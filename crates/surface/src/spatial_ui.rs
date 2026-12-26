//! Bounded declarative 3D content from an admitted independent application.
//! Coordinates are in a 1000 x 560 logical content volume, with positive Z
//! toward the viewer. No executable code, arbitrary GPU resources or paths.
pub use crate::spatial_graph::Group;
use crate::{
    invalid,
    spatial_graph::{self as graph, Rigid},
};
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
};

pub const WIDTH: u16 = 1000;
pub const HEIGHT: u16 = 560;
pub const MAX_NODES: usize = 40;
/// An opt-in non-actionable scene node advertises a refresh request. It is not
/// a pointer action and older apps never advertise it.
pub const POLL_NODE: u32 = u32::MAX;

pub const MAX_LABEL: usize = 56;
pub const MAX_IMAGE_EDGE: u16 = 256;
pub const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}
impl Preview {
    fn bytes(width: u16, height: u16) -> io::Result<usize> {
        if width == 0 || height == 0 || width > MAX_IMAGE_EDGE || height > MAX_IMAGE_EDGE {
            return Err(invalid("invalid preview dimensions"));
        }
        Ok(usize::from(width) * usize::from(height) * 4)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub id: u32,
    /// Zero is the content root; otherwise a declared transform group.
    pub parent: u32,
    pub actionable: bool,
    /// Top-left x/y and width/height in logical content coordinates.
    pub rect: [u16; 4],
    /// Actual solid thickness and offset of its rear face above the canvas.
    pub depth: u16,
    pub elevation: u16,
    pub yaw: i8,
    pub colour: [u8; 3],
    pub label: String,
    pub preview: Option<Preview>,
}
impl Node {
    /// The node solid and its attached faces share this resolved rigid pose.
    /// Extents are half-sizes in logical units. CLIP2 uses signed X/Y fields;
    /// legacy valid coordinates retain exactly the same interpretation.
    pub fn placed(&self, parent: Rigid) -> ([f32; 3], Rigid, [f32; 3]) {
        let [x, y] = crate::spatial_clip::virtual_xy(self.rect[0], self.rect[1]);
        let [w, h] = [f32::from(self.rect[2]), f32::from(self.rect[3])];
        let depth = f32::from(self.depth);
        let center = graph::canvas_point(
            x + w / 2.,
            y + h / 2.,
            f32::from(self.elevation) + depth / 2.,
        );
        (
            parent.point(center),
            parent.compose(Rigid::rotation([self.yaw, 0, 0])),
            [w / 2., h / 2., depth / 2.],
        )
    }
    #[cfg(test)]
    fn validate(&self) -> io::Result<usize> {
        self.validate_fields(false)
    }
    fn validate_fields(&self, clipped: bool) -> io::Result<usize> {
        let [x, y, w, h] = self.rect;
        let rect_valid = if clipped {
            crate::spatial_clip::encode_virtual_rect([
                i32::from(x as i16),
                i32::from(y as i16),
                i32::from(w),
                i32::from(h),
            ])
            .is_some()
        } else {
            w >= 10
                && h >= 10
                && u32::from(x) + u32::from(w) <= u32::from(WIDTH)
                && u32::from(y) + u32::from(h) <= u32::from(HEIGHT)
        };
        if self.id == 0
            || !rect_valid
            || self.depth == 0
            || self.depth > 72
            || u32::from(self.depth) + u32::from(self.elevation) > 100
            || !(-25..=25).contains(&self.yaw)
            || self.label.len() > MAX_LABEL
            || !self.label.bytes().all(|b| (32..=126).contains(&b))
        {
            return Err(invalid("invalid spatial UI node"));
        }
        // Preserve all legacy local bounds. A clipped node is instead checked
        // against its final, composed and clipped volume in Scene::validate.
        if !clipped {
            let a = f32::from(self.yaw).to_radians();
            let half = (f32::from(w) * a.cos().abs() + f32::from(self.depth) * a.sin().abs()) * 0.5;
            let center = f32::from(x) + f32::from(w) * 0.5;
            let z_half =
                (f32::from(w) * a.sin().abs() + f32::from(self.depth) * a.cos().abs()) * 0.5;
            let z_center = f32::from(self.elevation) + f32::from(self.depth) * 0.5;
            if center - half < -0.001
                || center + half > f32::from(WIDTH) + 0.001
                || z_center - z_half < -0.001
                || z_center + z_half > 100.001
            {
                return Err(invalid("rotated node exceeds content volume"));
            }
        }
        if let Some(image) = &self.preview {
            let count = Preview::bytes(image.width, image.height)?;
            if image.rgba.len() != count {
                return Err(invalid("invalid preview bytes"));
            }
            Ok(count)
        } else {
            Ok(0)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scene {
    pub revision: u64,
    pub groups: Vec<Group>,
    pub nodes: Vec<Node>,
}
impl Scene {
    pub fn validate(&self) -> io::Result<()> {
        if self.revision == 0 || self.nodes.is_empty() || self.nodes.len() > MAX_NODES {
            return Err(invalid("invalid spatial scene revision or node count"));
        }
        crate::spatial_pointer_wire::capture_intent(self)?;
        let clips = crate::spatial_clip::ClipSet::from_groups(&self.groups)?;
        let transforms = graph::resolve(&self.groups)?;
        let mut ids = self
            .groups
            .iter()
            .map(|group| group.id)
            .collect::<BTreeSet<_>>();
        let mut bytes = 0;
        for node in &self.nodes {
            if crate::spatial_clip::is_marker(node.parent) {
                return Err(invalid("viewport metadata cannot own nodes"));
            }
            if !ids.insert(node.id) {
                return Err(invalid("duplicate spatial node ID"));
            }
            let clip = clips.for_parent(node.parent);
            bytes += node.validate_fields(clip.is_some())?;
            let parent = transforms
                .get(&node.parent)
                .ok_or_else(|| invalid("missing spatial node parent"))?;
            let (center, orientation, extent) = node.placed(*parent);
            let enclosed = match clip {
                Some(rect) => {
                    crate::spatial_clip::clipped_encloses(rect, center, orientation, extent)
                }
                None => graph::encloses(center, orientation, extent),
            };
            if !enclosed {
                return Err(invalid("transformed node exceeds visible content volume"));
            }
            if bytes > MAX_IMAGE_BYTES {
                return Err(invalid("preview budget exceeded"));
            }
        }
        Ok(())
    }
    /// Resolve the complete validated group graph once per scene installation.
    pub fn transforms(&self) -> io::Result<std::collections::BTreeMap<u32, Rigid>> {
        graph::resolve(&self.groups)
    }
    pub fn actionable(&self, command: Command) -> bool {
        self.revision == command.revision
            && self
                .nodes
                .iter()
                .any(|n| n.id == command.node && n.actionable)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    pub revision: u64,
    pub node: u32,
}
impl Command {
    pub const INITIAL: Self = Self {
        revision: 0,
        node: 0,
    };
}

pub fn write_command(mut w: impl Write, command: Command) -> io::Result<()> {
    if (command.revision == 0) != (command.node == 0) {
        return Err(invalid("invalid spatial command"));
    }
    w.write_all(b"WYC1")?;
    w.write_all(&command.revision.to_le_bytes())?;
    w.write_all(&command.node.to_le_bytes())?;
    w.flush()
}

pub fn read_command(mut r: impl Read) -> io::Result<Option<Command>> {
    let mut b = [0; 16];
    if r.read(&mut b[..1])? == 0 {
        return Ok(None);
    }
    r.read_exact(&mut b[1..])?;
    if &b[..4] != b"WYC1" {
        return Err(invalid("invalid spatial command header"));
    }
    let command = Command {
        revision: u64::from_le_bytes(b[4..12].try_into().unwrap()),
        node: u32::from_le_bytes(b[12..16].try_into().unwrap()),
    };
    if (command.revision == 0) != (command.node == 0) {
        return Err(invalid("invalid spatial command"));
    }
    Ok(Some(command))
}

pub fn write_scene(mut w: impl Write, scene: &Scene) -> io::Result<()> {
    scene.validate()?;
    w.write_all(b"WYS2")?;
    w.write_all(&scene.revision.to_le_bytes())?;
    w.write_all(&[scene.nodes.len() as u8, scene.groups.len() as u8])?;
    for group in &scene.groups {
        w.write_all(&group.id.to_le_bytes())?;
        w.write_all(&group.parent.to_le_bytes())?;
        for value in group.pivot {
            w.write_all(&value.to_le_bytes())?;
        }
        for value in group.translation {
            w.write_all(&value.to_le_bytes())?;
        }
        w.write_all(&group.angles.map(|value| value as u8))?;
    }
    for node in &scene.nodes {
        w.write_all(&node.id.to_le_bytes())?;
        w.write_all(&node.parent.to_le_bytes())?;
        w.write_all(&[u8::from(node.actionable)])?;
        for value in node.rect.into_iter().chain([node.depth, node.elevation]) {
            w.write_all(&value.to_le_bytes())?;
        }
        w.write_all(&[node.yaw as u8])?;
        w.write_all(&node.colour)?;
        w.write_all(&[node.label.len() as u8])?;
        w.write_all(node.label.as_bytes())?;
        if let Some(image) = &node.preview {
            w.write_all(&image.width.to_le_bytes())?;
            w.write_all(&image.height.to_le_bytes())?;
            w.write_all(&image.rgba)?;
        } else {
            w.write_all(&[0; 4])?;
        }
    }
    w.flush()
}
fn take<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    r.read_exact(&mut bytes)?;
    Ok(bytes)
}
pub fn read_scene(mut r: impl Read) -> io::Result<Scene> {
    // New viewers can still reattach to a surviving v1 flat-scene process.
    let magic = take::<4>(&mut r)?;
    let hierarchical = match &magic {
        b"WYS1" => false,
        b"WYS2" => true,
        _ => return Err(invalid("invalid spatial scene header")),
    };
    let revision = u64::from_le_bytes(take(&mut r)?);
    let count = usize::from(take::<1>(&mut r)?[0]);
    if count == 0 || count > MAX_NODES || revision == 0 {
        return Err(invalid("invalid spatial scene header bounds"));
    }
    let group_count = if hierarchical {
        usize::from(take::<1>(&mut r)?[0])
    } else {
        0
    };
    if group_count > graph::MAX_GROUPS {
        return Err(invalid("spatial group budget exceeded"));
    }
    let mut groups = Vec::with_capacity(group_count);
    for _ in 0..group_count {
        let id = u32::from_le_bytes(take(&mut r)?);
        let parent = u32::from_le_bytes(take(&mut r)?);
        let mut pivot = [0; 3];
        let mut translation = [0; 3];
        for value in &mut pivot {
            *value = u16::from_le_bytes(take(&mut r)?);
        }
        for value in &mut translation {
            *value = i16::from_le_bytes(take(&mut r)?);
        }
        let angles = take::<3>(&mut r)?.map(|value| value as i8);
        groups.push(Group {
            id,
            parent,
            pivot,
            translation,
            angles,
        });
    }
    // Reject malformed topology before allocating preview pixels.
    graph::resolve(&groups)?;
    let mut nodes = Vec::with_capacity(count);
    let mut budget = MAX_IMAGE_BYTES;
    for _ in 0..count {
        let id = u32::from_le_bytes(take(&mut r)?);
        let parent = if hierarchical {
            u32::from_le_bytes(take(&mut r)?)
        } else {
            0
        };
        let actionable = match take::<1>(&mut r)?[0] {
            0 => false,
            1 => true,
            _ => return Err(invalid("invalid node action flag")),
        };
        let mut rect = [0; 4];
        for value in &mut rect {
            *value = u16::from_le_bytes(take(&mut r)?);
        }
        let depth = u16::from_le_bytes(take(&mut r)?);
        let elevation = u16::from_le_bytes(take(&mut r)?);
        let yaw = take::<1>(&mut r)?[0] as i8;
        let colour = take::<3>(&mut r)?;
        let length = usize::from(take::<1>(&mut r)?[0]);
        if length > MAX_LABEL {
            return Err(invalid("oversized spatial label"));
        }
        let mut label = vec![0; length];
        r.read_exact(&mut label)?;
        let label = String::from_utf8(label).map_err(|_| invalid("invalid spatial label"))?;
        let width = u16::from_le_bytes(take(&mut r)?);
        let height = u16::from_le_bytes(take(&mut r)?);
        let preview = if width == 0 && height == 0 {
            None
        } else {
            let size = Preview::bytes(width, height)?;
            budget = budget
                .checked_sub(size)
                .ok_or_else(|| invalid("preview budget exceeded"))?;
            let mut rgba = vec![0; size];
            r.read_exact(&mut rgba)?;
            Some(Preview {
                width,
                height,
                rgba,
            })
        };
        nodes.push(Node {
            id,
            parent,
            actionable,
            rect,
            depth,
            elevation,
            yaw,
            colour,
            label,
            preview,
        });
    }
    let scene = Scene {
        revision,
        groups,
        nodes,
    };
    scene.validate()?;
    Ok(scene)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node() -> Node {
        Node {
            id: 1,
            parent: 0,
            actionable: true,
            rect: [100, 100, 160, 100],
            depth: 18,
            elevation: 30,
            yaw: 10,
            colour: [10, 20, 30],
            label: "Test".into(),
            preview: Some(Preview {
                width: 1,
                height: 1,
                rgba: vec![1, 2, 3, 255],
            }),
        }
    }
    #[test]
    fn roundtrip_and_stale_activation() {
        let scene = Scene {
            revision: 4,
            groups: vec![],
            nodes: vec![node()],
        };
        let mut wire = Vec::new();
        write_scene(&mut wire, &scene).unwrap();
        assert_eq!(read_scene(&wire[..]).unwrap(), scene);
        assert!(scene.actionable(Command {
            revision: 4,
            node: 1
        }));
        assert!(!scene.actionable(Command {
            revision: 3,
            node: 1
        }));
        assert!(read_scene(&wire[..wire.len() - 1]).is_err());
    }
    #[test]
    fn reject_duplicate_out_of_bounds_and_oversized_images() {
        assert!(
            Scene {
                revision: 1,
                groups: vec![],
                nodes: vec![node(), node()]
            }
            .validate()
            .is_err()
        );
        let mut n = node();
        n.rect[0] = 999;
        assert!(n.validate().is_err());
        let mut n = node();
        n.elevation = 0;
        n.yaw = 25;
        assert!(n.validate().is_err());
        let mut n = node();
        n.preview.as_mut().unwrap().width = 257;
        assert!(n.validate().is_err());
    }
    #[test]
    fn backwards_read_flat_v1_scene() {
        let scene = Scene {
            revision: 1,
            groups: vec![],
            nodes: vec![node()],
        };
        let mut data = Vec::new();
        write_scene(&mut data, &scene).unwrap();
        assert_eq!(&data[..4], b"WYS2");
        data[..4].copy_from_slice(b"WYS1");
        data.drain(13..14); // group count
        data.drain(17..21); // node parent
        assert_eq!(read_scene(&data[..]).unwrap(), scene);
    }
    #[test]
    fn nested_placement_and_bounds() {
        let mut n = node();
        n.parent = 20;
        let mut scene = Scene {
            revision: 1,
            nodes: vec![n],
            groups: vec![
                Group {
                    id: 10,
                    parent: 0,
                    pivot: [500, 280, 40],
                    translation: [0, 0, 15],
                    angles: [0, 0, 0],
                },
                Group {
                    id: 20,
                    parent: 10,
                    pivot: [180, 150, 40],
                    translation: [0, 0, 10],
                    angles: [0, 10, 0],
                },
            ],
        };
        scene.validate().unwrap();
        let mut data = vec![];
        write_scene(&mut data, &scene).unwrap();
        assert_eq!(read_scene(&data[..]).unwrap(), scene);
        scene.groups[1].translation = [-128, 0, -128];
        assert!(scene.validate().is_err());
        scene.nodes[0].parent = 99;
        assert!(scene.validate().is_err());
    }
    #[test]
    fn signed_virtual_nodes_require_clip_ancestry_and_roundtrip() {
        use crate::spatial_clip::{ClipRect, encode_virtual_rect};
        let mut n = node();
        n.parent = 10;
        n.rect = encode_virtual_rect([-100, -20, 160, 100]).unwrap();
        n.yaw = 0;
        let group = Group {
            id: 10,
            parent: 0,
            pivot: [(-20i16) as u16, 30, 25],
            translation: [0; 3],
            angles: [0; 3],
        };
        let mut scene = Scene {
            revision: 1,
            groups: vec![group],
            nodes: vec![n],
        };
        assert!(scene.validate().is_err());
        scene.groups.extend(
            ClipRect::new([0, 0, 1000, 560])
                .unwrap()
                .markers(10)
                .unwrap(),
        );
        scene.validate().unwrap();
        let mut bytes = Vec::new();
        write_scene(&mut bytes, &scene).unwrap();
        assert_eq!(read_scene(bytes.as_slice()).unwrap(), scene);
        let (center, _, _) = scene.nodes[0].placed(scene.transforms().unwrap()[&10]);
        assert_eq!(center, [-520., 250., 39.]);
        // Even with a clip, a visible solid behind the canvas is invalid.
        scene.groups[0].translation[2] = -60;
        assert!(scene.validate().is_err());
        scene.groups[0].translation[2] = 0;
        scene.nodes[0].rect[0] = (-1001i16) as u16;
        assert!(scene.validate().is_err());
        scene.nodes[0].rect[0] = (-100i16) as u16;
        scene.groups[0].pivot[0] = (-1001i16) as u16;
        assert!(scene.validate().is_err());
    }
    #[test]
    fn bounded_commands() {
        let mut wire = vec![];
        write_command(&mut wire, Command::INITIAL).unwrap();
        assert_eq!(read_command(&wire[..]).unwrap(), Some(Command::INITIAL));
        assert!(
            write_command(
                Vec::new(),
                Command {
                    revision: 1,
                    node: 0
                }
            )
            .is_err()
        );
    }
}
