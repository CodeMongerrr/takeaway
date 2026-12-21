#!/usr/bin/env python3
"""Remove every repo-owned package from the target dir before the CI dependency cache is saved.

Our crates change on every commit, so their build output would only grow the cache. Third-party
dependencies stay.
"""

import json
import subprocess
import sys
from pathlib import Path


def own_package_ids(metadata: dict, repo: Path) -> list[str]:
    """Package ids, not names: two repo crates can share a name with a registry crate, and `-p name` is then ambiguous."""
    return sorted(
        package["id"]
        for package in metadata["packages"]
        if Path(package["manifest_path"]).resolve().is_relative_to(repo)
    )


def main() -> int:
    manifest = Path(sys.argv[1]).resolve()
    workspace = manifest.parent
    repo = next(
        (parent for parent in (workspace, *workspace.parents) if (parent / ".git").exists()),
        workspace,
    )
    metadata = json.loads(
        subprocess.check_output(
            [
                "cargo",
                "metadata",
                "--locked",
                "--format-version",
                "1",
                # Only this runner's platform: the others' crates are never built, so never downloaded here.
                "--filter-platform",
                "aarch64-apple-darwin",
                "--manifest-path",
                str(manifest),
            ],
            text=True,
        )
    )
    own = own_package_ids(metadata, repo)
    if not own:
        print(f"No repo-owned packages in {workspace}")
        return 0
    subprocess.run(
        ["cargo", "clean", "--manifest-path", str(manifest), "-p", *own],
        check=True,
    )
    print(f"Cleaned {len(own)} repo-owned packages from {workspace / 'target'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
