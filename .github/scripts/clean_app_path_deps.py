#!/usr/bin/env python3
"""Remove every repo-owned package from the target dir before the CI dependency cache is saved.

Our crates change on every commit, so their build output would only grow the cache. Third-party
dependencies stay.
"""

import json
import subprocess
import sys
from pathlib import Path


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
                "--manifest-path",
                str(manifest),
            ],
            text=True,
        )
    )
    own = sorted(
        {
            package["name"]
            for package in metadata["packages"]
            if Path(package["manifest_path"]).resolve().is_relative_to(repo)
        }
    )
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
