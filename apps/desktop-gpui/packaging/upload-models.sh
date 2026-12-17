#!/bin/zsh
# Puts each file the app downloads on first use (models, PDF fonts) under models/<sha256>.<ext>,
# unless that exact file is already served, then checks the served bytes. Hash-named files never
# change, so old releases keep finding theirs. Run before the installer and update are uploaded,
# so a failure here never leaves a release half published.
# Usage: upload-models.sh <bucket> <downloads base URL>
set -euo pipefail
bucket=$1 downloads=$2
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
# Keep in step with the Asset constants in crates/embedding, crates/pyannote-local and
# crates/export-core (platform::assets tests check the hashes and sizes).
models=(crates/embedding/src/onnx/embedding.onnx crates/pyannote-local/src/data/segmentation.onnx
  crates/export-core/fonts/Pretendard-{Regular,Medium,SemiBold,Bold}.otf)

name() { print -r -- "$(shasum -a 256 "$ROOT/$1" | cut -d' ' -f1).${1##*.}"; }
code() { curl -sI -o /dev/null -w '%{http_code}' "$1"; }

# A sign-in in front of models/ answers with a redirect. Publishing there would be wasted, and
# the app couldn't fetch the files anyway, so say so loudly and leave the rest of the release be.
probe=$(code "$downloads/models/$(name $models[1])")
if [[ $probe == 3* ]]; then
  print -r -- "WARNING: $downloads/models/ is behind a sign-in (HTTP $probe). Models and fonts were NOT published; this build can't download them until that path is public." >&2
  exit 0
fi

for model in $models; do
  file=$(name "$model")
  url="$downloads/models/$file"
  answer=$(code "$url")
  case $answer in
    200) ;;
    404)
      (cd "$ROOT/apps/takeaway-api" && pnpm exec wrangler r2 object put "$bucket/models/$file" \
        --file "$ROOT/$model" --content-type application/octet-stream \
        --cache-control "public, max-age=31536000, immutable" --remote) ;;
    *) print -r -- "Can't publish $model: $url answers HTTP $answer" >&2; exit 1 ;;
  esac
  served=$(mktemp)
  answer=$(curl -sS -o "$served" -w '%{http_code}' "$url")
  got=$(shasum -a 256 "$served" | cut -d' ' -f1)
  rm -f "$served"
  [[ $answer == 200 && $got == ${file%.*} ]] \
    || { print -r -- "The served $url (HTTP $answer) differs from $model" >&2; exit 1; }
done
