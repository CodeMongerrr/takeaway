import io
import json
import os
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import release_artifact as ra

SHA, REPO = "a" * 40, "o/r"
WORKFLOW = "build-production.yml"


def cert(**change):
    base = dict(sourceRepositoryDigest=SHA, sourceRepositoryRef="refs/heads/main", sourceRepositoryURI=f"https://github.com/{REPO}",
                buildSignerURI=f"https://github.com/{REPO}/.github/workflows/{WORKFLOW}@refs/heads/main")
    return [{"verificationResult": {"signature": {"certificate": {**base, **change}}}}]


class PackFixture(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = Path(self.tmp.name)
        self.cache, self.repo, self.out = root / "cache", root / "repo", root / "release.tar"
        for rel in ("version", "app/release/desktop-gpui", "workspace/release/takeaway"):
            self.put(self.cache / rel, rel.encode(), rel != "version")
        self.put(self.repo / "apps/desktop-gpui/packaging/resources/cli/takeaway-cli-aarch64-apple-darwin", b"cli", True)
        self.put(self.repo / "target/meeting-helpers/helper", b"swift", True)
        self.put(self.repo / "target/meeting-helpers/data.json", b"{}", False)
        self.put(self.repo / "apps/desktop-gpui/target/dsym/Takeaway-1.2.3.dSYM.zip", b"dsym", False)
        ra.pack(str(self.out), SHA, "stable", "1.2.3", self.cache, self.repo)

    def put(self, path, data, executable):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        path.chmod(0o755 if executable else 0o644)

    def unpack(self, **change):
        args = dict(sha=SHA, channel="stable")
        args.update(change)
        dest = Path(self.tmp.name) / "dest"
        ra.unpack(str(self.out), args["sha"], args["channel"], dest / "cache", dest / "repo")
        return dest

    def rewrite(self, edit):
        """Rewrite the tar with `edit(members: dict name -> bytes)` applied, keeping the manifest as it was unless edit changes it."""
        with tarfile.open(self.out) as tar:
            members = {m.name: tar.extractfile(m).read() for m in tar.getmembers()}
        edit(members)
        with tarfile.open(self.out, "w") as tar:
            for name, data in members.items():
                info = tarfile.TarInfo(name)
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))



class PackTests(PackFixture):
    def test_round_trip_keeps_content_and_executable_bits(self):
        dest = self.unpack()
        self.assertEqual((dest / "cache/app/release/desktop-gpui").read_bytes(), b"app/release/desktop-gpui")
        self.assertTrue(os.access(dest / "cache/workspace/release/takeaway", os.X_OK))
        self.assertTrue(os.access(dest / "repo/target/meeting-helpers/helper", os.X_OK))
        self.assertFalse(os.access(dest / "repo/target/meeting-helpers/data.json", os.X_OK))
        self.assertEqual((dest / "cache/version").read_text(), "version")

    def test_another_commit_or_channel_is_refused(self):
        for change in (dict(sha="b" * 40), dict(channel="staging")):
            with self.subTest(change=change), self.assertRaises(SystemExit):
                self.unpack(**change)

    def test_a_changed_byte_is_refused(self):
        self.rewrite(lambda m: m.__setitem__("cache/app/release/desktop-gpui", b"app/release/desktop-gpuX"))
        with self.assertRaises(SystemExit):
            self.unpack()

    def test_an_extra_or_missing_file_or_an_unexpected_path_is_refused(self):
        def extra(m):
            manifest = json.loads(m["manifest.json"])
            manifest["files"]["repo/.github/workflows/evil.yml"] = [ra.sha256(b"x"), False]
            m["manifest.json"] = json.dumps(manifest).encode()
            m["repo/.github/workflows/evil.yml"] = b"x"
        self.rewrite(extra)
        with self.assertRaises(SystemExit):
            self.unpack()  # listed in the manifest, still not an allowed path
        self.setUp()
        self.rewrite(lambda m: m.__setitem__("repo/target/meeting-helpers/unlisted", b"x"))
        with self.assertRaises(SystemExit):
            self.unpack()
        self.setUp()
        self.rewrite(lambda m: m.pop("cache/version"))
        with self.assertRaises(SystemExit):
            self.unpack()

    def test_path_traversal_and_links_are_refused(self):
        def traverse(m):
            manifest = json.loads(m["manifest.json"])
            manifest["files"]["repo/target/meeting-helpers/../../../escape"] = [ra.sha256(b"x"), False]
            m["manifest.json"] = json.dumps(manifest).encode()
            m["repo/target/meeting-helpers/../../../escape"] = b"x"
        self.rewrite(traverse)
        with self.assertRaises(SystemExit):
            self.unpack()
        self.setUp()
        with tarfile.open(self.out, "a") as tar:
            link = tarfile.TarInfo("repo/target/meeting-helpers/link")
            link.type, link.linkname = tarfile.SYMTYPE, "/etc/passwd"
            tar.addfile(link)
        with self.assertRaises(SystemExit):
            self.unpack()

    def test_a_symlink_in_the_build_output_is_not_packed(self):
        (self.repo / "target/meeting-helpers/link").symlink_to("/etc/passwd")
        with self.assertRaises(SystemExit):
            ra.pack(str(self.out), SHA, "stable", "1.2.3", self.cache, self.repo)


class StagingChannelTests(PackFixture):
    """The same artifact for staging: its own product name, branch and workflow."""

    def setUp(self):
        super().setUp()
        (self.repo / "apps/desktop-gpui/target/dsym/Takeaway-1.2.3.dSYM.zip").rename(self.repo / "apps/desktop-gpui/target/dsym/Takeaway-Staging-1.2.3.dSYM.zip")
        ra.pack(str(self.out), SHA, "staging", "1.2.3", self.cache, self.repo, "Takeaway-Staging")

    def unpack(self, **change):
        args = dict(sha=SHA, channel="staging")
        args.update(change)
        dest = Path(self.tmp.name) / "dest"
        ra.unpack(str(self.out), args["sha"], args["channel"], dest / "cache", dest / "repo")
        return dest

    def test_round_trip_and_the_channel_is_checked(self):
        self.assertTrue((self.unpack() / "repo/apps/desktop-gpui/target/dsym/Takeaway-Staging-1.2.3.dSYM.zip").is_file())
        with self.assertRaises(SystemExit):
            self.unpack(channel="stable")

    def test_a_manifest_cannot_pick_another_product(self):
        def swap(m):
            manifest = json.loads(m["manifest.json"])
            manifest["product"] = "Takeaway"
            m["manifest.json"] = json.dumps(manifest).encode()
        self.rewrite(swap)
        with self.assertRaises(SystemExit):
            self.unpack()

    def test_staging_attestation_and_run_are_pinned_to_the_staging_branch(self):
        ra.check_attestation(cert(sourceRepositoryRef="refs/heads/staging", buildSignerURI=f"https://github.com/{REPO}/.github/workflows/build-staging.yml@refs/heads/staging"),
                             REPO, "build-staging.yml", SHA, "staging")
        with self.assertRaises(SystemExit):
            ra.check_attestation(cert(), REPO, "build-staging.yml", SHA, "staging")  # a main attestation does not pass
        run = {"workflow_runs": [dict(id=3, head_sha=SHA, head_branch="staging", event="push", conclusion="success", head_repository={"full_name": REPO})]}
        with patch.object(ra, "gh_json", return_value=run):
            self.assertEqual(ra.find_run(REPO, "build-staging.yml", SHA, "staging"), 3)
            with self.assertRaises(SystemExit):
                ra.find_run(REPO, "build-staging.yml", SHA, "main")


class DeployedTests(unittest.TestCase):
    def test_only_a_run_that_really_uploaded_counts(self):
        runs = {"workflow_runs": [{"id": 1}, {"id": 2}, {"id": 3}]}

        def publish(upload):
            return {"jobs": [dict(name="verify-ci", conclusion="success", steps=[]),
                             dict(name="publish", conclusion="success", steps=[dict(name="Upload the signed release", conclusion=upload)])], "total_count": 2}
        jobs = {1: {"jobs": [dict(name="verify-ci", conclusion="success", steps=[]), dict(name="publish", conclusion="skipped", steps=[])], "total_count": 2},
                2: publish("skipped"),  # a rehearsal: the job succeeded, the upload step was skipped
                3: publish("success")}

        def answer(path):
            return runs if "workflows/" in path else jobs[int(path.split("/runs/")[1].split("/")[0])]
        with patch.object(ra, "gh_json", side_effect=answer):
            self.assertTrue(ra.deployed(REPO, "deploy-staging.yml", SHA, "publish", "Upload the signed release"))
            runs["workflow_runs"] = runs["workflow_runs"][:2]
            self.assertFalse(ra.deployed(REPO, "deploy-staging.yml", SHA, "publish", "Upload the signed release"))


class WaitSignedTests(unittest.TestCase):
    def wait(self, steps):
        """`steps` is a list of (sign job conclusion, artifacts) the API returns on successive polls."""
        answers = iter(steps)
        state = {}

        def gh(path):
            if "artifacts" in path:
                return {"artifacts": state["artifacts"]}
            state["conclusion"], state["artifacts"] = next(answers)
            return {"jobs": [{"name": "sign", "conclusion": state["conclusion"]}, {"name": "publish", "conclusion": None}]}
        with patch.object(ra, "gh_json", side_effect=gh):
            ra.wait_signed(REPO, 5, "signed-x", "sign", 2, sleep=lambda s: None)

    def test_returns_only_when_sign_succeeded_and_the_artifact_exists(self):
        art = [{"name": "signed-x", "expired": False}]
        self.wait([(None, []), (None, []), ("success", art)])
        with self.assertRaises(SystemExit):
            self.wait([(None, art)] * 10)  # an artifact without a finished sign job is not enough, and time runs out

    def test_a_failed_cancelled_or_skipped_sign_job_stops_the_wait(self):
        for conclusion in ("failure", "cancelled", "skipped", "timed_out"):
            with self.subTest(conclusion=conclusion), self.assertRaises(SystemExit):
                self.wait([(conclusion, [{"name": "signed-x", "expired": False}])])

    def test_an_expired_artifact_does_not_count(self):
        with self.assertRaises(SystemExit):
            self.wait([("success", [{"name": "signed-x", "expired": True}])] * 10)


class RunAndAttestationTests(unittest.TestCase):
    def run_record(self, **change):
        run = dict(id=7, head_sha=SHA, head_branch="main", event="push", conclusion="success", head_repository={"full_name": REPO})
        return {"workflow_runs": [{**run, **change}]}

    def test_finds_only_a_successful_push_run_on_main_for_this_commit_and_repository(self):
        with patch.object(ra, "gh_json", return_value=self.run_record()):
            self.assertEqual(ra.find_run(REPO, WORKFLOW, SHA), 7)
        with patch.object(ra, "gh_json", return_value=self.run_record(event="workflow_dispatch")):
            self.assertEqual(ra.find_run(REPO, WORKFLOW, SHA), 7)  # a manual build of a chosen version
        for change in (dict(head_sha="b" * 40), dict(head_branch="feature"), dict(event="pull_request"), dict(conclusion="failure"),
                       dict(head_repository={"full_name": "fork/r"})):
            with self.subTest(change=change), patch.object(ra, "gh_json", return_value=self.run_record(**change)), self.assertRaises(SystemExit):
                ra.find_run(REPO, WORKFLOW, SHA)
        with patch.object(ra, "gh_json", return_value={"workflow_runs": []}), self.assertRaises(SystemExit):
            ra.find_run(REPO, WORKFLOW, SHA)

    def test_the_attestation_must_name_this_workflow_branch_and_commit(self):
        ra.check_attestation(cert(), REPO, WORKFLOW, SHA)
        for change in (dict(sourceRepositoryDigest="b" * 40), dict(sourceRepositoryRef="refs/heads/staging"),
                       dict(buildSignerURI=f"https://github.com/{REPO}/.github/workflows/ci.yml@refs/heads/main"),
                       dict(buildSignerURI=f"https://github.com/{REPO}/.github/workflows/{WORKFLOW}@refs/heads/staging"),
                       dict(sourceRepositoryURI="https://github.com/fork/r")):
            with self.subTest(change=change), self.assertRaises(SystemExit):
                ra.check_attestation(cert(**change), REPO, WORKFLOW, SHA)
        for broken in ([], [{}], [{"verificationResult": {}}], None):
            with self.subTest(broken=broken), self.assertRaises(SystemExit):
                ra.check_attestation(broken, REPO, WORKFLOW, SHA)


if __name__ == "__main__":
    unittest.main()
