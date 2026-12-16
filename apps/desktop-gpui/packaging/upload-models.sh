#!/bin/zsh
# Puts each file the app downloads on first use (models, PDF fonts) under models/<sha256>.<ext>,
# unless that exact file is already served, then checks the served bytes. Hash-named files never
# change, so old releases keep finding theirs. Usage: upload-models.sh <bucket> <downloads base URL>
set -euo pipefail
bucket=$1 downloads=$2
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
# Keep in step with the Asset constants in crates/embedding, crates/pyannote-local and
# crates/export-core (platform::assets tests check the hashes).
for model in crates/embedding/src/onnx/embedding.onnx crates/pyannote-local/src/data/segmentation.onnx \
  crates/export-core/fonts/Pretendard-{Regular,Medium,SemiBold,Bold}.otf; do
  sha=$(shasum -a 256 "$ROOT/$model" | cut -d' ' -f1)
  name="$sha.${model##*.}"
  url="$downloads/models/$name"
  # Only a 200 means it is served; Cloudflare Access answers a protected path with 302.
  if [[ "$(curl -sI -o /dev/null -w '%{http_code}' "$url")" != 200 ]]; then
    (cd "$ROOT/apps/takeaway-api" && pnpm exec wrangler r2 object put "$bucket/models/$name" \
      --file "$ROOT/$model" --content-type application/octet-stream \
      --cache-control "public, max-age=31536000, immutable" --remote)
  fi
  [[ "$(curl -fsS "$url" | shasum -a 256 | cut -d' ' -f1)" == "$sha" ]] \
    || { echo "The served $url differs from $model"; exit 1; }
done
