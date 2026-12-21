"""Restart a CI run only when GitHub never gave its jobs a runner.

Mac runners are in short supply: a queued job that finds none for 15 minutes is cancelled with no runner and no steps.
That says nothing about the code, so the unsuccessful jobs may be run again, at most twice. A job that ran and failed
is never restarted, and a run that a newer push replaced is left alone.
"""

import json
import os
import subprocess
from datetime import datetime

MAX_RESTARTS = 2
# In today's CI these only fail because a lane they wait for was cancelled: they ran on a Linux runner and their check
# found the lane's result wrong. They are ignored when every other unsuccessful job never had a runner.
AGGREGATORS = {"rust-crates", "mac-app", "mac-checks", "takeaway-api"}
# GitHub gives up on an unacquired job after 15 minutes; a job cancelled sooner was cancelled by someone or by a newer push.
MIN_WAIT_SECONDS = 14 * 60


def gh(path, *args):
    return json.loads(subprocess.check_output(["gh", "api", *args, f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"]) or b"null")


def seconds(job):
    parse = lambda t: datetime.fromisoformat(t.replace("Z", "+00:00"))
    return (parse(job["completed_at"]) - parse(job["started_at"])).total_seconds()


def never_started(job):
    return (
        job["status"] == "completed" and job["conclusion"] in ("cancelled", "failure", "timed_out")
        and not job["runner_id"] and not job["runner_name"] and not job["steps"] and seconds(job) >= MIN_WAIT_SECONDS
    )


def should_restart(run, jobs, newer_runs, repository):
    """True only when every unsuccessful job never had a runner, in an own-repository run that nothing replaced."""
    if run["status"] != "completed" or run["conclusion"] not in ("failure", "cancelled") or run["run_attempt"] > MAX_RESTARTS:
        return False
    if (run.get("head_repository") or {}).get("full_name") != repository or run["event"] not in ("pull_request", "push"):
        return False
    if any(other["id"] != run["id"] and other["created_at"] > run["created_at"] for other in newer_runs):
        return False  # a newer push replaced this run (the workflow cancels superseded runs)
    if jobs["total_count"] > len(jobs["jobs"]):
        return False
    # Only the current CI has aggregators (its lanes are the matrix jobs, and after a failed-jobs-only restart `changes`
    # need not be in the attempt); in the older CI these names were real Mac jobs.
    current = any(job["name"] in ("changes", "identical") or job["name"].startswith(("crates-checks (", "app-checks (")) for job in jobs["jobs"])
    derived = AGGREGATORS if current else set()
    failed = [job for job in jobs["jobs"] if job["conclusion"] not in ("success", "skipped")
              and not (job["name"] in derived and any(label.startswith("ubuntu") for label in job["labels"]))]
    return bool(failed) and all(never_started(job) for job in failed)


def main():
    repository, run_id = os.environ["GITHUB_REPOSITORY"], os.environ["RUN_ID"]
    run = gh(f"actions/runs/{run_id}")
    jobs = gh(f"actions/runs/{run_id}/attempts/{run['run_attempt']}/jobs?per_page=100")
    newer = gh(f"actions/workflows/ci.yml/runs?branch={run['head_branch']}&event={run['event']}&per_page=5")["workflow_runs"]
    if should_restart(run, jobs, newer, repository):
        subprocess.check_call(["gh", "api", "-X", "POST", f"repos/{repository}/actions/runs/{run_id}/rerun-failed-jobs"])
        print(f"Restarted run {run_id}, attempt {run['run_attempt']}: no unsuccessful job ever had a runner")
    else:
        print(f"Run {run_id} left alone")


if __name__ == "__main__":
    main()
