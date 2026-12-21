#!/bin/zsh
# Builds Takeaway (the stable channel) from this checkout and publishes it, one version above the
# live one. A copy of publish-staging.sh with the stable names, so a change here can't break
# staging's deploys. Three stages, so third-party build code never gets a secret in its env:
#
#   build   compiles everything. Needs TAKEAWAY_ISSUER_URL, TAKEAWAY_API_URL, POSTHOG_API_KEY and
#           PRODUCTION_DOWNLOADS. The first release has no feed to read, so it needs APP_VERSION
#           as well; later releases may set it to skip ahead.
#   sign    signs, notarises and signs the update. Needs APPLE_SIGNING_IDENTITY, APPLE_TEAM_ID,
#           APPLE_ID and APPLE_PASSWORD (or APPLE_NOTARY_PROFILE), and UPDATER_SIGNING_PRIVATE_KEY.
#   upload  checks what Gatekeeper and the updater will see, then uploads. Needs
#           PRODUCTION_BUCKET, PRODUCTION_DOWNLOADS and Cloudflare credentials.
#
# The deploy-production workflow runs each stage as its own step. With no argument, all three run. (check-version and check are
# for a build made earlier by build-production.yml, `check` alone is the rehearsal: never part of `all`.)
# shortcut: on macOS a process can read the env another process of the same user started with
# (`ps eww`). So with no argument, cargo, Swift and node can read every secret exported to this
# script, and in CI the app that bundle.py runs to check itself can read the sign step's
# secrets. If the dependency tree stops being trusted, run that check in a step with no secrets
# and give signing its own job on a fresh runner.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
APP="$ROOT/apps/desktop-gpui"
CACHE="${TAKEAWAY_PRODUCTION_CACHE:-$HOME/Library/Caches/takeaway-production-ci}"
BUNDLE="$APP/target/packaging.noindex/aarch64-apple-darwin/release/bundle"
# The update signer and verifier. A prebuilt release builds them in the signing job (stage `signer`); the old path uses the ones its build stage made.
TOOLS="${TAKEAWAY_PRODUCTION_TOOLS:-$CACHE/workspace}"
SECRETS=(APPLE_ID APPLE_PASSWORD UPDATER_SIGNING_PRIVATE_KEY CLOUDFLARE_API_TOKEN CLOUDFLARE_ACCOUNT_ID)
mkdir -p "$CACHE"

# The live version, or nothing when there's no feed yet (404). A DNS or network failure or any
# other status fails, so an outage never reads as "no release".
feed_version() {
  local out code
  out=$(curl -sS -w '\n%{http_code}' "$PRODUCTION_DOWNLOADS/latest.json") || true
  code=${out##*$'\n'}
  case $code in
    200) print -r -- "${out%$'\n'*}" | python3 -c 'import json,sys; print(json.load(sys.stdin)["version"])' ;;
    404) ;;
    *) echo "Couldn't read $PRODUCTION_DOWNLOADS/latest.json (HTTP ${code:-none}). Stopping." >&2; return 1 ;;
  esac
}
source "${0:A:h}/publish-lib.sh"
published() { published_at "$PRODUCTION_DOWNLOADS" "$1"; }

build() (
  unset $SECRETS
  : "${TAKEAWAY_ISSUER_URL:?}" "${TAKEAWAY_API_URL:?}" "${PRODUCTION_DOWNLOADS:?}"
  # The app's analytics key is a public project key that ships inside the app. Stopping here beats
  # shipping a build that silently sends no usage or error reports.
  [[ "${POSTHOG_API_KEY:-}" == phc_* ]] || { echo "POSTHOG_API_KEY is missing or not a phc_ project key. Set the repository variable TAKEAWAY_POSTHOG_API_KEY (the public phc_ project key; the old path also accepts the POSTHOG_API_KEY secret)." >&2; exit 1; }
  live=$(feed_version)
  if [[ -n "${APP_VERSION:-}" ]]; then
    VERSION=$APP_VERSION
    # The app parses its version as semver; anything else turns its updater off for good.
    [[ $VERSION =~ '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' ]] \
      || { echo "APP_VERSION $VERSION must be MAJOR.MINOR.PATCH"; exit 1; }
    # The updater never moves down, so a release at or below the live one would reach nobody.
    [[ -z "$live" ]] || python3 -c 'import sys; v=lambda s: tuple(map(int, s.split("."))); sys.exit(v(sys.argv[1]) <= v(sys.argv[2]))' "$VERSION" "$live" \
      || { echo "APP_VERSION $VERSION is not above the live $live"; exit 1; }
    ! published "$VERSION" || { echo "APP_VERSION $VERSION was published before; choose a higher one"; exit 1; }
  elif [[ -n "$live" ]]; then
    VERSION=$(bump "$live")
    while published "$VERSION"; do VERSION=$(bump "$VERSION"); done
  else
    echo "No live feed at $PRODUCTION_DOWNLOADS; set APP_VERSION for the first release"; exit 1
  fi
  echo "Publishing production $VERSION (live: ${live:-none})"
  print -r -- "$VERSION" > "$CACHE/version"
  [[ -z "${GITHUB_OUTPUT:-}" ]] || print -r -- "version=$VERSION" >> "$GITHUB_OUTPUT"

  export TAKEAWAY_CHANNEL=stable APP_VERSION=$VERSION

  echo "== CLI and update tools"
  (cd "$ROOT" && CARGO_TARGET_DIR="$CACHE/workspace" cargo build --locked --release -p takeaway-cli \
    && CARGO_TARGET_DIR="$CACHE/workspace" cargo build --locked --release -p updater-sign -p updater-core --bins)
  # An official CLI ignores POSTHOG_HOST only if it was built with its channel.
  "$CACHE/workspace/release/takeaway" --version | grep -qF "($TAKEAWAY_CHANNEL)" \
    || { echo "The bundled CLI was built without TAKEAWAY_CHANNEL; refusing to package it." >&2; exit 1; }
  cp "$CACHE/workspace/release/takeaway" "$APP/packaging/resources/cli/takeaway-cli-aarch64-apple-darwin"

  echo "== Meeting helpers"
  (cd "$APP" && node packaging/prepare-meeting-helpers.mjs)

  echo "== App"
  (cd "$APP" && CARGO_TARGET_DIR="$CACHE/app" cargo build --locked --release)
  "$APP/packaging/archive-dsym.sh" "$CACHE/app/release/desktop-gpui" "$APP/target/dsym/Takeaway-$VERSION.dSYM.zip"
)

# The update signer, built from this checkout in the signing job before any key is there. It is its own small crate
# (updater-sign: the minisign crates and nothing else), so very little foreign code is compiled next to the keys.
signer() (
  unset $SECRETS
  (cd "$ROOT" && CARGO_TARGET_DIR="$TOOLS" cargo build --locked --release -p updater-sign --bins)
)

# The client's own verification tools (updater-core), built in the check job, which holds no credential.
verifier() (
  unset $SECRETS
  (cd "$ROOT" && CARGO_TARGET_DIR="$TOOLS" cargo build --locked --release -p updater-core --bins)
)

# For a build made earlier by build-production.yml and signed here: the version compiled into it must still be the next
# one. Another release may have landed since, and the updater never moves down.
check-version() (
  unset $SECRETS
  : "${PRODUCTION_DOWNLOADS:?}"
  VERSION=$(<"$CACHE/version")
  [[ -z "${EXPECT_VERSION:-}" || "$EXPECT_VERSION" == "$VERSION" ]] || { echo "The prebuilt version is $VERSION, not the requested $EXPECT_VERSION"; exit 1; }
  [[ $VERSION =~ '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' ]] || { echo "The prebuilt version $VERSION is not MAJOR.MINOR.PATCH"; exit 1; }
  live=$(feed_version)
  [[ -z "$live" ]] || python3 -c 'import sys; v=lambda s: tuple(map(int, s.split("."))); sys.exit(v(sys.argv[1]) <= v(sys.argv[2]))' "$VERSION" "$live" \
    || { echo "The prebuilt version $VERSION is not above the live $live; build again"; exit 1; }
  ! published "$VERSION" || { echo "Version $VERSION was published before; build again"; exit 1; }
)

sign() (
  unset CLOUDFLARE_API_TOKEN CLOUDFLARE_ACCOUNT_ID
  # A prebuilt release must sign with tools built in this job, never ones that came out of the build job's artifact.
  [[ "${TAKEAWAY_SKIP_APP_RUN:-}" != 1 || -n "${TAKEAWAY_PRODUCTION_TOOLS:-}" ]] || { echo "TAKEAWAY_PRODUCTION_TOOLS must name the directory of the tools built here"; exit 1; }
  VERSION=$(<"$CACHE/version")
  : "${APPLE_SIGNING_IDENTITY:?}" "${APPLE_TEAM_ID:?}" "${UPDATER_SIGNING_PRIVATE_KEY:?the stable update signing key}"
  # bundle.py would skip notarisation without these, and Gatekeeper then blocks every download.
  [[ -n "${APPLE_NOTARY_PROFILE:-}" ]] || : "${APPLE_ID:?}" "${APPLE_PASSWORD:?}"

  echo "== Bundle"
  # The signer is built before the key exists (build stage, or stage `signer`), so cargo compiles nothing while it is here.
  (cd "$APP" && UPDATER_SIGNER="${(q)TOOLS}/release/sign-updater-artifact" \
    python3 packaging/bundle.py bundle --channel stable --target aarch64-apple-darwin \
    --binary "$CACHE/app/release/desktop-gpui" --version "$VERSION" --team-id "$APPLE_TEAM_ID" \
    --meeting-helpers ../../target/meeting-helpers)
)

# The bundled app runs here, so this stage has no secret. With TAKEAWAY_SKIP_APP_RUN=1 on the sign step, bundle.py leaves
# that run to this stage.
verify-app() (
  unset $SECRETS
  : "${APPLE_TEAM_ID:?}"
  VERSION=$(<"$CACHE/version")
  (cd "$APP" && python3 packaging/bundle.py verify --channel stable --target aarch64-apple-darwin \
    --version "$VERSION" --team-id "$APPLE_TEAM_ID" --meeting-helpers ../../target/meeting-helpers "$BUNDLE")
)

check() (
  unset $SECRETS
  VERSION=$(<"$CACHE/version")
  DMG=$(ls "$BUNDLE"/dmg/*"_${VERSION}_"*.dmg)
  [[ -f "$BUNDLE/update/latest.json" ]] || { echo "No update feed: the stable updater config has no feed or key"; exit 1; }
  python3 "$APP/packaging/release_checks.py" size "$DMG"
  # Gatekeeper must accept both downloads offline: signed, notarised, and the ticket stapled.
  codesign --verify --deep --strict "$BUNDLE/macos/Takeaway.app"
  xcrun stapler validate "$BUNDLE/macos/Takeaway.app"
  xcrun stapler validate "$DMG"
  spctl -a -vv -t install "$DMG"
  # Newer builds update from the zstd archive, under the feed's darwin-aarch64-zst entry.
  python3 -c 'import json,sys; json.load(open(sys.argv[1]))["platforms"]["darwin-aarch64-zst"]' "$BUNDLE/update/latest.json" \
    || { echo "The feed has no darwin-aarch64-zst entry; install zstd and rebuild"; exit 1; }
  # The feed is checked the way the app's updater checks it (verify_release on every entry, with the feed's version):
  # signing succeeds even with the wrong key, and installs would then reject every later update.
  "$TOOLS/release/verify-update-feed" "$BUNDLE/update/latest.json" "$BUNDLE/update" \
    "$APP/packaging/config/desktop.conf.stable-macos.json"
)

# Only uploads, from files the signing job already checked. No codesign, so it runs on Linux.
publish() (
  unset APPLE_ID APPLE_PASSWORD UPDATER_SIGNING_PRIVATE_KEY
  : "${PRODUCTION_BUCKET:?}" "${PRODUCTION_DOWNLOADS:?}"
  check-version  # repeated here: a retry may find another release of the same commit already live
  VERSION=$(<"$CACHE/version")
  DMG=$(ls "$BUNDLE"/dmg/*"_${VERSION}_"*.dmg)
  put() { r2_put "$PRODUCTION_BUCKET" "$@"; }

  echo "== Upload"
  # The release under its version first. The feed points at that archive, which never changes,
  # and a rollback puts this feed back in place. Then the installer, and the feed last, so no app
  # sees a version before its files are there.
  # The speaker models this build downloads on first launch, before anything points at it.
  "$APP/packaging/upload-models.sh" "$PRODUCTION_BUCKET" "$PRODUCTION_DOWNLOADS"
  put "releases/$VERSION/Takeaway.dmg" "$DMG" application/x-apple-diskimage "public, max-age=31536000, immutable"
  put "releases/$VERSION/Takeaway.app.tar.gz" "$BUNDLE/update/Takeaway.app.tar.gz" application/gzip no-cache
  put "releases/$VERSION/Takeaway.app.tar.zst" "$BUNDLE/update/Takeaway.app.tar.zst" application/zstd no-cache
  python3 "$APP/packaging/release_checks.py" archives "$BUNDLE/update" "$PRODUCTION_DOWNLOADS" "$VERSION" Takeaway
  # The root installer before the versioned feed, so the one write that can leave "published" without "live" is the
  # root feed that follows it.
  put Takeaway.dmg "$DMG" application/x-apple-diskimage no-cache
  put "releases/$VERSION/latest.json" "$BUNDLE/update/latest.json" application/json no-cache
  put latest.json "$BUNDLE/update/latest.json" application/json no-store

  python3 "$APP/packaging/release_checks.py" feed "$BUNDLE/update" "$PRODUCTION_DOWNLOADS"
  echo "Production $VERSION is live"
)


upload() (
  check
  publish
)

case ${1:-all} in
  build | signer | verifier | check-version | sign | verify-app | check | publish | upload) $1 ;;
  all) build; sign; upload ;;
  *) echo "Usage: publish-production.sh [build|signer|verifier|check-version|sign|verify-app|check|publish|upload]"; exit 2 ;;
esac
