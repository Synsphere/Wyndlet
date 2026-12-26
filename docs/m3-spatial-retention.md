# M3.12 — Retained spatial scenes and bounded animation

**Status:** source candidate; real rendered screenshots and recording are
required for qualification. Builds on [M3.11](m3-spatial-hierarchy.md) and the
[independent app attachment contract](native-launch-recovery.md). No change to
Syn authority, Cog registration, Xpra, native process ownership or the wire format.

## Retained geometry

For consecutive validated snapshots in the same connection epoch, the host
retains the solid ECS entity for each surviving leaf ID. Its shared unit-cube
mesh is not regenerated when the position, thickness, rotation or colour
changes. The host updates a solid's material only when colour/actionability
changes, and its input Hit always carries the new revision. A label face retains
its mesh unless its text changes. A preview face retains its material and image
asset unless the preview dimensions or RGBA bytes change. A changed face reuses
its entity where possible; deleted faces/nodes are despawned and their asset
handles released. Shared unit cube, rectangle and white label material persist
in the renderer. Idle settled scenes with unchanged window layout do not update
transforms. Window resize, rotation and presentation still work through normal
shell layout and parenting.

IDs identify **scene elements within one connection**, not Syn object identities
or permanent file IDs. MediaSlide currently reuses card positions on a page;
new text/preview bytes replace old content even when the element ID is reused.
No retained object can cross a failed or disconnected epoch, placeholder or
nonconsecutive revision. A replacement scene receives fresh input identities.
Complete WYS1/WYS2 snapshots still travel over the existing connection. This is
incremental *ECS/asset installation*, not an incremental wire protocol or a claim
that only modified GPU subresources are uploaded. Older attached MediaSlide
processes remain usable without upgrade.

## Motion

The pure-Rust `spatial_motion` module builds a geometry-only transition plan for
consecutive validated snapshots with the same leaf IDs, parent links and rest
rectangles, and the same group IDs, parent links and pivots. Geometry-only
comparison avoids copying preview bytes into the animation plan. Structural and
layout changes install atomically. If local pose geometry did not change, no
transition is created, even if an appearance changed.

At each time step the renderer interpolates each group's local translation and
Euler angles and each leaf's local depth/elevation/yaw, then composes all
ancestors. Thus siblings maintain the same parent pose at intermediate times;
a selected card lifts independently in the moving filmstrip. Solids, extruded
labels, preview faces and hit boxes use the same resolved pose. The theme's
existing transition duration and smoothstep easing apply; a zero duration
installs immediately. Every sampled oriented solid is checked against the same
content volume used by the wire validator. If even one is out of bounds, the
host discards the complete sample and installs the validated destination. Legal
endpoints alone cannot establish intermediate bounds. This is a bounded local
transition, not an app-scripted animation/keyframe stream.

The application continues to own the final scene state. At present a spatial
activation is rejected while a transition or request is pending; it is never
queued against an old hit/revision. This conservative input policy means
successive spatial actions wait for motion to finish. Other windows and native
raster apps remain interactive. A disconnect clears the motion plan.

## MediaSlide demonstration and qualification

In Slide view select a PNG, then click **TILT**, choose another card, and click
**FLAT**. The filmstrip pivots continuously and the old/new selected cards change
lift and pitch under the same composed parent. The stage and navigation remain
stationary. A nonzero theme transition duration is necessary to see the motion.

- The pure Rust tests check fractional parent composition, sibling spacing,
  local lift/thickness, unchanged geometry, structural changes, stale revisions
  and unsafe intermediate bounds between valid endpoints.
- The headless ECS regression checks actual retained entity and asset handles,
  revised input identity, selective preview replacement, removal and detach.
- The independent Python geometry oracle samples each visible card for all
  pairs of six selections and both slide tilt states (21 samples per pair).
- The real X11 directory-preview lane records the tilt and nested selection,
  retains before/after screenshots, and checks the `spatialRender` counters
  for unchanged solid creation/removal and preview uploads during pure tilt,
  one changed tilt label, multiple sampled frames, completed transitions and no
  bounds fallback. Selection may update only the large stage preview. Counters
  are process-local diagnostics and contain no filenames or paths.

Run the existing directory-preview harness with `--record` after a locked build.
Source checks are not evidence that the renderer runs; inspect real captures and
recording before declaring graphical qualification. No physical GPU performance
claim is made. Generic app-driven timed animation, incremental wire updates,
custom meshes and live Syn object invocation remain separate future work.
