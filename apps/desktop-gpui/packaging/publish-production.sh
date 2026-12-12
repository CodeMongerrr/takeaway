#!/bin/zsh
# Builds Takeaway (the stable channel) from this checkout and publishes it, one version above the
# live one. Run by the deploy-production workflow. Needs TAKEAWAY_ISSUER_URL, TAKEAWAY_API_URL,
# PRODUCTION_BUCKET, PRODUCTION_DOWNLOADS, Cloudflare credentials and UPDATER_SIGNING_PRIVATE_KEY in
# the environment. The first release has no feed to read, so it needs APP_VERSION as well; later
# releases may set it to skip ahead. A copy of publish-staging.sh with the stable names, so a
# change here can't break staging's deploys.
set -euo pipefail

: "${TAKEAWAY_ISSUER_URL:?}" "${TAKEAWAY_API_URL:?}" "${PRODUCTION_BUCKET:?}" "${PRODUCTION_DOWNLOADS:?}"
: "${UPDATER_SIGNING_PRIVATE_KEY:?the stable update signing key}"
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
APP="$ROOT/apps/desktop-gpui"
CACHE="$HOME/Library/Caches/takeaway-production-ci"
mkdir -p "$CACHE"

feed_version() { curl -fsS "$PRODUCTION_DOWNLOADS/latest.json" | python3 -c 'import json,sys; print(json.load(sys.stdin)["version"])'; }
bump() { python3 -c 'import sys; a,b,c=sys.argv[1].split("."); print(f"{a}.{b}.{int(c)+1}")' "$1"; }
# A rolled-back release keeps its copy under releases/, and apps already on it never take a fix
# that reuses its number.
published() { [[ $(curl -sI -o /dev/null -w '%{http_code}' "$PRODUCTION_DOWNLOADS/releases/$1/latest.json") == 200 ]]; }
live=$(feed_version 2>/dev/null || true)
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

export TAKEAWAY_CHANNEL=stable APP_VERSION=$VERSION

echo "== CLI"
(cd "$ROOT" && CARGO_TARGET_DIR="$CACHE/workspace" cargo build --locked --release -p takeaway-cli)
cp "$CACHE/workspace/release/takeaway" "$APP/packaging/resources/cli/takeaway-cli-aarch64-apple-darwin"

echo "== Meeting helpers"
(cd "$APP" && node packaging/prepare-meeting-helpers.mjs)

echo "== App"
(cd "$APP" && CARGO_TARGET_DIR="$CACHE/app" cargo build --locked --release)

echo "== Bundle"
(cd "$APP" && APPLE_SIGNING_IDENTITY="${APPLE_SIGNING_IDENTITY:?}" python3 packaging/bundle.py bundle --channel stable \
  --target aarch64-apple-darwin --binary "$CACHE/app/release/desktop-gpui" --version "$VERSION" \
  --meeting-helpers ../../target/meeting-helpers)

BUNDLE="$APP/target/packaging.noindex/aarch64-apple-darwin/release/bundle"
DMG=$(ls "$BUNDLE"/dmg/*"_${VERSION}_"*.dmg)
[[ -f "$BUNDLE/update/latest.json" ]] || { echo "No update feed: the stable updater config has no feed or key"; exit 1; }
# Signing succeeds even with the wrong key; stable installs would then reject every later update.
(cd "$ROOT" && cargo run --locked -q -p updater-core --bin verify-updater-signature -- \
  "$BUNDLE/update/Takeaway.app.tar.gz" "$BUNDLE/macos/Takeaway.app.tar.gz.sig" \
  "$APP/packaging/config/desktop.conf.stable-macos.json")
put() {
  (cd "$ROOT/apps/takeaway-api" && pnpm exec wrangler r2 object put "$PRODUCTION_BUCKET/$1" \
    --file "$2" --content-type "$3" --cache-control "$4" --remote)
}

echo "== Upload"
# Copies under the version first, so a rollback can put this release back in place. Then the
# installer and the update archive, the feed last, so no app sees a version before its files are there.
put "releases/$VERSION/Takeaway.dmg" "$DMG" application/x-apple-diskimage "public, max-age=31536000, immutable"
put "releases/$VERSION/Takeaway.app.tar.gz" "$BUNDLE/update/Takeaway.app.tar.gz" application/gzip no-cache
put "releases/$VERSION/latest.json" "$BUNDLE/update/latest.json" application/json no-cache
put Takeaway.dmg "$DMG" application/x-apple-diskimage no-cache
put Takeaway.app.tar.gz "$BUNDLE/update/Takeaway.app.tar.gz" application/gzip no-cache
put latest.json "$BUNDLE/update/latest.json" application/json no-store

served=$(feed_version)
[[ "$served" == "$VERSION" ]] || { echo "The feed serves $served, not $VERSION"; exit 1; }
want=$(shasum -a 256 "$BUNDLE/update/Takeaway.app.tar.gz" | cut -d' ' -f1)
got=$(curl -fsS "$PRODUCTION_DOWNLOADS/Takeaway.app.tar.gz" | shasum -a 256 | cut -d' ' -f1)
[[ "$want" == "$got" ]] || { echo "The served update archive differs from the build"; exit 1; }
echo "Production $VERSION is live"
