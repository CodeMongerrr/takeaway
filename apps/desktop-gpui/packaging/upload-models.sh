#!/bin/zsh
# Puts each model the app downloads on first use under models/<sha256>.onnx, unless that exact
# file is already served, then checks the served bytes. Hash-named files never change, so old
# releases keep finding theirs. Usage: upload-models.sh <bucket> <downloads base URL>
set -euo pipefail
bucket=$1 downloads=$2
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
# Keep in step with the ASSET constants in crates/embedding and crates/pyannote-local.
for model in crates/embedding/src/onnx/embedding.onnx crates/pyannote-local/src/data/segmentation.onnx; do
  sha=$(shasum -a 256 "$ROOT/$model" | cut -d' ' -f1)
  url="$downloads/models/$sha.onnx"
  # Only a 200 means it is served; Cloudflare Access answers a protected path with 302.
  if [[ "$(curl -sI -o /dev/null -w '%{http_code}' "$url")" != 200 ]]; then
    (cd "$ROOT/apps/takeaway-api" && pnpm exec wrangler r2 object put "$bucket/models/$sha.onnx" \
      --file "$ROOT/$model" --content-type application/octet-stream \
      --cache-control "public, max-age=31536000, immutable" --remote)
  fi
  [[ "$(curl -fsS "$url" | shasum -a 256 | cut -d' ' -f1)" == "$sha" ]] \
    || { echo "The served $url differs from $model"; exit 1; }
done
