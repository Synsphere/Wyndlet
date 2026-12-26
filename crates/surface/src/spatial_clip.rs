//! Opt-in rectangular clipping in the Cog's rest-space canvas. Two otherwise
//! inert transform groups carry a viewport; the wire layout remains WYS2.
//! All geometric clipping is independent of the renderer and OS.
use crate::spatial_graph::Group;
use crate::{
    spatial_pointer_wire::{self as pointer, Request},
    spatial_ui::Scene,
};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
};

const MARKER: u32 = 0x6000_0000;
const MASK: u32 = 0xe000_0000;
const MAX_OWNER: u32 = 0x0fff_ffff;
/// The exact CLIP2 badge negotiates signed virtual coordinates. CLIP1 and
/// older viewers receive the existing conservative, unsigned fallback.
pub const CAPABILITY_LABEL: &str = "WHEEL / KEYS + CLIP2 + MOUSE2";
const MOUSE1_LABEL: &str = "WHEEL / KEYS + CLIP2 + MOUSE1";
const NEGOTIATE: &[u8; 4] = b"WYX2";
pub fn advertised(scene: &Scene) -> bool {
    scene.nodes.iter().any(|n| {
        n.id == pointer::ROOT_INPUT_NODE
            && !n.actionable
            && (n.label == CAPABILITY_LABEL
                || n.label == MOUSE1_LABEL
                || n.label == "WHEEL / KEYS + CLIP2")
    })
}
pub fn mouse_advertised(scene: &Scene) -> bool {
    scene.nodes.iter().any(|n| {
        n.id == pointer::ROOT_INPUT_NODE
            && !n.actionable
            && (n.label == CAPABILITY_LABEL || n.label == MOUSE1_LABEL)
    })
}
pub fn mouse_edges_advertised(scene: &Scene) -> bool {
    scene
        .nodes
        .iter()
        .any(|n| n.id == pointer::ROOT_INPUT_NODE && !n.actionable && n.label == CAPABILITY_LABEL)
}
pub fn write_request(mut w: impl Write, request: Request, clipped: bool) -> io::Result<()> {
    if clipped {
        if request.revision() == 0 {
            return Err(invalid());
        }
        w.write_all(NEGOTIATE)?;
    }
    pointer::write_request(w, request)
}
pub fn read_request(mut r: impl Read) -> io::Result<Option<(Request, bool)>> {
    let mut magic = [0; 4];
    if r.read(&mut magic[..1])? == 0 {
        return Ok(None);
    }
    r.read_exact(&mut magic[1..])?;
    if &magic == NEGOTIATE {
        let request = pointer::read_request(r)?.ok_or_else(invalid)?;
        if request.revision() == 0 {
            return Err(invalid());
        }
        Ok(Some((request, true)))
    } else {
        pointer::read_request(io::Cursor::new(magic).chain(r)).map(|r| r.map(|r| (r, false)))
    }
}

pub fn is_marker(id: u32) -> bool {
    id & MASK == MARKER
}

/// Signed two's-complement coordinates in the existing fixed-width WYS2
/// fields. Only nodes and groups under a validated clip may use overscan.
/// Allow one extra canvas extent on either side; do not admit arbitrary
/// offscreen allocations, huge poses or signed dimensions.
pub fn virtual_xy(x: u16, y: u16) -> [f32; 2] {
    [f32::from(x as i16), f32::from(y as i16)]
}
pub fn virtual_point_valid(x: i32, y: i32) -> bool {
    (-1000..=2000).contains(&x) && (-560..=1120).contains(&y)
}
pub fn encode_virtual_rect(rect: [i32; 4]) -> Option<[u16; 4]> {
    let [x, y, w, h] = rect;
    if !(10..=1000).contains(&w)
        || !(10..=560).contains(&h)
        || !virtual_point_valid(x, y)
        || !virtual_point_valid(x.checked_add(w)?, y.checked_add(h)?)
    {
        return None;
    }
    Some([x as i16 as u16, y as i16 as u16, w as u16, h as u16])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipRect {
    pub min: [u16; 2],
    pub max: [u16; 2],
}
impl ClipRect {
    pub fn new(rect: [u16; 4]) -> Option<Self> {
        let [x, y, w, h] = rect;
        let max = [x.checked_add(w)?, y.checked_add(h)?];
        (w > 0 && h > 0 && max[0] <= 1000 && max[1] <= 560).then_some(Self { min: [x, y], max })
    }
    pub fn intersect(self, other: Self) -> Self {
        Self {
            min: std::array::from_fn(|i| self.min[i].max(other.min[i])),
            max: std::array::from_fn(|i| self.max[i].min(other.max[i])),
        }
    }
    pub fn empty(self) -> bool {
        (0..2).any(|i| self.min[i] >= self.max[i])
    }
    /// Markers have no transform and must never own scene nodes.
    pub fn markers(self, owner: u32) -> Option<[Group; 2]> {
        if owner == 0
            || owner > MAX_OWNER
            || self.empty()
            || self.max[0] > 1000
            || self.max[1] > 560
        {
            return None;
        }
        let make = |bit, p: [u16; 2]| Group {
            id: MARKER | (owner << 1) | bit,
            parent: 0,
            pivot: [p[0], p[1], 0],
            translation: [0; 3],
            angles: [0; 3],
        };
        Some([make(0, self.min), make(1, self.max)])
    }
}

#[derive(Default)]
pub struct ClipSet {
    rects: BTreeMap<u32, ClipRect>,
    parents: BTreeMap<u32, u32>,
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid viewport clip metadata")
}
impl ClipSet {
    pub fn from_groups(groups: &[Group]) -> io::Result<Self> {
        let mut set = Self::default();
        let mut points = BTreeMap::<u32, [Option<[u16; 2]>; 2]>::new();
        for g in groups {
            if is_marker(g.parent) {
                return Err(invalid());
            }
            if !is_marker(g.id) {
                set.parents.insert(g.id, g.parent);
                continue;
            }
            if g.parent != 0
                || g.translation != [0; 3]
                || g.angles != [0; 3]
                || g.pivot[2] != 0
                || g.pivot[0] > 1000
                || g.pivot[1] > 560
            {
                return Err(invalid());
            }
            let owner = (g.id & !MASK) >> 1;
            let bit = (g.id & 1) as usize;
            if owner == 0
                || points.entry(owner).or_default()[bit]
                    .replace([g.pivot[0], g.pivot[1]])
                    .is_some()
            {
                return Err(invalid());
            }
        }
        for (owner, [lo, hi]) in points {
            let rect = ClipRect {
                min: lo.ok_or_else(invalid)?,
                max: hi.ok_or_else(invalid)?,
            };
            if rect.empty() || !set.parents.contains_key(&owner) {
                return Err(invalid());
            }
            set.rects.insert(owner, rect);
        }
        Ok(set)
    }
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }
    /// Nested viewports intersect in the common, unrotated canvas space.
    pub fn for_parent(&self, mut parent: u32) -> Option<ClipRect> {
        let mut result: Option<ClipRect> = None;
        for _ in 0..crate::spatial_graph::MAX_GROUP_DEPTH {
            if parent == 0 {
                break;
            }
            if let Some(&rect) = self.rects.get(&parent) {
                result = Some(result.map_or(rect, |r| r.intersect(rect)));
            }
            parent = self.parents.get(&parent).copied().unwrap_or(0);
        }
        result
    }
}

pub type V3 = [f32; 3];
fn add(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] + b[i])
}
fn sub(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] - b[i])
}
fn mul(a: V3, b: f32) -> V3 {
    a.map(|v| v * b)
}
fn dot(a: V3, b: V3) -> f32 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(v: V3) -> Option<V3> {
    let length = dot(v, v).sqrt();
    (length.is_finite() && length > 1e-8).then(|| mul(v, 1. / length))
}

/// Inside is dot(normal, position) + bias >= 0. Planes are expressed in
/// mesh-local coordinates and normalized, keeping tolerances scale-independent.
#[derive(Clone, Copy, Debug)]
pub struct Plane {
    pub normal: V3,
    pub bias: f32,
}
impl Plane {
    pub fn new(normal: V3, bias: f32) -> Option<Self> {
        let length = dot(normal, normal).sqrt();
        if !length.is_finite() || length <= 1e-8 || !bias.is_finite() {
            return None;
        }
        Some(Self {
            normal: mul(normal, 1. / length),
            bias: bias / length,
        })
    }
    pub fn distance(self, p: V3) -> f32 {
        dot(self.normal, p) + self.bias
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Vertex {
    pub position: V3,
    pub normal: V3,
    pub uv: [f32; 2],
}
impl Vertex {
    fn lerp(self, other: Self, t: f32) -> Self {
        let blend = |a: f32, b: f32| a + (b - a) * t;
        Self {
            position: std::array::from_fn(|i| blend(self.position[i], other.position[i])),
            normal: std::array::from_fn(|i| blend(self.normal[i], other.normal[i])),
            uv: std::array::from_fn(|i| blend(self.uv[i], other.uv[i])),
        }
    }
}
fn clip_polygon(poly: &[Vertex], plane: Plane, crossings: &mut Vec<V3>) -> Vec<Vertex> {
    let Some(&last) = poly.last() else {
        return Vec::new();
    };
    let mut prev = last;
    let mut d0 = plane.distance(prev.position);
    let mut out = Vec::with_capacity(poly.len() + 1);
    for &next in poly {
        let d1 = plane.distance(next.position);
        if (d0 >= 0.) != (d1 >= 0.) {
            let v = prev.lerp(next, (d0 / (d0 - d1)).clamp(0., 1.));
            crossings.push(v.position);
            out.push(v);
        }
        if d1 >= 0. {
            out.push(next);
        }
        prev = next;
        d0 = d1;
    }
    out
}
fn triangulate(poly: &[Vertex], out: &mut Vec<Vertex>) {
    for i in 1..poly.len().saturating_sub(1) {
        let (a, b, c) = (poly[0], poly[i], poly[i + 1]);
        let n = cross(sub(b.position, a.position), sub(c.position, a.position));
        if dot(n, n) > 1e-18 {
            out.extend([a, b, c]);
        }
    }
}
/// Clip an open triangle surface (preview or lettering) without changing its
/// UV interpolation or winding. At most seven vertices result per triangle
/// after four half-space cuts; no input-dependent unbounded recursion.
pub fn clip_triangle(triangle: [Vertex; 3], planes: &[Plane; 4], out: &mut Vec<Vertex>) {
    if triangle
        .iter()
        .all(|v| planes.iter().all(|p| p.distance(v.position) >= 0.))
    {
        out.extend(triangle);
        return;
    }
    let mut poly = triangle.to_vec();
    let mut scratch = Vec::new();
    for &plane in planes {
        poly = clip_polygon(&poly, plane, &mut scratch);
        scratch.clear();
        if poly.len() < 3 {
            return;
        }
    }
    triangulate(&poly, out);
}

/// The four canvas-space viewport planes in unit-cube coordinates. The
/// renderer applies the same equations after its uniform layout transform.
pub fn pose_planes(
    rect: ClipRect,
    center: V3,
    axes: crate::spatial_graph::Rigid,
    extent: V3,
) -> Option<[Plane; 4]> {
    if rect.empty()
        || center.into_iter().chain(extent).any(|v| !v.is_finite())
        || extent.iter().any(|&v| v <= 0.)
    {
        return None;
    }
    let make = |normal: V3, bias: f32| {
        let local = std::array::from_fn(|i| dot(normal, axes.axes[i]) * extent[i] * 2.);
        Plane::new(local, dot(normal, center) + bias)
    };
    Some([
        make([1., 0., 0.], 500. - f32::from(rect.min[0]))?,
        make([-1., 0., 0.], f32::from(rect.max[0]) - 500.)?,
        make([0., 1., 0.], f32::from(rect.max[1]) - 280.)?,
        make([0., -1., 0.], 280. - f32::from(rect.min[1]))?,
    ])
}

/// Validate the visible solid, not its untrimmed bounding box. X/Y are
/// clipped against a validated canvas rectangle; Z remains strictly bounded.
/// A fully excluded solid is harmless: the renderer hides it and its collider.
pub fn clipped_encloses(
    rect: ClipRect,
    center: V3,
    axes: crate::spatial_graph::Rigid,
    extent: V3,
) -> bool {
    if rect.empty() {
        return true;
    }
    if rect.max[0] > 1000 || rect.max[1] > 560 {
        return false;
    }
    let Some(planes) = pose_planes(rect, center, axes, extent) else {
        return false;
    };
    if crate::spatial_graph::encloses(center, axes, extent) {
        return true;
    }
    clip_cube(&planes).iter().all(|v| {
        let p = add(
            center,
            axes.direction(std::array::from_fn(|i| v.position[i] * extent[i] * 2.)),
        );
        (-500.001..=500.001).contains(&p[0])
            && (-280.001..=280.001).contains(&p[1])
            && (-0.001..=crate::spatial_graph::MAX_DEPTH + 0.001).contains(&p[2])
    })
}

/// Clip the unit cuboid as a closed convex polyhedron. The cap polygons are
/// necessary both for a solid-looking cut face and consistent ray admission.
pub fn clip_cube(planes: &[Plane; 4]) -> Vec<Vertex> {
    let mut faces = Vec::<Vec<Vertex>>::new();
    for (n, u, v) in [
        ([0., 0., 1.], [1., 0., 0.], [0., 1., 0.]),
        ([0., 0., -1.], [-1., 0., 0.], [0., 1., 0.]),
        ([1., 0., 0.], [0., 0., -1.], [0., 1., 0.]),
        ([-1., 0., 0.], [0., 0., 1.], [0., 1., 0.]),
        ([0., 1., 0.], [1., 0., 0.], [0., 0., -1.]),
        ([0., -1., 0.], [1., 0., 0.], [0., 0., 1.]),
    ] {
        let center = mul(n, 0.5);
        let u = mul(u, 0.5);
        let v = mul(v, 0.5);
        let face = [
            (-1., -1., [0., 1.]),
            (1., -1., [1., 1.]),
            (1., 1., [1., 0.]),
            (-1., 1., [0., 0.]),
        ];
        faces.push(
            face.map(|(x, y, uv)| Vertex {
                position: add(center, add(mul(u, x), mul(v, y))),
                normal: n,
                uv,
            })
            .to_vec(),
        );
    }
    for &plane in planes {
        let mut crossings = Vec::new();
        for face in &mut faces {
            *face = clip_polygon(face, plane, &mut crossings);
        }
        faces.retain(|f| f.len() >= 3);
        if faces.is_empty() {
            return Vec::new();
        }
        let mut cap: Vec<V3> = Vec::new();
        for p in crossings {
            if !cap.iter().any(|&q| dot(sub(p, q), sub(p, q)) < 1e-12) {
                cap.push(p);
            }
        }
        if cap.len() < 3 {
            continue;
        }
        let normal = mul(plane.normal, -1.);
        let axis = if normal[0].abs() < 0.8 {
            [1., 0., 0.]
        } else {
            [0., 1., 0.]
        };
        let Some(u) = unit(cross(axis, normal)) else {
            continue;
        };
        let v = cross(normal, u);
        let center = mul(
            cap.iter().copied().fold([0.; 3], add),
            1. / cap.len() as f32,
        );
        let angle = |p| {
            let d = sub(p, center);
            dot(d, v).atan2(dot(d, u))
        };
        cap.sort_by(|a, b| angle(*a).total_cmp(&angle(*b)));
        faces.push(
            cap.into_iter()
                .map(|position| Vertex {
                    position,
                    normal,
                    uv: [0.5, 0.5],
                })
                .collect(),
        );
    }
    let mut result = Vec::new();
    for face in faces {
        triangulate(&face, &mut result);
    }
    result
}

/// Ray against the exact clipped closed cuboid. Direction is deliberately not
/// normalized: the returned t remains the original world-space ray parameter.
pub fn ray_cube(origin: V3, direction: V3, planes: &[Plane; 4]) -> Option<f32> {
    if origin.into_iter().chain(direction).any(|v| !v.is_finite())
        || dot(direction, direction) < 1e-16
    {
        return None;
    }
    let mut near = 0.0_f32;
    let mut far = f32::INFINITY;
    let box_planes = [
        Plane {
            normal: [1., 0., 0.],
            bias: 0.5,
        },
        Plane {
            normal: [-1., 0., 0.],
            bias: 0.5,
        },
        Plane {
            normal: [0., 1., 0.],
            bias: 0.5,
        },
        Plane {
            normal: [0., -1., 0.],
            bias: 0.5,
        },
        Plane {
            normal: [0., 0., 1.],
            bias: 0.5,
        },
        Plane {
            normal: [0., 0., -1.],
            bias: 0.5,
        },
    ];
    for plane in box_planes.iter().chain(planes) {
        let dist = plane.distance(origin);
        let speed = dot(plane.normal, direction);
        if speed.abs() < 1e-8 {
            if dist < 0. {
                return None;
            }
        } else {
            let t = -dist / speed;
            if speed > 0. {
                near = near.max(t);
            } else {
                far = far.min(t);
            }
            if near > far {
                return None;
            }
        }
    }
    near.is_finite().then_some(near)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn feature_wrapper_is_connection_scoped_and_strict() {
        use crate::spatial_ui::Command;
        let initial = Request::Activation(Command::INITIAL);
        let request = Request::Activation(Command {
            revision: 1,
            node: 14,
        });
        let mut bytes = Vec::new();
        write_request(&mut bytes, initial, false).unwrap();
        let boundary = bytes.len();
        write_request(&mut bytes, request, true).unwrap();
        let mut stream = bytes.as_slice();
        assert_eq!(read_request(&mut stream).unwrap(), Some((initial, false)));
        assert_eq!(read_request(&mut stream).unwrap(), Some((request, true)));
        assert_eq!(read_request(&mut stream).unwrap(), None);
        assert_eq!(&bytes[boundary..boundary + 4], b"WYX2");
        for n in 1..bytes.len() - boundary {
            assert!(read_request(&bytes[boundary..boundary + n]).is_err());
        }
        assert!(write_request(Vec::new(), initial, true).is_err());
        assert!(read_request(b"WYX2WYX2".as_slice()).is_err());
        // A complete CLIP1 wrapper cannot negotiate signed geometry.
        let mut old = bytes[boundary..].to_vec();
        old[..4].copy_from_slice(b"WYX1");
        assert!(read_request(old.as_slice()).is_err());
        let mut legacy = Vec::new();
        write_request(&mut legacy, request, false).unwrap();
        assert_eq!(
            pointer::read_request(legacy.as_slice()).unwrap(),
            Some(request)
        );
    }
    fn group(id: u32, parent: u32) -> Group {
        Group {
            id,
            parent,
            pivot: [0; 3],
            translation: [0; 3],
            angles: [0; 3],
        }
    }
    #[test]
    fn capability_wrapper_is_connection_local_and_keeps_legacy_frames() {
        use crate::spatial_ui::Command;
        let initial = Request::Activation(Command::INITIAL);
        let action = Request::Activation(Command {
            revision: 1,
            node: 4,
        });
        let mut bytes = Vec::new();
        write_request(&mut bytes, initial, false).unwrap();
        write_request(&mut bytes, action, true).unwrap();
        write_request(&mut bytes, action, false).unwrap();
        let mut input = bytes.as_slice();
        assert_eq!(read_request(&mut input).unwrap(), Some((initial, false)));
        assert_eq!(read_request(&mut input).unwrap(), Some((action, true)));
        assert_eq!(read_request(&mut input).unwrap(), Some((action, false)));
        assert_eq!(read_request(&mut input).unwrap(), None);
        assert!(write_request(Vec::new(), initial, true).is_err());
        assert!(read_request(&b"WYX2"[..]).is_err());
        let mut wrapped = Vec::new();
        write_request(&mut wrapped, action, true).unwrap();
        for end in 1..wrapped.len() {
            assert!(read_request(&wrapped[..end]).is_err());
        }
    }
    #[test]
    fn signed_coordinates_are_bounded_and_keep_dimensions_unsigned() {
        let r = encode_virtual_rect([-90, -40, 200, 100]).unwrap();
        assert_eq!(virtual_xy(r[0], r[1]), [-90., -40.]);
        assert_eq!(r[2..], [200, 100]);
        for r in [
            [-1001, 0, 20, 20],
            [0, -561, 20, 20],
            [1990, 0, 20, 20],
            [0, 1110, 20, 20],
            [0, 0, -20, 20],
            [0, 0, 1001, 20],
            [i32::MAX, 0, 20, 20],
        ] {
            assert!(encode_virtual_rect(r).is_none(), "{r:?}");
        }
    }
    #[test]
    fn visible_volume_checks_depth_after_xy_clipping() {
        use crate::spatial_graph::Rigid;
        let rect = ClipRect::new([0, 0, 1000, 560]).unwrap();
        let axes = Rigid::IDENTITY;
        assert!(clipped_encloses(
            rect,
            [-520., 0., 50.],
            axes,
            [50., 30., 10.]
        ));
        assert!(!clipped_encloses(
            rect,
            [-520., 0., 5.],
            axes,
            [50., 30., 10.]
        ));
        assert!(!clipped_encloses(
            rect,
            [520., 0., 175.],
            axes,
            [50., 30., 10.]
        ));
        assert!(clipped_encloses(
            rect,
            [-800., 0., -20.],
            axes,
            [50., 30., 10.]
        ));
        let planes = pose_planes(rect, [-520., 0., 50.], axes, [50., 30., 10.]).unwrap();
        assert!(ray_cube([-0.1, 0., 2.], [0., 0., -1.], &planes).is_none());
        assert!(ray_cube([0.4, 0., 2.], [0., 0., -1.], &planes).is_some());
    }
    #[test]
    fn nested_markers_intersect_and_reject_orphans() {
        let a = ClipRect::new([10, 20, 500, 300]).unwrap();
        let b = ClipRect::new([200, 10, 500, 100]).unwrap();
        let mut groups = vec![group(1, 0), group(2, 1)];
        groups.extend(a.markers(1).unwrap());
        groups.extend(b.markers(2).unwrap());
        let set = ClipSet::from_groups(&groups).unwrap();
        assert_eq!(set.for_parent(2), ClipRect::new([200, 20, 310, 90]));
        groups.pop();
        assert!(ClipSet::from_groups(&groups).is_err());
        assert!(ClipSet::from_groups(&a.markers(8).unwrap()).is_err());
    }
    fn planes() -> [Plane; 4] {
        [
            Plane::new([1., 0., 0.], 0.1).unwrap(),
            Plane::new([-1., 0., 0.], 0.3).unwrap(),
            Plane::new([0., 1., 0.], 0.4).unwrap(),
            Plane::new([0., -1., 0.], 0.2).unwrap(),
        ]
    }
    #[test]
    fn closed_caps_and_matching_rays() {
        let p = planes();
        let m = clip_cube(&p);
        assert!(!m.is_empty() && m.len() % 3 == 0);
        assert!(
            m.iter()
                .all(|v| p.iter().all(|p| p.distance(v.position) >= -1e-6))
        );
        assert!(
            m.iter()
                .any(|v| v.normal == [-1., 0., 0.] && (v.position[0] + 0.1).abs() < 1e-6)
        );
        assert_eq!(ray_cube([0., 0., 2.], [0., 0., -1.], &p), Some(1.5));
        assert!(ray_cube([-0.2, 0., 2.], [0., 0., -1.], &p).is_none());
        assert!((ray_cube([-2., 0., 0.], [2., 0., 0.], &p).unwrap() - 0.95).abs() < 1e-6);
    }
    #[test]
    fn clip_interpolates_uv_at_rotated_cut() {
        let v = |x, y| Vertex {
            position: [x, y, 0.],
            normal: [0., 0., 1.],
            uv: [x + 0.5, y + 0.5],
        };
        let p = [
            Plane::new([1., 1., 0.], 0.).unwrap(),
            Plane::new([-1., 0., 0.], 1.).unwrap(),
            Plane::new([0., 1., 0.], 1.).unwrap(),
            Plane::new([0., -1., 0.], 1.).unwrap(),
        ];
        let mut out = Vec::new();
        clip_triangle([v(-0.5, -0.5), v(0.5, -0.5), v(0.5, 0.5)], &p, &mut out);
        assert!(!out.is_empty());
        for v in out {
            assert!(p.iter().all(|p| p.distance(v.position) >= -1e-6));
            assert!((v.uv[0] - v.position[0] - 0.5).abs() < 1e-6);
            assert!((v.uv[1] - v.position[1] - 0.5).abs() < 1e-6);
        }
    }
}
