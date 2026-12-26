//! Primary-mouse capture bridge for opt-in spatial controls. The press-time
//! plane stays fixed while the Cog updates geometry underneath the pointer.
use crate::{Hit, Part};
use bevy::prelude::*;
use std::{collections::VecDeque, sync::OnceLock, time::Instant};
use wyndlet_surface::{
    spatial_graph::Rigid,
    spatial_pointer::{Event, Kind, PointerType, Router, Sample, Target},
    spatial_pointer_wire::{self as pointer, HitGeometry, PointerFrame},
    spatial_ui::Scene,
};

pub(crate) fn is_control(hit: Hit) -> bool {
    matches!(hit.part, Part::Spatial { node, .. } if pointer::is_drag_control(node))
}

pub(crate) fn modifiers(keys: &ButtonInput<KeyCode>) -> u8 {
    use KeyCode::*;
    [(ShiftLeft, ShiftRight), (ControlLeft, ControlRight), (AltLeft, AltRight), (SuperLeft, SuperRight)]
        .into_iter().enumerate().fold(0, |bits, (i, (a, b))| {
            bits | (u8::from(keys.pressed(a) || keys.pressed(b)) << i)
        })
}

fn timestamp_ms() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.
}

/// Preserve ordered lifecycle events. Only adjacent unsent pointermove
/// samples may be replaced. A single primary-button gesture has at most nine
/// queued events, irrespective of the host motion frequency.
#[derive(Default)]
struct Pending {
    events: VecDeque<(Event, Option<HitGeometry>)>,
}
impl Pending {
    fn push(&mut self, event: Event, geometry: Option<HitGeometry>) {
        if event.kind == Kind::Move && self.events.back().is_some_and(|(last, _)| {
            last.kind == Kind::Move && last.target == event.target && last.sample.pointer_id == event.sample.pointer_id
        }) {
            self.events.pop_back();
        }
        self.events.push_back((event, geometry));
        debug_assert!(self.events.len() <= 9);
    }
    fn front(&self, revision: u64) -> Option<PointerFrame> {
        self.events.front().map(|&(event, geometry)| PointerFrame { revision, event, geometry })
    }
    fn sent(&mut self) { self.events.pop_front(); }
}

struct Plane {
    solid: GlobalTransform,
    center: [f32; 3],
    axes: Rigid,
    extent: [f32; 3],
}
impl Plane {
    fn geometry(&self, camera: (&Camera, &GlobalTransform), cursor: Vec2) -> Option<HitGeometry> {
        let ray = camera.0.viewport_to_world(camera.1, cursor).ok()?;
        // The displayed solid is a unit cube transformed by the compositor.
        // Map its normalized coordinates back into the validated Cog pose.
        let inverse = self.solid.affine().inverse();
        let o = inverse.transform_point3(ray.origin).to_array();
        let d = inverse.transform_vector3(*ray.direction).to_array();
        let scaled = |v: [f32; 3]| std::array::from_fn(|i| v[i] * self.extent[i] * 2.);
        let origin_delta = self.axes.direction(scaled(o));
        let origin = std::array::from_fn(|i| self.center[i] + origin_delta[i]);
        let direction = self.axes.direction(scaled(d));
        pointer::project_front(self.center, self.axes, self.extent, origin, direction)
    }
}

/// Same rest-space coordinates as captured pointer frames, without capture.
pub(crate) fn canvas_at(scene: &Scene, node: u32, solid: &GlobalTransform,
    camera: (&Camera, &GlobalTransform), cursor: Vec2) -> Option<[f32;2]> {
    let n=scene.nodes.iter().find(|n|n.id==node && n.actionable)?;
    let transforms=scene.transforms().ok()?;
    let (center,axes,extent)=n.placed(*transforms.get(&n.parent)?);
    let g=Plane {solid:*solid,center,axes,extent}.geometry(camera,cursor)?;
    Some([g.position[0]+500.,280.-g.position[1]])
}

pub(crate) struct Drag {
    pub(crate) hit: Hit,
    target: Target,
    plane: Plane,
    router: Router,
    pending: Pending,
    active: bool,
    last: Sample,
}
impl Drag {
    pub(crate) fn begin(hit: Hit, scene: &Scene, solid: &GlobalTransform,
        camera: (&Camera, &GlobalTransform), cursor: Vec2, modifiers: u8) -> Option<Self> {
        let Part::Spatial { revision, node, .. } = hit.part else { return None; };
        if scene.revision != revision || !pointer::is_drag_control(node) { return None; }
        let n = scene.nodes.iter().find(|n| n.id == node && n.actionable)?;
        let transforms = scene.transforms().ok()?;
        let (center, axes, extent) = n.placed(*transforms.get(&n.parent)?);
        let plane = Plane { solid: *solid, center, axes, extent };
        let geometry = plane.geometry(camera, cursor)?;
        let target = Target(node);
        let sample = Sample {
            pointer_id: 1, pointer_type: PointerType::Mouse, is_primary: true,
            client: cursor.to_array(), canvas: [geometry.position[0]+500., 280.-geometry.position[1]],
            button: 0, buttons: 1, pressure: 0.5, width: 1., height: 1.,
            tilt_x: 0, tilt_y: 0, twist: 0, modifiers, timestamp_ms: timestamp_ms(),
        };
        if !sample.valid() { return None; }
        let mut router = Router::default();
        let mut pending = Pending::default();
        for event in router.route(sample, Some(target)) { pending.push(event, Some(geometry)); }
        if !router.set_pointer_capture(1, target) { return None; }
        Some(Self { hit, target, plane, router, pending, active: true, last: sample })
    }
    pub(crate) fn active(&self) -> bool { self.active }
    pub(crate) fn front(&self, revision: u64) -> Option<PointerFrame> { self.pending.front(revision) }
    pub(crate) fn sent(&mut self) { self.pending.sent(); }
    pub(crate) fn sample(&mut self, camera: (&Camera, &GlobalTransform), cursor: Vec2,
        modifiers: u8, released: bool, over: bool) {
        if !self.active { return; }
        let geometry = self.plane.geometry(camera, cursor);
        // A parallel ray cannot supply a new position. A release must still
        // clear capture; use the last canvas point with no hit geometry.
        if !released && geometry.is_none() { return; }
        let sample = Sample {
            client: cursor.to_array(),
            canvas: geometry.map_or(self.last.canvas, |g| [g.position[0]+500., 280.-g.position[1]]),
            button: if released { 0 } else { -1 }, buttons: if released { 0 } else { 1 },
            pressure: if released { 0. } else { 0.5 }, modifiers, timestamp_ms: timestamp_ms(),
            ..self.last
        };
        if !sample.valid() { if released { self.cancel(); } return; }
        if !released && sample.client == self.last.client && sample.modifiers == self.last.modifiers { return; }
        for event in self.router.route(sample, over.then_some(self.target)) {
            self.pending.push(event, geometry);
        }
        self.last = sample;
        if released { self.active = false; }
    }
    pub(crate) fn cancel(&mut self) {
        if !self.active { return; }
        for event in self.router.cancel(1) { self.pending.push(event, None); }
        self.active = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(button: i8, buttons: u16, time: f64) -> Sample {
        Sample { pointer_id: 1, pointer_type: PointerType::Mouse, is_primary: true,
            client: [time as f32, 0.], canvas: [time as f32, 0.], button, buttons,
            pressure: if buttons == 0 {0.} else {0.5}, width: 1., height: 1., tilt_x: 0,
            tilt_y: 0, twist: 0, modifiers: 0, timestamp_ms: time }
    }
    #[test]
    fn burst_keeps_latest_move_and_all_lifecycle_events() {
        let mut router = Router::default();
        let mut pending = Pending::default();
        let target = Target(pointer::DRAG_CONTROL_BASE);
        for e in router.route(sample(0,1,0.),Some(target)) { pending.push(e,None); }
        assert!(router.set_pointer_capture(1,target));
        for i in 1..=1000 {
            for e in router.route(sample(-1,1,i as f64),None) { pending.push(e,None); }
        }
        for e in router.route(sample(0,0,1001.),None) { pending.push(e,None); }
        let expected = [Kind::Over, Kind::Enter, Kind::Down, Kind::GotCapture, Kind::Move, Kind::Up,
            Kind::LostCapture, Kind::Out, Kind::Leave];
        for (i, kind) in expected.into_iter().enumerate() {
            let f = pending.front(i as u64+1).unwrap();
            assert_eq!(f.event.kind,kind);
            assert_eq!(f.revision,i as u64+1);
            if kind == Kind::Move { assert_eq!(f.event.sample.timestamp_ms,1000.); }
            pending.sent();
        }
        assert!(pending.front(10).is_none());
    }
    #[test]
    fn cancellation_keeps_terminal_event_without_synthetic_up() {
        let mut router = Router::default();
        let mut pending = Pending::default();
        let target = Target(pointer::DRAG_CONTROL_BASE);
        for e in router.route(sample(0,1,1.),Some(target)) { pending.push(e,None); }
        router.set_pointer_capture(1,target);
        for e in router.route(sample(-1,1,2.),None) { pending.push(e,None); }
        for e in router.cancel(1) { pending.push(e,None); }
        let kinds = pending.events.iter().map(|(e,_)| e.kind).collect::<Vec<_>>();
        assert!(kinds.contains(&Kind::Cancel));
        assert!(kinds.contains(&Kind::LostCapture));
        assert!(!kinds.contains(&Kind::Up));
    }
}
