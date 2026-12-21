"""Only a completed full push run for this deployment revision can authorize release.

A main commit may also be released on the strength of staging's full run, but only when its tree is byte for byte
the tree of a parent commit that passed there. Everything else, and any doubt, needs main's own full run.
"""

import json
import os
import subprocess
import sys

# Include the underlying jobs so a green rollup with skipped native work is insufficient.
REQUIRED = {
    "changes", "api-checks", "repo-guard",
    "quick-crates", "quick-app", "rust-crates", "mac-app", "mac-checks", "takeaway-api",
    "crates-portable", "crates-checks (test)", "crates-checks (clippy)", "app-checks (test)", "app-checks (clippy)",
}
# What main's own run must show when its heavy lanes were skipped because staging already proved the same tree:
# the history and secret scan really ran, and the four named checks passed.
# The gate and the checks run from the commit they judge, so the shortcut is refused whenever these paths changed
# since the last production release (the code that could weaken a check is then checked by a full run on main).
# TEMPORARY (runner window): the branch that plays staging.
STAGING = os.environ.get("TAKEAWAY_STAGING_BRANCH", "staging")
PROTECTED_PATHS = (".github", "tools/repo-guard")
# The four required check names and the jobs that prove the scans ran; with the lanes skipped these are what must be green.
AGGREGATORS = {"rust-crates", "mac-app", "mac-checks", "takeaway-api"}
MAIN_WHEN_IDENTICAL = {"changes", "identical", "repo-guard", "rust-crates", "mac-app", "mac-checks", "takeaway-api"}


def gh(path):
    return json.loads(subprocess.check_output(["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"]))


def api(path):
    return gh(f"actions/{path}")


def successful_jobs(run):
    result = api(f"runs/{run['id']}/jobs?filter=latest&per_page=100")
    # Fail closed if the run ever has more jobs than one page shows.
    if result["total_count"] > len(result["jobs"]):
        raise SystemExit(f"CI run {run['id']} has {result['total_count']} jobs; only {len(result['jobs'])} were read")
    return {job["name"] for job in result["jobs"] if job["conclusion"] == "success"}


def latest_push_run(branch, sha):
    runs = api(f"workflows/ci.yml/runs?event=push&branch={branch}&head_sha={sha}&per_page=1")
    # Never fall back to an older success while the latest attempt is red or pending.
    return next(iter(runs["workflow_runs"]), None)


def completed_ok(run, branch, sha):
    return bool(run) and (
        run["event"] == "push" and run["head_branch"] == branch and run["head_sha"] == sha
        and run["status"] == "completed" and run["conclusion"] == "success"
    )


def full_run(branch, sha):
    run = latest_push_run(branch, sha)
    if not completed_ok(run, branch, sha):
        raise SystemExit(f"Full push CI has not passed for {branch} at {sha}")
    if missing := REQUIRED - successful_jobs(run):
        raise SystemExit("Missing successful CI jobs: " + ", ".join(sorted(missing)))
    return run


def path_sha(commit, path):
    """The git object id of `path` in a commit (None if absent), read one directory level at a time."""
    sha = gh(f"commits/{commit}")["commit"]["tree"]["sha"]
    for name in path.split("/"):
        tree = gh(f"git/trees/{sha}")
        if tree.get("truncated"):
            raise SystemExit("A directory listing was truncated")
        sha = next((e["sha"] for e in tree["tree"] if e["path"] == name), None)
        if sha is None:
            return None
    return sha


def protected_paths_equal(sha, other, what):
    for path in PROTECTED_PATHS:
        if path_sha(sha, path) != path_sha(other, path):
            raise SystemExit(f"{path} changed since {what}; a full run is required")


def last_release_sha():
    """The commit of the newest production run that really uploaded a release (not a rehearsal, not a run that stopped)."""
    runs = api("workflows/deploy-production.yml/runs?status=success&branch=main&per_page=20")["workflow_runs"]
    for run in runs:
        jobs = api(f"runs/{run['id']}/jobs?per_page=100")
        if jobs["total_count"] > len(jobs["jobs"]):
            raise SystemExit("More jobs than one page")
        uploaded = {("publish", "Upload the signed release"), ("mac", "Check the signatures, then upload")}
        if run["head_branch"] == "main" and any((j["name"], x["name"]) in uploaded and x["conclusion"] == "success" for j in jobs["jobs"] for x in j["steps"]):
            return run["head_sha"]
    raise SystemExit("No earlier production release to compare the workflows with")


def protected_paths_unchanged(sha):
    """Refuse unless the workflows, gate scripts and repo guard are exactly as in the last production release."""
    protected_paths_equal(sha, last_release_sha(), "the last production release")


def full_staging_run(commit):
    """A push run on staging for `commit` that ran every lane to green: the previous tip, or a parent of a release."""
    run = latest_push_run(STAGING, commit)
    if not completed_ok(run, STAGING, commit) or run["head_repository"]["full_name"] != os.environ["GITHUB_REPOSITORY"]:
        raise SystemExit(f"{commit} has no green staging run of its own")
    if REQUIRED - successful_jobs(run):
        raise SystemExit(f"{commit}'s staging run did not run every lane to green")
    return run


def pr_tested_run(sha):
    """The green pull request run that tested exactly what landed as staging commit `sha`, else SystemExit.

    `sha` must be a merge of the previous staging tip B and the head H of a pull request from this repository, and
    the PR's newest run must have tested H on top of that same B with EVERY lane green (a lane skipped by a path filter
    is not proof on this content). Same two parents, same merge: same tree. B must have a full green run of its own,
    and the workflows and repo guard must not have changed. No chains: anything else runs the full checks."""
    repository = os.environ["GITHUB_REPOSITORY"]
    try:
        parents = [p["sha"] for p in gh(f"commits/{sha}")["parents"]]
        if len(parents) != 2:
            raise SystemExit("Not a merge of a previous tip and a pull request head")
        base, head = parents
        protected_paths_equal(sha, base, "the previous staging tip")
        pr = next((p for p in gh(f"commits/{sha}/pulls") if p.get("merge_commit_sha") == sha and p["head"]["sha"] == head
                   and p["base"]["ref"] == STAGING and p["head"]["repo"]["full_name"] == repository), None)
        if pr is None:
            raise SystemExit("No pull request from this repository merged as this commit")
        runs = api(f"workflows/ci.yml/runs?event=pull_request&head_sha={head}&per_page=30")["workflow_runs"]
        # The list of pull requests on a run is empty once the branch is gone, so the run is matched by head commit,
        # repository and branch, and the base it was tested on is read from its title (see run-name in ci.yml).
        mine = [r for r in runs if r["head_repository"]["full_name"] == repository and r["head_sha"] == head
                and r["head_branch"] == pr["head"]["ref"] and r["event"] == "pull_request"]
        run = max(mine, key=lambda r: r["created_at"], default=None)  # never fall back to an older green run
        if not run or run["status"] != "completed" or run["conclusion"] != "success" or run["display_title"] != f"pr-base:{base}":
            raise SystemExit("The pull request's latest run is not a green run of this head on this base")
        if REQUIRED - successful_jobs(run):
            raise SystemExit("The pull request run did not run every lane to green")
        full_staging_run(base)
        return run
    except SystemExit:
        raise
    except Exception as error:
        raise SystemExit(f"Could not compare with the pull request: {type(error).__name__}")


def identical_staging_run(sha):
    """The full green staging push run of a parent of `sha` whose tree equals sha's, else SystemExit. Any error is a refusal."""
    try:
        protected_paths_unchanged(sha)
        commit = gh(f"commits/{sha}")
        tree = commit["commit"]["tree"]["sha"]
        for parent in (p["sha"] for p in commit["parents"]):
            if gh(f"commits/{parent}")["commit"]["tree"]["sha"] != tree:
                continue
            try:
                return full_staging_run(parent)
            except SystemExit:
                continue  # no full green run on this parent: look at the other one
    except SystemExit:
        raise
    except Exception as error:  # an API error, a missing field: never an approval
        raise SystemExit(f"Could not compare with staging: {type(error).__name__}")
    raise SystemExit(f"No full green staging run on a parent of {sha} with an identical tree")


def require_identical(sha):
    staging = identical_staging_run(sha)
    # Main still scans its own history and commit messages; the tree hash does not cover those.
    run = latest_push_run("main", sha)
    if not completed_ok(run, "main", sha) or MAIN_WHEN_IDENTICAL - successful_jobs(run):
        raise SystemExit(f"Main's own run for {sha} has not finished its scans and checks")
    print(f"Verified main at {sha} by identical tree, staging run {staging['id']} at {staging['head_sha']}")


def require_pr_tested(sha):
    run = pr_tested_run(sha)
    own = latest_push_run(STAGING, sha)
    if not completed_ok(own, STAGING, sha) or MAIN_WHEN_IDENTICAL - successful_jobs(own):
        raise SystemExit(f"Staging's own run for {sha} has not finished its scans and checks")
    print(f"Verified staging at {sha} by the pull request run {run['id']} that tested the same merge")


def require_ci(branch, sha):
    if branch not in ("staging", "main"):
        raise SystemExit("Deployments require staging or main")
    try:
        run = full_run(branch, sha)
    except (SystemExit, Exception) as error:
        full = error if isinstance(error, SystemExit) else SystemExit(f"Could not read CI runs: {type(error).__name__}")
        try:
            (require_identical if branch == "main" else require_pr_tested)(sha)
        except SystemExit as shortcut:
            raise SystemExit(f"{full}\n{shortcut}")
        return
    print(f"Verified CI run {run['id']} for {branch} at {sha}")


def same_as_pr(sha):
    """For the CI run on staging: did a green pull request run test exactly this merge? False on any doubt."""
    try:
        pr_tested_run(sha)
        return True
    except BaseException:
        return False


def same_as_staging(sha):
    """For the CI run on main: can the heavy lanes be skipped? False on any doubt. The deploy gate decides again on its own."""
    try:
        identical_staging_run(sha)
        return True
    except BaseException:
        return False


if __name__ == "__main__":
    if sys.argv[1:] == ["identical"]:
        push = os.environ.get("GITHUB_EVENT_NAME") == "push"
        sha = os.environ["GITHUB_SHA"]
        same = (push and os.environ.get("GITHUB_REF") == "refs/heads/main" and same_as_staging(sha)) or (
            push and os.environ.get("GITHUB_REF") == f"refs/heads/{STAGING}" and same_as_pr(sha))
        with open(os.environ["GITHUB_OUTPUT"], "a") as out:
            out.write(f"same={'true' if same else 'false'}\n")
        print(f"same={same}")
    else:
        require_ci(os.environ["GITHUB_REF_NAME"], os.environ["GITHUB_SHA"])
