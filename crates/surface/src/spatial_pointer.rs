//! Transport-independent pointer routing for native spatial cogs.
//! DOM-inspired event names and button masks; coordinates are supplied by the
//! compositor, not trusted child code. No platform input injection.
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerType {
    Mouse,
    Pen,
    Touch,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Over,
    Enter,
    Down,
    Move,
    Up,
    Cancel,
    Out,
    Leave,
    GotCapture,
    LostCapture,
}
impl Kind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Over => "pointerover",
            Self::Enter => "pointerenter",
            Self::Down => "pointerdown",
            Self::Move => "pointermove",
            Self::Up => "pointerup",
            Self::Cancel => "pointercancel",
            Self::Out => "pointerout",
            Self::Leave => "pointerleave",
            Self::GotCapture => "gotpointercapture",
            Self::LostCapture => "lostpointercapture",
        }
    }
}
/// Target identity is scoped to one admitted cog instance and connection epoch.
/// The caller must discard the router when that epoch ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target(pub u32);
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub pointer_id: u32,
    pub pointer_type: PointerType,
    pub is_primary: bool,
    pub client: [f32; 2],
    /// Logical cog canvas coordinates, which may be outside during capture.
    pub canvas: [f32; 2],
    pub button: i8,
    pub buttons: u16,
    pub pressure: f32,
    pub width: f32,
    pub height: f32,
    pub tilt_x: i8,
    pub tilt_y: i8,
    pub twist: u16,
    pub modifiers: u8,
    pub timestamp_ms: f64,
}
impl Sample {
    pub fn valid(self) -> bool {
        self.pointer_id != 0
            && self
                .client
                .into_iter()
                .chain(self.canvas)
                .all(|v| v.is_finite() && v.abs() <= 1_000_000.)
            && (-1..=5).contains(&self.button)
            && self.buttons & !63 == 0
            && (0. ..=1.).contains(&self.pressure)
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.
            && self.height > 0.
            && (-90..=90).contains(&self.tilt_x)
            && (-90..=90).contains(&self.tilt_y)
            && self.twist < 360
            && self.modifiers & !15 == 0
            && self.timestamp_ms.is_finite()
            && self.timestamp_ms >= 0.
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Event {
    pub kind: Kind,
    pub target: Target,
    pub related_target: Option<Target>,
    pub sample: Sample,
}
#[derive(Debug, Clone, Copy)]
struct State {
    last: Sample,
    hover: Option<Target>,
    capture: Option<Target>,
    pending: Option<Target>,
    hit: Option<Target>,
}
/// Flat-target routing. DOM ancestor propagation is intentionally left to the
/// receiving UI tree; the compositor's transform groups are not DOM elements.
#[derive(Default)]
pub struct Router {
    pointers: BTreeMap<u32, State>,
}
fn emit(
    out: &mut Vec<Event>,
    kind: Kind,
    target: Option<Target>,
    related_target: Option<Target>,
    sample: Sample,
) {
    if let Some(target) = target {
        out.push(Event {
            kind,
            target,
            related_target,
            sample,
        });
    }
}
fn boundary(state: &mut State, next: Option<Target>, sample: Sample, out: &mut Vec<Event>) {
    if state.hover == next {
        return;
    }
    emit(out, Kind::Out, state.hover, next, sample);
    emit(out, Kind::Leave, state.hover, next, sample);
    emit(out, Kind::Over, next, state.hover, sample);
    emit(out, Kind::Enter, next, state.hover, sample);
    state.hover = next;
}
fn capture(state: &mut State, sample: Sample, out: &mut Vec<Event>) {
    if state.capture != state.pending {
        emit(out, Kind::LostCapture, state.capture, None, sample);
        state.capture = state.pending;
        emit(out, Kind::GotCapture, state.capture, None, sample);
    }
}
impl Router {
    /// The caller must verify target is an admitted live node in this cog.
    /// Requests take effect before dispatch of the next pointer event.
    pub fn set_pointer_capture(&mut self, id: u32, target: Target) -> bool {
        if let Some(s) = self.pointers.get_mut(&id) {
            if s.last.buttons != 0 && target.0 != 0 {
                s.pending = Some(target);
                return true;
            }
        }
        false
    }
    pub fn release_pointer_capture(&mut self, id: u32, target: Target) -> bool {
        if let Some(s) = self.pointers.get_mut(&id) {
            if s.pending == Some(target) {
                s.pending = None;
                return true;
            }
        }
        false
    }
    pub fn has_pointer_capture(&self, id: u32, target: Target) -> bool {
        self.pointers
            .get(&id)
            .is_some_and(|s| s.pending == Some(target))
    }
    /// Feed ordered samples, including button changes. Mouse chord changes
    /// are move events, with down/up reserved for first/last button transitions.
    pub fn route(&mut self, sample: Sample, hit: Option<Target>) -> Vec<Event> {
        let mut out = Vec::new();
        if !sample.valid() || hit == Some(Target(0)) {
            return out;
        }
        if !self.pointers.contains_key(&sample.pointer_id) && self.pointers.len() >= 64 {
            return out;
        }
        let state = self
            .pointers
            .entry(sample.pointer_id)
            .or_insert_with(|| State {
                last: Sample {
                    buttons: 0,
                    ..sample
                },
                hover: None,
                capture: None,
                pending: None,
                hit: None,
            });
        if state.last.pointer_type != sample.pointer_type
            || sample.timestamp_ms < state.last.timestamp_ms
        {
            return out;
        }
        state.hit = hit;
        capture(state, sample, &mut out);
        let target = state.capture.or(hit);
        boundary(state, target, sample, &mut out);
        let kind = match (state.last.buttons != 0, sample.buttons != 0) {
            (false, true) => Kind::Down,
            (true, false) => Kind::Up,
            _ => Kind::Move,
        };
        // Direct manipulation devices implicitly capture on contact.
        if kind == Kind::Down && sample.pointer_type == PointerType::Touch {
            state.pending = target;
        }
        emit(&mut out, kind, target, None, sample);
        state.last = sample;
        if kind == Kind::Up {
            state.pending = None;
            capture(state, sample, &mut out);
            boundary(
                state,
                if sample.pointer_type == PointerType::Touch {
                    None
                } else {
                    hit
                },
                sample,
                &mut out,
            );
            if sample.pointer_type == PointerType::Touch {
                self.pointers.remove(&sample.pointer_id);
            }
        }
        out
    }
    /// Focus loss, device removal, or an invalidated target must cancel active
    /// streams; never synthesize a successful release on cancellation.
    pub fn cancel(&mut self, id: u32) -> Vec<Event> {
        let mut out = Vec::new();
        if let Some(mut state) = self.pointers.remove(&id) {
            let sample = Sample {
                buttons: 0,
                button: -1,
                pressure: 0.,
                ..state.last
            };
            if state.last.buttons != 0 {
                emit(
                    &mut out,
                    Kind::Cancel,
                    state.capture.or(state.hover),
                    None,
                    sample,
                );
            }
            state.pending = None;
            capture(&mut state, sample, &mut out);
            boundary(&mut state, None, sample, &mut out);
        }
        out
    }
    pub fn cancel_all(&mut self) -> Vec<Event> {
        let ids: Vec<_> = self.pointers.keys().copied().collect();
        ids.into_iter().flat_map(|id| self.cancel(id)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(button: i8, buttons: u16, time: f64) -> Sample {
        Sample {
            pointer_id: 1,
            pointer_type: PointerType::Mouse,
            is_primary: true,
            client: [20., 30.],
            canvas: [40., 60.],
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
    fn kinds(events: Vec<Event>) -> Vec<Kind> {
        events.into_iter().map(|e| e.kind).collect()
    }
    #[test]
    fn chorded_buttons_and_capture() {
        let mut r = Router::default();
        let a = Target(1);
        let b = Target(2);
        assert_eq!(
            kinds(r.route(sample(0, 1, 1.), Some(a))),
            vec![Kind::Over, Kind::Enter, Kind::Down]
        );
        assert!(r.set_pointer_capture(1, a));
        let events = r.route(sample(2, 3, 2.), Some(b));
        assert_eq!(
            events.iter().map(|e| e.kind).collect::<Vec<_>>(),
            vec![Kind::GotCapture, Kind::Move]
        );
        assert!(events.iter().all(|e| e.target == a));
        assert_eq!(kinds(r.route(sample(0, 2, 3.), None)), vec![Kind::Move]);
        assert_eq!(
            kinds(r.route(sample(2, 0, 4.), Some(b))),
            vec![
                Kind::Up,
                Kind::LostCapture,
                Kind::Out,
                Kind::Leave,
                Kind::Over,
                Kind::Enter
            ]
        );
        assert!(!r.has_pointer_capture(1, a));
    }
    #[test]
    fn cancel_clears_capture_and_never_emits_up() {
        let mut r = Router::default();
        let a = Target(1);
        r.route(sample(0, 1, 1.), Some(a));
        r.set_pointer_capture(1, a);
        r.route(sample(-1, 1, 2.), None);
        assert_eq!(
            kinds(r.cancel(1)),
            vec![Kind::Cancel, Kind::LostCapture, Kind::Out, Kind::Leave]
        );
        assert!(r.cancel_all().is_empty());
    }
    #[test]
    fn touch_implicit_capture_and_release() {
        let mut r = Router::default();
        let a = Target(1);
        let mut s = sample(0, 1, 1.);
        s.pointer_type = PointerType::Touch;
        r.route(s, Some(a));
        assert!(r.has_pointer_capture(1, a));
        s.button = -1;
        s.timestamp_ms = 2.;
        assert_eq!(kinds(r.route(s, None)), vec![Kind::GotCapture, Kind::Move]);
        s.button = 0;
        s.buttons = 0;
        s.pressure = 0.;
        s.timestamp_ms = 3.;
        assert_eq!(
            kinds(r.route(s, None)),
            vec![Kind::Up, Kind::LostCapture, Kind::Out, Kind::Leave]
        );
        assert!(!r.has_pointer_capture(1, a));
    }
    #[test]
    fn rejects_invalid_samples() {
        let mut r = Router::default();
        let mut s = sample(0, 1, 1.);
        s.canvas[0] = f32::NAN;
        assert!(r.route(s, Some(Target(1))).is_empty());
        assert!(r.cancel_all().is_empty());
    }
}
