# M3.11 — Hierarchical native 3D content

**Status:** source candidate; the contribution rule requires real rendered
screenshots and preferably a recording before this UI is considered qualified.
This extends [native spatial Cogs](m3-spatial-cogs.md) after the
[process launch and reattachment work](native-launch-recovery.md). Xpra remains
deferred. No live Syn registration, external service, or application code in
Wyndlet is introduced by this slice.

## Reusable rigid scene hierarchy

An admitted spatial Cog owns its scene state and interactions in an independent
native process. A scene is an atomic, revisioned declaration: a bounded graph
of non-rendering transform groups and solid leaves. A group may parent other
groups and leaves. Zero denotes the content root, and IDs are unique across
both namespaces. The host resolves group transforms in order, then installs
actual solid meshes, extruded labels and image-textured faces. All three share
the resolved rigid orientation and center. The viewer's normal window transform
and resize apply to the whole assembly, and ray intersection uses the actual
presented solid transform rather than a two-dimensional hit rectangle.

Groups are *rest-space delta transforms*, not absolute world-space transforms.
A pivot `(x,y,z)` is expressed in the untransformed 1000 by 560 logical canvas
(X right, Y down, Z outward), then mapped to right-handed content-centered
coordinates `(x-500, 280-y, z)`. The translation uses the right-handed axes
(+X right, +Y up, +Z toward the viewer). Rotation is yaw about Y, pitch about X,
roll about Z, composed `Rz * Ry * Rx`. For a rest-space point `p`, local group
mapping is `R*(p-pivot)+pivot+translation`. A parent is applied after its child.
Node-local yaw is applied about the solid's center before the group transforms.
The current renderer flattens this *transform calculation* into rigid poses of
real ECS solids; it does not flatten graphics to a raster. It uses a uniform
logical unit across X, Y and Z, centered in the available content area, so
pitch and roll cannot introduce shear when the physical shell is resized.

Limits: 24 groups, four group edges from the root, 40 solid nodes, parent
before child, no duplicate/missing IDs, each group translation within ±128
logical units and each Euler angle within ±30 degrees. Group pivot Z is
0–180 units. Existing per-node rect/depth/yaw limits remain unchanged; every
composed solid must have all eight corners within the 1000 × 560 × 180 content
volume (small floating-point tolerance). Label and preview offsets are
host-owned. The previous 4 MiB image budget, 256-pixel preview edge, ASCII
label bound and command/reply backpressure continue to apply. Invalid topology
or placement rejects the complete scene; group IDs themselves are not input
targets. Only current-revision actionable leaves can be activated. No arbitrary
meshes, shader code, texture paths, negative/nonuniform scaling or remote input
authority are added.

## Wire evolution and reattachment

`WYC1` command framing is unchanged. New native MediaSlide executables publish
`WYS2`: magic, little-endian u64 revision, u8 leaf count, u8 group count,
then group records, then leaves. Each group contains u32 ID, u32 parent ID,
three u16 pivot coordinates, three i16 translation components and three i8
angles (yaw/pitch/roll). Each leaf extends its v1 record with a u32 parent ID
immediately after its ID. The remainder of its label/image payload is unchanged.
The `wyndlet-spatial/2` Cog descriptor identifies the new implementation.

New viewers also accept `WYS1` from an already-running older child, treating
it as a scene without groups. There is no requirement to destroy a surviving
v1 application just to upgrade Wyndlet. A v1 child does not acquire new scene
features until explicitly closed and reopened with the newly built executable.
Older viewers cannot read WYS2: downgrade to a compatible binary pair or
explicitly close the upgraded child first. There is no change to the attachment
profile key or native raster wire formats. A reattachment continues to start
with a fresh scene revision and the child's retained view state.

## MediaSlide demonstration

Thumbnails and slide cards belong to a shared gallery group. Each visible card
belongs to its own child group. The selected card has a 24-unit positive-Z lift
and a small negative pitch independent of the rest of the gallery. In Slide
mode the **TILT** control pitches the parent filmstrip 12 degrees and raises
it 12 units; **FLAT** restores the parent transform. Select a different card
while tilted: the former selection returns to its ordinary local pose and the
new selection lifts relative to the same tilted parent. The preview stage and
navigation controls are siblings at the content root, so the filmstrip does
not drag them along. All four view modes, directory navigation and shared
selection continue to work. The process retains the tilt preference on detach.

The original M3.11 renderer used instantaneous pose replacement and rebuilt
scene entities. [M3.12 retained scenes](m3-spatial-retention.md) supersedes that
implementation with retained resources and bounded local pose transitions.
Independent app-driven animation and richer interactive components remain open. Generic Syn object invocation
and instance discovery are also outstanding.

## Qualification

- Pure Rust graph tests cover composition, pivots, cycles, duplicates, bounds,
  hierarchy limits and the v1/v2 roundtrip. The browser tests exercise all
  selection positions, both tilt states and all four views.
- The independent Python decoder evaluates transformed corners with its own
  Euler-vector implementation, rejects malformed parent chains and verifies
  bounds across the six visible MediaSlide positions.
- The display-free native process smoke test exercises 14 scene revisions,
  including TILT/FLAT; live attachment test compares restored groups and
  leaves after reconnecting to the same child.
- The existing real X11 `--directory-preview --record` lane now captures the
  tilted hierarchy and a different selected child, in addition to the original
  eight screenshots. It drives real mouse activation at projected centers,
  checks same PID/epoch, compares rendered pixel changes, and records the
  declared group state. Neither tests nor conceptual diagrams alone constitute
  visual evidence. Hardware responsiveness and actual host qualification remain
  separate from software Vulkan CI.
