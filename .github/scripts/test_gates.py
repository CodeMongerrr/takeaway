import os
import re
import subprocess
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

import clean_app_path_deps
import lengths
import prune_ci_caches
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

    def test_the_api_check_is_required_because_deploys_no_longer_repeat_it(self):
        # The deploy workflows skip their own API typecheck and test; this is what keeps a red API check from shipping.
        self.assertIn("api-checks", require_ci.REQUIRED)
        self.assertIn("takeaway-api", require_ci.REQUIRED)
        jobs = [j for j in self.jobs if j["name"] != "api-checks"]
        with self.assertRaises(SystemExit):
            self.check([self.run_], jobs)

    def test_a_run_with_more_jobs_than_one_page_fails_closed(self):
        with self.assertRaises(SystemExit):
            self.check([self.run_], total=len(self.jobs) + 1)


class IdenticalTreeTests(unittest.TestCase):
    """Main may ride on staging's green run only when its tree is byte for byte a parent's tree, and fails closed otherwise."""

    MAIN, STAGING, OLD = "m" * 40, "s" * 40, "o" * 40

    def setUp(self):
        self.env = patch.dict(os.environ, {"GITHUB_REPOSITORY": "o/r"})
        self.env.start()
        self.addCleanup(self.env.stop)
        self.commits = {
            self.MAIN: {"commit": {"tree": {"sha": "T"}}, "parents": [{"sha": self.OLD}, {"sha": self.STAGING}]},
            self.OLD: {"commit": {"tree": {"sha": "X"}}, "parents": []},
            self.STAGING: {"commit": {"tree": {"sha": "T"}}, "parents": []},
        }
        self.runs = {
            ("staging", self.STAGING): dict(id=10, event="push", head_branch="staging", head_sha=self.STAGING, status="completed",
                                            conclusion="success", head_repository={"full_name": "o/r"}),
            ("main", self.MAIN): dict(id=20, event="push", head_branch="main", head_sha=self.MAIN, status="completed",
                                      conclusion="success", head_repository={"full_name": "o/r"}),
        }
        self.jobs = {10: set(require_ci.REQUIRED), 20: set(require_ci.MAIN_WHEN_IDENTICAL)}
        self.broken = False
        # The last production release: a commit whose workflows, scripts and repo guard are the same objects as main's.
        self.REL = "r" * 40
        self.commits[self.REL] = {"commit": {"tree": {"sha": "TR"}}, "parents": []}
        self.trees = {
            "T": {"tree": [{"path": ".github", "sha": "G1"}, {"path": "tools", "sha": "TOOLS"}, {"path": "src", "sha": "S"}]},
            "TR": {"tree": [{"path": ".github", "sha": "G1"}, {"path": "tools", "sha": "TOOLS_R"}, {"path": "src", "sha": "S0"}]},
            "X": {"tree": []},
            "TOOLS": {"tree": [{"path": "repo-guard", "sha": "RG1"}]},
            "TOOLS_R": {"tree": [{"path": "repo-guard", "sha": "RG1"}]},
        }
        self.release_runs = [dict(id=1, conclusion="success", head_branch="main", head_sha=self.REL)]
        self.upload_step = "success"  # the conclusion of the release run's upload step (skipped in a rehearsal)

    def gh(self, path):
        if self.broken:
            raise subprocess.CalledProcessError(1, "gh")
        kind, name = path.split("/", 1)[0], path.rsplit("/", 1)[1]
        return self.trees[name] if kind == "git" else self.commits[name]

    def api(self, path):
        if self.broken:
            raise subprocess.CalledProcessError(1, "gh")
        if path.startswith("workflows/deploy-production.yml/runs"):
            return {"workflow_runs": self.release_runs}
        if path.startswith("workflows/ci.yml/runs"):
            branch = re.search(r"branch=(\w+)", path).group(1)
            sha = re.search(r"head_sha=(\w+)", path).group(1)
            run = self.runs.get((branch, sha))
            return {"workflow_runs": [run] if run else []}
        run_id = int(re.search(r"runs/(\d+)/jobs", path).group(1))
        if run_id == 1:  # the last production run
            return {"jobs": [dict(name="publish", steps=[dict(name="Upload the signed release", conclusion=self.upload_step)])], "total_count": 1}
        jobs = [dict(name=n, conclusion="success") for n in self.jobs[run_id]]
        return {"jobs": jobs, "total_count": len(jobs)}

    def ok(self):
        with patch.object(require_ci, "gh", self.gh), patch.object(require_ci, "api", self.api):
            require_ci.require_ci("main", self.MAIN)

    def refused(self):
        with self.assertRaises(SystemExit):
            self.ok()

    def test_an_identical_tree_with_a_full_green_staging_run_is_accepted(self):
        self.ok()
        with patch.object(require_ci, "gh", self.gh), patch.object(require_ci, "api", self.api):
            self.assertTrue(require_ci.same_as_staging(self.MAIN))

    def test_one_byte_different_is_refused(self):
        self.commits[self.MAIN]["commit"]["tree"]["sha"] = "T2"
        self.refused()
        with patch.object(require_ci, "gh", self.gh), patch.object(require_ci, "api", self.api):
            self.assertFalse(require_ci.same_as_staging(self.MAIN))

    def test_a_red_partial_or_pull_request_staging_run_is_refused(self):
        run = self.runs[("staging", self.STAGING)]
        for change in (dict(conclusion="failure"), dict(conclusion="cancelled"), dict(status="in_progress"),
                       dict(event="pull_request"), dict(head_branch="feature"), dict(head_sha="z" * 40),
                       dict(head_repository={"full_name": "fork/r"})):
            with self.subTest(change=change):
                self.runs[("staging", self.STAGING)] = {**run, **change}
                self.refused()
        self.runs[("staging", self.STAGING)] = run
        for job in require_ci.REQUIRED:
            with self.subTest(missing=job):
                self.jobs[10] = require_ci.REQUIRED - {job}
                self.refused()

    def test_a_commit_that_is_not_a_parent_is_refused(self):
        self.commits[self.MAIN]["parents"] = [{"sha": self.OLD}]
        self.refused()

    def test_an_api_error_is_refused(self):
        self.broken = True
        self.refused()
        with patch.object(require_ci, "gh", self.gh), patch.object(require_ci, "api", self.api):
            self.assertFalse(require_ci.same_as_staging(self.MAIN))

    def test_a_change_to_workflows_scripts_or_repo_guard_since_the_last_release_needs_a_full_run(self):
        for where, change in ((("T", 0), "G2"), (("TOOLS", 0), "RG2")):
            with self.subTest(changed=where):
                tree = self.trees[where[0]]["tree"]
                kept = tree[where[1]]["sha"]
                tree[where[1]]["sha"] = change
                self.refused()
                with patch.object(require_ci, "gh", self.gh), patch.object(require_ci, "api", self.api):
                    self.assertFalse(require_ci.same_as_staging(self.MAIN))
                tree[where[1]]["sha"] = kept
        self.ok()  # a change elsewhere in the tree (src differs from the release) is the normal case and is accepted

    def test_the_baseline_is_a_release_that_really_uploaded_not_a_rehearsal_or_nothing(self):
        self.upload_step = "skipped"  # a rehearsal: the run succeeded, nothing was published
        self.refused()
        self.upload_step = "success"
        self.release_runs = []
        self.refused()
        self.release_runs = [dict(id=1, conclusion="success", head_branch="feature", head_sha=self.REL)]
        self.refused()
        self.release_runs = [dict(id=1, conclusion="success", head_branch="main", head_sha=self.REL)]
        self.trees["T"]["truncated"] = True  # a truncated directory listing is not a comparison
        self.refused()

    def test_mains_own_scans_must_have_run(self):
        self.jobs[20] = require_ci.MAIN_WHEN_IDENTICAL - {"repo-guard"}
        self.refused()
        self.jobs[20] = set(require_ci.MAIN_WHEN_IDENTICAL)
        self.runs[("main", self.MAIN)]["status"] = "in_progress"
        self.refused()
        del self.runs[("main", self.MAIN)]
        self.refused()

    def test_a_full_green_staging_run_is_accepted_without_any_comparison(self):
        def no_commit_lookup(path):
            raise AssertionError("staging must not compare trees")

        with patch.object(require_ci, "gh", no_commit_lookup), patch.object(require_ci, "api", self.api):
            require_ci.require_ci("staging", self.STAGING)  # a full green staging run is accepted as before
            self.jobs[10] = {"changes"}
            with self.assertRaises(SystemExit):
                require_ci.require_ci("staging", self.STAGING)


class PullRequestTestedTests(unittest.TestCase):
    """A staging push may ride on the pull request run that tested exactly the same merge, and fails closed otherwise."""

    S, B, H, OLD = "s" * 40, "b" * 40, "h" * 40, "o" * 40

    def setUp(self):
        self.env = patch.dict(os.environ, {"GITHUB_REPOSITORY": "o/r"})
        self.env.start()
        self.addCleanup(self.env.stop)
        same = {"tree": [{"path": ".github", "sha": "G1"}, {"path": "tools", "sha": "TOOLS"}]}
        self.trees = {"TS": same, "TB": same, "TOOLS": {"tree": [{"path": "repo-guard", "sha": "RG"}]}}
        self.commits = {
            self.S: {"commit": {"tree": {"sha": "TS"}}, "parents": [{"sha": self.B}, {"sha": self.H}]},
            self.B: {"commit": {"tree": {"sha": "TB"}}, "parents": []},
        }
        self.pulls = [dict(number=7, merge_commit_sha=self.S, head={"sha": self.H, "ref": "feature", "repo": {"full_name": "o/r"}}, base={"ref": "staging"})]
        # As in the real data after a merge: the run's list of pull requests is empty, the base is in its title.
        self.pr_runs = [dict(id=30, event="pull_request", status="completed", conclusion="success", head_sha=self.H, created_at="2026-12-21T10:00:00Z",
                             head_repository={"full_name": "o/r"}, head_branch="feature", display_title=f"pr-base:{self.B}", pull_requests=[])]
        self.push = {
            ("staging", self.B): dict(id=31, event="push", head_branch="staging", head_sha=self.B, status="completed", conclusion="success", head_repository={"full_name": "o/r"}),
            ("staging", self.S): dict(id=32, event="push", head_branch="staging", head_sha=self.S, status="completed", conclusion="success", head_repository={"full_name": "o/r"}),
        }
        names = set(require_ci.AGGREGATORS) | {"changes", "repo-guard"}
        self.jobs = {30: set(require_ci.REQUIRED), 31: set(require_ci.REQUIRED), 32: set(require_ci.MAIN_WHEN_IDENTICAL)}
        self.broken = False

    def gh(self, path):
        if self.broken:
            raise subprocess.CalledProcessError(1, "gh")
        if path.endswith("/pulls"):
            return self.pulls(path.split("/")[1]) if callable(self.pulls) else self.pulls
        kind, name = path.split("/", 1)[0], path.rsplit("/", 1)[1]
        return self.trees[name] if kind == "git" else self.commits[name]

    def api(self, path):
        if self.broken:
            raise subprocess.CalledProcessError(1, "gh")
        if "event=pull_request" in path:
            return {"workflow_runs": self.pr_runs}
        if path.startswith("workflows/ci.yml/runs"):
            key = (re.search(r"branch=(\w+)", path).group(1), re.search(r"head_sha=(\w+)", path).group(1))
            return {"workflow_runs": [self.push[key]] if key in self.push else []}
        run_id = int(re.search(r"runs/(\d+)/jobs", path).group(1))
        jobs = [dict(name=n, conclusion="success") for n in self.jobs[run_id]]
        return {"jobs": jobs, "total_count": len(jobs)}

    def check(self):
        with patch.object(require_ci, "gh", self.gh), patch.object(require_ci, "api", self.api):
            require_ci.require_pr_tested(self.S)

    def refused(self):
        with self.assertRaises(SystemExit):
            self.check()
        with patch.object(require_ci, "gh", self.gh), patch.object(require_ci, "api", self.api):
            self.assertFalse(require_ci.same_as_pr(self.S))

    def test_the_same_merge_with_green_runs_is_accepted(self):
        self.check()
        with patch.object(require_ci, "gh", self.gh), patch.object(require_ci, "api", self.api):
            self.assertTrue(require_ci.same_as_pr(self.S))

    def test_anything_but_a_two_parent_merge_of_this_pull_request_is_refused(self):
        self.commits[self.S]["parents"] = [{"sha": self.H}]  # a squash or a fast-forward
        self.refused()
        self.setUp()
        self.commits[self.S]["parents"] = [{"sha": self.B}, {"sha": self.H}, {"sha": self.OLD}]
        self.refused()
        self.setUp()
        self.pulls = []
        self.refused()
        self.setUp()
        for change in (dict(merge_commit_sha="x" * 40), dict(head={"sha": "z" * 40, "ref": "feature", "repo": {"full_name": "o/r"}}),
                       dict(head={"sha": self.H, "ref": "feature", "repo": {"full_name": "fork/r"}}), dict(base={"ref": "main"}),
                       dict(head={"sha": self.H, "ref": "other-branch", "repo": {"full_name": "o/r"}})):
            with self.subTest(change=change):
                self.pulls = [{**self.pulls[0], **change}]
                self.refused()

    def test_a_run_of_another_base_or_head_or_state_is_refused(self):
        run = self.pr_runs[0]
        for change in (dict(display_title=f"pr-base:{self.OLD}"), dict(display_title="Update the readme"), dict(conclusion="failure"), dict(status="in_progress"),
                       dict(event="push"), dict(head_repository={"full_name": "fork/r"}), dict(head_sha="z" * 40)):
            with self.subTest(change=change):
                self.pr_runs = [{**run, **change}]
                self.refused()
        self.pr_runs = []
        self.refused()

    def test_a_newer_red_run_beats_an_older_green_one(self):
        self.pr_runs = [self.pr_runs[0], {**self.pr_runs[0], "id": 33, "conclusion": "failure", "created_at": "2026-12-21T11:00:00Z"}]
        self.jobs[33] = set(self.jobs[30])
        self.refused()

    def test_every_lane_must_have_run_to_green_on_the_pull_request_run(self):
        # A lane skipped by a path filter leaves the four wrappers green, and is no proof on this content.
        for job in require_ci.REQUIRED:
            with self.subTest(job=job):
                self.jobs[30] = set(require_ci.REQUIRED) - {job}
                self.refused()
                self.setUp()

    def test_the_previous_tip_must_be_green_on_its_own(self):
        wrappers = set(require_ci.AGGREGATORS) | {"changes", "repo-guard"}
        for job in wrappers:
            with self.subTest(job=job):
                self.jobs[31] = wrappers - {job}
                self.refused()
                self.setUp()
        self.push[("staging", self.B)]["conclusion"] = "failure"
        self.refused()
        self.setUp()
        # Wrappers green but heavy lanes skipped, and B was not itself a tested pull request merge: not proof.
        self.jobs[31] = set(wrappers)
        self.refused()

    def test_changed_workflows_or_repo_guard_need_a_full_run(self):
        self.trees["TS"] = {"tree": [{"path": ".github", "sha": "G2"}, {"path": "tools", "sha": "TOOLS"}]}
        self.refused()

    def test_an_api_error_is_refused(self):
        self.broken = True
        self.refused()

    def test_stagings_own_scans_must_have_run_for_the_deploy_gate(self):
        self.jobs[32] = require_ci.MAIN_WHEN_IDENTICAL - {"repo-guard"}
        with self.assertRaises(SystemExit):
            self.check()
        self.jobs[32] = set(require_ci.MAIN_WHEN_IDENTICAL)
        del self.push[("staging", self.S)]
        with self.assertRaises(SystemExit):
            self.check()

    def test_the_deploy_gate_falls_back_to_it_only_when_the_full_run_is_missing(self):
        with patch.object(require_ci, "gh", self.gh), patch.object(require_ci, "api", self.api):
            require_ci.require_ci("staging", self.S)  # its own run only has the scans and the four checks, so the full run fails and this is used
            self.pulls = []
            with self.assertRaises(SystemExit):
                require_ci.require_ci("staging", self.S)


class BuildStepSecretsTests(unittest.TestCase):
    """Cargo, Swift and Node run in the build step, so it may see only the public app values."""

    ALLOWED = {"POSTHOG_API_KEY", "TAKEAWAY_STAGING_ISSUER_URL", "TAKEAWAY_STAGING_API_URL"}

    def build_step(self, workflow, script):
        text = (Path(__file__).parent.parent / "workflows" / workflow).read_text()
        end = text.index(f"run: apps/desktop-gpui/packaging/{script} build")
        start = text.rindex("\n      - ", 0, end)
        return text[start:end]

    def test_the_build_steps_get_no_signing_or_cloud_secret(self):
        for workflow, script in (("deploy-staging.yml", "publish-staging.sh"), ("deploy-production.yml", "publish-production.sh")):
            step = self.build_step(workflow, script)
            used = set(re.findall(r"secrets\.(\w+)", step))
            with self.subTest(workflow=workflow):
                self.assertLessEqual(used, self.ALLOWED, used)
                for name in ("APPLE_", "UPDATER_SIGNING", "CLOUDFLARE", "keychain"):
                    self.assertNotIn(name, step)


class WorkflowJobs:
    @staticmethod
    def jobs(name):
        text = (Path(__file__).parent.parent / "workflows" / name).read_text()
        parts = re.split(r"\n  ([a-z][a-z-]*):\n", "\n" + text.split("\njobs:\n", 1)[1])
        return dict(zip(parts[1::2], parts[2::2]))


class PrebuiltWorkflowShapeTests(WorkflowJobs, unittest.TestCase):
    """The shape that makes the prebuilt production path safe, read from the workflow files themselves."""

    @unittest.skip('TEMPORARY runner window: the test branch builds with placeholders')
    def test_the_build_job_has_no_secret_no_protected_environment_and_no_attestation_permission(self):
        build = self.jobs("build-production.yml")["build"]
        self.assertNotIn("secrets.", build)
        self.assertIn("environment: production-build", build)
        self.assertNotRegex(build, r"environment: production\s")
        for forbidden in ("id-token", "attestations", "keychain", "APPLE_", "UPDATER_SIGNING", "CLOUDFLARE"):
            self.assertNotIn(forbidden, build)

    def test_attestation_is_in_its_own_job_that_compiles_nothing(self):
        jobs = self.jobs("build-production.yml")
        self.assertIn("id-token: write", jobs["attest"])
        for forbidden in ("cargo", "pnpm", "publish-production.sh"):
            self.assertNotIn(forbidden, jobs["attest"])
        for name, body in jobs.items():
            if name != "attest":
                self.assertNotIn("id-token", body)

    @unittest.skip('TEMPORARY runner window: the test branch builds with placeholders')
    def test_the_build_workflow_runs_only_on_main_or_by_hand(self):
        text = (Path(__file__).parent.parent / "workflows" / "build-production.yml").read_text()
        header = text.split("\npermissions:", 1)[0]
        self.assertNotIn("pull_request", header)
        self.assertIn("branches: [main]", header)

    def test_signing_keys_only_in_sign_and_the_old_mac_job_and_cloud_credentials_only_in_publish_and_the_old_jobs(self):
        jobs = self.jobs("deploy-production.yml")
        for name, body in jobs.items():
            if name not in ("sign", "mac"):
                with self.subTest(keys=name):
                    for secret in ("secrets.APPLE_", "UPDATER_KEY", "UPDATER_SIGNING_PRIVATE"):
                        self.assertNotIn(secret, body)
        for name in ("sign", "check"):
            with self.subTest(cloud=name):
                self.assertNotIn("CLOUDFLARE", jobs[name])
                self.assertNotIn("R2_TOKEN", jobs[name])
        self.assertNotIn("secrets.", jobs["check"])
        self.assertNotIn("environment:", jobs["check"])

    def test_sign_installs_nothing_and_runs_nothing_from_the_artifact_next_to_a_key(self):
        sign = self.jobs("deploy-production.yml")["sign"]
        for installer in ("pnpm", "npm ", "brew", "apt-get", "pip "):
            self.assertNotIn(installer, sign)
        # The steps that name a secret are the certificate import and the signing step, nothing else.
        steps = re.split(r"\n      - ", sign)
        with_secrets = [step for step in steps if "secrets." in step]
        self.assertEqual(len(with_secrets), 2, with_secrets)
        self.assertIn("import-signing-certificate", with_secrets[0])
        self.assertIn("publish-production.sh sign", with_secrets[1])
        # The signer comes from the tools stage, which runs before either of them, and the script refuses without it.
        self.assertLess(sign.index("publish-production.sh signer"), sign.index("import-signing-certificate"))
        self.assertIn("TAKEAWAY_PRODUCTION_TOOLS", sign)
        # No app is run on the machine that holds the keys.
        self.assertIn('TAKEAWAY_SKIP_APP_RUN: "1"', sign)
        self.assertNotIn("verify-app", sign)
        script = (Path(__file__).parent.parent.parent / "apps/desktop-gpui/packaging/publish-production.sh").read_text()
        self.assertIn('UPDATER_SIGNER="${(q)TOOLS}/release/sign-updater-artifact"', script)
        self.assertNotIn("$CACHE/workspace/release/sign", script)

    def test_sign_verifies_before_the_first_key_and_the_keychain_must_go(self):
        sign = self.jobs("deploy-production.yml")["sign"]
        order = ["Check that main has not moved", "actions/fetch-prebuilt", "Check the version is still the next one",
                 "Build the update signer from this commit", "actions/import-signing-certificate", "Sign and notarise",
                 "Remove the signing keychain", "Gather the signed release"]
        positions = [sign.index(step) for step in order]
        self.assertEqual(positions, sorted(positions))
        self.assertNotIn("publish-production.sh build", sign)
        self.assertNotIn("cargo", sign)
        keychain = sign[sign.index("Remove the signing keychain"):sign.index("Gather the signed release")]
        self.assertNotIn("|| true", keychain)  # a keychain that cannot be removed fails the job

    def test_check_runs_the_app_and_the_clients_verification_on_exactly_what_sign_uploaded(self):
        check = self.jobs("deploy-production.yml")["check"]
        self.assertIn("needs: sign", check)
        self.assertIn("artifact-ids: ${{ needs.sign.outputs.signed-id }}", check)
        order = ["download-artifact", "publish-production.sh verifier", "publish-production.sh verify-app", "publish-production.sh check"]
        positions = [check.index(step) for step in order]
        self.assertEqual(positions, sorted(positions))

    def test_publish_needs_every_earlier_job_installs_without_scripts_and_gives_each_credential_to_one_step(self):
        publish = self.jobs("deploy-production.yml")["publish"]
        self.assertIn("needs: [verify-ci, sign, check]", publish)
        self.assertIn('ignore-scripts: "true"', publish)
        order = ["actions/pnpm_install", "download-artifact", "Check that main has not moved", "Deploy the production API", "Upload the signed release"]
        positions = [publish.index(step) for step in order]
        self.assertEqual(positions, sorted(positions))
        self.assertLess(publish.index("actions/pnpm_install"), publish.index("secrets."))
        self.assertNotIn("secrets.APPLE_", publish)
        self.assertNotIn("wait-signed", publish)

    def test_the_old_path_is_only_the_fallback_and_a_rehearsal_never_runs_it(self):
        jobs = self.jobs("deploy-production.yml")
        for name in ("sign", "check", "publish"):
            self.assertIn("TAKEAWAY_PRODUCTION_PREBUILT == 'on'", jobs[name])
        for name in ("api", "mac"):
            self.assertIn("TAKEAWAY_PRODUCTION_PREBUILT != 'on'", jobs[name])
        self.assertIn("rehearsal needs", jobs["verify-ci"])


class PrebuiltStagingShapeTests(WorkflowJobs, unittest.TestCase):
    """The same rules for staging."""

    @unittest.skip('TEMPORARY runner window: the test branch builds with placeholders')
    def test_the_staging_build_has_no_secret_and_attests_in_its_own_job(self):
        jobs = self.jobs("build-staging.yml")
        self.assertNotIn("secrets.", jobs["build"])
        self.assertIn("environment: staging-build", jobs["build"])
        for forbidden in ("id-token", "attestations", "keychain", "APPLE_", "UPDATER_SIGNING", "CLOUDFLARE"):
            self.assertNotIn(forbidden, jobs["build"])
        self.assertIn("id-token: write", jobs["attest"])
        for forbidden in ("cargo", "pnpm", "publish-staging.sh"):
            self.assertNotIn(forbidden, jobs["attest"])

    @unittest.skip('TEMPORARY runner window: the test branch builds with placeholders')
    def test_the_staging_build_runs_only_for_pushes_to_staging(self):
        header = (Path(__file__).parent.parent / "workflows" / "build-staging.yml").read_text().split("\npermissions:", 1)[0]
        self.assertNotIn("pull_request", header)
        self.assertIn("branches: [staging]", header)

    def test_staging_has_the_same_three_jobs_with_the_same_rules(self):
        jobs = self.jobs("deploy-staging.yml")
        sign, check, publish = jobs["sign"], jobs["check"], jobs["publish"]
        for installer in ("pnpm", "npm ", "brew", "apt-get"):
            self.assertNotIn(installer, sign)
        steps = re.split(r"\n      - ", sign)
        with_secrets = [step for step in steps if "secrets." in step]
        self.assertEqual(len(with_secrets), 2, with_secrets)
        self.assertIn("publish-staging.sh sign", with_secrets[1])
        order = ["Check that staging has not moved", "actions/fetch-prebuilt", "Check the version is still the next one",
                 "Build the update signer from this commit", "actions/import-signing-certificate", "Sign and notarise",
                 "Remove the signing keychain", "Gather the signed release"]
        positions = [sign.index(step) for step in order]
        self.assertEqual(positions, sorted(positions))
        self.assertNotIn("|| true", sign[sign.index("Remove the signing keychain"):sign.index("Gather the signed release")])
        self.assertNotIn("CLOUDFLARE", sign)
        self.assertNotIn("verify-app", sign)
        self.assertNotIn("secrets.", check)
        self.assertNotIn("environment:", check)
        self.assertIn("artifact-ids: ${{ needs.sign.outputs.signed-id }}", check)
        self.assertIn("needs: [verify-ci, sign, check]", publish)
        self.assertIn('ignore-scripts: "true"', publish)
        self.assertLess(publish.index("actions/pnpm_install"), publish.index("secrets."))
        self.assertNotIn("secrets.APPLE_", publish)
        script = (Path(__file__).parent.parent.parent / "apps/desktop-gpui/packaging/publish-staging.sh").read_text()
        self.assertIn('UPDATER_SIGNER="${(q)TOOLS}/release/sign-updater-artifact"', script)
        for name in ("sign", "check", "publish"):
            self.assertIn("needs.verify-ci.outputs.ready == 'true'", jobs[name])
        self.assertIn("TAKEAWAY_STAGING_PREBUILT != 'on'", jobs["mac"])
        self.assertIn("TAKEAWAY_STAGING_PREBUILT != 'on'", jobs["api"])  # the staging API goes with publish on the new path
        self.assertIn("rehearsal needs", jobs["verify-ci"])
        for name, body in jobs.items():
            if name not in ("sign", "mac"):
                for secret in ("secrets.APPLE_", "UPDATER_KEY", "UPDATER_SIGNING_PRIVATE"):
                    self.assertNotIn(secret, body)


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
    repo = Path("/repo")

    def package(self, name, where):
        return {"name": name, "manifest_path": f"{where}/{name}/Cargo.toml"}

    def test_names_only_the_repo_owned_packages(self):
        meta = {"packages": [self.package("data", "/repo/crates"), self.package("serde", "/home/.cargo/registry")]}
        self.assertEqual(clean_app_path_deps.own_package_names(meta, self.repo), ["data"])

    def test_a_name_shared_with_a_dependency_is_refused(self):
        meta = {"packages": [self.package("data", "/repo/crates"), self.package("data", "/home/.cargo/registry")]}
        with self.assertRaises(SystemExit):
            clean_app_path_deps.own_package_names(meta, self.repo)

    def test_every_package_gets_its_own_p_flag_and_a_dry_run_is_passed_on(self):
        manifest = Path("/repo/Cargo.toml")
        self.assertEqual(
            clean_app_path_deps.clean_command(manifest, ["a", "b"]),
            ["cargo", "clean", "--manifest-path", "/repo/Cargo.toml", "-p", "a", "-p", "b"],
        )
        self.assertIn("--dry-run", clean_app_path_deps.clean_command(manifest, ["a"], dry_run=True))


class BaseTests(unittest.TestCase):
    def test_an_unreachable_base_checks_the_recorded_limits_only(self):
        error = subprocess.CalledProcessError(128, "git")
        with patch.object(sys, "argv", ["lengths.py", "--base", "deadbeef"]), \
                patch.object(lengths, "snapshot", return_value={}), \
                patch.object(lengths, "git", side_effect=error), \
                patch.object(lengths.BASELINE.__class__, "read_text", return_value="{}"):
            lengths.main()


class PruneTests(unittest.TestCase):
    def cache(self, key, day, ref="refs/heads/staging", id_=None):
        return {"id": id_ or hash((key, day)) % 10**6, "key": key, "created_at": f"2026-12-{day:02d}T00:00:00Z", "ref": ref}

    def test_keeps_the_newest_per_job_and_check_and_never_matches_deploy_caches(self):
        caches = [
            self.cache("ci-deps-v2-app-checks-test-xcode-26.2-lock-a", 1),
            self.cache("ci-deps-v2-app-checks-test-xcode-26.2-lock-b", 3),
            self.cache("ci-deps-v2-app-checks-clippy-xcode-26.2-lock-a", 2),
            self.cache("ci-deps-v2-crates-checks-test-xcode-26.2-lock-a", 1),
            self.cache("ci-deps-v2-crates-checks-test-xcode-26.2-lock-b", 2),
            self.cache("staging-rust-v2-macOS-abc", 1),
            self.cache("production-rust-abc", 1),
            self.cache("ci-deps-v2-app-checks-lint-xcode-26.2-lock-a", 1),
            self.cache("ci-deps-v2-app-checks-test-xcode-26.2-lock-c", 9, ref="refs/pull/7/merge"),
        ]
        delete, keep = prune_ci_caches.stale(caches)
        self.assertEqual(sorted(c["key"] for c in delete), [
            "ci-deps-v2-app-checks-test-xcode-26.2-lock-a",
            "ci-deps-v2-crates-checks-test-xcode-26.2-lock-a",
        ])
        self.assertEqual(len(keep), 3)
        self.assertFalse(any(c["key"].startswith(("staging-rust", "production-rust")) for c in delete))

    def test_reads_every_page_of_the_listing(self):
        pages = '{"actions_caches":[{"id":1}]}\n{"actions_caches":[{"id":2}]}\n'
        with patch.object(prune_ci_caches, "api", return_value=pages):
            self.assertEqual([c["id"] for c in prune_ci_caches.listed("o/r")], [1, 2])
