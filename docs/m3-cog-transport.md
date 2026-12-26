# M3.14 — Independent spatial Cog collections and timeline transport (draft)

The four static shells now accept an ordered collection of locally admitted
Cog invocations. Each has a separate child, worker, scene revision, retained
geometry and endpoint. Duplicate adapter types are allowed. The ordered source
set (including any explicitly selected WAV) binds the reattachment profile.
A single invocation with no WAV retains its former profile key; changing a
collection does not attach a different source to an old session. Auxiliary
native-app windows remain reserved for their owning raster processes. This is
not yet an elastic shell allocator, live Syn registry, or runtime app picker.

```powershell
.\Run-Wyndlet.cmd --directory C:\Photos --stemlab-timeline C:\Analysis\beat-timeline.json --framerudiments-timeline C:\Edits\project.timeline.json --tunemoves-timeline C:\Music\song.timeline.json
.\Run-Wyndlet.cmd --tunemoves-timeline C:\Music\song.timeline.json --timeline-audio C:\Music\mix.wav
```

The shared native timeline transport has play/pause and seek. Without audio,
PLAY runs a clearly labelled silent clock. Explicit local mono/stereo PCM16,
PCM24, PCM32 or float32 WAV audition is bounded and must match the timeline's
duration to one WAV sample. It is not claimed to be the source identified by
StemLab's SHA or a verified project render. No embedded file references,
network URLs, instruments or effects are loaded. The audio device opens only
on Play, using the already locked Rodio playback backend. Audio stops on detach;
reattachment retains the cursor. Each invocation has its own transport; these
are shared implementation, not yet one cross-app synchronised clock.

ADD CUE adds a transient local annotation at the playhead, CUE +/- moves a
selected scratch cue by a sample for corrected StemLab maps, an output frame
for FrameRudiments manifests/reports, or 1 ms for other inputs. UNDO restores
up to 32 scratch-lane states. This never edits authoritative beat anchors,
clips, MIDI notes or project JSON. Edits are retained in the child on compatible
reattachment but not persisted on disk; source-specific revision-checked
editing and save are separate gates. Playing timelines advertise a reserved
non-actionable refresh node; the host polls only advertised scenes and keeps
pointer actions revision-bound. Old spatial apps do not advertise polling.

Evidence gates: native process smoke exercises silent playback and scratch edits
against an unchanged file; actual device playback and multi-window graphical
qualification are still required. Local helper tests alone cannot qualify UI.
