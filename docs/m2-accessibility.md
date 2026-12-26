# M2.10 — Keyboard desk and accessibility (source candidate)

The 3D window geometry remains authoritative. Non-spatial controls are an additional way to manipulate the same bounded `Desktop`, not a second window model or a substitute screenshot. This increment completes the planned initial accessibility *source implementation*, not M2 acceptance.

## Input contract

Outside the command desk:

| Key | Command |
| --- | --- |
| Tab / Shift+Tab | Traverse visible app focus in stable order, forward/backward |
| Alt+arrows | Move the focused window or its recalled/selected linked set in bounded XY steps |
| Alt+Shift+arrows | Independent width/height changes, preserving the existing resize anchor and bounds |
| Alt+Ctrl+arrows | Adjust yaw/pitch in bounded angular steps |
| Alt+Home | Set yaw and pitch to zero |
| F1 | Open keyboard desk, initially targeting the focused app |

Existing lifecycle, camera, group and docking shortcuts remain available. Geometry commands use discrete key presses. No OS-wide shortcut registration or remapping is attempted; an OS may intercept Alt combinations. F1 gives an alternative for those operations. A scene pointer capture is not stolen by a new keyboard command.

Inside the keyboard desk, Tab / right / down navigate forward, Shift+Tab / left / up navigate backward. Enter or Space activates the highlighted command. Escape or F1 returns to the scene. A mouse click may also activate a command on release over its armed control. Selecting an application changes the command target; Show / focus explicitly restores and focuses the target. Window, Geometry and Groups pages expose lifecycle, docking, move/resize/rotate/level and selection/arrangement commands. Disabled controls are skipped in keyboard traversal and reject activation. The desk stays open after a command so it can be used repeatedly without spatial targeting. Geometry changes are immediately applied through existing model limits; lifecycle transitions still use the selected theme's motion settings. Camera input and underlying scene picking are blocked while the desk is open and during its closing frame.

## UI and native semantics

- Bevy UI overlays the existing camera's rendered scene with a high-contrast panel, using actual text and layout rather than an embedded texture. The ordinary window title and a small F1 launcher advertise the alternate input path. The active page, target app, selection and window mode are indicated in text, not colour alone. A gold border identifies keyboard focus.
- The existing dependency graph already includes Bevy UI and AccessKit 0.24.1; the viewer opts in to the UI/render/input-focus features and uses that exact AccessKit version for explicit semantic nodes. No new third-party application service, Xpra or Potbot connection is required. The lockfile change adds the existing package to the viewer's direct dependencies and must be checked with Cargo in CI.
- The panel has a modal dialog node, labelled control groups, current status and real button nodes. Names include command targets and current modes. Hidden pages are hidden in the accessibility tree, and disabled commands expose disabled state. Bevy `InputFocus` is synchronised with keyboard focus and accessible focus requests. The OS accessibility Click and Focus request handler checks the current entity, root tree, visibility and enabled state before dispatching the same model command as keyboard input. No arbitrary backend action or OS input injection is exposed.
- The desk and current command cursor are transient; only the existing desktop layout changes may persist. The hidden panel does not regenerate text/semantic state on ordinary scene drags. No new image or mesh is allocated by a geometry command outside the existing renderer's resizing path.

## Evidence and open gates

`--keyboard-preview` uses real X11 key events, captures the running desktop and open panel, traverses real focus, manipulates a window, minimises/restores/docks it, returns to the scene and tests direct keyboard movement and reverse focus. The artifact contains PNGs, a requested MP4 and a trace identifying the tested source/binary/backend. The source includes tests for reversed traversal, semantic labels and actions, hidden/disabled activation guards, geometry bounds, restore preservation and modal input consumption.

These tests must execute on the pinned toolchain, and the required screenshot must be inspected before the UI change is considered accepted. The current development container has no Rust compiler or graphical Wyndlet session. Do not treat the source, trace or a generated mock-up as rendered evidence. The existing physical-GPU acceptance, user latency checks and prior UI evidence backlog remain open.

This is not a claim of WCAG conformance or verified screen-reader usability. Test native Windows UI Automation (e.g. Narrator/NVDA) and Linux AT-SPI (e.g. Orca), keyboard-only interaction, focus restoration and high-DPI / narrow-window layouts. The initial screenshot fixture uses 1440×900; the compact panel is not yet qualified on very small host windows. Built-in application content is still static imagery, so it has no application-level text editing, semantic content tree or screen-reader navigation. That belongs to M3's real built-in application model and subsequent backend accessibility work.
