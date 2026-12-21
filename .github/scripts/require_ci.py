"""Only a completed full push run for this deployment revision can authorize release."""

import json
import os
import subprocess

# Include the underlying jobs so a green rollup with skipped native work is insufficient.
REQUIRED = {
    "changes", "api-checks", "repo-guard", "mac-native", "dmg-size",
    "quick-crates", "quick-app", "rust-crates", "mac-app", "mac-checks", "takeaway-api",
    "crates-checks (test)", "crates-checks (clippy)", "app-checks (test)", "app-checks (clippy)",
}


def api(path):
    repo = os.environ["GITHUB_REPOSITORY"]
    return json.loads(subprocess.check_output(["gh", "api", f"repos/{repo}/actions/{path}"]))


def require_ci(branch, sha):
    if branch not in ("staging", "main"):
        raise SystemExit("Deployments require staging or main")
    runs = api(f"workflows/ci.yml/runs?event=push&branch={branch}&head_sha={sha}&per_page=1")
    # Never fall back to an older success while the latest attempt is red or pending.
    run = next(iter(runs["workflow_runs"]), None)
    if not run or not (
        run["event"] == "push" and run["head_branch"] == branch and run["head_sha"] == sha
        and run["status"] == "completed" and run["conclusion"] == "success"
    ):
        raise SystemExit(f"Full push CI has not passed for {branch} at {sha}")
    result = api(f"runs/{run['id']}/jobs?filter=latest&per_page=100")
    # Fail closed if the run ever has more jobs than one page shows.
    if result["total_count"] > len(result["jobs"]):
        raise SystemExit(f"CI run {run['id']} has {result['total_count']} jobs; only {len(result['jobs'])} were read")
    passed = {job["name"] for job in result["jobs"] if job["conclusion"] == "success"}
    if missing := REQUIRED - passed:
        raise SystemExit("Missing successful CI jobs: " + ", ".join(sorted(missing)))
    print(f"Verified CI run {run['id']} for {branch} at {sha}")


if __name__ == "__main__":
    require_ci(os.environ["GITHUB_REF_NAME"], os.environ["GITHUB_SHA"])
