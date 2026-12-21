# Shared by publish-staging.sh and publish-production.sh (sourced, zsh).

# The next patch version after $1.
bump() { python3 -c 'import sys; a,b,c=sys.argv[1].split("."); print(f"{a}.{b}.{int(c)+1}")' "$1"; }

# Uploads one file to an R2 bucket through wrangler: r2_put <bucket> <key> <file> <content-type> <cache-control>
r2_put() {
  (cd "$ROOT/apps/takeaway-api" && pnpm exec wrangler r2 object put "$1/$2" \
    --file "$3" --content-type "$4" --cache-control "$5" --remote)
}
