# Shared by publish-staging.sh and publish-production.sh (sourced, zsh).

# The next patch version after $1.
bump() { python3 -c 'import sys; a,b,c=sys.argv[1].split("."); print(f"{a}.{b}.{int(c)+1}")' "$1"; }

# Uploads one file to an R2 bucket through wrangler: r2_put <bucket> <key> <file> <content-type> <cache-control>
r2_put() {
  (cd "$ROOT/apps/takeaway-api" && pnpm exec wrangler r2 object put "$1/$2" \
    --file "$3" --content-type "$4" --cache-control "$5" --remote)
}

# Is this version already out under releases/? A rolled-back release keeps its copy there, and apps already on it never
# take a fix that reuses its number. Only 200 and 404 answer that; anything else stops the script.
# published_at <downloads url> <version>   (returns 0 for yes, 1 for no)
published_at() {
  local code
  code=$(curl -sSI -o /dev/null -w '%{http_code}' "$1/releases/$2/latest.json") || true
  case $code in
    200) return 0 ;;
    404) return 1 ;;
    *) echo "Couldn't check $1/releases/$2 (HTTP ${code:-none}). Stopping." >&2; exit 1 ;;
  esac
}
