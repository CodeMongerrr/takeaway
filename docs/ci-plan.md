# Faster Takeaway CI

[PR 1](https://github.com/The-Convenience-Store/takeaway/actions/runs/50618193430) took 41m16s for the Mac app and 34m26s for shared crates, including 20m33s and 12m31s of Clippy. The Worker took 2m21s. Estimates below are per affected run, exclude queues and overlap. Measure before adding more jobs.

## Feedback and merge policy

Only PRs targeting `staging` start PR CI. A release PR from `staging` into `main` reuses the full staging push checks on the same head SHA. This saves one full run per release. Keep the four required names unchanged and route changes through staging. A different head or a separate check on the test merge commit may require fresh checks. Pushes to both branches and `merge_group` still run the full suite.

PRs changing only `*.md` or `docs/**` use a 10-minute Ubuntu job. Changes under `.github/` always use normal CI. The docs job checks the PR history and diff with checksum-pinned Gitleaks, runs the full repository guard and rejects binary or executable files, hidden controls and insecure HTTP links. All four required checks depend on its success.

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

## Cache policy

GitHub uses [one eviction pool](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching#usage-limits-and-eviction-policy) across prefixes. On Dec 21 the repository reported **4.2 GB** in use: **3.5 GB** for the staging deploy cache (`staging-rust-v2-`, worth about 35 minutes per deploy) and **0.8 GB** for the production downloads cache (`production-rust-`). Both must not be evicted. CI uses [Swatinem/rust-cache v2.9.3](https://github.com/Swatinem/rust-cache) pinned at `d1527c8f67ef9af357290475d4af4b0fab8f12e0` under the `ci-deps-v1-` prefix, adding four per-job caches (app and shared-crate Clippy/test) expected to use **3.2–4.6 GB compressed** and keep the reported total around **7.4–8.8 GB of the 10 GB budget**. A lockfile change starts a new cache for one workspace while the old one remains until LRU eviction; watch the `du` output in job logs and clear `ci-deps-v1-*` caches if usage approaches 10 GB.

| Layer and scope | When and key inputs | Expected compressed size | Cost and risk |
| --- | --- | --- | --- |
| `ci-deps-v1-*` via Swatinem/rust-cache, one per workspace, job and matrix check | Restores on every run; saves only after a successful `push` to `refs/heads/staging` (`save-if` checks event and ref, `cache-on-failure: false`; PRs, merge groups and `main` pushes restore read-only). The action automatically keys on the workspace `Cargo.lock`/`Cargo.toml`, `rust-toolchain.toml`, rustc version and environment; the explicit shared key adds job, matrix check, Xcode version, `devdebug0-testdebug0-incremental0` flags, workspace toolchain and `Cargo.lock` hashes and the `.github/ci-rust.toml` hash. | App Clippy/test **1.1–1.6 GB** each; shared-crate Clippy/test **0.5–0.8 GB** each | Caches each workspace's `target` dependencies, `~/.cargo/registry` (registry source directory cleaned by the action), `~/.cargo/git` and `~/Library/Caches/ort.pyke.io` via `cache-directories`. `cache-bin: false` avoids caching Cargo binaries. The action removes workspace crates, incremental state and unused dependency artifacts before saving. The ort cache is required for restored targets to link `onnxruntime`. |
| App shared path crates | `.github/scripts/clean_app_path_deps.py` runs before rust-cache's post save on staging app jobs only. | Included in the app cache estimate above | Swatinem/rust-cache treats packages whose manifest is outside the workspace root as dependencies. The app workspace path-depends on shared crates under `crates/`, so the small script runs `cargo clean -p` for only those repo-owned path packages; it is not a general pruner. |
| Staging deploy cache | Saved by staging deploys under `staging-rust-v2-` + both lock and toolchain pins; includes release target, workspace cache and ort. | 3.5 GB measured | Must not be evicted; saves about 35 minutes per deploy. Deploy workflows use only `staging-rust-v2-` and never restore CI or PR-written caches. |
| Production deploy cache | Saved by production deploys under `production-rust-`; downloaded sources only. | 0.8 GB measured | Separate trusted key; production builds compile clean and never restore CI or PR-written caches. |

Only successful staging pushes save; pull requests can restore trusted caches read-only and cannot write a cache consumed by another build. `CARGO_INCREMENTAL=0` stays in the workflow environment and is also exported by rust-cache. Debug info is set to `debug = 0` in `.github/ci-rust.toml`; because swift-rs reads the Cargo build script `DEBUG` env to choose Swift's debug or release configuration, the six Swift-linking packages keep `debug = "line-tables-only"` package overrides so `DEBUG` stays true and the Swift helpers build exactly as before. Cache misses, cleanup failures or a missing cache only make the job slower and never fail a check. One short `du` step prints the target, registry, git and ort sizes after each job; there is no custom cache-size limit.

### Expected job times

Cold means a cache miss (first staging push after a lockfile, toolchain, Xcode or flag change, or after the CI caches are cleared); warm means restoring the matching caches. Clippy and tests already run as separate parallel matrix jobs in both workspaces. Ranges include checkout, Xcode selection, Metal toolchain download, cache restore and the app path dependency cleanup.

| Job | Cold | Warm caches | Saved |
| --- | ---: | ---: | ---: |
| `app-checks (clippy)` | about 16.3 min measured | about 6.5–7.5 min | about 9–10 min |
| `app-checks (test)` | about 19.4 min measured (17.7 build + 1.7 run) | about 9–10 min | about 9.5–10.5 min |
| `crates-checks (clippy)` | about 12–14 min (estimate) | about 4–5 min | about 8–9 min |
| `crates-checks (test)` | about 14–16 min (estimate) | about 5–6 min | about 9–10 min |

App cold figures are measured staging timings; shared-crate figures are estimates until two warm staging runs are reported by the `timings` job. A cold cache still runs every check; it recompiles dependencies instead of restoring them.

### Clearing CI caches

Clearing CI caches does not touch the deploy caches and requires no workflow change. Delete only keys starting with `ci-deps-v1-` on Actions → Caches, or with the API:

```sh
gh api --paginate repos/The-Convenience-Store/takeaway/actions/caches \
  --jq '.actions_caches[] | select(.key | startswith("ci-deps-v1-")) | .id' \
  | xargs -n1 gh api -X DELETE repos/The-Convenience-Store/takeaway/actions/caches/
```

Bump `prefix-key` or the `shared-key` inputs of the rust-cache step in `.github/workflows/ci.yml` to roll all CI caches after a key or flag change. Do not delete `staging-rust-v2-*` or `production-rust-*`; those are the deploy caches.

## Release gates

Staging deploys automatically after successful push CI on the current `staging` tip. Manual staging dispatch remains available. The completion trigger assumes `staging` stays the default branch. It rejects PRs, stale pushes and runs from other repositories. Production requires manual dispatch from `main`. Both workflows verify the latest push run and each required job for the exact checkout SHA before accessing a deployment environment. Only the release lead tags the published production version. Both channels serve versioned gzip and zstd archives under `releases/<version>/`. SHA-256 checks of both downloads precede publishing the feed.

The DMG budget is **53,865,000 bytes** (51.3 MB measured plus 5%). Lower the ceiling as release sizes shrink. CI measures a release build without signing credentials when either Rust workspace or the Swift capture helper is in scope. Both publishers check the final signed DMG again. This costs a parallel Mac build. No release credential is available to the PR build.

The repository guard checks tracked source including tests against 2,000 lines per file and 200 per function or callback. The original exceptions live in `.github/scripts/lengths.json`. CI also compares with the PR base, merge group base or previous push so reductions stick. New paths and renamed functions start at the standard limits. To check locally, install `.github/scripts/lengths-requirements.txt` in a Python 3.13 virtual environment, then run `python .github/scripts/lengths.py --base origin/staging`.
