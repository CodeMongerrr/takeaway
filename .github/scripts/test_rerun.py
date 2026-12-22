import copy
import json
import unittest
from pathlib import Path
from unittest.mock import patch

import rerun_unacquired as rerun

# Real data: CI run 50857271232, attempt 1, where three Mac jobs waited 15 minutes for a runner and were cancelled.
JOBS = json.loads((Path(__file__).parent / "fixtures/run-50857271232-attempt1-jobs.json").read_text())
REPO = "The-Convenience-Store/takeaway"


class RestartTests(unittest.TestCase):
    def setUp(self):
        self.run = dict(id=50857271232, status="completed", conclusion="cancelled", run_attempt=1, event="pull_request",
                        head_repository={"full_name": REPO}, created_at="2026-12-21T17:23:50Z")
        self.jobs = copy.deepcopy(JOBS)

    def should(self, newer=()):
        return rerun.should_restart(self.run, self.jobs, list(newer) + [self.run], REPO)

    def test_the_real_run_is_restarted(self):
        self.assertEqual([j["conclusion"] for j in self.jobs["jobs"]].count("cancelled"), 3)
        self.assertTrue(self.should())

    def test_restarts_stop_after_two(self):
        self.run["run_attempt"] = 2
        self.assertTrue(self.should())
        self.run["run_attempt"] = 3
        self.assertFalse(self.should())

    def test_a_job_that_ran_and_failed_is_never_restarted(self):
        failed = next(j for j in self.jobs["jobs"] if j["conclusion"] == "success")
        # a summary job with a runner is ignored now, so this uses a normal job
        failed["name"] = "mac-native"
        failed["conclusion"] = "failure"  # ran its steps, then failed
        self.assertFalse(self.should())
        # Even one never-started job beside a real failure is left alone: the failure needs a person.
        self.run["conclusion"] = "failure"
        self.assertFalse(self.should())

    def test_a_job_with_a_runner_or_steps_or_a_short_wait_is_not_unacquired(self):
        for change in ({"runner_id": 5}, {"runner_name": "GitHub Actions 5"}, {"steps": [{"name": "Set up job", "conclusion": "success"}]},
                       {"completed_at": "2026-12-21T17:25:00Z"}):
            with self.subTest(change=change):
                jobs = copy.deepcopy(JOBS)
                job = next(j for j in jobs["jobs"] if j["conclusion"] == "cancelled")
                # a summary job with a runner is ignored now, so this uses a normal job
                job["name"] = "mac-native"
                job.update(change)
                self.assertFalse(rerun.should_restart(self.run, jobs, [self.run], REPO))

    def test_nothing_unsuccessful_or_not_completed_or_another_repository_or_replaced_is_left_alone(self):
        self.jobs["jobs"] = [j for j in self.jobs["jobs"] if j["conclusion"] == "success"]
        self.jobs["total_count"] = 1
        self.assertFalse(self.should())
        self.setUp()
        self.run["status"] = "in_progress"
        self.assertFalse(self.should())
        self.setUp()
        self.run["head_repository"] = {"full_name": "fork/takeaway"}
        self.assertFalse(self.should())
        self.setUp()
        newer = dict(id=1, created_at="2026-12-21T18:00:00Z")
        self.assertFalse(self.should([newer]))
        self.assertTrue(self.should([dict(id=2, created_at="2026-12-21T10:00:00Z")]))

    def test_a_listing_longer_than_one_page_is_left_alone(self):
        self.jobs["total_count"] = 101
        self.assertFalse(self.should())

    def test_main_posts_the_restart_only_when_it_should(self):
        env = {"GITHUB_REPOSITORY": REPO, "RUN_ID": str(self.run["id"])}
        answers = {f"actions/runs/{self.run['id']}": self.run,
                   f"actions/runs/{self.run['id']}/attempts/1/jobs?per_page=100": self.jobs,
                   "actions/workflows/ci.yml/runs?branch=x&event=pull_request&per_page=5": {"workflow_runs": [self.run]}}
        self.run["head_branch"] = "x"
        with patch.dict("os.environ", env), patch.object(rerun, "gh", side_effect=lambda path, *a: answers[path]), \
                patch.object(rerun.subprocess, "check_call") as call:
            rerun.main()
            self.assertIn("rerun-failed-jobs", call.call_args.args[0][-1])
            self.assertEqual(call.call_args.args[0][:4], ["gh", "api", "-X", "POST"])
            call.reset_mock()
            self.run["run_attempt"] = 3
            answers[f"actions/runs/{self.run['id']}/attempts/3/jobs?per_page=100"] = self.jobs
            rerun.main()
            call.assert_not_called()


# Real data: CI run 51009624272, attempt 1, where the four summary jobs failed on Linux after Mac jobs found no runner.
SUMMARY_RUN = json.loads((Path(__file__).parent / "fixtures/run-51009624272-attempt1-jobs.json").read_text())


class SummaryFailureTests(unittest.TestCase):
    def setUp(self):
        self.run = dict(id=51009624272, status="completed", conclusion="failure", run_attempt=1, event="push",
                        head_repository={"full_name": REPO}, created_at="2026-12-22T08:21:30Z")
        self.jobs = copy.deepcopy(SUMMARY_RUN)

    def should(self, newer=()):
        return rerun.should_restart(self.run, self.jobs, list(newer) + [self.run], REPO)

    def test_a_run_whose_mac_jobs_never_got_a_runner_is_restarted(self):
        self.assertTrue(self.should())

    def test_a_real_job_failure_beside_it_is_not_restarted(self):
        next(j for j in self.jobs["jobs"] if j["conclusion"] == "success")["conclusion"] = "failure"
        self.assertFalse(self.should())

    def test_only_the_summary_failures_left_is_not_restarted(self):
        for job in self.jobs["jobs"]:
            if job["conclusion"] == "cancelled":
                job["conclusion"] = "success"
        self.assertFalse(self.should())

if __name__ == "__main__":
    unittest.main()
