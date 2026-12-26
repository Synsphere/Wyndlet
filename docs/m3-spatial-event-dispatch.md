# Logical spatial event dispatch

`wyndlet_surface::spatial_events` adds a DOM-inspired receiver-side layer above
`spatial_pointer::Router`. Logical event ancestry is explicit; it is not
inferred from transform groups, which may exist solely for animation.

- `EventTree::new` admits parent-before-child IDs, with 256 targets and a
  maximum 32-element path. `dispatch` calls capture ancestors, target
  capture and noncapture listeners, then bubble ancestors for bubbling events.
- `pointerenter` and `pointerleave` do not bubble. The router expands them
  across the crossed part of the logical tree without re-entering common
  ancestors. `pointerover` and `pointerout` bubble. `expand_pointer` also
  accepts already-routed pointer frames without rerunning pointer state.
- A listener can stop propagation, stop immediate propagation within the
  current listener group, or prevent a cancelable default action. Passive
  listeners cannot prevent defaults. Listener registration and default
  actions belong to the caller; check the returned `DispatchResult`.
- `DomRouter::route` accepts ordered samples and admitted hit targets,
  including no-hit motion. It synthesizes click, dblclick, auxclick and
  contextmenu with a nearest-common-ancestor release target, capture-aware
  targeting, and configurable click slop and double-click interval. Chorded
  buttons and drag/cancel sequences intentionally do not produce clicks.
  Touch streams are removed at release; double-click tracking is per pointer.
- Capture requests are checked against the logical tree and are applied by
  the existing pointer router before the next event. Capture is not a way to
  bypass the compositor's existing admission checks.

## Integration contract and limitations

This is an additive library API, not a new negotiated wire protocol. Existing
WYC1, WYP1 and root-input messages remain unchanged. Existing MediaSlide slider
capture is unchanged. The viewer does not yet forward arbitrary hover or
button streams, and no child-to-viewer capture request is introduced here.
A future live bridge must map stable admitted node IDs to logical targets,
route all no-hit samples, and cancel on focus loss or scene/epoch changes.
No retargeting across shadow roots, composed paths, synthetic keyboard clicks,
OS-specific contextmenu timing, or multi-button click emulation is claimed.
The caller must keep target identity stable and cancel before replacing a tree.

Run `cargo test -p wyndlet-surface spatial_events --locked` for the library
regressions, then the existing surface and viewer suites.
