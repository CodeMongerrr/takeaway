#!/usr/bin/env python3
"""Remove repo-owned path dependencies from the app target before rust-cache runs.

Swatinem/rust-cache treats crates outside the app workspace root as dependencies. Shared
crates under crates/ are outside apps/desktop-gpui, so remove just those with cargo clean.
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
            if (path := Path(package["manifest_path"]).resolve()).is_relative_to(repo)
            and not path.is_relative_to(workspace)
        }
    )
    if not own:
        print(f"No repo-owned path dependencies outside {workspace}")
        return 0
    subprocess.run(
        ["cargo", "clean", "--manifest-path", str(manifest), "-p", *own],
        check=True,
    )
    print(f"Cleaned {len(own)} repo-owned path dependencies from {workspace / 'target'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
