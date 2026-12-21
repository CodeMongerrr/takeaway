#!/bin/zsh
# Builds Takeaway Staging from this checkout and publishes it, one version above the live one, or at
# APP_VERSION when that is set. The same three stages as publish-production.sh, so third-party build
# code never has a secret in its environment:
#
#   build   compiles everything. Needs TAKEAWAY_ISSUER_URL, TAKEAWAY_API_URL, POSTHOG_API_KEY and
#           STAGING_DOWNLOADS.
#   sign    signs, notarises and signs the update. Needs UPDATER_SIGNING_PRIVATE_KEY, APPLE_SIGNING_IDENTITY,
#           APPLE_TEAM_ID and APPLE_ID with APPLE_PASSWORD (or APPLE_NOTARY_PROFILE); it refuses without
#           them, so an ad-hoc, unnotarised app can never be published.
#   upload  checks the size and the feed, then uploads. Needs STAGING_BUCKET, STAGING_DOWNLOADS and
#           Cloudflare credentials.
#
# The deploy-staging workflow runs each stage as its own step. With no argument all three run.
# shortcut: as in publish-production.sh, a process can read the env another process of the same
# user started with (`ps eww`), so with no argument every stage sees every secret exported here.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
APP="$ROOT/apps/desktop-gpui"
# Kept between runs so each build only recompiles what changed.
CACHE="${TAKEAWAY_STAGING_CACHE:-$HOME/Library/Caches/takeaway-staging-ci}"
BUNDLE="$APP/target/packaging.noindex/aarch64-apple-darwin/release/bundle"
SECRETS=(APPLE_ID APPLE_PASSWORD UPDATER_SIGNING_PRIVATE_KEY CLOUDFLARE_API_TOKEN CLOUDFLARE_ACCOUNT_ID)
mkdir -p "$CACHE"
source "${0:A:h}/publish-lib.sh"

build() (
  unset $SECRETS
  : "${TAKEAWAY_ISSUER_URL:?}" "${TAKEAWAY_API_URL:?}" "${STAGING_DOWNLOADS:?}"
  # The app's analytics key is a public project key that ships inside the app. Stopping here beats
  # shipping a build that silently sends no usage or error reports.
  [[ "${POSTHOG_API_KEY:-}" == phc_* ]] || { echo "POSTHOG_API_KEY is missing or not a phc_ project key. Add the POSTHOG_API_KEY secret to this environment." >&2; exit 1; }

  live=$(curl -fsS "$STAGING_DOWNLOADS/latest.json" | python3 -c 'import json,sys; print(json.load(sys.stdin)["version"])')
  if [[ -n "${APP_VERSION:-}" ]]; then
    VERSION=$APP_VERSION
    # The app parses its version as semver; anything else turns its updater off for good.
    [[ $VERSION =~ '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' ]] \
      || { echo "APP_VERSION $VERSION must be MAJOR.MINOR.PATCH"; exit 1; }
    # The updater never moves down, so a build at or below the live one would reach nobody.
    python3 -c 'import sys; v=lambda s: tuple(map(int, s.split("."))); sys.exit(v(sys.argv[1]) <= v(sys.argv[2]))' "$VERSION" "$live" \
      || { echo "APP_VERSION $VERSION is not above the live $live"; exit 1; }
  else
    VERSION=$(bump "$live")
  fi
  echo "Publishing staging $VERSION (live: $live)"
  print -r -- "$VERSION" > "$CACHE/version"
  [[ -z "${GITHUB_OUTPUT:-}" ]] || print -r -- "version=$VERSION" >> "$GITHUB_OUTPUT"

  export TAKEAWAY_CHANNEL=staging APP_VERSION=$VERSION

  echo "== CLI and update tools"
  # The update signer is built here with the CLI, as production does. Left to bundle.py it compiles in
  # debug (2m26 in run 50806153925) while the signing key is already in the environment.
  (cd "$ROOT" && CARGO_TARGET_DIR="$CACHE/workspace" cargo build --locked --release -p takeaway-cli \
    && CARGO_TARGET_DIR="$CACHE/workspace" cargo build --locked --release -p updater-core --bins)
  # An official CLI ignores POSTHOG_HOST only if it was built with its channel.
  "$CACHE/workspace/release/takeaway" --version | grep -qF "($TAKEAWAY_CHANNEL)" \
    || { echo "The bundled CLI was built without TAKEAWAY_CHANNEL; refusing to package it." >&2; exit 1; }
  cp "$CACHE/workspace/release/takeaway" "$APP/packaging/resources/cli/takeaway-cli-aarch64-apple-darwin"

  echo "== Meeting helpers"
  (cd "$APP" && node packaging/prepare-meeting-helpers.mjs)

  echo "== App"
  (cd "$APP" && CARGO_TARGET_DIR="$CACHE/app" cargo build --locked --release)
  # The app ships stripped; its dSYM turns crash reports back into names and lines.
  "$APP/packaging/archive-dsym.sh" "$CACHE/app/release/desktop-gpui" "$APP/target/dsym/Takeaway-Staging-$VERSION.dSYM.zip"
)

# For a build made earlier by build-staging.yml and signed here: its version must still be above the live one.
check-version() (
  unset $SECRETS
  : "${STAGING_DOWNLOADS:?}"
  VERSION=$(<"$CACHE/version")
  [[ $VERSION =~ '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' ]] || { echo "The prebuilt version $VERSION is not MAJOR.MINOR.PATCH"; exit 1; }
  live=$(curl -fsS "$STAGING_DOWNLOADS/latest.json" | python3 -c 'import json,sys; print(json.load(sys.stdin)["version"])')
  python3 -c 'import sys; v=lambda s: tuple(map(int, s.split("."))); sys.exit(v(sys.argv[1]) <= v(sys.argv[2]))' "$VERSION" "$live" \
    || { echo "The prebuilt version $VERSION is not above the live $live; build again"; exit 1; }
)

sign() (
  unset CLOUDFLARE_API_TOKEN CLOUDFLARE_ACCOUNT_ID
  VERSION=$(<"$CACHE/version")
  # As in production: without these bundle.py would fall back to an ad-hoc signature and skip notarisation
  # (it only requires it for stable), and the upload would publish an app Gatekeeper blocks.
  : "${APPLE_SIGNING_IDENTITY:?}" "${APPLE_TEAM_ID:?}" "${UPDATER_SIGNING_PRIVATE_KEY:?the staging update signing key}"
  [[ -n "${APPLE_NOTARY_PROFILE:-}" ]] || : "${APPLE_ID:?}" "${APPLE_PASSWORD:?}"

  echo "== Bundle"
  # The signer built in the build stage, so cargo compiles nothing while the key is here.
  (cd "$APP" && UPDATER_SIGNER="${(q)CACHE}/workspace/release/sign-updater-artifact" \
    python3 packaging/bundle.py bundle --channel staging \
    --target aarch64-apple-darwin --binary "$CACHE/app/release/desktop-gpui" --version "$VERSION" --team-id "$APPLE_TEAM_ID" \
    --meeting-helpers ../../target/meeting-helpers)
)

# What the upload stage checks before anything leaves this machine, the same as production's.
check() (
  unset $SECRETS
  VERSION=$(<"$CACHE/version")
  DMG=$(ls "$BUNDLE"/dmg/*"_${VERSION}_"*.dmg)
  python3 "$APP/packaging/release_checks.py" size "$DMG"
  # Gatekeeper must accept both downloads offline: signed, notarised, and the ticket stapled.
  codesign --verify --deep --strict "$BUNDLE/macos/Takeaway Staging.app"
  xcrun stapler validate "$BUNDLE/macos/Takeaway Staging.app"
  xcrun stapler validate "$DMG"
  spctl -a -vv -t install "$DMG"
  # Signing succeeds even with the wrong key; installs would then reject every later update.
  "$CACHE/workspace/release/verify-updater-signature" \
    "$BUNDLE/update/Takeaway-Staging.app.tar.gz" "$BUNDLE/macos/Takeaway Staging.app.tar.gz.sig" \
    "$APP/packaging/config/desktop.conf.staging.json"
  # Newer builds update from the zstd archive; refuse before uploading anything if it or its feed
  # entry is missing (bundle.py skips it without the zstd tool).
  [[ -f "$BUNDLE/update/Takeaway-Staging.app.tar.zst" ]] && python3 -c 'import json,sys; json.load(open(sys.argv[1]))["platforms"]["darwin-aarch64-zst"]' "$BUNDLE/update/latest.json" \
    || { echo "The zstd update archive or its feed entry is missing; install zstd and rebuild"; exit 1; }
  "$CACHE/workspace/release/verify-updater-signature" \
    "$BUNDLE/update/Takeaway-Staging.app.tar.zst" "$BUNDLE/macos/Takeaway Staging.app.tar.zst.sig" \
    "$APP/packaging/config/desktop.conf.staging.json"
)

upload() (
  unset APPLE_ID APPLE_PASSWORD UPDATER_SIGNING_PRIVATE_KEY
  : "${STAGING_BUCKET:?}" "${STAGING_DOWNLOADS:?}"
  check
  VERSION=$(<"$CACHE/version")
  DMG=$(ls "$BUNDLE"/dmg/*"_${VERSION}_"*.dmg)
  ZST="$BUNDLE/update/Takeaway-Staging.app.tar.zst"
  put() { r2_put "$STAGING_BUCKET" "$@"; }

  echo "== Upload"
  # The installer and the update archive go first, the feed last, so no app sees a version
  # before its files are there.
  # The models and fonts this build downloads on first use, before anything that points at it.
  "$APP/packaging/upload-models.sh" "$STAGING_BUCKET" "$STAGING_DOWNLOADS"
  put "releases/$VERSION/Takeaway-Staging.app.tar.gz" "$BUNDLE/update/Takeaway-Staging.app.tar.gz" application/gzip no-cache
  put "releases/$VERSION/Takeaway-Staging.app.tar.zst" "$ZST" application/zstd no-cache
  python3 "$APP/packaging/release_checks.py" archives "$BUNDLE/update" "$STAGING_DOWNLOADS" "$VERSION" Takeaway-Staging
  put Takeaway-Staging.dmg "$DMG" application/x-apple-diskimage no-cache
  put latest.json "$BUNDLE/update/latest.json" application/json no-store
  python3 "$APP/packaging/release_checks.py" feed "$BUNDLE/update" "$STAGING_DOWNLOADS"
  echo "Staging $VERSION is live"
)

case ${1:-all} in
  build | check-version | sign | check | upload) $1 ;;
  all) build; sign; upload ;;
  *) echo "Usage: publish-staging.sh [build|check-version|sign|check|upload]"; exit 2 ;;
esac
