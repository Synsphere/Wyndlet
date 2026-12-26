# M3.6 — Application-owned window metadata and hierarchy

Source candidate targeting main `8fe8c22`. The compositor continues to launch only the reviewed sibling executables; Xeyes and Minesweeper are independent native processes. This increment does not add an external process admission API, Xpra or a new graphics dependency.

## Behaviour

- Every configured native surface supplies a title, an optional 8×8 monochrome icon, and minimum/maximum normal shell width and height. Both title bar and dock label render the icon and title as real extruded meshes; the keyboard desk uses the same title for its visual and accessibility labels. App identity, shell index and routing keys do not depend on the name. The icon does not intercept input. A label mesh is rebuilt only when the binding metadata changes; no per-frame mesh allocation is introduced.
- Xeyes and Minesweeper declare their own titles and icons. Their primary normal windows use the existing desktop limits. Their About/Help windows request 90–135% width and 80–130% height. Mouse and keyboard resize clamp to these limits, including Shift aspect lock. Incompatible dock/arrangement commands do not change the model; the keyboard desk disables them. Maximised presentation deliberately remains independent of normal limits. Neither the two raster density tiers nor logical input coordinates change.
- An announced auxiliary is a **nonmodal** child of the surface whose input request created it. Right-click an Xeyes About surface to open a nested About. Child surfaces have independent placement and visibility using the existing shared shell pool. Closing a parent closes its descendant branch, with leaf-first retirement on the connection. Closing a leaf leaves siblings and parent alive. Minimising a parent does not minimise its children. Closing/crashing the whole process removes all its owned surfaces; the other app keeps running. This is a lifetime hierarchy, not a modal menu/popup placement or always-on-top policy.
- Metadata is scoped to one connection and surface lifetime, not persisted; old titles/icons cannot determine routing for a reused shell. Layout format remains 4. Existing stable layouts are retained; transient shells are still removed before persistence. If a new size contract contradicts a restored dock slot, the slot is released and the normal pose is clamped.

## WYM5 envelope (historical; superseded by [WYM6/WYE6](m3-async-events.md))

Rebuild the viewer and both app executables together. Requests retain the 12-byte little-endian envelope (`WYM5`, u32 target surface, u32 zero) and existing WYAP/3 input. Replies retain `WYM5`, u32 target, u32 newly announced surface (zero if none), followed by:

| Field | Encoding |
| --- | --- |
| Metadata title length | u8, zero for absent, otherwise 1–20 bytes |
| Title | exactly that many ASCII bytes (letters, digits, spaces, hyphens; no leading/trailing whitespace) |
| Icon | eight u8 rows, MSB left; all zeros for no icon |
| Limits | four u8 percentages: min width, max width, min height, max height |
| Pixel update | unchanged WYAP/3 frame and bounded payload |

Only Configure replies carry metadata; every later Configure must repeat the same metadata exactly. Non-Configure replies have a single zero byte. A malformed, missing, unsolicited or changed metadata record fails the connection before its baseline/book is advanced. Metadata payload is bounded before allocation (33 bytes including length). Width must satisfy 75 ≤ min ≤ max ≤ 155, height 55 ≤ min ≤ max ≤ 155. Child IDs increase monotonically, and parent IDs are derived from the validated request that opened them, not an arbitrary client reference. Both ends reject parent retirement before descendants; cross-owner and retired IDs remain invalid. This allows the existing four-slot allocator and private request/response worker to stay bounded.

## Qualification

- Run the independent Python decoder fixtures and locked Rust workspace tests. Metadata truncation, illegal titles/limits, changes after initial Configure, nested close ordering, size policy/transaction rejection and icon geometry are covered by regression tests.
- Run `python -B scripts/native_apps_smoke.py --bin-dir target/release` with the real child binaries. It checks their metadata, nested creation and leaf retirement in addition to existing damage and PID checks.
- Run the isolated X11 `--native-preview --record` lane. Verify app title/icon, clamp the About width to 135%, right-click it to open nested About, then close the parent while the child is live. Check both app PIDs survive and the branch retires. Retain actual `04c-native-auxiliary-open.png`, `04i-native-title-icon-size-limit.png`, `04j-native-nested-about.png`, `04k-native-nested-branch-retired.png` and recorded MP4 with tested commit/backend. Do not accept a conceptual diagram as evidence.
- This increment is a draft until Rust compilation, real process execution and rendered evidence pass. Unicode chrome, dynamic title changes, arbitrary-size icons, modal positioning, asynchronous events, reconnect/resync, elastic ECS allocation and GPU partial uploads are not implemented here.
