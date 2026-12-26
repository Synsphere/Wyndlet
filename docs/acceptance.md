# Milestone 1 acceptance

Run source checks on Linux and Windows. Run the visual checklist on at least one real host with a supported GPU; ideally the intended Windows development workstation as well as Linux. A successful `cargo check` is not visual qualification.

## Source checks

- [ ] Repository helper tests and strict tracked-lockfile gate pass. See [repository practices](repository-practices.md).

- [ ] Review the retained CI-generated Cargo.lock and run `cargo test -p wyndlet-core --locked`. No automatic lockfile generation remains.
- [ ] `cargo check --workspace --locked` succeeds on Windows and Linux.
- [ ] `cargo test --workspace --locked` succeeds.
- [ ] Mandatory `cargo fmt --all -- --check` passes; review any retained CI correction patch.
- [ ] `cargo build --release --locked` succeeds. No Potbot installation needed.

## Real rendering checks

- [ ] Launch on Windows/Linux; four distinct windows and the separate dock appear with readable embedded content.
- [ ] Orbit the camera or right-drag a window: body has visible depth; chrome and contents stay attached.
- [ ] Drag the title bar, verify focus and movement. Click close/minimise/maximise without accidentally moving the body.
- [ ] Drag the lower-right resize handle horizontally and vertically; width and height change independently, the local top-left anchor stays fixed, controls and title retain their sizes, and content retains its aspect ratio.
- [ ] Shift-drag the handle to preserve the initial shell aspect ratio. Test while rotated, and at min/max size.
- [ ] Minimise, reopen via dock; close, reopen via dock. Each preserves prior normal placement.
- [ ] Maximise and restore; normal placement survives. Select another dock entry while maximised.
- [ ] Overlap two rotated windows; click the nearest face and confirm the far window is not selected through it.
- [ ] Close all four; dock remains usable. Restore using 1–4. R resets all transforms and visibility.
- [ ] Rapidly press, move and release a title or rotated surface without waiting for the next frame. Initial and final movement are retained; no delayed or stuck grab. Verify first press after restoring host focus with a stationary cursor.
- [ ] Alt-tab or leave the host window during a drag: grab is cleared. No mouse capture remains on focus loss.
- [ ] Resize native host window, test at 100% and 150% scaling; verify pointer hit location and document any clipping on small displays.
- [ ] Confirm the terminal, file list and monitor are labelled demo data and do not access host resources.

## Performance baseline to collect

Capture actual renderer FPS/frame time, resident memory and GPU VRAM on the target workstation at idle, during rotation, and while moving/resizing a window. M1 deliberately has no claim of event-driven rendering, zero-copy imports, or measured performance. Record the exact commit, toolchain, OS, GPU, driver and backend. Later use the same fixture to compare live Xpra updates.

## Automated software-rendered graphical smoke

Linux CI runs the optimised binary in a disposable Xvfb display with Mesa's CPU Vulkan driver. The harness sends ordinary X11 input events through the real viewer, observes the opt-in acceptance trace, and retains PNG screenshots, a result JSON and viewer log. It checks window movement, rotation, resizing, minimise/restore, maximise/restore, close/reopen, keyboard focus, the empty desktop/dock, and reset. This is actual rendering, not a synthetic screenshot generator; it is **not** physical GPU acceptance or a new application-window backend. Never run the automation against an active user desktop.

See [M1 qualification](m1-qualification.md) for commands, evidence and limitations. Keep the physical GPU/DPI/latency checklist above open until measured on an appropriate host.

## Current evidence

Initial source CI passed Linux compilation/tests and Windows compilation. These bootstrap builds preceded the committed dependency lock and do not establish exact-head graphical acceptance. The new locked builds and software-rendered smoke remain pending until run on the updated source. No physical-GPU capture or performance qualification has been obtained. See [M1 qualification](m1-qualification.md).

## M2.2 nine-slice regression checks

- [ ] Widen and shorten windows independently, then rotate: chrome corners retain their physical dimensions where the face can fit them, body patterns repeat without distortion, title borders stretch only on their designated axes.
- [ ] Verify thin sides and narrow title-bar edges fit opposing borders without overlap; focus colour and controls remain correct after resizing and restore.
- [ ] Record real resized desktop screenshots and driver/backend. See [nine-slice contract](nine-slicing.md). The original app content remains aspect-correct, never nine-sliced.

## M2.3 physical controls and transitions

- [ ] Hold the left button over a title control and watch the cap and glyph depress together. Release outside its bounds and verify the original window mode remains unchanged. Repress and release inside to activate once. Alt-tab while held, then release; the control must not activate.
- [ ] Minimise/close and restore via dock, maximise and restore. Check eased intermediate geometry, normal pose retention, and no input click-through on moving shells. Verify a keyboard reversal mid-transition and an immediate reset.
- [ ] Confirm the software-rendered smoke reports real button depression and observed transitions before settled screenshots. Run on real hardware separately. See [M2 motion](m2-motion.md).

## M2.4 theme evidence (draft)

- [ ] `--check-theme` validates both checked-in manifests without a display on Linux and Windows.
- [ ] Render the default and Aurora themes on the same locked build; verify actual screenshot pixel differences and readable application regions.
- [ ] Resize an Aurora window, verify nine-slice corners and title geometry remain intact, and review the before/after screenshots.
- [ ] Run Quiet, verify immediate transitions and no physical hover/press movement. Colour feedback and click ownership remain active.
- [ ] Capture at least one actual screenshot; review the optional FFmpeg recording in the isolated smoke artifact or record a real host demonstration. Record OS, backend and tested commit. Physical GPU qualification remains separate.

## M2.5 studio lighting evidence (draft)

- [ ] Validate Studio headlessly and run it with the same locked binary on Windows/Linux.
- [ ] Review actual shadows-on, shadows-off, shadows-restored and rotated-window captures. F8 must leave logical window modes, normal poses and projected hit points unchanged.
- [ ] Verify a visible shadow change and compare the centre of every unlit app texture: shadow settings must not recolour the app pixels.
- [ ] Check specular/clearcoat highlights and the static environment probe on rotated shells; verify no shadow acne, severe aliasing, chrome obscuring content, or excessive contrast loss.
- [ ] Retain screenshots and preferably video with actual build identity, GPU/driver and backend. Measure shadow on/off frame time and GPU memory on physical hardware before selecting a default quality level. See [M2.5 lighting](m2-lighting.md).

## Pointer latency regression

- [ ] Review `01b-rapid-drag.png`, `01c-rapid-rotation.png`, the optional recording and the `pointerBursts` entries in the software-rendered smoke result.
- [ ] On a real GPU, compare the first visible movement and tracking lag before/after the change, with the same theme, camera, display refresh, graphics backend and driver. Report frame time and observed latency rather than treating the CPU-side trace timestamp as input-to-photon latency. See [pointer responsiveness](pointer-responsiveness.md).

## M2.6 camera projection evidence (draft)

- [ ] Press F7 from perspective: camera eases towards the face-on orthographic view. Check real depth and separate window meshes remain present; the endpoint is a native parallel-ray projection, not a flattened screenshot.
- [ ] Switch back and forth at different orbits and zoom levels. Each mode restores its own orbit and shares zoom; window poses, modes and focus are unchanged. Reverse a transition partway, check continuity. Quiet switches without motion.
- [ ] Move, rotate, resize and operate physical window controls in orthographic mode. Hold a title drag and press F7/orbit keys; the captured window remains attached to the pointer and the camera stays frozen. Resume any paused transition only after release. Check host resize/DPI changes and focus loss separately.
- [ ] Review the camera Studio lane screenshots and recording (`camera-studio/`). Verify the actual projection type, intermediate camera states, rendered differences, shadows and readable application content; check that no excessive clipping, shadow jumps or final projection pop impair usability.
- [ ] Measure frame timing and first-motion responsiveness on a real GPU. The finite dolly approximation is not a mathematically continuous morph for all depths; see [M2.6 camera modes](m2-camera.md). A source test or CPU software capture is not hardware qualification.

## M2.7 spatial alignment and docking

- [ ] Free title drag remains unsnapped and responsive; Shift during drag aligns nearby edges/centres, including resized and rotated shell footprints. Release Shift while still dragging to resume the raw pose; hold Shift until mouse-up to commit the snapped position. No guide persists after release, cancellation, reset or focus loss.
- [ ] Ctrl+arrows place the focused settled normal window in the corresponding desk-plane half, respect dimension constraints and leave other windows and camera orbit unchanged. Verify repeat-slot toggle, Ctrl+Home, minimise/restore, maximise/restore, and direct manipulation after docking.
- [ ] Confirm guides are visible in actual rendered captures, do not intercept input or cast shadows, and are comprehensible with both camera projections. Inspect the required spatial preview screenshot sequence and preferred MP4. The initial automated fixture uses a straight-on orthographic projection; perspective readability requires additional review.
- [ ] See [M2.7 spatial design and evidence](m2-spatial.md). A source test or a guide trace alone does not satisfy the UI evidence requirement.

## M2.8 spatial groups and arrangements (draft)

- [ ] Ctrl-click two distinct normal windows without moving them. Verify amber selection outlines and matching group badges after Ctrl+G. Clear selection with Escape and recall the group by clicking a member's title. Ctrl+Shift+G dissolves touched groups without moving windows.
- [ ] Drag either selected title with a rapid press/move/release. Every captured member receives the same bounded XY translation; rotation, dimensions and modes are preserved. Move against the desk position limit, reverse direction, release outside and lose host focus. No orphaned grab or accumulated relative error. Individual rotation/resize and mode controls remain individual.
- [ ] Hidden or maximised windows are excluded from selection/arrangement; links survive visibility changes. Arrange a selected pair, then all normal windows. Tiling fits the desk rectangle without mutual overlap; cascade uses deterministic depth order and offsets. Other windows are not repositioned. Reset clears groups and selection.
- [ ] Run the isolated X11 `--group-preview` lane and inspect actual PNGs and MP4, including selection outline/badge readability, rigid movement, tiling, cascade and reset. Record the exact commit, adapter/backend and binary digest; qualify physical GPU usability and latency separately. See [M2.8 design](m2-groups.md).

## M2.9 persistent layouts (draft)

- [ ] Move, resize and rotate windows, change stacking, link groups, dock a window, minimise/close others, switch camera and adjust orbit/zoom. Wait for a settled save; inspect the versioned JSON and relaunch. Verify the complete logical layout, both camera orbit memories, dock restoration pose and visible geometry. Selection and pointer grabs must not survive.
- [ ] Repeat with `--no-layout`, a named layout, a corrupted/newer-version file, unwritable storage and two participating instances using the same file. Invalid originals remain untouched; launch with defaults and an actionable diagnostic. R persists a reset only when enabled. Verify normal shutdown and interruption during save; no partial destination file is accepted.
- [ ] Inspect the isolated `--layout-preview` lane before/after restart PNGs, two MP4 recordings, layout JSON and exact binary/source evidence. Test on Windows and Linux with native GPU and confirm no added drag latency. See [M2.9 layouts](m2-layouts.md).

## M2.10 keyboard and non-spatial access (draft)

- [ ] Open F1 keyboard desk using only the keyboard. Traverse application targets and command pages in both directions; verify visible focus, readable labels and disabled commands. Use Enter/Space to move, resize, rotate, minimise, restore, dock/undock and link or arrange windows. Escape returns to the desktop without changing the target window state.
- [ ] Outside the desk, verify Tab/Shift+Tab skip hidden windows and wrap, and Alt+arrows move, Alt+Shift+arrows resize, Alt+Ctrl+arrows rotate and Alt+Home faces the window forward. No keyboard shortcut may steal an active pointer capture or orbit the camera during a window manipulation. Check OS shortcut conflicts.
- [ ] With the desk open, mouse and keyboard input must not operate underlying chrome. Check mouse press/release outside controls, losing focus, and stale or disabled accessibility actions. Opening or closing the desk does not affect the saved layout.
- [ ] Run the isolated X11 `--keyboard-preview` lane. Inspect actual screenshots and MP4, including focus indicators, readable text and the real window changes. The trace is not a screen-reader test. Qualify native AccessKit with a Windows screen reader and Linux AT-SPI, keyboard-only operation at different DPI, small viewports and high-contrast settings on physical devices. See [M2.10 accessibility](m2-accessibility.md).

## M3.1 — Independent native application acceptance

See [native application protocol and qualification](m3-native-apps.md). Retain the display-free two-PID protocol smoke output on Windows/Linux and the separate `native-apps` graphical lane's PNG/MP4, including pupil following, flags/reveal, minimisation retaining PID and game state, rotation, close/reopen and child crash isolation. Capture actual rendered Wyndlet output, not source-app mockups; record exact commit, driver/backend and hardware. Physical-GPU acceptance is separate.

## M3.2 — Surface negotiation and damage

Use the [native app protocol](m3-native-apps.md) display-free process smoke to verify both negotiated raster sizes, independent reconstruction of changed rectangles, unchanged acknowledgements, sequence and bounds validation, and application state surviving a density change. The native desktop smoke also captures actual maximise/restore at both densities and checks the same child PID and board appearance. Record byte counts separately from GPU-upload cost.

The merged accessibility/native-app source at `b84997a` failed locked resolution before compilation. Do not remove `--locked` from builds. To repair a deliberately changed workspace graph, run `cargo metadata --format-version 1` with the pinned toolchain using the existing lockfile, inspect `git diff -- Cargo.lock`, then run `cargo metadata --format-version 1 --locked` and the normal locked checks. The dedicated CI lockfile job retains a Cargo-generated correction for review without committing it or claiming build success.

## M3.3 — Child-announced multiple surfaces

- [ ] Run the display-free process verifier on Windows and Linux. Verify that Minesweeper opens a second surface in the same child, negotiates independent raster sizes, maintains independent baselines, retires its ID on close and allocates a fresh ID on reopen. Reject cross-surface responses and reused or unconfigured IDs. At M3.3 Xeyes did not announce auxiliary surfaces; M3.5 explicitly exercises its About windows.
- [ ] In `--native-preview`, click Help, capture the separate visible shell and move it independently; close/reopen it and compare the original game PID and board. Close the primary while Help is open and verify both surfaces retire while Xeyes remains alive. Save/restart with Help open: transient child-owned surfaces must not be restored from disk.
- [ ] Retain actual PNGs and MP4, the exact commit and renderer backend. This is a source candidate until those gates pass. See [multiplexed native surfaces](m3-multiple-surfaces.md).

### M3.4 native input

Run the native preview with recording enabled. Capture focused Minesweeper with F6; check that arrows and wheel move the selected cell, F flags it, Space reveals, and R does not reset the desktop. Verify camera state remains unchanged. Escape returns to the desktop; a pointer click or focus loss must also revoke capture. Verify child PID stays fixed and no stale input reaches a reopened surface. Record the actual capture, flag, wheel, reveal and release screenshots. See [native input](m3-native-input.md).

### M3.5 shared auxiliary shell pool

- [ ] Open four auxiliary shells across both independent native owners, check unique shell indices and correct owner/PID bindings. Deny an excess request without process failure; close a shell and reassign it to the other owner, verifying fresh input identity and texture baseline.
- [ ] Minimise and restore a live auxiliary; close the primary with several auxiliaries still live, including minimised ones. Verify its peer and that peer’s auxiliary surfaces survive. Crash either owner in the isolated test; verify all its shells retire. Retain real screenshots and MP4 and compare before/after with actual binary and commit identifiers.
- [ ] Migrate layout profiles 1–3, with no live child surfaces restored. Check the active-only auxiliary dock/keyboard targets, bounded depth and over-capacity tile rejection. See [M3.5](m3-dynamic-shells.md).

### M3.6 application metadata and hierarchy

- [ ] Confirm both native processes declare validated titles/icons and the correct per-window limits in WYM5 Configure replies. Verify mouse and keyboard resize, aspect lock, incompatible docking/arrangement rejection and maximised restore.
- [ ] Open nested Xeyes About windows, close the intermediate parent, and confirm descendants retire leaf first without stopping either app. Retain real PNGs and MP4 from the native preview as specified in [M3.6](m3-window-metadata.md).

### M3.7 asynchronous native events

- [ ] Run the display-free process test and verify that Xeyes emits multiple asynchronous updates while the input pipe stays open with no commands, changes density without corrupting the baseline, and announces a delayed About on its own event sequence. Verify orderly EOF.
- [ ] In the real native preview, toggle autonomous motion, keep the pointer stationary, and confirm that the event counter advances while the command acknowledgement counter is unchanged. Capture both animation phases and the timer-created About with the same PID. Close that window independently. Retain the PNGs, video, trace, exact commit and renderer backend. See [M3.7](m3-async-events.md).

### M3.8 surface refresh and recovery

- [ ] Run the lightweight native-protocol job and display-free smoke; verify Resync returns the exact last published raster at both densities, including interleaved timed events and auxiliary surfaces, without invoking app input or changing metadata.
- [ ] Exercise a missing local pixel baseline and confirm subsequent deltas are suppressed until a full frame arrives. Malformed or out-of-order IPC must still terminate that connection.
- [ ] Use F10 on focused Minesweeper with a changed board; verify the same PID/epoch, geometry and game pixels. In the isolated native preview, crash Xeyes, focus its failed shell and use Shift+F10. Verify a fresh PID and epoch without moving the primary window or restarting Minesweeper. Retain actual PNGs, recording, trace, commit and backend. See [M3.8](m3-recovery.md).

### M3.9 decoded surface boundary

- [ ] Run the shared lifecycle and raster tests with distinct backend/source/epoch/incarnation keys, parent retirement, arbitrary bounded extents, malformed damage and missing revisions.
- [ ] Run the viewer texture ingress tests for an arbitrary non-native size and full refresh after a revision gap.
- [ ] Rerun the real native preview and confirm that autonomous animation and F10 full refresh advance installed pixel revisions without PID changes or game reset. Preserve actual screenshots, MP4 and trace. See [M3.9](m3-surface-interface.md).

## M3.10 spatial Cog evidence

See [M3.10 spatial Cogs](m3-spatial-cogs.md) for the independent wire/process test, synthetic directory fixture and real X11 screenshot/recording lane. Treat implementation, CI rendering and hardware acceptance as distinct; no live Syn registration or Xpra qualification is claimed.

## M3.11 spatial scene hierarchy

The same directory-preview lane now clicks TILT, selects a different card in the transformed group, and returns to FLAT. Retain the before/after screenshots and recording; the trace records the app-reported group poses, while actual pointer activation and changed rendered pixels exercise their composition. See [hierarchy contract](m3-spatial-hierarchy.md). Native process and graphics evidence remain separate.

## M3.12 retained scenes and motion

- [ ] Run the [retained spatial scene checks](m3-spatial-retention.md) on the exact commit. Inspect the actual directory-preview screenshots and recording of TILT/FLAT and selected-card motion. Trace counters must show retained geometry and previews, completed multi-frame transitions, and no bounds fallback in the fixture. Test a zero-motion theme and physical GPU interaction separately.
