# Ordinary spatial mouse events (MOUSE1)

MediaSlide advertises MOUSE1 in its root input badge. New viewers retain the
CLIP2 negotiation and can still use CLIP2 with an older child. An old viewer
uses ordinary WYC1 activations and conservative clipping with a new child.

WYE1 types 2 (hover observation) and 3 (click) use the two existing byte fields
as a little-endian 16-bit leaf ID, the low four modifier bits, and four float
slots for client and rest-canvas positions. Zero is only legal for hover exit.
Drag IDs are outside this range; captured WYP1 controls retain their own stream.
Both new messages require the exact published revision and an actionable leaf
(except hover exit). Observations are ordered pipe notifications: no response,
no revision increment, no scene install. Clicks return one normal scene.

MediaSlide expands hover boundaries and dispatches them through the logical
event tree. Hover state is connection-local and not painted into the scene.
Clicks select or activate as before. A second primary click within 500ms and
four client pixels opens the same resolved gallery path; recycled slot IDs
are not used as the double-click identity. Timing is measured at child receipt.
The viewer cancels ordinary clicks after movement beyond four client pixels.
The host can drop best-effort observations under backpressure.

This milestone does not yet send ordinary pointerdown/up, right-click/context
menu, pen/touch, or child-controlled capture requests. Existing drag capture
and desktop right-button window rotation are intentionally unchanged.

Run `cargo test -p wyndlet-surface --locked`, `cargo test -p wyndlet-native-apps
--bin wyndlet-mediaslide --locked` and `cargo build --workspace --release --locked`.
