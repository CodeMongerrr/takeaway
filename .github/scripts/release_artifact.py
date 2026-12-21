"""Pack, find and check the prebuilt production app that moves from the build job to the signing job.

The build job has no key and the signing job runs on another machine, so everything the signing job needs travels in
one tar with a manifest of sha-256 digests. Before anything is signed the signing job checks, in this order: the run
that built it (workflow, branch, commit), GitHub's attestation for the tar, the manifest, and every file's digest.
Anything unexpected is a refusal.
"""

import argparse
import hashlib
import io
import json
import os
import subprocess
import sys
import tarfile
import time
from pathlib import Path

MANIFEST = "manifest.json"
# The channel decides the product name the dSYM archive carries, so a manifest cannot choose its own.
PRODUCTS = {"stable": "Takeaway", "staging": "Takeaway-Staging"}
# The update signer and verifier are NOT here: the signing job builds them itself from its own checkout, so no program
# from the build job ever runs next to a key.
EXECUTABLE = {
    "cache/app/release/desktop-gpui", "cache/workspace/release/takeaway",
    "repo/apps/desktop-gpui/packaging/resources/cli/takeaway-cli-aarch64-apple-darwin",
}
FIXED = EXECUTABLE | {"cache/version"}
# Prefixes whose contents vary: the Swift helpers, and the one crash-symbol archive of this version.
PREFIXES = ("repo/target/meeting-helpers/",)


def allowed(path, version, product):
    return (
        path in FIXED or path.startswith(PREFIXES)
        or path == f"repo/apps/desktop-gpui/target/dsym/{product}-{version}.dSYM.zip"
    )


def sha256(data_or_path):
    digest = hashlib.sha256()
    if isinstance(data_or_path, (bytes, bytearray)):
        digest.update(data_or_path)
    else:
        with open(data_or_path, "rb") as f:
            for chunk in iter(lambda: f.read(1 << 20), b""):
                digest.update(chunk)
    return digest.hexdigest()


def root_of(name, cache, repo):
    head, _, rest = name.partition("/")
    return ({"cache": Path(cache), "repo": Path(repo)}[head], rest)


def pack(out, sha, channel, version, cache, repo, product="Takeaway"):
    files = {}
    for source, prefix in ((Path(cache), "cache"), (Path(repo), "repo")):
        paths = [source / p[len(prefix) + 1:] for p in FIXED if p.startswith(prefix + "/")]
        paths += [source / "apps/desktop-gpui/target/dsym" / f"{product}-{version}.dSYM.zip"] if prefix == "repo" else []
        if prefix == "repo":
            paths += [p for p in (source / "target/meeting-helpers").rglob("*") if p.is_file()]
        for path in paths:
            name = f"{prefix}/{path.relative_to(source).as_posix()}"
            if not allowed(name, version, product) or not path.is_file() or path.is_symlink():
                raise SystemExit(f"Not a plain expected file: {name}")
            files[name] = [sha256(path), name in EXECUTABLE or bool(path.stat().st_mode & 0o111)]
    manifest = json.dumps({"sha": sha, "channel": channel, "version": version, "product": product, "files": files}, indent=1, sort_keys=True).encode()
    with tarfile.open(out, "w") as tar:
        info = tarfile.TarInfo(MANIFEST)
        info.size = len(manifest)
        tar.addfile(info, io.BytesIO(manifest))
        for name in sorted(files):
            root, rest = root_of(name, cache, repo)
            member = tarfile.TarInfo(name)
            member.size = (root / rest).stat().st_size
            member.mode = 0o755 if files[name][1] else 0o644
            with open(root / rest, "rb") as f:
                tar.addfile(member, f)
    print(f"Packed {len(files)} files for {sha}, version {version}")


def unpack(archive, sha, channel, cache, repo):
    with tarfile.open(archive, "r") as tar:
        members = tar.getmembers()
        manifest_member = next((m for m in members if m.name == MANIFEST), None)
        if manifest_member is None or not manifest_member.isreg():
            raise SystemExit("No manifest")
        manifest = json.loads(tar.extractfile(manifest_member).read())
        if manifest.get("sha") != sha or manifest.get("channel") != channel:
            raise SystemExit("The artifact is for another commit or channel")
        version, files, product = manifest["version"], manifest["files"], manifest["product"]
        if product != PRODUCTS[channel]:
            raise SystemExit("The artifact names another product")
        names = [m.name for m in members if m.name != MANIFEST]
        if len(names) != len(set(names)) or set(names) != set(files):
            raise SystemExit("The files in the artifact are not the files in its manifest")
        for member in members:
            if member.name == MANIFEST:
                continue
            if not member.isreg() or not allowed(member.name, version, product) or ".." in Path(member.name).parts or member.name.startswith("/"):
                raise SystemExit(f"Unexpected member {member.name!r}")
            data = tar.extractfile(member).read()
            if sha256(data) != files[member.name][0]:
                raise SystemExit(f"Digest of {member.name} does not match the manifest")
            root, rest = root_of(member.name, cache, repo)
            target = root / rest
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            target.chmod(0o755 if files[member.name][1] else 0o644)
    print(version)


def gh_json(*args):
    return json.loads(subprocess.check_output(["gh", "api", *args]))


def find_run(repository, workflow, sha, branch="main"):
    """The newest successful run of `workflow` (a push, or a manual run with a chosen version) on `branch` for exactly `sha`, in this repository. Never builds one."""
    runs = gh_json(f"repos/{repository}/actions/workflows/{workflow}/runs?branch={branch}&head_sha={sha}&status=success&per_page=1")["workflow_runs"]
    run = next(iter(runs), None)
    if not run or (run["head_sha"], run["head_branch"], run["conclusion"]) != (sha, branch, "success") \
            or run["event"] not in ("push", "workflow_dispatch") or run["head_repository"]["full_name"] != repository:
        raise SystemExit(f"No successful {workflow} run on {branch} for {sha}")
    return run["id"]


def deployed(repository, workflow, sha, job, step):
    """True when an earlier run of `workflow` for `sha` ran step `step` of job `job` to success. A run whose jobs were all
    skipped (nothing was ready yet) does not count, and neither does a rehearsal, whose upload step is skipped."""
    runs = gh_json(f"repos/{repository}/actions/workflows/{workflow}/runs?head_sha={sha}&status=success&per_page=20")["workflow_runs"]
    for run in runs:
        jobs = gh_json(f"repos/{repository}/actions/runs/{run['id']}/jobs?per_page=100")
        if jobs["total_count"] > len(jobs["jobs"]):
            raise SystemExit("More jobs than one page")
        if any(j["name"] == job and any(x["name"] == step and x["conclusion"] == "success" for x in j["steps"]) for j in jobs["jobs"]):
            return True
    return False


def wait_signed(repository, run_id, name, job, minutes, sleep=time.sleep):
    """Block until the artifact `name` of this run exists, or fail when the job that makes it has failed, was cancelled or
    skipped. Runs inside `publish` so that it and `sign` wait for one approval together."""
    for _ in range(minutes * 3):
        jobs = gh_json(f"repos/{repository}/actions/runs/{run_id}/jobs?per_page=100")["jobs"]
        made_by = next((j for j in jobs if j["name"] == job), None)
        if made_by and made_by["conclusion"] in ("failure", "cancelled", "skipped", "timed_out"):
            raise SystemExit(f"The {job} job {made_by['conclusion']}; nothing to publish")
        artifacts = gh_json(f"repos/{repository}/actions/runs/{run_id}/artifacts?name={name}")["artifacts"]
        if any(a["name"] == name and not a["expired"] for a in artifacts):
            if made_by and made_by["conclusion"] == "success":
                return
        sleep(20)
    raise SystemExit(f"No {name} after {minutes} minutes")


def check_attestation(results, repository, workflow, sha, branch="main"):
    """`results` is the JSON of `gh attestation verify --format json`. Every field must say this workflow, branch and commit."""
    try:
        certs = [r["verificationResult"]["signature"]["certificate"] for r in results]
        ok = bool(certs) and all(
            c["sourceRepositoryDigest"] == sha and c["sourceRepositoryRef"] == f"refs/heads/{branch}"
            and c["buildSignerURI"] == f"https://github.com/{repository}/.github/workflows/{workflow}@refs/heads/{branch}"
            and c["sourceRepositoryURI"] == f"https://github.com/{repository}" for c in certs
        )
    except (KeyError, TypeError):
        ok = False
    if not ok:
        raise SystemExit(f"The attestation does not say this workflow built this commit on {branch}")


def verify_attestation(archive, repository, workflow, sha, branch="main"):
    out = subprocess.check_output(["gh", "attestation", "verify", archive, "--repo", repository,
                                   "--signer-workflow", f"{repository}/.github/workflows/{workflow}", "--format", "json"])
    check_attestation(json.loads(out), repository, workflow, sha, branch)
    print("Attestation verified")


def main(argv=None):
    cli = argparse.ArgumentParser()
    sub = cli.add_subparsers(dest="command", required=True)
    p = sub.add_parser("pack")
    p.add_argument("out"), p.add_argument("--sha", required=True), p.add_argument("--channel", required=True)
    p.add_argument("--version", required=True), p.add_argument("--cache", required=True), p.add_argument("--repo", required=True)
    p.add_argument("--product", default="Takeaway")
    p = sub.add_parser("unpack")
    p.add_argument("archive"), p.add_argument("--sha", required=True), p.add_argument("--channel", required=True)
    p.add_argument("--cache", required=True), p.add_argument("--repo", required=True)
    p = sub.add_parser("find-run")
    p.add_argument("--workflow", required=True), p.add_argument("--sha", required=True), p.add_argument("--branch", default="main")
    p = sub.add_parser("wait-signed")
    p.add_argument("--name", required=True), p.add_argument("--job", required=True), p.add_argument("--run", required=True)
    p.add_argument("--minutes", type=int, default=60)
    p = sub.add_parser("deployed")
    p.add_argument("--workflow", required=True), p.add_argument("--sha", required=True), p.add_argument("--job", required=True)
    p.add_argument("--step", required=True)
    p = sub.add_parser("verify-attestation")
    p.add_argument("archive"), p.add_argument("--workflow", required=True), p.add_argument("--sha", required=True), p.add_argument("--branch", default="main")
    a = cli.parse_args(argv)
    repository = os.environ.get("GITHUB_REPOSITORY", "")
    if a.command == "pack":
        pack(a.out, a.sha, a.channel, a.version, a.cache, a.repo, a.product)
    elif a.command == "unpack":
        unpack(a.archive, a.sha, a.channel, a.cache, a.repo)
    elif a.command == "wait-signed":
        wait_signed(repository, a.run, a.name, a.job, a.minutes)
    elif a.command == "deployed":
        print("true" if deployed(repository, a.workflow, a.sha, a.job, a.step) else "false")
    elif a.command == "find-run":
        print(find_run(repository, a.workflow, a.sha, a.branch))
    else:
        verify_attestation(a.archive, repository, a.workflow, a.sha, a.branch)


if __name__ == "__main__":
    sys.exit(main())
