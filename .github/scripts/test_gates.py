import re
import subprocess
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

import clean_app_path_deps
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
    def setUp(self):
        self.run_ = dict(id=1, event="push", head_branch="main", head_sha="abc",
                         status="completed", conclusion="success")
        self.jobs = [dict(name=name, conclusion="success") for name in sorted(require_ci.REQUIRED)]

    def check(self, runs, jobs=None, total=None):
        jobs = self.jobs if jobs is None else jobs
        answers = [{"workflow_runs": runs}, {"jobs": jobs, "total_count": len(jobs) if total is None else total}]
        with patch.object(require_ci, "api", side_effect=answers) as api:
            require_ci.require_ci("main", "abc")
        return api

    def test_requires_successful_push_ci_on_this_branch_and_revision(self):
        api = self.check([self.run_])
        # The query itself pins the workflow, event, branch and revision.
        url = api.call_args_list[0].args[0]
        for part in ("workflows/ci.yml/runs", "event=push", "branch=main", "head_sha=abc"):
            self.assertIn(part, url)
        with self.assertRaises(SystemExit):
            self.check([])
        for change in (dict(event="pull_request"), dict(head_branch="staging"),
                       dict(head_sha="def"), dict(status="in_progress"),
                       dict(conclusion="failure"), dict(conclusion="cancelled")):
            with self.subTest(change=change), self.assertRaises(SystemExit):
                self.check([{**self.run_, **change}, self.run_])

    def test_every_required_job_must_have_succeeded(self):
        for index, job in enumerate(self.jobs):
            for conclusion in ("skipped", "failure", "cancelled", None):
                jobs = [dict(j) for j in self.jobs]
                jobs[index]["conclusion"] = conclusion
                with self.subTest(job=job["name"], conclusion=conclusion), self.assertRaises(SystemExit):
                    self.check([self.run_], jobs)
            with self.subTest(job=job["name"], missing=True), self.assertRaises(SystemExit):
                self.check([self.run_], self.jobs[:index] + self.jobs[index + 1:])

    def test_a_run_with_more_jobs_than_one_page_fails_closed(self):
        with self.assertRaises(SystemExit):
            self.check([self.run_], total=len(self.jobs) + 1)


class DocsOnlyTests(unittest.TestCase):
    """Runs the workflow's own classifier, so a path list that skips Rust checks is tested as written."""

    @staticmethod
    def docs_only(paths):
        yml = (Path(__file__).parent.parent / "workflows" / "ci.yml").read_text()
        block = re.search(r"            docs_only=true\n(.*?)            done < \"\$paths\"", yml, re.S).group(1)
        script = "docs_only=true\nwhile IFS= read -r -d '' path; do\n" + block.split("while IFS= read -r -d '' path; do\n", 1)[1] + "done\necho $docs_only\n"
        out = subprocess.run(["bash", "-c", script], input="".join(p + "\0" for p in paths), text=True, capture_output=True, check=True)
        return out.stdout.strip() == "true"

    def test_only_markdown_that_no_code_reads_is_docs_only(self):
        for path in ("README.md", "docs/guides/start.md", "docs/api.md", "docs/ci-plan.md", "apps/takeaway-api/README.md"):
            with self.subTest(path=path):
                self.assertTrue(self.docs_only([path]))
        # Read by include_str! or asserted on by Rust tests, or part of CI itself.
        for path in ("skills/takeaway/references/cli.md", "docs/reference/mcp.mdx", "apps/desktop-gpui/changelog/1.0.2.md",
                     ".github/README.md", "crates/db-core/README.md", "apps/cli/src/cli.rs", "Cargo.lock"):
            with self.subTest(path=path):
                self.assertFalse(self.docs_only([path]))
                self.assertFalse(self.docs_only(["README.md", path]))


class CleanTests(unittest.TestCase):
    def test_own_packages_are_named_by_id_so_a_shared_name_is_not_ambiguous(self):
        repo = Path("/repo")
        meta = {"packages": [
            {"name": "data", "id": "path+file:///repo/crates/data#0.1.0", "manifest_path": "/repo/crates/data/Cargo.toml"},
            {"name": "data", "id": "registry+https://github.com/rust-lang/crates.io-index#data@2.0.0", "manifest_path": "/home/.cargo/registry/data/Cargo.toml"},
        ]}
        self.assertEqual(clean_app_path_deps.own_package_ids(meta, repo), ["path+file:///repo/crates/data#0.1.0"])


class BaseTests(unittest.TestCase):
    def test_an_unreachable_base_checks_the_recorded_limits_only(self):
        error = subprocess.CalledProcessError(128, "git")
        with patch.object(sys, "argv", ["lengths.py", "--base", "deadbeef"]), \
                patch.object(lengths, "snapshot", return_value={}), \
                patch.object(lengths, "git", side_effect=error), \
                patch.object(lengths.BASELINE.__class__, "read_text", return_value="{}"):
            lengths.main()
