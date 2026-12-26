# Repository engineering practices

Portable lessons are adapted from [Potbot at 627a517](https://github.com/Synsphere/Potbot/tree/627a51746856c01d34f3eb5b0cd58357c313f101), particularly its [.gitattributes](https://github.com/Synsphere/Potbot/blob/627a51746856c01d34f3eb5b0cd58357c313f101/.gitattributes), [.gitignore](https://github.com/Synsphere/Potbot/blob/627a51746856c01d34f3eb5b0cd58357c313f101/.gitignore), [Windows test wrapper](https://github.com/Synsphere/Potbot/blob/627a51746856c01d34f3eb5b0cd58357c313f101/scripts/Invoke-Tests.ps1), [check runner](https://github.com/Synsphere/Potbot/blob/627a51746856c01d34f3eb5b0cd58357c313f101/scripts/check.py) and [CI](https://github.com/Synsphere/Potbot/blob/627a51746856c01d34f3eb5b0cd58357c313f101/.github/workflows/ci.yml).

| Lesson | Wyndlet adaptation |
| --- | --- |
| Windows/Linux line-ending divergence | LF in Git and checkout; CRLF only for BAT/CMD checkout; explicit binary attributes; EditorConfig |
| Generated files accidentally committed | Ignore targets, caches, logs, machine-local settings, scratch and generated evidence; keep Cargo.lock tracked |
| Redirected, stale or unwritable Windows temp directories | Unique run under LOCALAPPDATA/Wyndlet/test-tmp, write/read/rename/delete probe, child-only TEMP/TMP/TMPDIR, own-directory cleanup |
| Launch scripts depend on current directory or swallow errors | Self-relative quoted shell and PowerShell paths, explicit lockfile, checked exits; deliberate automatic prerequisite bootstrap only on normal launch; system installation needs the OS approval path |
| Ambiguous test selection | Explicit core/workspace/release scopes |
| CI and release reproducibility | Exact toolchain and engine pins, immutable action refs, read-only token, no retained checkout credentials, independent OS outcomes, bounded jobs |
| False acceptance claims | Source evidence separated from real GPU/input and release qualification |
| Repository maintainability | README, contributor guide, PR template, active roadmap and historical plans |

The check runner does not delete abandoned scratch trees, global TEMP, Cargo target or other worktrees. The owned directory is removed on normal exit or handled failure; forced host termination may leave an identified abandoned run requiring reconciliation. Cargo uses its own cache and locking. Python is development-only.

## Bootstrap debt

The initial bootstrap resolution was captured by the Ubuntu CI artifact documented in [M1 qualification](m1-qualification.md). The committed lockfile is now required by the check runner and CI; no bootstrap exception remains. Formatting is a separate mandatory gate: if the pinned formatter detects drift, CI retains an exact correction patch for review, while the platform build jobs continue independently. Strict release checks still require Clippy, tests and an optimised build. No lockfile regeneration, automatic formatting commit or release publication occurs in CI.

No workflow automatically mutates a branch or upgrades dependencies. No automatic release is configured. Review dependency changes and retain exact-head evidence.

## Product-specific fixes not copied

Potbot's uv/Python stack, PostgreSQL, WSL startup, firewall repair, sandbox and credential controls, Xpra host service, signing and root-service installation are not applicable to a standalone Rust static demo. Future adapters must use existing authority contracts rather than recreating them.

## Visual evidence for UI changes

The [contribution instructions](../CONTRIBUTING.md#required-visual-evidence-for-ui-changes) require at least one actual running screenshot for every new UI feature or user-visible change; a short screen recording is strongly preferred. Keep the evidence with the PR or link the relevant CI artifacts and identify the tested commit and graphics backend. A change without the required screenshot remains a draft; synthetic or illustrative images cannot qualify it. Physical GPU acceptance is a separate requirement where applicable.

## Before first release

Commit the reviewed Cargo.lock; normalise formatting; pass both source lanes and strict release checks; perform real-device [acceptance](acceptance.md); select the project license and distribution metadata with the owner; define platform packages, checksums and third-party notices. Publishing remains explicit.

### Main-branch evidence retention

Wyndlet CI does not interrupt an already-running main-branch workflow merely because another merge lands. GitHub may still replace a pending run with the latest head. Evidence remains scoped to the commit that produced it; a pass from an older commit is not qualification of a newer change. Other branch/PR runs may still cancel stale runs. Independent rendered smoke scenarios collect their own evidence, and the graphical step fails if any required scenario fails.
