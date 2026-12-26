# Contributing to Wyndlet

Wyndlet is a standalone Rust desktop. Work against the [current plan](docs/development-plan.md); historical plans are reference material.

## Workflow

1. Branch from current main and scope one change. Keep unrelated Potbot/Syn deployments untouched.
2. Use the exact toolchain and committed Cargo.lock. Review dependency changes explicitly.
3. Keep window policy in the GPU-independent core; rendering and platform dependencies belong in the viewer or future adapter crates.
4. Run the helper tests, focused core tests and workspace gates. Use a real GPU for graphical changes.
5. Open a PR with the tested commit, OS/toolchain, exact commands, actual outcomes, required visual evidence for UI changes, and limitations.

## Required visual evidence for UI changes

Every new UI feature or user-visible change **must be accompanied by at least one screenshot of the actual running implementation**. A short screen-recorded video demonstration is strongly preferred, especially for animation, transitions, gestures and interactive behaviour. Capture the new behaviour in context; include before/after screenshots when the difference is otherwise unclear. A video complements the screenshot rather than replacing the minimum requirement.

Attach the evidence to the pull request or link to retained CI artifacts. Identify the tested commit, OS and graphics backend; distinguish software-rendered CI from physical GPU acceptance. Mock-ups, generated illustrations, source code, and successful compilation are not substitutes for evidence of the running UI. Capture only intended test content; do not expose credentials or unrelated private applications.

If the feature cannot yet be run or captured, mark it as a **draft / visual evidence outstanding**. Do not describe the UI as accepted or ready to merge until the required screenshot is available. Report the reason a recording could not be provided when it would materially help explain the change.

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
