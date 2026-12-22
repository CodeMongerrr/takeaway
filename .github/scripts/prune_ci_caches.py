"""Keep the newest CI dependency cache for each job and check; delete the older ones.

Only keys that start with `ci-deps-v2-` and name one of the four job/check pairs and the DMG size build are ever touched, so the
deploy caches (`staging-rust-v2-`, `production-rust-`) can never match. Only caches saved on staging count.
"""

import json
import os
import re
import subprocess

GROUP = re.compile(r"^(ci-deps-v2-(?:(?:crates-checks|app-checks)-(?:test|clippy)|dmg-size))-xcode-")
REF = "refs/heads/staging"


def api(*args):
    return subprocess.check_output(["gh", "api", *args], text=True)


def listed(repo):
    # --paginate prints one JSON document per page.
    text = api("--paginate", f"repos/{repo}/actions/caches?per_page=100&ref={REF}&key=ci-deps-v2-")
    decoder, caches, at = json.JSONDecoder(), [], 0
    while at < len(text):
        page, at = decoder.raw_decode(text, at)
        caches += page["actions_caches"]
        while at < len(text) and text[at].isspace():
            at += 1
    return caches


def stale(caches):
    """The caches to delete (id, key), and the newest kept per group."""
    groups = {}
    for cache in caches:
        match = GROUP.match(cache["key"])
        if match and cache.get("ref", REF) == REF:
            groups.setdefault(match.group(1), []).append(cache)
    delete, keep = [], []
    for group in sorted(groups):
        newest, *older = sorted(groups[group], key=lambda c: c["created_at"], reverse=True)
        keep.append(newest)
        delete += older
    return delete, keep


def main():
    repo = os.environ["GITHUB_REPOSITORY"]
    delete, keep = stale(listed(repo))
    for cache in delete:
        api("-X", "DELETE", f"repos/{repo}/actions/caches/{cache['id']}")
    print("| Kept cache | MB (compressed, measured) |\n| --- | ---: |")
    for cache in keep:
        print(f"| `{cache['key'][:90]}` | {cache['size_in_bytes'] / 1e6:.0f} |")
    print(f"\nDeleted {len(delete)} older CI cache(s).")


if __name__ == "__main__":
    main()
