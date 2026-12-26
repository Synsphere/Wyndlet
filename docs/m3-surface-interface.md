# M3.9 — Decoded surface boundary

**Status: source candidate.** Targets the M3.8 recovery merge `6e842b1`.
No new user-facing UI or transport; the two independent native executables
remain the first producers. Exact-head Rust, process and graphical acceptance
are required before claiming qualification. WYM7/WYE7/WYAP4 are unchanged.

## Shared types and lifecycle

`wyndlet-surface::scene` contains no Bevy, process, network or credential
handling. It is the first transport-neutral slice of the surface interface.

- `ConnectionKey`: backend namespace, host-allocated nonzero source identifier,
  nonzero connection epoch. A source identifier is not a PID, ticket, raw Xpra
  window ID or an authority claim. An admitted stream adapter must allocate a
  distinct identifier for each scoped workspace/session, rather than derive
  identity from untrusted window IDs. The compositor must advance the epoch
  before replacing a connection.
- `SurfaceKey`: connection plus backend window ID and monotonically allocated
  incarnation. The native protocol never reuses IDs in an epoch, so its wire
  ID can also serve as its incarnation. A backend with recycled window IDs
  must allocate a fresh incarnation. Every queued raster and input capture
  carries the full key, not a physical shell number.
- `SurfaceTree<T>`: bounded directory for one admitted connection with generic
  adapter state. `check_open`/`open` validate scope, capacity, incarnation and
  live parent; `check_retire`/`retire` require descendant-first retirement;
  `disconnect` checks the connection and makes the old directory terminal.
  A new directory is required for a new epoch. Parent links and stale-key
  rejection do not depend on any compositor geometry or wire encoding.
  Capacity is limited to 64 records, with a tighter five-surface limit in the
  native wire adapter. Retired IDs do not require an ever-growing tombstone
  table. The native supervisor now uses this shared directory in `SurfaceBook`
  instead of three separate maps and a separate ID high-water mark.

The directory is a local correctness boundary, not an authentication or
admission mechanism. Native process launch and reply/event validation remain
in the existing supervisor. Native-specific scheduling, shell assignment,
metadata installation, capture and child retirement acknowledgements remain
in `native_apps.rs`; they have not yet become a pluggable multi-backend runtime.

## Decoded raster ingress

`RasterSize` validates nonzero dimensions, a maximum side of 8192 pixels and
64 MiB per tightly packed top-left-origin RGBA8 raster. Adapters must validate
the dimensions and rectangle payload length **before** allocating/decoding a
remote payload. These per-raster bounds are not a global VRAM or memory budget;
future remote admission must enforce aggregate live-window, queue and byte
limits as well. Native negotiation still supports only 480×280 and 960×560.
`Frame::apply_damage` and the decoder's native rectangle length check use
this same generic bounds and row-copy implementation.

`RasterUpdate::new` accepts only a validated full buffer or damage rectangle,
with a positive per-surface pixel revision. The native adapter increments this
revision for each changed raster in receive order, after validating its
separate command and event counters. Unchanged acknowledgements consume no pixel
revision. Transport-specific packet ordering and loss detection remain the
adapter's responsibility; do not renumber away a gap in remote damage.

`viewer::surface_scene::SurfacePixels` carries a key and decoded raster.
Before applying a queued update to a reusable physical shell, the native
adapter checks the complete current surface key. A failure or retirement in
the same drain batch cannot apply an old surface's pixels to a later owner.
`surface_scene::install` is a Bevy-side sink that accepts arbitrary checked
raster dimensions without native resolution tiers, sequence counters or PIDs.
`RasterBaseline` tracks the last successfully installed pixel revision and
size: a stale revision is ignored, a missing baseline/gap/unbased resize
requires a new full raster, and a newer complete raster can bridge the gap.
The revision is committed only after successful pixel installation. A missing
CPU image buffer invalidates its baseline; the native adapter requests the
existing Resync command and never replays application input. The trace reports
`pixelRevision` (received) and `installedRevision` (committed) per surface.

The renderer still uses Bevy image assets and complete texture uploads after
changed pixels. The neutral raster interface does not implement partial GPU
writes, zero-copy sharing, or a new logical-coordinate mapping for Xpra.

## Qualification

- `cargo test -p wyndlet-surface --locked`: scope/incarnation reuse, bounded
  directory, parent retirement, invalid disconnect, raster dimensions,
  transactional rectangle writes, stale/gapped revisions and full recovery;
  existing native protocol tests exercise the refactored supervisor directory.
- `cargo test -p wyndlet --locked`: install a synthetic non-native 713×307
  raster, apply damage, reject stale or foreign identities and recover after
  a gap with a different full size. Native baseline and sequencing tests
  exercise the same sink.
- Existing native process and graphical acceptance lanes must pass with all
  executables independently running. Native autonomous animation and F10
  refresh now also assert installed pixel revision equals received revision.
  Retain actual screenshots, recording, trace and renderer backend. This is a
  rendering-path refactor, not a new visual design; no mock-up is evidence.

## Potbot/Xpra follow-on

Use Potbot's existing admitted, read-only per-window transport and pinned
compatible decoder, not desktop capture or another X server. A separate
adapter must translate accepted window announcements, metadata, decoded
pixels and retirement into the common keys/directory and raster sink;
map backend dimensions and logical coordinates correctly; and connect that
adapter to shared shell allocation and view-only lifecycle controls. Enforce
session quotas and distinguish local close/minimise from remote process
lifecycle. Remote input is **not** part of this interface: it remains disabled
until existing Potbot authority and input leases can be reused and qualified.
No external connection, credential storage, server upgrade, remote commands,
reconnect to live Xpra sessions or new admission path are introduced here.
