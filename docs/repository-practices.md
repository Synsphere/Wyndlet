# Repository engineering practices

Portable lessons are adapted from [Potbot at 627a517](https://github.com/Synsphere/Potbot/tree/627a51746856c01d34f3eb5b0cd58357c313f101), particularly its [.gitattributes](https://github.com/Synsphere/Potbot/blob/627a51746856c01d34f3eb5b0cd58357c313f101/.gitattributes), [.gitignore](https://github.com/Synsphere/Potbot/blob/627a51746856c01d34f3eb5b0cd58357c313f101/.gitignore), [Windows test wrapper](https://github.com/Synsphere/Potbot/blob/627a51746856c01d34f3eb5b0cd58357c313f101/scripts/Invoke-Tests.ps1), [check runner](https://github.com/Synsphere/Potbot/blob/627a51746856c01d34f3eb5b0cd58357c313f101/scripts/check.py) and [CI](https://github.com/Synsphere/Potbot/blob/627a51746856c01d34f3eb5b0cd58357c313f101/.github/workflows/ci.yml).

| Lesson | Wyndlet adaptation |
| --- | --- |
| Windows/Linux line-ending divergence | LF in Git and checkout; CRLF only for BAT/CMD checkout; explicit binary attributes; EditorConfig |
| Generated files accidentally committed | Ignore targets, caches, logs, machine-local settings, scratch and generated evidence; keep Cargo.lock tracked |
| Redirected, stale or unwritable Windows temp directories | Unique run under LOCALAPPDATA/Wyndlet/test-tmp, write/read/rename/delete probe, child-only TEMP/TMP/TMPDIR, own-directory cleanup |
| Launch scripts depend on current directory or swallow errors | Self-relative quoted shell and PowerShell paths, explicit lockfile, checked exits; no implicit installs or UAC |
| Ambiguous test selection | Explicit core/workspace/release scopes |
| CI and release reproducibility | Exact toolchain and engine pins, immutable action refs, read-only token, no retained checkout credentials, independent OS outcomes, bounded jobs |
| False acceptance claims | Source evidence separated from real GPU/input and release qualification |
| Repository maintainability | README, contributor guide, PR template, active roadmap and historical plans |

The check runner does not delete abandoned scratch trees, global TEMP, Cargo target or other worktrees. The owned directory is removed on normal exit or handled failure; forced host termination may leave an identified abandoned run requiring reconciliation. Cargo uses its own cache and locking. Python is development-only.

## Bootstrap debt

The initial published source lacks Cargo.lock and is not rustfmt-normalised. CI may generate a candidate lockfile while absent and upload the Ubuntu result for review. Windows and Linux can resolve different versions in bootstrap mode; neither is release evidence. The repository-policy job intentionally fails until a nonempty lockfile is committed. Once tracked, use --locked on both platforms. Normal run scripts never generate a lockfile automatically. Initial formatting is advisory in CI until the baseline is normalised; strict release checks already require formatting and Clippy. Remove the bootstrap exception and make formatting mandatory after baseline qualification.

No workflow automatically mutates a branch or upgrades dependencies. No automatic release is configured. Review dependency changes and retain exact-head evidence.

## Product-specific fixes not copied

Potbot's uv/Python stack, PostgreSQL, WSL startup, firewall repair, sandbox and credential controls, Xpra host service, signing and root-service installation are not applicable to a standalone Rust static demo. Future adapters must use existing authority contracts rather than recreating them.

## Before first release

Commit the reviewed Cargo.lock; normalise formatting; pass both source lanes and strict release checks; perform real-device [acceptance](acceptance.md); select the project license and distribution metadata with the owner; define platform packages, checksums and third-party notices. Publishing remains explicit.
