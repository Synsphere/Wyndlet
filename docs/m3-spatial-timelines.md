# M3.13 — Native spatial timeline interface Cogs

**Source candidate; actual rendering and native build acceptance pending.** This
is the first shared Rust timeline projection for three independent Syn UI tools.
The existing producers own their evidence and musical/editing semantics; Wyndlet
is not a new beat detector, DAW, video renderer, or analysis service. No React or
browser is embedded. Real cuboids represent timing items, tracks, notes, controls
and dense time bins. Pitch affects note position and solid depth; waveform peaks
and numeric values affect bar height. Selection raises the corresponding item.
The compositor's existing bounded scene, animation and ray-picking implementation
hosts the same runtime for each independently launched Cog.

## Proposed Syn associations

| Cog | Proposed target Type | Explicit local input |
| --- | --- | --- |
| `syn://cog/stemlab-timeline` | `syn://type/stemlab-analysis` | `stemlab.beat-timeline.v1` JSON or static timeline export directory |
| `syn://cog/framerudiments-timeline` | `syn://type/framerudiments-timeline` | `framerudiments.timeline-interchange.v1` manifest or output-seconds field-camera report |
| `syn://cog/tunemoves-timeline` | `syn://type/tunemoves-timeline` | TuneMoves `schema_version: 1` timeline snapshot |

All three are `syn://type/ui-interface` Cogs, related to their intended Types by
`has-ui-interface`. These names are proposed local descriptors, not assertions
that the types or Cogs already exist in a live Syn catalogue. `--list-interface-cogs`
now prints a JSON array including MediaSlide and the three new Cogs. It grants
neither execution nor write authority. Live Syn registration/resolution, inherited
Type associations and independent multi-Cog windows in a single desktop remain
open. This implementation reuses the existing single spatial Files shell, and a
single selected source per invocation. Each invocation runs a separate reviewed
`wyndlet-timeline` executable. The existing private attachment profile binds the
adapter and canonical source path; a detached process retains its own view state.
No protocol version change is needed. Existing MediaSlide profiles retain their
old keys. A retained timeline is a snapshot: close/reopen to read changed files.

## Inputs and clocks

- **StemLab:** corrected anchors use the authoritative integer `frame`, sample
  rate and `origin_beat`; 64 pips per beat, irregular intervals, and the original
  estimated/artist review label remain distinct. The local BPM display derives
  only from adjacent observed anchors; no added beat, smoothing or time warp.
  The existing static export supports its master envelope, saved detector beat
  and downbeat lanes, and source-matching lyric audition lines/words when present.
  The master envelope is a presentation-only resampling of the exported min/max
  buckets, not sample-exact evidence. Original master bytes are not accessed or
  rehashed. Absence of a lane does not assert that analysis was performed.
- **FrameRudiments:** interchange items retain integer output frame ranges and
  rational fps; transitions represent overlaps around a cut, not extra duration.
  Gaps remain labelled gaps. Markers retain exact output frames. The other
  supported saved report exposes output-seconds field camera zoom/centre keys.
  The interface never opens clip URIs, evaluates a graph or starts a render.
  This is not an OTIO reader or a complete `framerudiments.project.v1` editor.
  Use the existing upstream interchange validation/export tools first.
- **TuneMoves:** reads `project_snapshot()` v1, using the supplied project seconds
  and variable-tempo quarter-note grid, MIDI pitch and optional tick ranges,
  audio arrangement intervals, sections and sample-timed gain/balance automation.
  The original snapshot revision and disabled automation status stay visible.
  No recomputation of MIDI clocks, inferred meter, plugin loading, transport,
  sound generation or command execution. Upstream omissions are not recreated.

Inputs are explicitly selected local JSON. No network, writes, HTML, executable
paths from documents, clip loading or audio output. Fixed local export artifact
paths are checked for links and root containment. These checks are not an OS
sandbox against concurrent file replacement; local metadata is not authenticated
source proof. Unknown primary formats, malformed required fields and invalid time
ranges fail. This is a bounded presentation adapter, not a replacement for the
producers' full validators.

## Run

```powershell
.\Run-Wyndlet.cmd --list-interface-cogs
.\Run-Wyndlet.cmd --stemlab-timeline "C:\analysis\timing\beat-timeline.json"
.\Run-Wyndlet.cmd --stemlab-timeline "C:\exports\stemlab-timeline-site"
.\Run-Wyndlet.cmd --framerudiments-timeline "C:\projects\example.timeline.json"
.\Run-Wyndlet.cmd --tunemoves-timeline "C:\projects\song.timeline.json"
```

On Linux substitute `./scripts/run.sh`. TuneMoves produces its existing snapshot
via `uv run --locked tunemoves timeline projects/song.tunemoves.json -o renders/song.timeline.json`
in the TuneMoves checkout. StemLab's existing static exporter is documented in
its Arcadians timeline guide. For FrameRudiments use a saved interchange manifest
or the documented field camera report, not an arbitrary project JSON.

The FIT, ZOOM, PAN and LANES controls operate on one shared time viewport.
Click a ruler cell to seek the silent inspection cursor to the cell start; click
a solid item to inspect its exact saved timing detail. There are two visible
lanes per page, ten item/bin solids per lane, and a total of at most 40 nodes
per snapshot. Dense/overlapping ranges may be shown as marked `BINS` containing
counts (a range spanning several bins contributes to each overlapping bin), or
peak magnitude for waveform bins. Zoom further to inspect sparse items. Very
dense coincident events cannot all be individually picked in this version.
Display coordinates are quantised to the scene resolution; source timing and
file contents are unchanged. No live audio, scrub playback, editing, arbitrary
mesh graph or multi-timeline concurrent window support is asserted.

## Upstream source references

- [StemLab beat timeline](https://github.com/kieransimkin/stemlab/blob/1ceb6dc38f859429ec3b97fda06933fa52aed021/docs/beat-timeline.md) and [static export](https://github.com/kieransimkin/stemlab/blob/1ceb6dc38f859429ec3b97fda06933fa52aed021/src/stemlab/static_timeline.py).
- [FrameRudiments interchange](https://github.com/kieransimkin/FrameRudiments/blob/a34bdfad15b7e0b7116bb7070e0923deb0b14ce8/docs/timeline-interchange-m13.md) and [field camera report](https://github.com/kieransimkin/FrameRudiments/blob/a34bdfad15b7e0b7116bb7070e0923deb0b14ce8/examples/christmas-tat-continuous-pan/timeline.json).
- [TuneMoves snapshot schema](https://github.com/kieransimkin/TuneMoves/blob/d11f703a6102310e95fb47ea2e5c00ca33967993/schemas/timeline-snapshot.schema.json) and [project projection](https://github.com/kieransimkin/TuneMoves/blob/d11f703a6102310e95fb47ea2e5c00ca33967993/src/tunemoves/integrations/timeline.py).

## Qualification

`cargo test -p wyndlet-native-apps --locked` checks timing math, projection,
selection and bounded scene generation. `python -B scripts/timeline_smoke.py
--bin-dir target/release` runs the actual independent native executable with
synthetic upstream-format fixtures and a second independent wire decoder. It
checks navigation, revisions, stale-action refusal, unchanged source bytes and
scratch-cue Undo/Redo across a real process restart. Session unit tests also
cover grouped edits, multi-fragment overwrite recovery, semantic corruption
fallback, the 32-entry Undo/Redo window, repeated replay after restart, and
redo invalidation after a new edit. A child process is forcibly terminated
after syncing a temporary snapshot but before atomic publication.
Three new graphical CI lanes retain actual Wyndlet screenshots and recordings
of zoom, pan, lane navigation and rotation for the native scene. The fixtures
are synthetic, not evidence of any specific song analysis or production render.
No screenshot or video qualifies this source candidate until those tests run.
Physical GPU/Windows qualification remains separate. The existing native wire
and Xpra boundaries stay unchanged.

## Persistent timeline edit sessions

When launched with an explicit `--session` directory, the timeline Cog stores
source-bound committed edits and bounded Undo/Redo history in alternating,
checksummed sidecar snapshots. Scratch-cue edits use compact per-event reversible
deltas rather than cloning the entire cue lane for each operation. History is
validated by simulating Undo and Redo in their actual replay order, including
reverse-order grouped edits. Transient pointer gestures, selection and transport
state are not persisted. Recovery validates snapshots from newest to oldest and
falls back to the previous checkpoint when a checksum-valid snapshot fails
projection or history validation. Each attempt is isolated so a rejected
snapshot cannot partially mutate the recovered timeline. Schema v2 snapshots
remain backward-compatible with v1 snapshots, including legacy cue-lane history
and snapshots without history fields; a recovered v1 session is upgraded on its
next save. Source evidence files are never rewritten by session recovery.

Within one committed transaction, repeated item or track override records are
coalesced to the earliest saved value and nested groups are flattened. Scratch
cue operations retain their replay order, and distinct user transactions are
never merged. Recovered history is validated in full before coalescing.

Saved checkpoints omit hidden derived fragments that neither retained history
stack references. Remaining fragment indices and their override/history keys
are compacted per lane, preserving immutable source roots. Live editing also
reclaims unreachable fragments at committed request boundaries, before the
next scene revision is published. Captured gestures are never compacted;
selection and group keys follow surviving fragments. Old scene revisions
remain inadmissible, and reclaimed capacity is available without reopening.
A fresh split, lift/extract or overwrite may count hidden fragments reachable
only through the redo branch against its post-commit capacity. Planning does
not discard redo or mutate live keys; only a successful edit clears redo and
reclaims those fragments before the next scene is saved or published. Hidden
fragments still referenced by undo do not contribute to this capacity credit.
