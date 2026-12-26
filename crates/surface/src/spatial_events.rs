//! Logical UI event propagation for spatial Cogs, independent of transforms.
//! A caller owns the event tree and feeds ordered, admitted pointer samples.
//! No wire-format changes or implicit compositor-side default actions.
use crate::spatial_pointer::{Event, Kind, PointerType, Router, Sample, Target};
use std::collections::BTreeMap;

pub const MAX_EVENT_TARGETS: usize = 256;
pub const MAX_EVENT_DEPTH: usize = 32;
const MAX_POINTERS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeError {
    Capacity,
    InvalidTarget,
    Duplicate,
    MissingParent,
    Depth,
}

/// Parents precede their children; multiple roots are permitted. Target zero
/// is reserved. The immutable tree prevents cycles and mutation mid-dispatch.
#[derive(Default, Debug)]
pub struct EventTree {
    parents: BTreeMap<u32, Option<Target>>,
}
impl EventTree {
    pub fn new(
        entries: impl IntoIterator<Item = (Target, Option<Target>)>,
    ) -> Result<Self, TreeError> {
        let mut tree = Self::default();
        for (target, parent) in entries {
            if target.0 == 0 {
                return Err(TreeError::InvalidTarget);
            }
            if tree.contains(target) {
                return Err(TreeError::Duplicate);
            }
            if tree.parents.len() >= MAX_EVENT_TARGETS {
                return Err(TreeError::Capacity);
            }
            if let Some(p) = parent {
                let path = tree.path(p).ok_or(TreeError::MissingParent)?;
                if path.len() >= MAX_EVENT_DEPTH {
                    return Err(TreeError::Depth);
                }
            }
            tree.parents.insert(target.0, parent);
        }
        Ok(tree)
    }
    pub fn contains(&self, target: Target) -> bool {
        self.parents.contains_key(&target.0)
    }
    /// Target first, root last.
    pub fn path(&self, target: Target) -> Option<Vec<Target>> {
        let mut path = Vec::new();
        let mut next = Some(target);
        while let Some(t) = next {
            if path.len() >= MAX_EVENT_DEPTH {
                return None;
            }
            path.push(t);
            next = *self.parents.get(&t.0)?;
        }
        Some(path)
    }
    pub fn common_ancestor(&self, a: Target, b: Target) -> Option<Target> {
        let b = self.path(b)?;
        self.path(a)?.into_iter().find(|t| b.contains(t))
    }
    /// Convert the low-level router's flat enter/leave into DOM-style
    /// boundary events on each crossed ancestor, excluding shared ancestors.
    pub fn expand_pointer(&self, e: Event, out: &mut Vec<UiEvent>) {
        let Some(mut path) = self.path(e.target) else {
            return;
        };
        if !matches!(e.kind, Kind::Enter | Kind::Leave) {
            out.push(UiEvent::pointer(e));
            return;
        }
        let shared = e
            .related_target
            .and_then(|t| self.path(t))
            .unwrap_or_default();
        path.retain(|t| !shared.contains(t));
        if e.kind == Kind::Enter {
            path.reverse();
        }
        for target in path {
            out.push(UiEvent::pointer(Event { target, ..e }));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    Pointer(Kind),
    Click,
    DoubleClick,
    AuxClick,
    ContextMenu,
}
impl EventKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pointer(k) => k.name(),
            Self::Click => "click",
            Self::DoubleClick => "dblclick",
            Self::AuxClick => "auxclick",
            Self::ContextMenu => "contextmenu",
        }
    }
    pub const fn bubbles(self) -> bool {
        !matches!(self, Self::Pointer(Kind::Enter | Kind::Leave))
    }
    pub const fn cancelable(self) -> bool {
        !matches!(
            self,
            Self::Pointer(
                Kind::Enter | Kind::Leave | Kind::Cancel | Kind::GotCapture | Kind::LostCapture
            )
        )
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiEvent {
    pub kind: EventKind,
    pub target: Target,
    pub related_target: Option<Target>,
    pub sample: Sample,
    /// Consecutive click count, zero for pointer events and context menus.
    pub detail: u8,
}
impl UiEvent {
    pub fn pointer(e: Event) -> Self {
        Self {
            kind: EventKind::Pointer(e.kind),
            target: e.target,
            related_target: e.related_target,
            sample: e.sample,
            detail: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventPhase {
    Capturing,
    AtTarget,
    Bubbling,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DispatchResult {
    pub default_prevented: bool,
    pub propagation_stopped: bool,
}

/// A phase-specific listener invocation. The caller may run its registered
/// listeners in order; stop_immediate_propagation also stops later listeners
/// in that invocation. A passive listener must not prevent the default.
pub struct ListenerEvent<'a> {
    pub event: &'a UiEvent,
    pub current_target: Target,
    pub phase: EventPhase,
    pub capture_listener: bool,
    result: &'a mut DispatchResult,
    immediate: bool,
    passive: bool,
}
impl ListenerEvent<'_> {
    pub fn stop_propagation(&mut self) {
        self.result.propagation_stopped = true;
    }
    pub fn stop_immediate_propagation(&mut self) {
        self.immediate = true;
        self.stop_propagation();
    }
    pub fn immediate_propagation_stopped(&self) -> bool {
        self.immediate
    }
    pub fn set_passive(&mut self, passive: bool) {
        self.passive = passive;
    }
    pub fn prevent_default(&mut self) {
        if !self.passive && self.event.kind.cancelable() {
            self.result.default_prevented = true;
        }
    }
    pub fn default_prevented(&self) -> bool {
        self.result.default_prevented
    }
}

impl EventTree {
    /// Synchronous dispatch through capture, target capture/noncapture, and
    /// bubble. The caller runs its default action only if not prevented.
    /// Listener registration/storage is owned by the receiving UI framework.
    pub fn dispatch(
        &self,
        event: &UiEvent,
        mut listener: impl FnMut(&mut ListenerEvent<'_>),
    ) -> Option<DispatchResult> {
        let path = self.path(event.target)?;
        let mut result = DispatchResult::default();
        let mut invoke = |target, phase, capture_listener, result: &mut DispatchResult| {
            let mut call = ListenerEvent {
                event,
                current_target: target,
                phase,
                capture_listener,
                result,
                immediate: false,
                passive: false,
            };
            listener(&mut call);
        };
        for &target in path[1..].iter().rev() {
            invoke(target, EventPhase::Capturing, true, &mut result);
            if result.propagation_stopped {
                return Some(result);
            }
        }
        invoke(event.target, EventPhase::AtTarget, true, &mut result);
        if result.propagation_stopped {
            return Some(result);
        }
        invoke(event.target, EventPhase::AtTarget, false, &mut result);
        if event.kind.bubbles() && !result.propagation_stopped {
            for &target in &path[1..] {
                invoke(target, EventPhase::Bubbling, false, &mut result);
                if result.propagation_stopped {
                    break;
                }
            }
        }
        Some(result)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GestureConfig {
    pub double_click_ms: f64,
    pub click_slop_px: f32,
}
impl Default for GestureConfig {
    fn default() -> Self {
        Self {
            double_click_ms: 500.,
            click_slop_px: 4.,
        }
    }
}
#[derive(Clone, Copy)]
struct Press {
    target: Target,
    button: i8,
    mask: u16,
    client: [f32; 2],
}
#[derive(Clone, Copy)]
struct PreviousClick {
    target: Target,
    client: [f32; 2],
    time: f64,
    count: u8,
}
#[derive(Clone, Copy)]
struct Track {
    last: Sample,
    press: Option<Press>,
    previous: Option<PreviousClick>,
}
fn near(a: [f32; 2], b: [f32; 2], radius: f32) -> bool {
    (a[0] - b[0]).hypot(a[1] - b[1]) <= radius
}
fn mask(button: i8) -> Option<u16> {
    Some(match button {
        0 => 1,
        1 => 4,
        2 => 2,
        3 => 8,
        4 => 16,
        5 => 32,
        _ => return None,
    })
}

/// One logical event tree and router per admitted connection epoch. Use
/// cancel_all before replacing the tree; never reuse target IDs for unrelated
/// controls in an active gesture. This API is transport-independent.
pub struct DomRouter {
    tree: EventTree,
    pointer: Router,
    tracks: BTreeMap<u32, Track>,
    config: GestureConfig,
}
impl DomRouter {
    pub fn new(tree: EventTree, config: GestureConfig) -> Self {
        let config = GestureConfig {
            double_click_ms: if config.double_click_ms.is_finite() {
                config.double_click_ms.clamp(0., 2000.)
            } else {
                500.
            },
            click_slop_px: if config.click_slop_px.is_finite() {
                config.click_slop_px.clamp(0., 64.)
            } else {
                4.
            },
        };
        Self {
            tree,
            pointer: Router::default(),
            tracks: BTreeMap::new(),
            config,
        }
    }
    pub fn tree(&self) -> &EventTree {
        &self.tree
    }
    pub fn set_pointer_capture(&mut self, id: u32, target: Target) -> bool {
        self.tree.contains(target) && self.pointer.set_pointer_capture(id, target)
    }
    pub fn release_pointer_capture(&mut self, id: u32, target: Target) -> bool {
        self.pointer.release_pointer_capture(id, target)
    }
    pub fn has_pointer_capture(&self, id: u32, target: Target) -> bool {
        self.pointer.has_pointer_capture(id, target)
    }
    /// Feed every sample, including motion with no hit. The configured slop
    /// suppresses accidental clicks after a drag. Chords are pointer events
    /// but do not synthesize clicks in this single-button gesture policy.
    pub fn route(&mut self, sample: Sample, hit: Option<Target>) -> Vec<UiEvent> {
        if !sample.valid() || hit.is_some_and(|t| !self.tree.contains(t)) {
            return Vec::new();
        }
        if !self.tracks.contains_key(&sample.pointer_id) {
            if self.tracks.len() >= MAX_POINTERS
                || (sample.pointer_type == PointerType::Touch && sample.buttons == 0)
            {
                return Vec::new();
            }
        }
        let track = self.tracks.entry(sample.pointer_id).or_insert(Track {
            last: Sample {
                buttons: 0,
                ..sample
            },
            press: None,
            previous: None,
        });
        if track.last.pointer_type != sample.pointer_type
            || sample.timestamp_ms < track.last.timestamp_ms
        {
            return Vec::new();
        }
        if track.press.is_some_and(|p| {
            !near(p.client, sample.client, self.config.click_slop_px)
                || (sample.buttons != 0 && sample.buttons != p.mask)
        }) {
            track.press = None;
            track.previous = None;
        }
        // A new press without a hit is not part of a click sequence.
        if track.last.buttons == 0 && sample.buttons != 0 && hit.is_none() {
            track.previous = None;
        }
        let events = self.pointer.route(sample, hit);
        let mut out = Vec::new();
        let mut gestures = Vec::new();
        for e in events {
            self.tree.expand_pointer(e, &mut out);
            match e.kind {
                Kind::Down => {
                    track.press = mask(sample.button)
                        .filter(|&m| m == sample.buttons && sample.is_primary)
                        .map(|m| Press {
                            target: e.target,
                            button: sample.button,
                            mask: m,
                            client: sample.client,
                        });
                    if track.press.is_none() || sample.button != 0 {
                        track.previous = None;
                    }
                }
                Kind::Up => {
                    let click_target = track
                        .press
                        .take()
                        .filter(|p| p.button == sample.button)
                        .and_then(|p| self.tree.common_ancestor(p.target, e.target));
                    if let Some(target) = click_target {
                        let kind = if sample.button == 0 {
                            EventKind::Click
                        } else {
                            EventKind::AuxClick
                        };
                        let count = if kind == EventKind::Click {
                            track
                                .previous
                                .filter(|p| {
                                    p.target == target
                                        && sample.timestamp_ms - p.time
                                            <= self.config.double_click_ms
                                        && near(p.client, sample.client, self.config.click_slop_px)
                                })
                                .map_or(1, |p| p.count.saturating_add(1))
                        } else {
                            1
                        };
                        let click = UiEvent {
                            kind,
                            target,
                            related_target: None,
                            sample,
                            detail: count,
                        };
                        gestures.push(click);
                        if kind == EventKind::Click {
                            track.previous = Some(PreviousClick {
                                target,
                                client: sample.client,
                                time: sample.timestamp_ms,
                                count,
                            });
                            if count == 2 {
                                gestures.push(UiEvent {
                                    kind: EventKind::DoubleClick,
                                    ..click
                                });
                            }
                        } else {
                            track.previous = None;
                            if sample.button == 2 {
                                gestures.push(UiEvent {
                                    kind: EventKind::ContextMenu,
                                    detail: 0,
                                    ..click
                                });
                            }
                        }
                    } else {
                        track.previous = None;
                    }
                }
                Kind::Cancel => {
                    track.press = None;
                    track.previous = None;
                }
                _ => {}
            }
        }
        // An up outside every target may have produced no pointerup event.
        if track.last.buttons != 0 && sample.buttons == 0 && track.press.take().is_some() {
            track.previous = None;
        }
        track.last = sample;
        if sample.pointer_type == PointerType::Touch && sample.buttons == 0 {
            self.tracks.remove(&sample.pointer_id);
        }
        out.extend(gestures);
        out
    }
    pub fn cancel(&mut self, id: u32) -> Vec<UiEvent> {
        self.tracks.remove(&id);
        let mut out = Vec::new();
        for e in self.pointer.cancel(id) {
            self.tree.expand_pointer(e, &mut out);
        }
        out
    }
    pub fn cancel_all(&mut self) -> Vec<UiEvent> {
        let ids: Vec<_> = self.tracks.keys().copied().collect();
        ids.into_iter().flat_map(|id| self.cancel(id)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tree() -> EventTree {
        EventTree::new([
            (Target(1), None),
            (Target(2), Some(Target(1))),
            (Target(3), Some(Target(2))),
            (Target(4), Some(Target(2))),
            (Target(5), Some(Target(1))),
        ])
        .unwrap()
    }
    fn sample(button: i8, buttons: u16, time: f64, x: f32) -> Sample {
        Sample {
            pointer_id: 1,
            pointer_type: PointerType::Mouse,
            is_primary: true,
            client: [x, 20.],
            canvas: [x, 20.],
            button,
            buttons,
            pressure: if buttons == 0 { 0. } else { 0.5 },
            width: 1.,
            height: 1.,
            tilt_x: 0,
            tilt_y: 0,
            twist: 0,
            modifiers: 0,
            timestamp_ms: time,
        }
    }
    fn event(kind: EventKind) -> UiEvent {
        UiEvent {
            kind,
            target: Target(3),
            related_target: None,
            sample: sample(-1, 0, 1., 10.),
            detail: 0,
        }
    }
    fn gestures(events: &[UiEvent]) -> Vec<(EventKind, Target, u8)> {
        events
            .iter()
            .filter(|e| !matches!(e.kind, EventKind::Pointer(_)))
            .map(|e| (e.kind, e.target, e.detail))
            .collect()
    }
    #[test]
    fn event_tree_rejects_invalid_topology_and_depth() {
        assert_eq!(
            EventTree::new([(Target(0), None)]).unwrap_err(),
            TreeError::InvalidTarget
        );
        assert_eq!(
            EventTree::new([(Target(1), Some(Target(1)))]).unwrap_err(),
            TreeError::MissingParent
        );
        assert_eq!(
            EventTree::new([(Target(1), None), (Target(1), None)]).unwrap_err(),
            TreeError::Duplicate
        );
        assert_eq!(
            EventTree::new((1..=33).map(|i| (Target(i), (i > 1).then(|| Target(i - 1)))))
                .unwrap_err(),
            TreeError::Depth
        );
        assert_eq!(
            EventTree::new((1..=257).map(|i| (Target(i), None))).unwrap_err(),
            TreeError::Capacity
        );
    }
    #[test]
    fn capture_target_bubble_and_noncancelable_events() {
        let t = tree();
        let mut seen = Vec::new();
        let result = t
            .dispatch(&event(EventKind::Click), |e| {
                seen.push((e.current_target.0, e.phase, e.capture_listener));
                if e.current_target == Target(3) && !e.capture_listener {
                    e.prevent_default();
                }
            })
            .unwrap();
        use EventPhase::*;
        assert_eq!(
            seen,
            [
                (1, Capturing, true),
                (2, Capturing, true),
                (3, AtTarget, true),
                (3, AtTarget, false),
                (2, Bubbling, false),
                (1, Bubbling, false)
            ]
        );
        assert!(result.default_prevented);
        seen.clear();
        let result = t
            .dispatch(&event(EventKind::Pointer(Kind::Enter)), |e| {
                seen.push((e.current_target.0, e.phase, e.capture_listener));
                e.prevent_default();
            })
            .unwrap();
        assert_eq!(seen.len(), 4);
        assert!(!result.default_prevented);
        let result = t
            .dispatch(&event(EventKind::Click), |e| {
                e.set_passive(true);
                e.prevent_default();
                e.stop_immediate_propagation();
                assert!(e.immediate_propagation_stopped());
            })
            .unwrap();
        assert!(!result.default_prevented && result.propagation_stopped);
        let mut count = 0;
        let _ = t.dispatch(&event(EventKind::Click), |e| {
            count += 1;
            if e.current_target == Target(2) {
                e.stop_propagation();
            }
        });
        assert_eq!(count, 2);
    }
    #[test]
    fn hover_crossing_excludes_shared_ancestors() {
        let mut r = DomRouter::new(tree(), Default::default());
        let events = r.route(sample(-1, 0, 1., 10.), Some(Target(3)));
        let entered = events
            .iter()
            .filter(|e| e.kind == EventKind::Pointer(Kind::Enter))
            .map(|e| e.target.0)
            .collect::<Vec<_>>();
        assert_eq!(entered, [1, 2, 3]);
        let events = r.route(sample(-1, 0, 2., 12.), Some(Target(4)));
        let boundary = events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::Pointer(Kind::Enter | Kind::Leave)))
            .map(|e| (e.kind, e.target.0))
            .collect::<Vec<_>>();
        assert_eq!(
            boundary,
            [
                (EventKind::Pointer(Kind::Leave), 3),
                (EventKind::Pointer(Kind::Enter), 4)
            ]
        );
        let events = r.route(sample(-1, 0, 3., 15.), None);
        let left = events
            .iter()
            .filter(|e| e.kind == EventKind::Pointer(Kind::Leave))
            .map(|e| e.target.0)
            .collect::<Vec<_>>();
        assert_eq!(left, [4, 2, 1]);
    }
    #[test]
    fn clicks_double_click_common_ancestor_and_context_menu() {
        let mut r = DomRouter::new(tree(), Default::default());
        for (i, time) in [10., 110.].into_iter().enumerate() {
            r.route(sample(0, 1, time, 10.), Some(Target(3)));
            let events = r.route(sample(0, 0, time + 1., 10.), Some(Target(4)));
            let mut expected = vec![(EventKind::Click, Target(2), i as u8 + 1)];
            if i == 1 {
                expected.push((EventKind::DoubleClick, Target(2), 2));
            }
            assert_eq!(gestures(&events), expected);
        }
        r.route(sample(2, 2, 200., 10.), Some(Target(3)));
        assert_eq!(
            gestures(&r.route(sample(2, 0, 201., 10.), Some(Target(3)))),
            [
                (EventKind::AuxClick, Target(3), 1),
                (EventKind::ContextMenu, Target(3), 0)
            ]
        );
    }
    #[test]
    fn no_hit_motion_suppresses_click_and_touch_releases_state() {
        let mut r = DomRouter::new(tree(), Default::default());
        r.route(sample(0, 1, 1., 10.), Some(Target(3)));
        r.route(sample(-1, 1, 2., 90.), None);
        r.route(sample(-1, 1, 3., 10.), None);
        assert!(gestures(&r.route(sample(0, 0, 4., 10.), Some(Target(3)))).is_empty());
        for id in 2..100 {
            let mut down = sample(0, 1, 5., 10.);
            down.pointer_id = id;
            down.pointer_type = PointerType::Touch;
            let mut up = Sample {
                button: 0,
                buttons: 0,
                pressure: 0.,
                timestamp_ms: 6.,
                ..down
            };
            assert!(r.route(up, Some(Target(3))).is_empty());
            assert!(!r.route(down, Some(Target(3))).is_empty());
            up.timestamp_ms = 7.;
            assert_eq!(
                gestures(&r.route(up, Some(Target(3)))),
                [(EventKind::Click, Target(3), 1)]
            );
        }
        assert_eq!(r.tracks.len(), 1);
    }
    #[test]
    fn drag_chords_cancel_stale_samples_and_capture() {
        let mut r = DomRouter::new(tree(), Default::default());
        r.route(sample(0, 1, 1., 10.), Some(Target(3)));
        assert!(!r.set_pointer_capture(1, Target(999)));
        assert!(r.set_pointer_capture(1, Target(3)));
        let events = r.route(sample(-1, 1, 2., 50.), None);
        assert!(
            events
                .iter()
                .any(|e| e.kind == EventKind::Pointer(Kind::GotCapture))
        );
        assert!(r.route(sample(-1, 1, 1., 10.), None).is_empty());
        assert!(gestures(&r.route(sample(0, 0, 3., 10.), None)).is_empty());
        assert!(!r.has_pointer_capture(1, Target(3)));
        r.route(sample(0, 1, 4., 10.), Some(Target(3)));
        r.route(sample(2, 3, 5., 10.), Some(Target(3)));
        r.route(sample(2, 1, 6., 10.), Some(Target(3)));
        assert!(gestures(&r.route(sample(0, 0, 7., 10.), Some(Target(3)))).is_empty());
        r.route(sample(0, 1, 8., 10.), Some(Target(3)));
        assert!(gestures(&r.cancel_all()).is_empty());
        assert!(gestures(&r.route(sample(0, 0, 9., 10.), Some(Target(3)))).is_empty());
    }
}
