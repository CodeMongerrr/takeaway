import unittest
from pathlib import Path
from unittest.mock import patch

import lengths
import require_ci


class SourceLengthTests(unittest.TestCase):
    def test_limits_include_both_delimiters_and_ignore_braces_in_literals(self):
        def rust(lines):
            data = b'impl A { fn f() {\n' + b'  let s = "}";\n' * (lines - 2) + b'}}'
            return lengths.measure(Path("a.rs"), data)

        self.assertEqual(rust(200), {})
        self.assertEqual(rust(201), {"impl A::f": [201]})
        self.assertNotIn("<file>", rust(2000))
        self.assertEqual(rust(2001)["<file>"], [2001])

    def test_new_growth_and_regrowth_fail_but_shrinking_passes(self):
        def sizes(file, function):
            return {"x.rs": {"<file>": [file], "run": [function]}}

        old = sizes(2200, 310)
        smaller = sizes(2100, 305)
        self.assertFalse(list(lengths.growth(smaller, old)))
        self.assertEqual(len(list(lengths.growth(old, smaller))), 2)
        self.assertEqual(len(list(lengths.growth(old, {}))), 2)
        self.assertFalse(list(lengths.growth({}, old)))

    def test_overloaded_functions_do_not_share_one_exception(self):
        old = {"x.swift": {"run": [250, 201]}}
        new = {"x.swift": {"run": [249, 202]}}
        self.assertTrue(list(lengths.growth(new, old)))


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
