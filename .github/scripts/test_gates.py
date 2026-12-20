import unittest
from pathlib import Path
from unittest.mock import patch

import require_ci


class ReleaseTests(unittest.TestCase):
    def test_requires_successful_push_ci_on_this_branch_and_revision(self):
        run = dict(id=1, event="push", head_branch="main", head_sha="abc",
                   status="completed", conclusion="success")
        jobs = [dict(name=name, conclusion="success") for name in require_ci.REQUIRED]

        def check(runs):
            with patch.object(require_ci, "api", side_effect=[{"workflow_runs": runs}, {"jobs": jobs}]):
                require_ci.require_ci("main", "abc")

        check([run])
        with self.assertRaises(SystemExit):
            check([])
        for change in (dict(event="pull_request"), dict(head_branch="staging"),
                       dict(head_sha="def"), dict(status="in_progress"),
                       dict(conclusion="failure"), dict(conclusion="cancelled")):
            with self.subTest(change=change), self.assertRaises(SystemExit):
                check([{**run, **change}, run])
        jobs[0]["conclusion"] = "skipped"
        with self.assertRaises(SystemExit):
            check([run])
