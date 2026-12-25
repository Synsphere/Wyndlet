# Milestone 1 acceptance

Run source checks on Linux and Windows. Run the visual checklist on at least one real host with a supported GPU; ideally the intended Windows development workstation as well as Linux. A successful `cargo check` is not visual qualification.

## Source checks

- [ ] Repository helper tests and strict tracked-lockfile gate pass. See [repository practices](repository-practices.md).

- [ ] Resolve and commit Cargo.lock, then run `cargo test -p wyndlet-core --locked`.
- [ ] `cargo check --workspace --locked` succeeds on Windows and Linux.
- [ ] `cargo test --workspace --locked` succeeds.
- [ ] Review `cargo fmt --all -- --check`; apply formatting before tagging the initial release.
- [ ] `cargo build --release --locked` succeeds. No Potbot installation needed.

## Real rendering checks

- [ ] Launch on Windows/Linux; four distinct windows and the separate dock appear with readable embedded content.
- [ ] Orbit the camera or right-drag a window: body has visible depth; chrome and contents stay attached.
- [ ] Drag the title bar, verify focus and movement. Click close/minimise/maximise without accidentally moving the body.
- [ ] Drag the lower-right resize handle; the body, controls, lettering and content resize together without distortion.
- [ ] Minimise, reopen via dock; close, reopen via dock. Each preserves prior normal placement.
- [ ] Maximise and restore; normal placement survives. Select another dock entry while maximised.
- [ ] Overlap two rotated windows; click the nearest face and confirm the far window is not selected through it.
- [ ] Close all four; dock remains usable. Restore using 1–4. R resets all transforms and visibility.
- [ ] Alt-tab during a drag: grab is cleared. No mouse capture remains on focus loss.
- [ ] Resize native host window, test at 100% and 150% scaling; verify pointer hit location and document any clipping on small displays.
- [ ] Confirm the terminal, file list and monitor are labelled demo data and do not access host resources.

## Performance baseline to collect

Capture actual renderer FPS/frame time, resident memory and GPU VRAM on the target workstation at idle, during rotation, and while moving/resizing a window. M1 deliberately has no claim of event-driven rendering, zero-copy imports, or measured performance. Record the exact commit, toolchain, OS, GPU, driver and backend. Later use the same fixture to compare live Xpra updates.

## Current evidence

The generated PNGs and repository package can be checked without compiling. The original authoring environment did not contain Rust/Cargo and could not reach the Rust distribution server or crates.io. No local compile, CI run, GPU screenshot, or live acceptance was performed. The checklist remains open. Do not represent the application as running until a real build and launch succeeds.
