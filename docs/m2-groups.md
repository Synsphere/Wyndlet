# M2.8 — Multi-window selection, spatial groups and arrangements

**Status:** draft source candidate. The visual evidence rule in [CONTRIBUTING](../CONTRIBUTING.md) requires a screenshot of the actual running implementation, preferably a recorded demonstration, before qualification. No new external application backend, network dependency or Potbot integration.

## Interaction

| Control | Result |
| --- | --- |
| Ctrl+left-click a title, body or content | Toggle just that presented, settled normal window in the selection; focus it, but do not start a grab. |
| Ctrl+A | Select all presented, settled normal windows. |
| Escape or plain click on empty space | Clear selection; preserve existing groups. |
| Ctrl+G | Link at least two selected windows into a runtime group. Old groups intersecting this selection are disbanded before the new link is created. |
| Ctrl+Shift+G | Dissolve every group touched by the selection. |
| Plain click an unselected linked window | Recall its eligible group members. Clicking an already-selected member retains the selection. |
| Title drag | Move the selection together in desk-plane XY, without easing. |
| Ctrl+T | Tile the selected normal windows into non-overlapping desk rectangles. |
| Ctrl+Shift+T | Cascade the selected normal windows in stable back-to-front order. |

An amber physical outline identifies the active selection; matching small coloured title badges identify linked groups even when selection is cleared. These reusable meshes are unlit, do not cast/receive shadows, and have no hit target. The focussed title appearance still identifies a single primary focus. Group and selection are separate: one can move/arrange an unlinked selection, or recall a previously linked group. Clicking outside clears only selection. Tab and digit restore shortcuts clear selection while retaining links. Ctrl+A, grouping, arrangement and docking shortcuts do not steal active mouse capture.

Rotation, resize, minimise, maximise, close and individual docking still act on one window. Right-drag or corner resize selects just that window. Hidden or maximised windows cannot participate in selection; a group's membership survives minimise/close/restore, but hidden members remain stationary. Consequently a group can have a temporarily changed relative layout when a hidden member is restored. Selecting a different linked member recalls the currently eligible members. Explicit reset discards selection and all links. No storage on disk is introduced yet. These groups are local desktop layout constructs, not Syn primitives or future backend ownership/security groups.

## Model and geometry

`wyndlet-core::groups` uses bounded bit sets for the four built-in app identities. Each member stores the same disjoint group mask; no unbounded IDs or heap allocations are required for group membership or grab snapshots. Grouping dissolves intersecting previous groups (including unselected members); ungrouping dissolves entire intersecting groups. Visibility changes prune selection, not membership.

A title press snapshots the selected, settled normal members' starting poses. The leading pointer ray supplies an absolute translation, applied in the same update. Intersect every member's allowable position displacement interval and clamp the common delta before applying it. This preserves XY relative offsets even at the position limits and avoids accumulated floating-point drift from repeatedly applying deltas. If a captured member is no longer selectable, cancel rather than move the remaining members. Shape and orientation are unchanged; focus still changes normal depth order for the clicked member. Group motion is not a physics joint, world-rotation operation or 3D collision solver. Shift alignment is intentionally single-window only until a future group-bounds snapping policy can preserve the group as a whole. No new work is added to single-window mesh regeneration.

Tile uses one or two columns, enough rows for the selected windows, a fixed 0.24-unit margin/gap, independent size bounds, and centre positioning within each cell corrected for the existing top-left anchor. It resets the arranged windows' yaw and pitch to zero. One window or a small selection may leave unused desk area when maximum dimensions are reached. Cascade uses the normal-size shell and fixed offsets (0.65, -0.38) in back-to-front order, intentionally overlapping windows but exposing title bars. Both actions affect only the selection, retain group links and act immediately. Changing a pose clears its previous directional docking restore record per the existing direct-manipulation rule. No exclusive desk allocation is assumed; unselected windows may overlap the arranged ones.

## Verification and evidence

Core regression tests cover disjoint membership and recall, hidden member exclusion, rigid boundary clamping and return to original pose, stale capture rejection, tiled bounds and non-overlap for 1–4 windows, and unaffected windows during arrangement. The isolated X11 `--group-preview` mode drives actual native Ctrl-click, grouping, Escape, rapid group movement, ungrouping, pair/all tiling, cascade and reset. It checks group traces and independent projected shell bounds, requires visible pixel changes for selection/badges/movement, records nine rendered captures and requests an MP4. The two Python helper tests exercise rejection of a deformed or out-of-scope translation and overlapping tile geometry. Capture paths in CI: `artifacts/gui-smoke/groups/`.

This is not proof of a successful renderer run. Inspect actual evidence and record the tested commit, backend and binary SHA-256; independently test on physical hardware (including pointer latency, focus loss, and high DPI). Until source and graphical acceptance pass, do not claim the milestone qualified. No generated mock-up counts as implementation evidence.
