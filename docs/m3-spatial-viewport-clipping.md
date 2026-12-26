# Native spatial viewport clipping

This milestone introduces real CPU mesh clipping for native spatial cogs.
The window root continues to own transforms and presentation; a child supplies
bounded canvas rectangles, never executable shaders or mesh data.

## Transport and capability

The scene format remains `WYS2`. A MediaSlide process advertises `WHEEL / KEYS + CLIP1`
on its existing non-actionable root-input node. The viewer always starts the
connection with the legacy `WYC1` initial request. Once it sees this capability
on the last admitted scene, it can prefix subsequent `WYC1`, `WYP1`, and root
input requests with `WYX1`. The child enables clipping metadata only for a
request with this wrapper. Initial or truncated wrappers are rejected. An
unwrapped request immediately restores conservative layout; every attachment
starts unwrapped, including persistent process reattachments. Legacy clients
and older cogs do not receive or produce the wrapper.

Two identity transform groups encode a clip rectangle without consuming scene
node slots: group IDs `0x60000000 | (owner << 1)` and the following ID carry the
top-left and bottom-right canvas coordinates in their pivots, with Z zero.
The owner is an ordinary nonzero group ID up to `0x0fffffff`. Metadata IDs are
reserved; they must have parent zero, zero angles and translation, must occur
as a complete pair, and cannot parent nodes or other groups. The owner must
exist. Nested viewports intersect in the shared, unrotated cog canvas space.
The existing 24-group, 40-node, 4 MiB preview and geometry bounds still apply.

## Rendering and interaction

The compositor derives four half-space planes in each mesh's local coordinates
from the current layout and the exact displayed transform. It clips cuboid
faces and closes the resulting polyhedron with correctly oriented cap faces.
Preview and extruded label triangles use the same planes with interpolated
normals and UVs. Fully enclosed meshes reuse their original handles; empty
meshes are hidden. Source meshes remain available for restoration and resize.
The hit test intersects the same four half spaces plus the unit box, retaining
the original world-ray distance parameter for nearest-hit ordering. Clipped
portions therefore do not occlude or capture pointer interaction.

For MediaSlide, fractional gallery/filmstrip cards whose original untrimmed
geometry passes the existing WYS2 bounds retain their pose, label and entire
preview texture; the compositor clips their visible shape. An edge card whose
original rectangle or rotated solid exceeds the existing outer canvas/depth
bounds still uses the prior conservative crop/flat fallback. Signed virtual
poses outside the outer canvas are intentionally not introduced in this patch.
Tree row clipping remains the existing bounded rectangular layout. The cogs'
30 Hz eased snapshots continue to drive smooth scrolling; independent viewer
pose interpolation is disabled while clip metadata is present or removed to
avoid displaying a different clip from the hit volume. Non-clipped scenes
retain normal transitions.

## Verification

`cargo test -p wyndlet-surface spatial_clip --locked` exercises viewport
metadata, protocol wrapping, cap geometry, UV continuity and clipped ray tests.
`cargo test -p wyndlet-native-apps --bin wyndlet-mediaslide --locked` includes
an integration regression for fractional layouts, retained original edge
geometry and the legacy fallback. Run `python scripts/check_spatial_clip_geometry.py`
for an independent standard-library numeric check: it transcribes the clipping
algorithm and compares with half-space vertex enumeration and triangle-ray
intersection. This does not substitute for compiling the Rust code or testing
actual graphics on Windows/Linux. Rebuild and exercise the native cog and
viewer before release; use Shift+F10 to restart an old running cog if necessary.
