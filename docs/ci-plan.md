# Faster Takeaway CI

[PR 1](https://github.com/The-Convenience-Store/takeaway/actions/runs/50618193430) took 41m16s for the Mac app and 34m26s for shared crates, including 20m33s and 12m31s of Clippy. The Worker took 2m21s. Savings below are estimates per affected run unless marked measured; they exclude queues and overlap. Measure before adding more jobs.

## Feedback and merge policy

Only PRs targeting `staging` start PR CI. A release PR from `staging` into `main` reuses the full staging push checks on the same head SHA. This saves one full run per release. Keep the four required names unchanged and route changes through staging. A different head or a separate check on the test merge commit may require fresh checks. Pushes to both branches and `merge_group` still run the full suite.

PRs that change only root-level `*.md`, `docs/guides/`, `docs/api.md`, `docs/ci-plan.md` or `apps/takeaway-api/README.md` use a 10-minute Ubuntu job. That is an allowlist of Markdown no code reads. Everything else takes the normal path, including `.github/`, `skills/`, `docs/reference/` and the app's changelog, because Rust compiles them in with `include_str!`, asserts on them in tests or bakes them into the app. The docs job checks the PR history and diff with checksum-pinned Gitleaks, runs the full repository guard and rejects binary or executable files, hidden controls and insecure HTTP links. All four required checks depend on its success. `test_gates.py` runs the workflow's own classifier against both lists.

| When | Work | Estimated minutes saved | Cost and risk |
| --- | --- | --- | --- |
| Now | Format each affected workspace on Ubuntu. Run Clippy and library tests for small changed portable crates plus two smoke packages. Start the corresponding Mac jobs after a pass. Run Worker and guard checks independently. | Aim for failures in 2–3 min, 10–38 earlier. | Adds up to 3 min on green runs. Keep native crates off Linux. |
| Now | Run full locked Clippy and tests in parallel on separate standard Macs with the CI profile. Cancel superseded PR runs. | App 8–15, crates 5–10 before the fast lane. | Warm dependency caches remove repeated dependency builds; a cold lockfile, toolchain, Xcode or flag change still repeats them. Six Macs can contend with deploys. Watch audio test timeouts. |
| Now | On other PRs, skip unrelated Rust workspaces. Count deletions and both sides of renames. Keep API contracts, skills, CLI docs, channel config and design tokens with their consumers. | Avoid 34–41 per skipped workspace at baseline. | Unknown inputs run both. Keep the full-history guard on every run. |
| Now | Show wait, runtime, median, P90 and cache use. Compare total time by event and Rust scope. Warn above the median by both 20% and 1 minute with 5–10 samples. | 0 directly | One advisory Ubuntu job. Exclude reruns and monitor queue noise. |
| Now | Support `merge_group` with full checks. Preserve `takeaway-api`, `rust-crates`, `mac-app` and `mac-checks`. | 0 directly | One full run per merge group if enabled. |
| Later | Require those four checks on staging and main with up-to-date branches or a [merge queue](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue). | 0–40 per avoided rebase run | Owner setting. Deployment also requires successful push CI for the exact revision. |
| Later | Use locked Cargo metadata from both revisions and both workspaces to expand reverse dependencies. Keep full coverage for manifest, graph, build input or feature uncertainty. | 0–10 on narrow PRs | Compare with full runs first. Most shared crates feed the app. |
| Later | Keep fixed seeds, native suites and push checks. Only move redundant slow copies to nightly after mandatory full merge checks cover the exact commit and direct pushes are blocked. | 0 now, potentially 20–35 per push | Delayed detection. Fresh billing seeds already run nightly. |
| Later | Run the static site's frozen install, build and link checks on Ubuntu for site and shared content changes once its source and build command are identified. | 0 here | No site workspace in this checkout. Missing shared inputs could hide breakage. |

## Three levels of checking

We are an open source project and everyone sees what lands. No level trades security, efficiency or code quality for speed. Level 1 is fast by scope, never by skipping a check that applies.

| Level | When | What runs | What it answers |
| --- | --- | --- | --- |
| 1. Pull request into staging | Every PR | Always: the secret and history scan, and a fresh review of the diff. For what the PR touches, in full: format, Clippy with `-D warnings`, and the tests of every crate the change can reach, the Mac lanes whenever Mac code changed. A PR that changes app code is never merged on Linux results alone. A docs-only PR runs no Mac job. | "Is this change safe to land?" A docs-only PR finished in about 3 minutes on a test branch. The Linux lanes take 0.4 to 9.5 minutes cold. A PR that changes Mac code waits for the Mac lanes (about 18 to 33 minutes cold, plus the queue). |
| 2. Push to staging | Every merge into staging | Every lane, every test, the Mac app included. No path filter applies to a push. | "Is staging green?" This is the run the staging deploy and the release shortcut trust. |
| 3. Staging into main | A release | Main's tree must equal a staging commit whose full run was green (the identical rule, failing closed), then the release gates: release notes for the version, the 53,865,000 byte DMG cap, signing, notarisation and the signature check of the update feed, all in the deploy. | "Is this exact tree fit to ship?" Never a second full run for the same tree. |

### Choosing what level 1 runs: err towards more
Selection decides which checks a PR needs, and it must only ever add work. An unknown path runs everything. A changed `Cargo.lock`, `rust-toolchain.toml`, any `Cargo.toml`, `build.rs`, a `.cargo` or `.github` file, or a workflow runs everything. A change a crate can reach through its dependents runs the dependents too. Uncertainty about the dependency graph, features or build inputs runs everything. Today the selection is the path filters in `ci.yml`; the changed-crate version with reverse dependencies is a later step and must keep these rules.

### When staging is red
A red staging is the exception, not the plan: it means a check missed something. Fix it forward on staging with a small PR within the hour, or revert the change that broke it. The fix-forward PR must also add the test (or the check) that would have caught it, so the same hole cannot reopen. While staging is red the staging app build does not deploy (it needs a green push run on the exact commit) and nothing goes to main (the identical rule and the production gate both need a full green run). A run that never got a Mac machine is restarted by the restart workflow, at most twice; it is not a red run until it has run. A flaky test is a bug: fix it in its own PR, do not rerun until it passes.

### Not done yet
A PR that changes Mac code runs the whole Mac Clippy and test lanes, not only the crates it touched, and the Linux portable lane runs all 60 crates on any Rust change. That is slower than it must be but never weaker. Changed-crate selection with reverse dependencies from locked Cargo metadata (the "Later" row below) shortens them and must follow the rules above. It cuts the length of the lanes, not the Mac queue.

## Cache policy

GitHub uses [one eviction pool](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching#usage-limits-and-eviction-policy) across prefixes: least recently used goes first once the repository passes 10 GB, and any cache not read for 7 days goes regardless. On Dec 21 the repository reported **4.2 GB** in use (measured): **3.5 GB** for the staging deploy cache (`staging-rust-v2-`, worth about 35 minutes per deploy, measured) and **0.8 GB** for the production downloads cache (`production-rust-`, measured). CI adds four caches (app and shared-crate, Clippy and test) under the `ci-deps-v2-` prefix with `actions/cache` v6.1.0 pinned by SHA. Their sizes are **not measured yet**. The earlier plan estimated 3.2–4.6 GB in all for these four, from a design that pruned unused artifacts; plain `actions/cache` does not prune, so the first cold staging run reports the real sizes (the `prune-ci-caches` job prints each kept cache's compressed size to the run summary) before this lands.

**Deploy caches are protected by recency only.** They have separate prefixes and the deploy workflows never restore a CI key, so CI cannot poison them. A lockfile change adds a new cache per job and check, so on every staging push a small Linux job (`prune-ci-caches`, the only job with `actions: write`, never run for a pull request) deletes all but the newest `ci-deps-v2-<job>-<check>` cache saved on staging. It matches only those four exact key prefixes, so it can never touch `staging-rust-v2-` or `production-rust-`. If the pool still passes 10 GB, the least recently used cache goes, and `production-rust-` is read only on a production release, so it is the first candidate (it is also dropped after 7 days unused, which was already true). It is only downloaded sources, 0.8 GB, and a production build compiles from clean anyway. The staging cache is read on every staging deploy.

| Layer and scope | When and key inputs | Size | Cost and risk |
| --- | --- | --- | --- |
| `ci-deps-v2-*`, one per workflow job and matrix check (`crates-checks` and `app-checks`, each `test` and `clippy`) | Every run restores with `actions/cache/restore`. Only a successful `push` to `refs/heads/staging` saves, with `actions/cache/save`, and only on a cache miss. PRs, merge groups and `main` pushes only restore, and GitHub scopes a PR's own cache to its merge ref, so nothing a PR does is read by another build. The key is job, check, Xcode version, `rust-toolchain.toml` hash, `.github/ci-rust.toml` hash, lockfile hash and a hash of every `Cargo.toml` and `.cargo/config.toml`, so a profile or feature change gets a fresh key. The restore key stops after the lockfile prefix, so a lockfile change starts from the previous cache and recompiles what changed. | Estimated, not measured (see above) | A failed restore only makes the job slower. Caches `target`, `~/.cargo/registry`, `~/.cargo/git` and `~/Library/Caches/ort.pyke.io` (needed for restored targets to link `onnxruntime`). A cache hit on the exact key is never refreshed. |
| Cleanup before save | `.github/scripts/clean_app_path_deps.py` runs on staging pushes that miss the cache. It reads `cargo metadata --filter-platform aarch64-apple-darwin` and runs `cargo clean -p` on every repo-owned package by package id (a name alone is ambiguous when a repo crate shares a name with a registry crate). It also removes `target/debug/incremental`. | Included above | A failed cleanup or a target above the size guard skips the save, leaves the check green and prints a `::warning::` and a line in the run summary, so a cache that never saves is visible. `cargo clean` takes one `-p` per package, so the script repeats the flag; it refuses (and skips the save) if a repo crate shares a name with a dependency. Run it with `--dry-run` to check. |
| Size guard | After cleanup, a `target` over 5 GB (uncompressed) skips the save. | 5 GB is an estimate: about 3 to 1 compression would put it near 1.7 GB saved | Replace it with the measured sizes from the first cold run. |
| Staging deploy cache | Saved by staging deploys under `staging-rust-v2-` + both lock and toolchain pins; includes the release target and ort. | 3.5 GB (measured) | Must not be evicted; saves about 35 minutes per deploy. |
| Production deploy cache | Saved by production deploys under `production-rust-`; downloaded sources only. | 0.8 GB (measured) | Separate trusted key. Evicted first, by recency. |

Only successful staging pushes save, so a pull request cannot write a cache that another build reads. `CARGO_INCREMENTAL=0` stays in the workflow environment. Debug info is set to `debug = 0` in `.github/ci-rust.toml`; because swift-rs reads the Cargo build script `DEBUG` env to choose Swift's debug or release configuration, the six Swift-linking packages keep `debug = "line-tables-only"` package overrides so `DEBUG` stays true and the Swift helpers build exactly as before. A cache miss or a missing cache only makes the job slower. One short `du` step prints the target, registry, git and ort sizes after each job. A lockfile change leaves the old CI caches until they are evicted; clear them (below) if usage approaches 10 GB.

### Expected job times

Cold means a cache miss (first staging push after a lockfile, toolchain, Xcode or flag change, or after the CI caches are cleared); warm means restoring the matching caches. Clippy and tests already run as separate parallel matrix jobs in both workspaces. Ranges include checkout, Xcode selection, Metal toolchain download, cache restore and the cleanup.

| Job | Cold | Warm caches | Saved |
| --- | ---: | ---: | ---: |
| `app-checks (clippy)` | about 16.3 min (measured) | about 6.5–7.5 min (estimate) | about 9–10 min (estimate) |
| `app-checks (test)` | about 19.4 min (measured: 17.7 build + 1.7 run) | about 9–10 min (estimate) | about 9.5–10.5 min (estimate) |
| `crates-checks (clippy)` | about 12–14 min (estimate) | about 4–5 min (estimate) | about 8–9 min (estimate) |
| `crates-checks (test)` | about 14–16 min (estimate) | about 5–6 min (estimate) | about 9–10 min (estimate) |

Every warm figure and the shared-crate cold figures are estimates until one cold and two warm staging runs are reported by the `timings` job; this page is updated with the measured numbers before the PR leaves draft. A cold cache still runs every check; it recompiles dependencies instead of restoring them.

### Clearing CI caches

Clearing CI caches does not touch the deploy caches and requires no workflow change. Delete only keys starting with `ci-deps-v2-` on Actions → Caches, or with the API:

```sh
gh api --paginate repos/The-Convenience-Store/takeaway/actions/caches \
  --jq '.actions_caches[] | select(.key | startswith("ci-deps-v2-")) | .id' \
  | xargs -n1 gh api -X DELETE repos/The-Convenience-Store/takeaway/actions/caches/
```

Change `ci-deps-v2` to `ci-deps-v3` in both places of the `key` and `restore-keys` in `.github/workflows/ci.yml` to roll all CI caches after a key or flag change. Do not delete `staging-rust-v2-*` or `production-rust-*`; those are the deploy caches.

## Release gates

Staging deploys automatically after successful push CI on the current `staging` tip. Both deploy workflows use a concurrency group per ref, so a manual dispatch from another branch can't replace a queued release. Manual staging dispatch remains available. The completion trigger assumes `staging` stays the default branch. It rejects PRs, stale pushes and runs from other repositories. Production requires manual dispatch from `main`. Neither deploy repeats the API typecheck and tests: the push CI that the gate checks ran them on this exact commit. Both workflows verify that the SHA is still the branch tip, then the latest push run and each required job for that SHA, before accessing a deployment environment. A re-run or late dispatch of an older commit stops there. The gate script lives in the commit it gates, so a change to it is reviewed like any other; making `.github/` code-owned and requiring the four checks on both branches (the owner settings under Later) is what closes that. Only the release lead tags the published production version. Both channels serve versioned gzip and zstd archives under `releases/<version>/`. SHA-256 checks of both downloads precede publishing the feed.

The DMG budget is **53,865,000 bytes** (51.3 MB measured plus 5%). Lower the ceiling as release sizes shrink. CI measures a release build without signing credentials on pull requests when either Rust workspace or the Swift capture helper is in scope (the `dmg-size` job; push runs skip it, since each publisher checks the real DMG before any upload and the push run would compile the same release a second time). The production publisher checks the final signed and stapled DMG again; the staging publisher repeats only the size check. This costs a parallel Mac build. No release credential is available to the PR build.

The repository guard checks tracked source including tests against 2,000 lines per file and 200 per function or callback. The original exceptions live in `.github/scripts/lengths.json`. CI also compares with the PR base, merge group base or previous push so reductions stick. New paths and renamed functions start at the standard limits. To check locally, install `.github/scripts/lengths-requirements.txt` in a Python 3.13 virtual environment, then run `python .github/scripts/lengths.py --base origin/staging`.

### Releasing main on staging's green run

A release merges staging into main, and main's tree is then usually byte for byte staging's. When it is, the second full run on main proves nothing new. On a push to main the `identical` job asks the API whether a parent of the main commit has the same git tree hash and a full, green push run on this repository's `staging` branch (every required job successful; a pull request run never counts). If so, the heavy lanes skip. The repo guard (history, commit messages, secrets) always runs on main, because the tree hash does not cover those. The production deploy does not trust that job, a label or a skipped lane: its gate (`require_ci.py`) repeats the comparison itself and also needs main's own run to have finished with the guard and the four named checks green. The shortcut is also refused when `.github/` or `tools/repo-guard/` differ from the last successful production release (the gate and the checks run from the commit they judge, so a change there needs main's own full run). Any difference, a missing or partial or red staging run, a commit that is not a parent, or an API error means no shortcut, and main's own full run is required exactly as before. Production is still built from clean sources, then signed and notarised, as before. Owner decision of 21 Dec, from the release after 1.0.2.
