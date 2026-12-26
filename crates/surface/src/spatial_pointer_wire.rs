//! Versioned pointer-event frames for spatial Cogs. WYP1 is distinct from
//! legacy WYC1 activation messages. Hosts must negotiate support before sending
//! pointer frames; the old command decoder and WYS1/WYS2 scenes are unchanged.
use crate::spatial_graph::Rigid;
use crate::spatial_pointer::{Event, Kind, PointerType, Sample, Target};
use crate::spatial_ui::{self, Command, Node, Scene};
use std::io::{self, Read, Write};

const MAGIC: &[u8; 4] = b"WYP1";
const MAX_COORD: f32 = 1_000_000.;
const MAX_PACKET: usize = 104;

/// Reserved actionable node IDs opt a Cog into primary-mouse drag delivery.
/// Old Cogs never publish this range, so they continue receiving WYC1 only.
/// A control must retain its identity until the gesture ends; no row-slot IDs.
pub const DRAG_CONTROL_BASE: u32 = 0x4000_0000;
pub const DRAG_CONTROL_END: u32 = DRAG_CONTROL_BASE + 0xffff;
/// A non-actionable scene badge advertises WYE1 support without a handshake.
/// Surviving older Cog processes do not publish this ID.
pub const ROOT_INPUT_NODE: u32 = DRAG_CONTROL_END + 1;
pub fn is_drag_control(id: u32) -> bool {
    (DRAG_CONTROL_BASE..=DRAG_CONTROL_END).contains(&id)
}

/// CAP1: an inert, root-owned group carries the application's desired
/// capture state for primary pointer 1. The ordinary WYS2 wire stays intact.
/// Older viewers see an identity transform with no descendants.
pub const CAPTURE_MARKER: u32 = 0x5000_0000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureIntent {
    Legacy,
    Released,
    Requested(Target),
}

pub fn capture_marker(target: Option<Target>) -> io::Result<crate::spatial_graph::Group> {
    let pivot = match target {
        None => [0, 0, 0],
        Some(t) if is_drag_control(t.0) => {
            let [lo, hi] = ((t.0 - DRAG_CONTROL_BASE) as u16).to_le_bytes();
            [u16::from(lo), u16::from(hi), 1]
        }
        Some(_) => return Err(invalid()),
    };
    Ok(crate::spatial_graph::Group {
        id: CAPTURE_MARKER,
        parent: 0,
        pivot,
        translation: [0; 3],
        angles: [0; 3],
    })
}

/// Strictly validate metadata before any target is used. A scene can advertise
/// an intent, but only the viewer can grant capture to its current press.
pub fn capture_intent(scene: &Scene) -> io::Result<CaptureIntent> {
    if scene
        .nodes
        .iter()
        .any(|n| n.id == CAPTURE_MARKER || n.parent == CAPTURE_MARKER)
        || scene.groups.iter().any(|g| g.parent == CAPTURE_MARKER)
    {
        return Err(invalid());
    }
    let mut markers = scene.groups.iter().filter(|g| g.id == CAPTURE_MARKER);
    let Some(g) = markers.next() else {
        return Ok(CaptureIntent::Legacy);
    };
    if markers.next().is_some() || g.parent != 0 || g.translation != [0; 3] || g.angles != [0; 3] {
        return Err(invalid());
    }
    match g.pivot {
        [0, 0, 0] => Ok(CaptureIntent::Released),
        [lo, hi, 1] if lo <= 255 && hi <= 255 => {
            let id = DRAG_CONTROL_BASE + u32::from(u16::from_le_bytes([lo as u8, hi as u8]));
            if !scene.nodes.iter().any(|n| n.id == id && n.actionable) {
                return Err(invalid());
            }
            Ok(CaptureIntent::Requested(Target(id)))
        }
        _ => Err(invalid()),
    }
}

/// Geometry in the Cog's right-handed rest coordinate space (not screen
/// pixels). Local offset is measured from the front face's top-left corner in
/// logical UI units, and is deliberately unclamped during pointer capture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitGeometry {
    pub offset: [f32; 2],
    pub position: [f32; 3],
    pub normal: [f32; 3],
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn finite(values: impl IntoIterator<Item = f32>) -> bool {
    values
        .into_iter()
        .all(|x| x.is_finite() && x.abs() <= MAX_COORD)
}
impl HitGeometry {
    pub fn valid(self) -> bool {
        finite(
            self.offset
                .into_iter()
                .chain(self.position)
                .chain(self.normal),
        ) && (dot(self.normal, self.normal) - 1.).abs() < 0.001
    }
}

/// Project a ray onto the currently displayed node's front face. The supplied
/// pose must be the same resolved pose used for hit testing/rendering. Unlike
/// a box hit, the projection remains useful outside the node during capture.
/// A parallel or backwards ray has no position; callers may still dispatch
/// lifecycle events such as pointercancel with no geometry.
pub fn project_front(
    center: [f32; 3],
    axes: Rigid,
    extent: [f32; 3],
    origin: [f32; 3],
    direction: [f32; 3],
) -> Option<HitGeometry> {
    if !finite(
        center
            .into_iter()
            .chain(origin)
            .chain(direction)
            .chain(extent),
    ) || !finite(axes.axes.into_iter().flatten())
        || extent.iter().any(|&e| e <= 0.)
    {
        return None;
    }
    let [x_axis, y_axis, normal] = axes.axes;
    let denominator = dot(direction, normal);
    if denominator.abs() < 1e-6 {
        return None;
    }
    let front: [f32; 3] = std::array::from_fn(|i| center[i] + normal[i] * extent[2]);
    let difference = std::array::from_fn(|i| front[i] - origin[i]);
    let t = dot(difference, normal) / denominator;
    if !t.is_finite() || t < 0. {
        return None;
    }
    let position = std::array::from_fn(|i| origin[i] + direction[i] * t);
    let delta = std::array::from_fn(|i| position[i] - front[i]);
    let result = HitGeometry {
        offset: [
            dot(delta, x_axis) + extent[0],
            extent[1] - dot(delta, y_axis),
        ],
        position,
        normal,
    };
    result.valid().then_some(result)
}

/// Convenience for non-animated scenes. Animated viewers should pass their
/// sampled pose directly to project_front instead of the scene's target pose.
pub fn project_node(
    node: &Node,
    parent: Rigid,
    origin: [f32; 3],
    direction: [f32; 3],
) -> Option<HitGeometry> {
    let (center, axes, extent) = node.placed(parent);
    project_front(center, axes, extent, origin, direction)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerFrame {
    /// Revision of the displayed scene from which target identities originate.
    pub revision: u64,
    pub event: Event,
    pub geometry: Option<HitGeometry>,
}
impl PointerFrame {
    pub fn valid(self) -> bool {
        self.revision != 0
            && self.event.target.0 != 0
            && self.event.target.0 != spatial_ui::POLL_NODE
            && self
                .event
                .related_target
                .is_none_or(|t| t.0 != 0 && t.0 != spatial_ui::POLL_NODE && t != self.event.target)
            && self.event.sample.valid()
            && self.geometry.is_none_or(HitGeometry::valid)
    }
    /// Reject stale or unadvertised IDs at the connection boundary. This does
    /// not replace host capture ownership or the Cog's own authorization checks.
    pub fn admitted(self, scene: &Scene) -> bool {
        self.valid()
            && self.revision == scene.revision
            && scene
                .nodes
                .iter()
                .any(|n| n.id == self.event.target.0 && n.actionable)
            && self
                .event
                .related_target
                .is_none_or(|t| scene.nodes.iter().any(|n| n.id == t.0 && n.actionable))
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid spatial pointer frame")
}
fn kind_code(kind: Kind) -> u8 {
    match kind {
        Kind::Over => 0,
        Kind::Enter => 1,
        Kind::Down => 2,
        Kind::Move => 3,
        Kind::Up => 4,
        Kind::Cancel => 5,
        Kind::Out => 6,
        Kind::Leave => 7,
        Kind::GotCapture => 8,
        Kind::LostCapture => 9,
    }
}
fn parse_kind(n: u8) -> io::Result<Kind> {
    Ok(match n {
        0 => Kind::Over,
        1 => Kind::Enter,
        2 => Kind::Down,
        3 => Kind::Move,
        4 => Kind::Up,
        5 => Kind::Cancel,
        6 => Kind::Out,
        7 => Kind::Leave,
        8 => Kind::GotCapture,
        9 => Kind::LostCapture,
        _ => return Err(invalid()),
    })
}
fn take<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    r.read_exact(&mut bytes)?;
    Ok(bytes)
}
fn f32_read(r: &mut impl Read) -> io::Result<f32> {
    Ok(f32::from_le_bytes(take(r)?))
}
fn f32s<const N: usize>(r: &mut impl Read) -> io::Result<[f32; N]> {
    let mut values = [0.; N];
    for v in &mut values {
        *v = f32_read(r)?;
    }
    Ok(values)
}

/// All fields are little-endian; no attacker-controlled allocation or length.
/// Layout: magic(4), revision(8), target/related/pointer id(12), kind/device/
/// flags/button/buttons/tilt/twist/modifiers/reserved(12), timestamp(8),
/// client/canvas/pressure/contact(28), geometry(32). Geometry flag determines
/// whether the final eight floats are present semantically; otherwise zero.
pub fn write_pointer(mut w: impl Write, frame: PointerFrame) -> io::Result<()> {
    if !frame.valid() {
        return Err(invalid());
    }
    let e = frame.event;
    let s = e.sample;
    let mut bytes = Vec::with_capacity(MAX_PACKET);
    bytes.extend(MAGIC);
    bytes.extend(frame.revision.to_le_bytes());
    for n in [
        e.target.0,
        e.related_target.map_or(0, |t| t.0),
        s.pointer_id,
    ] {
        bytes.extend(n.to_le_bytes());
    }
    let device = match s.pointer_type {
        PointerType::Mouse => 0,
        PointerType::Pen => 1,
        PointerType::Touch => 2,
    };
    let flags = u8::from(s.is_primary) | (u8::from(frame.geometry.is_some()) << 1);
    bytes.extend([kind_code(e.kind), device, flags, s.button as u8]);
    bytes.extend(s.buttons.to_le_bytes());
    bytes.extend([s.tilt_x as u8, s.tilt_y as u8]);
    bytes.extend(s.twist.to_le_bytes());
    bytes.extend([s.modifiers, 0]);
    bytes.extend(s.timestamp_ms.to_le_bytes());
    for x in s
        .client
        .into_iter()
        .chain(s.canvas)
        .chain([s.pressure, s.width, s.height])
    {
        bytes.extend(x.to_le_bytes());
    }
    let g = frame.geometry.unwrap_or(HitGeometry {
        offset: [0.; 2],
        position: [0.; 3],
        normal: [0.; 3],
    });
    for x in g.offset.into_iter().chain(g.position).chain(g.normal) {
        bytes.extend(x.to_le_bytes());
    }
    debug_assert_eq!(bytes.len(), MAX_PACKET);
    w.write_all(&bytes)?;
    w.flush()
}
fn read_body(mut r: impl Read) -> io::Result<PointerFrame> {
    let revision = u64::from_le_bytes(take(&mut r)?);
    let target = Target(u32::from_le_bytes(take(&mut r)?));
    let related = u32::from_le_bytes(take(&mut r)?);
    let pointer_id = u32::from_le_bytes(take(&mut r)?);
    let [kind, device, flags, button] = take(&mut r)?;
    let pointer_type = match device {
        0 => PointerType::Mouse,
        1 => PointerType::Pen,
        2 => PointerType::Touch,
        _ => return Err(invalid()),
    };
    if flags & !3 != 0 {
        return Err(invalid());
    }
    let buttons = u16::from_le_bytes(take(&mut r)?);
    let [tilt_x, tilt_y] = take(&mut r)?;
    let twist = u16::from_le_bytes(take(&mut r)?);
    let [modifiers, reserved] = take(&mut r)?;
    if reserved != 0 {
        return Err(invalid());
    }
    let timestamp_ms = f64::from_le_bytes(take(&mut r)?);
    let client = f32s(&mut r)?;
    let canvas = f32s(&mut r)?;
    let [pressure, width, height] = f32s(&mut r)?;
    let offset = f32s(&mut r)?;
    let position = f32s(&mut r)?;
    let normal = f32s(&mut r)?;
    let geometry = if flags & 2 != 0 {
        Some(HitGeometry {
            offset,
            position,
            normal,
        })
    } else {
        if offset
            .into_iter()
            .chain(position)
            .chain(normal)
            .any(|n| n.to_bits() != 0)
        {
            return Err(invalid());
        }
        None
    };
    let frame = PointerFrame {
        revision,
        geometry,
        event: Event {
            kind: parse_kind(kind)?,
            target,
            related_target: (related != 0).then_some(Target(related)),
            sample: Sample {
                pointer_id,
                pointer_type,
                is_primary: flags & 1 != 0,
                client,
                canvas,
                button: button as i8,
                buttons,
                pressure,
                width,
                height,
                tilt_x: tilt_x as i8,
                tilt_y: tilt_y as i8,
                twist,
                modifiers,
                timestamp_ms,
            },
        },
    };
    if !frame.valid() {
        return Err(invalid());
    }
    Ok(frame)
}

/// Scroll destinations are stable regions, not recycled row/card IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ScrollRegion {
    Tree = 1,
    Gallery = 2,
}

/// DOM WheelEvent.deltaMode values. The host preserves the device's units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DeltaMode {
    Pixel = 0,
    Line = 1,
    Page = 2,
}

/// The navigation-key subset of KeyboardEvent.key. These keys have identical
/// key/code names except for Space (key=" ", code="Space").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NavigationKey {
    ArrowLeft = 1,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Space,
    Backspace,
}
impl NavigationKey {
    pub fn code(self) -> &'static str {
        match self {
            Self::ArrowLeft => "ArrowLeft",
            Self::ArrowRight => "ArrowRight",
            Self::ArrowUp => "ArrowUp",
            Self::ArrowDown => "ArrowDown",
            Self::PageUp => "PageUp",
            Self::PageDown => "PageDown",
            Self::Home => "Home",
            Self::End => "End",
            Self::Enter => "Enter",
            Self::Space => "Space",
            Self::Backspace => "Backspace",
        }
    }
    pub fn key(self) -> &'static str {
        if self == Self::Space {
            " "
        } else {
            self.code()
        }
    }
    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::ArrowLeft,
            2 => Self::ArrowRight,
            3 => Self::ArrowUp,
            4 => Self::ArrowDown,
            5 => Self::PageUp,
            6 => Self::PageDown,
            7 => Self::Home,
            8 => Self::End,
            9 => Self::Enter,
            10 => Self::Space,
            11 => Self::Backspace,
            _ => return None,
        })
    }
}

/// WYE1 input: wheel or navigation key, scoped to the admitted Cog root.
/// Modifiers use the same shift/ctrl/alt/meta bit order as WYP1.
/// Positive wheel deltas mean right/down, as in the DOM, not Bevy's scroll sign.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MousePhase {
    LeftDown = 4,
    LeftUp = 5,
    RightDown = 6,
    RightUp = 7,
    Cancel = 8,
}
impl MousePhase {
    pub fn down(self) -> bool {
        matches!(self, Self::LeftDown | Self::RightDown)
    }
    pub fn up(self) -> bool {
        matches!(self, Self::LeftUp | Self::RightUp)
    }
    pub fn button(self) -> i8 {
        match self {
            Self::LeftDown | Self::LeftUp => 0,
            Self::RightDown | Self::RightUp => 2,
            Self::Cancel => -1,
        }
    }
    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            4 => Self::LeftDown,
            5 => Self::LeftUp,
            6 => Self::RightDown,
            7 => Self::RightUp,
            8 => Self::Cancel,
            _ => return None,
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RootInput {
    Wheel {
        region: ScrollRegion,
        mode: DeltaMode,
        delta: [f32; 2],
        client: [f32; 2],
        modifiers: u8,
    },
    Key {
        key: NavigationKey,
        down: bool,
        repeat: bool,
        modifiers: u8,
    },
    /// MOUSE1: zero node is a hover exit; click always names a live leaf.
    Mouse {
        node: u16,
        click: bool,
        client: [f32; 2],
        canvas: [f32; 2],
        modifiers: u8,
    },
    /// MOUSE2: down/cancel are notices; up is a revision-producing command.
    /// Cancel names no leaf because the press may have left the viewport.
    MouseEdge {
        node: u16,
        phase: MousePhase,
        client: [f32; 2],
        canvas: [f32; 2],
        modifiers: u8,
    },
}
impl RootInput {
    pub fn observation(self) -> bool {
        matches!(
            self,
            Self::Mouse { click: false, .. }
                | Self::MouseEdge {
                    phase: MousePhase::LeftDown | MousePhase::RightDown | MousePhase::Cancel,
                    ..
                }
        )
    }
    pub fn mouse(self) -> bool {
        matches!(self, Self::Mouse { .. } | Self::MouseEdge { .. })
    }
    pub fn mouse_edge(self) -> bool {
        matches!(self, Self::MouseEdge { .. })
    }
    pub fn valid(self) -> bool {
        match self {
            Self::Wheel {
                delta,
                client,
                modifiers,
                ..
            } => {
                finite(client)
                    && delta
                        .into_iter()
                        .all(|v| v.is_finite() && v.abs() <= 16_384.)
                    && modifiers & !15 == 0
            }
            Self::Key {
                down,
                repeat,
                modifiers,
                ..
            } => (!repeat || down) && modifiers & !15 == 0,
            Self::Mouse {
                node,
                click,
                client,
                canvas,
                modifiers,
            } => (!click || node != 0) && finite(client) && finite(canvas) && modifiers & !15 == 0,
            Self::MouseEdge {
                node,
                phase,
                client,
                canvas,
                modifiers,
            } => {
                (node == 0) == (phase == MousePhase::Cancel)
                    && finite(client)
                    && finite(canvas)
                    && modifiers & !15 == 0
            }
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputFrame {
    pub revision: u64,
    pub event: RootInput,
}
impl InputFrame {
    pub fn valid(self) -> bool {
        self.revision != 0 && self.event.valid()
    }
}

// Fixed 32-byte packet: magic(4), revision(8), type/a/b/flags(4),
// four f32 slots(16). Key messages require zero float slots; reserved bits
// and unknown enums are rejected before application dispatch.
pub fn write_root_input(mut w: impl Write, frame: InputFrame) -> io::Result<()> {
    if !frame.valid() {
        return Err(invalid());
    }
    let (fields, values) = match frame.event {
        RootInput::Wheel {
            region,
            mode,
            delta,
            client,
            modifiers,
        } => (
            [0, region as u8, mode as u8, modifiers],
            [delta[0], delta[1], client[0], client[1]],
        ),
        RootInput::Key {
            key,
            down,
            repeat,
            modifiers,
        } => (
            [
                1,
                key as u8,
                u8::from(down) | (u8::from(repeat) << 1),
                modifiers,
            ],
            [0.; 4],
        ),
        RootInput::Mouse {
            node,
            click,
            client,
            canvas,
            modifiers,
        } => {
            let [a, b] = node.to_le_bytes();
            (
                [if click { 3 } else { 2 }, a, b, modifiers],
                [client[0], client[1], canvas[0], canvas[1]],
            )
        }
        RootInput::MouseEdge {
            node,
            phase,
            client,
            canvas,
            modifiers,
        } => {
            let [a, b] = node.to_le_bytes();
            (
                [phase as u8, a, b, modifiers],
                [client[0], client[1], canvas[0], canvas[1]],
            )
        }
    };
    let mut bytes = [0u8; 32];
    bytes[..4].copy_from_slice(b"WYE1");
    bytes[4..12].copy_from_slice(&frame.revision.to_le_bytes());
    bytes[12..16].copy_from_slice(&fields);
    for (chunk, value) in bytes[16..].chunks_exact_mut(4).zip(values) {
        chunk.copy_from_slice(&value.to_le_bytes());
    }
    w.write_all(&bytes)?;
    w.flush()
}
fn read_root_body(mut r: impl Read) -> io::Result<InputFrame> {
    let revision = u64::from_le_bytes(take(&mut r)?);
    let [kind, a, b, modifiers] = take(&mut r)?;
    let values: [f32; 4] = f32s(&mut r)?;
    let event = match kind {
        0 => RootInput::Wheel {
            region: match a {
                1 => ScrollRegion::Tree,
                2 => ScrollRegion::Gallery,
                _ => return Err(invalid()),
            },
            mode: match b {
                0 => DeltaMode::Pixel,
                1 => DeltaMode::Line,
                2 => DeltaMode::Page,
                _ => return Err(invalid()),
            },
            delta: [values[0], values[1]],
            client: [values[2], values[3]],
            modifiers,
        },
        1 if b & !3 == 0 && values.iter().all(|v| v.to_bits() == 0) => RootInput::Key {
            key: NavigationKey::from_code(a).ok_or_else(invalid)?,
            down: b & 1 != 0,
            repeat: b & 2 != 0,
            modifiers,
        },
        2 | 3 => RootInput::Mouse {
            node: u16::from_le_bytes([a, b]),
            click: kind == 3,
            client: [values[0], values[1]],
            canvas: [values[2], values[3]],
            modifiers,
        },
        4..=8 => RootInput::MouseEdge {
            node: u16::from_le_bytes([a, b]),
            phase: MousePhase::from_code(kind).ok_or_else(invalid)?,
            client: [values[0], values[1]],
            canvas: [values[2], values[3]],
            modifiers,
        },
        _ => return Err(invalid()),
    };
    let frame = InputFrame { revision, event };
    if !frame.valid() {
        return Err(invalid());
    }
    Ok(frame)
}

/// New receivers can read all three message types from the same stream.
/// Legacy clients keep using spatial_ui::read_command. WYE1 requires root-input opt-in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Request {
    Activation(Command),
    Pointer(PointerFrame),
    Input(InputFrame),
}
impl Request {
    pub fn revision(self) -> u64 {
        match self {
            Self::Activation(c) => c.revision,
            Self::Pointer(p) => p.revision,
            Self::Input(i) => i.revision,
        }
    }
    /// Validate against the last published scene's live activation IDs. The
    /// worker uses these compact IDs rather than cloning preview pixel buffers.
    pub fn admitted(self, revision: u64, live: &[u32]) -> bool {
        if self.revision() != revision {
            return false;
        }
        match self {
            Self::Activation(c) => c.node != ROOT_INPUT_NODE && live.contains(&c.node),
            Self::Pointer(p) => {
                p.valid()
                    && is_drag_control(p.event.target.0)
                    && live.contains(&p.event.target.0)
                    && p.event
                        .related_target
                        .is_none_or(|t| is_drag_control(t.0) && live.contains(&t.0))
            }
            // The worker admits the badge only if it is non-actionable.
            Self::Input(i) => {
                i.valid()
                    && live.contains(&ROOT_INPUT_NODE)
                    && match i.event {
                        RootInput::Mouse { node, .. } | RootInput::MouseEdge { node, .. } => {
                            node == 0
                                || (u32::from(node) != ROOT_INPUT_NODE
                                    && live.contains(&u32::from(node)))
                        }
                        _ => true,
                    }
            }
        }
    }
}
pub fn read_request(mut r: impl Read) -> io::Result<Option<Request>> {
    let mut magic = [0; 4];
    if r.read(&mut magic[..1])? == 0 {
        return Ok(None);
    }
    r.read_exact(&mut magic[1..])?;
    match &magic {
        b"WYC1" => spatial_ui::read_command(io::Cursor::new(magic).chain(r))
            .map(|v| v.map(Request::Activation)),
        b"WYP1" => read_body(r).map(|v| Some(Request::Pointer(v))),
        b"WYE1" => read_root_body(r).map(|v| Some(Request::Input(v))),
        _ => Err(invalid()),
    }
}
pub fn write_request(w: impl Write, request: Request) -> io::Result<()> {
    match request {
        Request::Activation(c) => spatial_ui::write_command(w, c),
        Request::Pointer(p) => write_pointer(w, p),
        Request::Input(i) => write_root_input(w, i),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn root_input_roundtrip_and_validation() {
        for event in [
            RootInput::Wheel {
                region: ScrollRegion::Tree,
                mode: DeltaMode::Pixel,
                delta: [0., 12.5],
                client: [20., 30.],
                modifiers: 1,
            },
            RootInput::Key {
                key: NavigationKey::ArrowDown,
                down: true,
                repeat: true,
                modifiers: 0,
            },
        ] {
            let request = Request::Input(InputFrame { revision: 9, event });
            let mut bytes = Vec::new();
            write_request(&mut bytes, request).unwrap();
            assert_eq!(bytes.len(), 32);
            assert_eq!(read_request(bytes.as_slice()).unwrap(), Some(request));
            for n in 1..bytes.len() {
                assert!(read_request(&bytes[..n]).is_err());
            }
            assert!(request.admitted(9, &[4, ROOT_INPUT_NODE]));
            assert!(!request.admitted(9, &[4]));
            assert!(!request.admitted(8, &[ROOT_INPUT_NODE]));
            assert!(
                !Request::Activation(Command {
                    revision: 9,
                    node: ROOT_INPUT_NODE
                })
                .admitted(9, &[ROOT_INPUT_NODE])
            );
            bytes[15] = 128;
            assert!(read_request(bytes.as_slice()).is_err());
        }
        let invalid = InputFrame {
            revision: 1,
            event: RootInput::Key {
                key: NavigationKey::Space,
                down: false,
                repeat: true,
                modifiers: 0,
            },
        };
        assert!(write_root_input(Vec::new(), invalid).is_err());
        assert_eq!(NavigationKey::Space.key(), " ");
        assert_eq!(NavigationKey::Space.code(), "Space");
    }
    #[test]
    fn mouse_edges_roundtrip_and_reject_invalid_nodes() {
        use MousePhase::*;
        for phase in [LeftDown, LeftUp, RightDown, RightUp, Cancel] {
            let node = if phase == Cancel { 0 } else { 100 };
            let event = RootInput::MouseEdge {
                node,
                phase,
                client: [10., 20.],
                canvas: [30., 40.],
                modifiers: 0,
            };
            let request = Request::Input(InputFrame { revision: 9, event });
            let mut bytes = Vec::new();
            write_request(&mut bytes, request).unwrap();
            assert_eq!(bytes.len(), 32);
            assert_eq!(read_request(bytes.as_slice()).unwrap(), Some(request));
            assert_eq!(event.observation(), !phase.up());
            assert!(request.admitted(9, &[100, ROOT_INPUT_NODE]));
            assert!(!request.admitted(8, &[100, ROOT_INPUT_NODE]));
            for n in 1..bytes.len() {
                assert!(read_request(&bytes[..n]).is_err());
            }
            let invalid = RootInput::MouseEdge {
                node: if node == 0 { 100 } else { 0 },
                phase,
                client: [10., 20.],
                canvas: [30., 40.],
                modifiers: 0,
            };
            assert!(
                write_request(
                    Vec::new(),
                    Request::Input(InputFrame {
                        revision: 9,
                        event: invalid
                    })
                )
                .is_err()
            );
        }
    }
    fn frame() -> PointerFrame {
        PointerFrame {
            revision: 2,
            geometry: Some(HitGeometry {
                offset: [-12., 150.],
                position: [1., 2., 3.],
                normal: [0., 0., 1.],
            }),
            event: Event {
                kind: Kind::Move,
                target: Target(4),
                related_target: None,
                sample: Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [100., 200.],
                    canvas: [10., 20.],
                    button: -1,
                    buttons: 1,
                    pressure: 0.5,
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers: 3,
                    timestamp_ms: 45.,
                },
            },
        }
    }
    #[test]
    fn mixed_stream_and_every_truncation() {
        let p = frame();
        let mut bytes = vec![];
        write_request(&mut bytes, Request::Activation(Command::INITIAL)).unwrap();
        write_request(&mut bytes, Request::Pointer(p)).unwrap();
        write_request(
            &mut bytes,
            Request::Activation(Command {
                revision: 2,
                node: 4,
            }),
        )
        .unwrap();
        let mut r = bytes.as_slice();
        assert_eq!(
            read_request(&mut r).unwrap(),
            Some(Request::Activation(Command::INITIAL))
        );
        assert_eq!(read_request(&mut r).unwrap(), Some(Request::Pointer(p)));
        assert_eq!(
            read_request(&mut r).unwrap(),
            Some(Request::Activation(Command {
                revision: 2,
                node: 4
            }))
        );
        assert_eq!(read_request(&mut r).unwrap(), None);
        let mut packet = vec![];
        write_pointer(&mut packet, p).unwrap();
        assert_eq!(packet.len(), MAX_PACKET);
        for n in 1..packet.len() {
            assert!(read_request(&packet[..n]).is_err());
        }
        packet[24] = 255;
        assert!(read_request(packet.as_slice()).is_err());
    }
    #[test]
    fn no_geometry_and_invalid_fields() {
        let mut p = frame();
        p.geometry = None;
        let mut packet = vec![];
        write_pointer(&mut packet, p).unwrap();
        assert_eq!(
            read_request(packet.as_slice()).unwrap(),
            Some(Request::Pointer(p))
        );
        packet[MAX_PACKET - 1] = 1;
        assert!(read_request(packet.as_slice()).is_err());
        p.event.sample.pressure = f32::NAN;
        assert!(write_pointer(Vec::new(), p).is_err());
        p = frame();
        p.revision = 0;
        assert!(write_pointer(Vec::new(), p).is_err());
    }
    #[test]
    fn capture_intent_rejects_foreign_or_malformed_metadata() {
        use crate::spatial_ui::Node;
        let target = Target(DRAG_CONTROL_BASE + 5);
        let node = Node {
            id: target.0,
            parent: 0,
            actionable: true,
            rect: [20, 20, 80, 60],
            depth: 10,
            elevation: 3,
            yaw: 0,
            colour: [1, 2, 3],
            label: "DRAG".into(),
            preview: None,
        };
        let mut scene = Scene {
            revision: 1,
            groups: vec![],
            nodes: vec![node],
        };
        assert_eq!(capture_intent(&scene).unwrap(), CaptureIntent::Legacy);
        scene.groups.push(capture_marker(None).unwrap());
        assert_eq!(capture_intent(&scene).unwrap(), CaptureIntent::Released);
        scene.groups[0] = capture_marker(Some(target)).unwrap();
        assert_eq!(
            capture_intent(&scene).unwrap(),
            CaptureIntent::Requested(target)
        );
        let mut bytes = Vec::new();
        spatial_ui::write_scene(&mut bytes, &scene).unwrap();
        assert_eq!(spatial_ui::read_scene(bytes.as_slice()).unwrap(), scene);
        scene.nodes[0].actionable = false;
        assert!(scene.validate().is_err());
        scene.nodes[0].actionable = true;
        scene.groups[0].pivot[0] = 256;
        assert!(scene.validate().is_err());
        scene.groups[0] = capture_marker(None).unwrap();
        scene.nodes[0].parent = CAPTURE_MARKER;
        assert!(scene.validate().is_err());
        assert!(capture_marker(Some(Target(5))).is_err());
    }
    #[test]
    fn projection_supports_capture_outside_and_rotation() {
        let g = project_front(
            [0.; 3],
            Rigid::IDENTITY,
            [50., 20., 5.],
            [75., -25., 50.],
            [0., 0., -1.],
        )
        .unwrap();
        assert_eq!(g.offset, [125., 45.]);
        assert_eq!(g.position, [75., -25., 5.]);
        assert!(
            project_front(
                [0.; 3],
                Rigid::IDENTITY,
                [50., 20., 5.],
                [0., 0., 50.],
                [1., 0., 0.]
            )
            .is_none()
        );
        let axes = Rigid::rotation([20, 10, 5]);
        let n = axes.axes[2];
        let g = project_front(
            [0.; 3],
            axes,
            [50., 20., 5.],
            n.map(|x| x * 50.),
            n.map(|x| -x),
        )
        .unwrap();
        assert!((g.offset[0] - 50.).abs() < 0.001 && (g.offset[1] - 20.).abs() < 0.001);
    }
    #[test]
    fn live_requests_require_opt_in_for_pointer_frames() {
        let mut p = frame();
        assert!(!Request::Pointer(p).admitted(2, &[4]));
        assert!(
            Request::Activation(Command {
                revision: 2,
                node: 4
            })
            .admitted(2, &[4])
        );
        p.event.target = Target(DRAG_CONTROL_BASE);
        assert!(Request::Pointer(p).admitted(2, &[DRAG_CONTROL_BASE]));
        assert!(!Request::Pointer(p).admitted(3, &[DRAG_CONTROL_BASE]));
        assert!(!Request::Pointer(p).admitted(2, &[]));
        p.event.related_target = Some(Target(4));
        assert!(!Request::Pointer(p).admitted(2, &[DRAG_CONTROL_BASE, 4]));
        p.event.related_target = Some(Target(DRAG_CONTROL_BASE + 1));
        assert!(Request::Pointer(p).admitted(2, &[DRAG_CONTROL_BASE, DRAG_CONTROL_BASE + 1]));
    }
    #[test]
    fn frame_admission_checks_revision_and_node() {
        let p = frame();
        let mut scene = Scene {
            revision: 2,
            groups: vec![],
            nodes: vec![Node {
                id: 4,
                parent: 0,
                actionable: true,
                rect: [10, 10, 20, 20],
                depth: 10,
                elevation: 3,
                yaw: 0,
                colour: [0; 3],
                label: String::new(),
                preview: None,
            }],
        };
        assert!(p.admitted(&scene));
        scene.revision = 3;
        assert!(!p.admitted(&scene));
        scene.revision = 2;
        scene.nodes[0].actionable = false;
        assert!(!p.admitted(&scene));
    }
}
