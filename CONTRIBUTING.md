# Contributing to Wyndlet

Wyndlet is a standalone Rust desktop. Work against the [current plan](docs/development-plan.md); historical plans are reference material.

## Workflow

1. Branch from current main and scope one change. Keep unrelated Potbot/Syn deployments untouched.
2. Use the exact toolchain and committed Cargo.lock. Review dependency changes explicitly.
3. Keep window policy in the GPU-independent core; rendering and platform dependencies belong in the viewer or future adapter crates.
4. Run the helper tests, focused core tests and workspace gates. Use a real GPU for graphical changes.
5. Open a PR with the tested commit, OS/toolchain, exact commands, actual outcomes, screenshots or measurements when relevant, and limitations.

## Commands

- `python -B -m unittest discover -s scripts -p test_check.py` — helper tests.
- `python -B scripts/check.py --scope core` — focused core tests.
- `python -B scripts/check.py --scope workspace` — tests and all-target compile.
- `cargo fmt --all` — explicit source formatting.
- `cargo fmt --all -- --check` — formatting validation.
- `python -B scripts/check.py --scope release` — strict format, tests, Clippy and release build.

PowerShell: `.\scripts\check.ps1 -Scope core`.

Use [acceptance.md](docs/acceptance.md) for visual qualification. A mock frame, generated image, cargo check or incomplete CI run does not prove graphical acceptance. Keep generated logs and screenshots out of source unless intentionally reviewed documentation assets.

## Hygiene and boundaries

Use LF for Rust, PowerShell, shell, docs, config and lockfiles; only BAT/CMD uses CRLF on checkout. Binary assets stay byte-exact. Do not broadly clean shared TEMP, Cargo caches or other worktrees. See [repository practices](docs/repository-practices.md).

No auto-publishing, elevation, backend installation, private socket access or production Potbot changes are part of ordinary Wyndlet tests. Record unavailable checks and leave gates open. Project license and crate publication policy remain owner decisions; do not import GPL code or assets with uncertain rights on the basis of repository visibility alone.
