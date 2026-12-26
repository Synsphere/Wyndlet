# CLIP2: signed virtual coordinates

CLIP2 retains WYS2's fixed-width node and group record layouts. The X/Y
origin and pivot fields of clipped descendants use signed 16-bit two's
complement; extents and Z remain unsigned. The permitted virtual range is
[-1000, 2000] by [-560, 1120] and the complete rectangle must fit it. The
original 1000 x 560 canvas is unchanged. Width/height, preview byte and
scene node/group budgets are unchanged.

A connection starts with a legacy request. The exact `WHEEL / KEYS + CLIP2`
badge allows the viewer to wrap subsequent requests in `WYX2`. CLIP1 and
unwrapped viewers use conservative flat clipping. A CLIP2 viewer attached to
an older CLIP1 child will use the fallback until the child is rebuilt.

An off-canvas node or pivot is legal only under validated viewport metadata.
The validator resolves the group graph, clips the oriented unit cube to the
four viewport half spaces, then checks the visible world-space corners
against the original XYZ envelope. A fully hidden solid produces no visible
geometry or ray hit. Unclipped nodes keep their original validation rules.
The renderer uses the same half spaces for solids, labels, previews and rays.
Clipped scenes remain excluded from legacy scene interpolation.

MediaSlide uses the untrimmed rectangle and pivot for smooth gallery cards,
including outer canvas edges. If the visible depth exceeds the safe volume,
it still uses the conservative flat fallback. No extra node or group slots
are needed relative to CLIP1.

Regression tests cover signed roundtrips, invalid offscreen ranges, clip
ancestry, visible depth, ray exclusion, negotiation, legacy reattachment
and signed filmstrip cards. Run the workspace tests and graphical acceptance
suite before releasing a new viewer and cog pair.
