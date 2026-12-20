# Faster Takeaway CI

[PR 1](https://github.com/The-Convenience-Store/takeaway/actions/runs/50618193430) took 41m16s for the Mac app and 34m26s for shared crates, including 20m33s and 12m31s of Clippy. The Worker took 2m21s. Estimates below are per affected run, exclude queues and overlap. Measure before adding more jobs.

## Feedback and merge policy

Only PRs targeting `staging` start PR CI. A release PR from `staging` into `main` reuses the full staging push checks on the same head SHA. This saves one full run per release. Keep the four required names unchanged and route changes through staging. A different head or a separate check on the test merge commit may require fresh checks. Pushes to both branches and `merge_group` still run the full suite.

PRs changing only `*.md` or `docs/**` use a 10-minute Ubuntu job. Changes under `.github/` always use normal CI. The docs job checks the PR history and diff with checksum-pinned Gitleaks, runs the full repository guard and rejects binary or executable files, hidden controls and insecure HTTP links. All four required checks depend on its success.

| When | Work | Estimated minutes saved | Cost and risk |
| --- | --- | --- | --- |
| Now | Format each affected workspace on Ubuntu. Run Clippy and library tests for small changed portable crates plus two smoke packages. Start the corresponding Mac jobs after a pass. Run Worker and guard checks independently. | Aim for failures in 2–3 min, 10–38 earlier. | Adds up to 3 min on green runs. Keep native crates off Linux. |
| Now | Run full locked Clippy and tests in parallel on separate standard Macs with the CI profile. Cancel superseded PR runs. | App 8–15, crates 5–10 before the fast lane. | Cold dependency builds repeat. Six Macs can contend with deploys. Watch audio test timeouts. |
| Now | On other PRs, skip unrelated Rust workspaces. Count deletions and both sides of renames. Keep API contracts, skills, CLI docs, channel config and design tokens with their consumers. | Avoid 34–41 per skipped workspace at baseline. | Unknown inputs run both. Keep the full-history guard on every run. |
| Now | Show wait, runtime, median, P90 and cache use. Compare total time by event and Rust scope. Warn above the median by both 20% and 1 minute with 5–10 samples. | 0 directly | One advisory Ubuntu job. Exclude reruns and monitor queue noise. |
| Now | Support `merge_group` with full checks. Preserve `takeaway-api`, `rust-crates`, `mac-app` and `mac-checks`. | 0 directly | One full run per merge group if enabled. |
| Later | Require those four checks on staging and main with up-to-date branches or a [merge queue](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue). | 0–40 per avoided rebase run | Owner setting. Deployment also requires successful push CI for the exact revision. |
| Later | Use locked Cargo metadata from both revisions and both workspaces to expand reverse dependencies. Keep full coverage for manifest, graph, build input or feature uncertainty. | 0–10 on narrow PRs | Compare with full runs first. Most shared crates feed the app. |
| Later | Keep fixed seeds, native suites and push checks. Only move redundant slow copies to nightly after mandatory full merge checks cover the exact commit and direct pushes are blocked. | 0 now, potentially 20–35 per push | Delayed detection. Fresh billing seeds already run nightly. |
| Later | Run the static site's frozen install, build and link checks on Ubuntu for site and shared content changes once its source and build command are identified. | 0 here | No site workspace in this checkout. Missing shared inputs could hide breakage. |

## Cache policy

GitHub uses [one eviction pool](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching#usage-limits-and-eviction-policy) across prefixes. On Dec 20 the API reported 14.99 GB across three staging entries, newest 7.07 GB. Target **10 GB** with 8 GB for staging, 1 GB for production downloads and 1 GB headroom. CI writes **0 GB** now to protect about 35 minutes per staging cache hit.

Later, measure compressed sizes across two lockfile changes. Only pilot a cache if all retained generations plus headroom fit. Give any pilot a maximum of 0.5 GB from verified spare capacity. Save only on trusted staging pushes, restore read-only on PRs, and stop saves if the budget is exceeded. Never cache credentials, signing material, local config or the entire Cargo home.

| Layer and scope | When and key inputs | Warm minutes saved | Cost and risk |
| --- | --- | --- | --- |
| Cargo downloads | Later, `ci-src-v1` + OS, arch and both lock hashes. Only registry index, crate archives and git DBs. | 0.5–2 | Large GPUI git history can consume the pilot alone. |
| Rust toolchains | Now use runner tools and both rustup pins. Later consider `ci-tools-v1` + OS, arch and toolchain file hash. | 0–0.5 | Downloading a cached toolchain can be slower. |
| Compiled dependencies | Keep `staging-rust-v2-` release reuse and `production-rust-` downloads keyed by OS, both locks and toolchain pins. Later compare a trimmed `ci-deps-v1` with [sccache GHA](https://github.com/mozilla/sccache/blob/main/docs/GHA.md) separately. Scope by workspace, arch, compiler, SDK, profile, flags and lock. | 5–15 | Reject unbounded writes. Keep production builds clean and signing outside CI. |
| Xcode and Swift | Now use image Xcode and Metal. Later try SwiftPM download repositories under `ci-spm-v1` + arch, Xcode build, SDK and Package.swift / Package.resolved hashes. | 0–2 | Avoid DerivedData and patched Soniqo checkouts. |
| Node | Now run the guard with Node alone and use a frozen Worker install. Later consider a pnpm store under `ci-pnpm-v1` + OS, arch, Node, pnpm and lock hash. | 0.1–0.3 | Native modules vary by platform. Avoid caching node_modules. |

## Release gates

Staging deploys automatically after successful push CI on the current `staging` tip. Manual staging dispatch remains available. The completion trigger assumes `staging` stays the default branch. It rejects PRs, stale pushes and runs from other repositories. Production requires manual dispatch from `main`. Both workflows verify the latest push run and each required job for the exact checkout SHA before accessing a deployment environment. Only the release lead tags the published production version. Both channels serve versioned gzip and zstd archives under `releases/<version>/`. SHA-256 checks of both downloads precede publishing the feed.

The DMG budget is **53,865,000 bytes** (51.3 MB measured plus 5%). Lower the ceiling as release sizes shrink. CI measures a release build without signing credentials when either Rust workspace or the Swift capture helper is in scope. Both publishers check the final signed DMG again. This costs a parallel Mac build. No release credential is available to the PR build.

The repository guard checks tracked source including tests against 2,000 lines per file and 200 per function or callback. The original exceptions live in `.github/scripts/lengths.json`. CI also compares with the PR base, merge group base or previous push so reductions stick. New paths and renamed functions start at the standard limits. To check locally, install `.github/scripts/lengths-requirements.txt` in a Python 3.13 virtual environment, then run `python .github/scripts/lengths.py --base origin/staging`.
