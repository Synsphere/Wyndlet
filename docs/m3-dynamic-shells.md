# M3.5 — Shared dynamic native shell allocation

**Source candidate.** No native application logic runs in the compositor. Xeyes and Minesweeper remain separately supervised executables. Each connection may announce several auxiliary windows, rather than being assigned a hard-coded Minesweeper Help shell.

## User-visible behaviour

- Click Help in Minesweeper more than once to open independent Help surfaces. Right-click the Xeyes content to open an About window. The content labels identify the connection-local surface ID. These applications can each retain their primary surface and up to four auxiliaries.
- The desktop admits at most four auxiliaries total across all owners, using generic `Surface 1` through `Surface 4` shells. Active auxiliaries have their own second-row dock buttons, with the original six launcher buttons centred above them. The keyboard desk lists only allocated auxiliaries. Normal move, rotate, resize, docking, maximise, minimise, selection and group commands are available. A closed slot is not launchable from the dock or keyboard desk.
- Closing one auxiliary does not close its siblings or primary. Minimising keeps the live connection and its state. Closing or losing the primary retires every shell belonging to that process, not windows belonging to another process.
- Tiling more than six minimum-size windows is deliberately a no-op (disabled in the command desk); cascading and group translation remain available. Depth is bounded even with ten visible shells.

## Allocator and ownership

The current implementation preallocates a small pool of reusable 3D geometry/texture shells. The **binding** is dynamic, not the number of ECS entities: there is no owner-specific slot. A connection is identified by owner executable identity and supervisor epoch, and each surface by its non-reused wire ID. The desktop slot index is never sent as a wire ID. An auxiliary binding is exclusive until CloseSurface is acknowledged or its entire connection has been revoked. The shell must also be visually closed and no desktop grab or modal desk interaction may be active before it is reused. An otherwise-valid announcement when no slot is available is retired using CloseSurface, not treated as a malformed message or process crash. The denied count is exposed in the opt-in acceptance trace. Pointer and application-key capture include owner, epoch and surface ID; reuse cannot deliver stale application input to a different owner. Queues are bounded and the worker round-robins eligible live surfaces; closes have priority. The fixed allowlist of sibling binaries is unchanged, not a security sandbox or external process admission API.

The `nativeAuxiliaries` trace lists `[shell_index, owner_index, wire_id, pid, sequence, metrics]`; `nativeDenied` reports per-owner denied announcement counts. Native surface content uses the existing independent raster density and damage baseline. At M3.5 the shell chrome used generic titles; [M3.6](m3-window-metadata.md) introduces app-owned metadata and a nonmodal lifetime hierarchy. Popup placement, a fully elastic entity allocator, external admission, asynchronous updates and GPU subregion uploads remain later increments.

## Wire and layout compatibility

Rebuild all three executables together: the envelope magic is now `WYM4`, the same 12-byte layout as WYM3 (`surface_id`, `opened_surface_id`), with WYAP/3 command/frame payloads. Both the producer and supervisor enforce four auxiliary surfaces per connection, increasing nonzero IDs, valid sequences, per-surface configuration and bounded payloads. A configured surface can announce another in response to a user click, pressed key or committed text. At the producer's limit a request leaves the existing surfaces unchanged. The viewer may retire a new ID before configuring it when the shared pool is full. Retired IDs never revive on the same connection.

Layout profiles 1–3 migrate to profile 4. The legacy `minesweeper-help` entry is mapped only during migration to the first generic slot; all durable auxiliary records must be closed, undocked and ungrouped. Persistence removes all child-owned shells before writing. Stable window positions, modes, groups of remaining stable windows, order, and camera settings survive. No stale auxiliary wire ID is persisted.

## Qualification

Run `python -B -m unittest discover -s scripts -p 'test_*.py'` for helper/decoder fixtures, then the normal locked Rust checks and `python -B scripts/native_apps_smoke.py --bin-dir target/release` on Windows and Linux. The latter drives both actual child binaries and includes Xeyes opening four simultaneous auxiliary surfaces, refusing a fifth, closing one and opening a fresh ID, while checking independent frame baselines. Rust tests cover nested announcements, capacity, core slot retirement, stale captures across owner/epoch/ID and pool exclusivity.

The existing `--native-preview` real-X11 lane now captures the shared pool at capacity, denial without crashing either child, and reassigning a released Xeyes shell to Minesweeper. It verifies owner PIDs and closes individual windows. Retain actual screenshots `04f-native-shared-pool.png`, `04g-native-cross-owner-reuse.png`, `04h-native-pool-released.png` and the MP4; retain failed logs as well. A prior screenshot of a different milestone is not evidence of this feature. Rust compilation and rendered evidence are required before accepting this candidate; physical-GPU and accessibility review remain separate.
