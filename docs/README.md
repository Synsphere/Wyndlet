# Wyndlet documentation

Start with the active development plan. Design documents are not evidence of implementation or qualification.

| Document | Status and purpose |
| --- | --- |
| [Development plan v3](development-plan.md) | **Current** — independent repository, static-first, backend later |
| [Architecture](architecture.md) | Initial source structure and future interface boundaries |
| [M1 qualification record](m1-qualification.md) | Lockfile provenance, automated smoke and current evidence |
| [M2.1 sizing](m2-sizing.md) | Independent physical resizing and qualification gates |
| [Nine-slicing](nine-slicing.md) | M2.2 sliced/tiled physical chrome |
| [M2.3 motion](m2-motion.md) | Physical control feedback and animated presentation |
| [M2.4 themes](m2-themes.md) | Local manifest, geometry/material/motion configuration; draft until actual visual evidence |
| [M2.5 lighting](m2-lighting.md) | Studio lighting, shadows, clearcoat and environment reflections; draft pending evidence |
| [M2.6 camera modes](m2-camera.md) | Native perspective/orthographic projections, capture-safe transitions; draft pending evidence |
| [M2.7 spatial alignment and docking](m2-spatial.md) | Modifier-driven alignment guides, bounded slots and restore; draft pending evidence |
| [M2.8 groups and arrangements](m2-groups.md) | Bounded multi-selection, runtime groups, rigid movement and tile/cascade; draft pending evidence |
| [M2.9 persistent layouts](m2-layouts.md) | Versioned snapshots, background saves and restart acceptance (source candidate) |
| [M2.10 accessibility and keyboard desk](m2-accessibility.md) | Non-spatial command surface, direct keyboard manipulation and AccessKit semantics (source candidate) |
| [M3.1 independent native apps](m3-native-apps.md) | Xeyes and Minesweeper, process ownership, density negotiation and incremental local IPC (source candidate) |
| [M3.3 multiplexed native surfaces](m3-multiple-surfaces.md) | Child-announced auxiliary surfaces, distinct baselines, lifecycle and same-process Help window (source candidate) |
| [Pointer responsiveness](pointer-responsiveness.md) | Ordered native input, rapid drag regression and latency measurement boundaries |
| [Milestone 1 acceptance](acceptance.md) | Source and real-device tests, evidence requirements |
| [Repository practices](repository-practices.md) | Potbot-derived portable engineering fixes |
| [v1 — native compositor](plans/01-native-compositor.md) | Superseded original research and roadmap |
| [v2 — Xpra / Potbot](plans/02-xpra-potbot.md) | Superseded milestone ordering; backend direction retained |

Historical plans reconstruct the initial design discussion and its assumptions, including why each was superseded. Do not overwrite history to make earlier decisions look current. Amend the active plan or add a new numbered plan when scope changes.

- [Fresh-host bootstrap and recovery](bootstrap.md) — Windows and Linux launchers, prerequisite detection and verification.

- [M3.4 native keyboard/text/wheel input](m3-native-input.md) — capture, wire fields, safety and acceptance.

- [M3.5 shared dynamic native shells](m3-dynamic-shells.md) — pooled allocation, process ownership, retirement, layout migration and acceptance.

- [M3.6 native window metadata and hierarchy](m3-window-metadata.md) — bounded app-supplied chrome and size policy, nested child retirement, wire framing and visual qualification.

- [M3.7 asynchronous native events](m3-async-events.md) — app-owned timers, ordered event/reply streams, backpressure, validation and qualification.

- [M3.8 surface refresh and recovery](m3-recovery.md) — full-baseline resync, epoch-safe restart, lightweight native-protocol CI and evidence requirements.

- [M3.9 decoded surface boundary](m3-surface-interface.md) — transport-neutral lifecycle validation, decoded raster dimensions/revisions, common texture installation and adapter integration limits.

- [M3.10 native spatial Type-interface Cogs](m3-spatial-cogs.md) — bounded 3D scene content, independent Rust MediaSlide directory browser and candidate Syn Cog association; draft pending qualification.

- [Native process launch and recovery](native-launch-recovery.md) — Windows-safe
  launch generations and the authenticated local application reattachment contract.

- [M3.11 hierarchical spatial content](m3-spatial-hierarchy.md) — reusable parented 3D transforms, scene version compatibility, nested filmstrip and graphical qualification.
- [M3.12 retained spatial scenes and motion](m3-spatial-retention.md)

- [M3.13 spatial timeline Cogs](m3-spatial-timelines.md) — shared Rust timeline projection for StemLab, FrameRudiments and TuneMoves; source candidate.

- [M3.14 Cog collections and transport](m3-cog-transport.md) — independent slots, explicit WAV audition and scratch cue editing.
