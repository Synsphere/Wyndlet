//! Bounded declarative 3D content from an admitted independent application.
//! Coordinates are in a 1000 x 560 logical content volume, with positive Z
//! toward the viewer. No executable code, arbitrary GPU resources or paths.
use crate::invalid;
use std::{collections::BTreeSet, io::{self, Read, Write}};

pub const WIDTH: u16 = 1000;
pub const HEIGHT: u16 = 560;
pub const MAX_NODES: usize = 40;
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
    fn validate(&self) -> io::Result<usize> {
        let [x, y, w, h] = self.rect;
        if self.id == 0 || w < 10 || h < 10 || u32::from(x) + u32::from(w) > u32::from(WIDTH)
            || u32::from(y) + u32::from(h) > u32::from(HEIGHT) || self.depth == 0
            || self.depth > 72 || u32::from(self.depth) + u32::from(self.elevation) > 100
            || !(-25..=25).contains(&self.yaw) || self.label.len() > MAX_LABEL
            || !self.label.bytes().all(|b| (32..=126).contains(&b)) {
            return Err(invalid("invalid spatial UI node"));
        }
        // Conservative enclosure: a turned cuboid must remain in the content
        // rectangle, including the extra depth projected on its X axis.
        let a = f32::from(self.yaw).to_radians();
        let half = (f32::from(w) * a.cos().abs() + f32::from(self.depth) * a.sin().abs()) * 0.5;
        let center = f32::from(x) + f32::from(w) * 0.5;
        let z_half = (f32::from(w) * a.sin().abs() + f32::from(self.depth) * a.cos().abs()) * 0.5;
        let z_center = f32::from(self.elevation) + f32::from(self.depth) * 0.5;
        if center - half < -0.001 || center + half > f32::from(WIDTH) + 0.001
            || z_center - z_half < -0.001 || z_center + z_half > 100.001 {
            return Err(invalid("rotated node exceeds content volume"));
        }
        if let Some(image) = &self.preview {
            let count = Preview::bytes(image.width, image.height)?;
            if image.rgba.len() != count { return Err(invalid("invalid preview bytes")); }
            Ok(count)
        } else { Ok(0) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scene {
    pub revision: u64,
    pub nodes: Vec<Node>,
}
impl Scene {
    pub fn validate(&self) -> io::Result<()> {
        if self.revision == 0 || self.nodes.is_empty() || self.nodes.len() > MAX_NODES {
            return Err(invalid("invalid spatial scene revision or node count"));
        }
        let mut ids = BTreeSet::new();
        let mut bytes = 0;
        for node in &self.nodes {
            if !ids.insert(node.id) { return Err(invalid("duplicate spatial node ID")); }
            bytes += node.validate()?;
            if bytes > MAX_IMAGE_BYTES { return Err(invalid("preview budget exceeded")); }
        }
        Ok(())
    }
    pub fn actionable(&self, command: Command) -> bool {
        self.revision == command.revision && self.nodes.iter().any(|n| n.id == command.node && n.actionable)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    pub revision: u64,
    pub node: u32,
}
impl Command {
    pub const INITIAL: Self = Self { revision: 0, node: 0 };
}

pub fn write_command(mut w: impl Write, command: Command) -> io::Result<()> {
    if (command.revision == 0) != (command.node == 0) { return Err(invalid("invalid spatial command")); }
    w.write_all(b"WYC1")?;
    w.write_all(&command.revision.to_le_bytes())?;
    w.write_all(&command.node.to_le_bytes())?;
    w.flush()
}

pub fn read_command(mut r: impl Read) -> io::Result<Option<Command>> {
    let mut b = [0; 16];
    if r.read(&mut b[..1])? == 0 { return Ok(None); }
    r.read_exact(&mut b[1..])?;
    if &b[..4] != b"WYC1" { return Err(invalid("invalid spatial command header")); }
    let command = Command { revision: u64::from_le_bytes(b[4..12].try_into().unwrap()), node: u32::from_le_bytes(b[12..16].try_into().unwrap()) };
    if (command.revision == 0) != (command.node == 0) { return Err(invalid("invalid spatial command")); }
    Ok(Some(command))
}

pub fn write_scene(mut w: impl Write, scene: &Scene) -> io::Result<()> {
    scene.validate()?;
    w.write_all(b"WYS1")?;
    w.write_all(&scene.revision.to_le_bytes())?;
    w.write_all(&[scene.nodes.len() as u8])?;
    for node in &scene.nodes {
        w.write_all(&node.id.to_le_bytes())?;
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
        } else { w.write_all(&[0; 4])?; }
    }
    w.flush()
}
fn take<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    r.read_exact(&mut bytes)?;
    Ok(bytes)
}
pub fn read_scene(mut r: impl Read) -> io::Result<Scene> {
    if &take::<4>(&mut r)? != b"WYS1" { return Err(invalid("invalid spatial scene header")); }
    let revision = u64::from_le_bytes(take(&mut r)?);
    let count = usize::from(take::<1>(&mut r)?[0]);
    if count == 0 || count > MAX_NODES || revision == 0 { return Err(invalid("invalid spatial scene header bounds")); }
    let mut nodes = Vec::with_capacity(count);
    let mut budget = MAX_IMAGE_BYTES;
    for _ in 0..count {
        let id = u32::from_le_bytes(take(&mut r)?);
        let actionable = match take::<1>(&mut r)?[0] { 0 => false, 1 => true, _ => return Err(invalid("invalid node action flag")) };
        let mut rect = [0; 4];
        for value in &mut rect { *value = u16::from_le_bytes(take(&mut r)?); }
        let depth = u16::from_le_bytes(take(&mut r)?);
        let elevation = u16::from_le_bytes(take(&mut r)?);
        let yaw = take::<1>(&mut r)?[0] as i8;
        let colour = take::<3>(&mut r)?;
        let length = usize::from(take::<1>(&mut r)?[0]);
        if length > MAX_LABEL { return Err(invalid("oversized spatial label")); }
        let mut label = vec![0; length];
        r.read_exact(&mut label)?;
        let label = String::from_utf8(label).map_err(|_| invalid("invalid spatial label"))?;
        let width = u16::from_le_bytes(take(&mut r)?);
        let height = u16::from_le_bytes(take(&mut r)?);
        let preview = if width == 0 && height == 0 { None } else {
            let size = Preview::bytes(width, height)?;
            budget = budget.checked_sub(size).ok_or_else(|| invalid("preview budget exceeded"))?;
            let mut rgba = vec![0; size];
            r.read_exact(&mut rgba)?;
            Some(Preview { width, height, rgba })
        };
        nodes.push(Node { id, actionable, rect, depth, elevation, yaw, colour, label, preview });
    }
    let scene = Scene { revision, nodes };
    scene.validate()?;
    Ok(scene)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node() -> Node {
        Node { id: 1, actionable: true, rect: [100, 100, 160, 100], depth: 18, elevation: 30, yaw: 10,
            colour: [10, 20, 30], label: "Test".into(), preview: Some(Preview { width: 1, height: 1, rgba: vec![1, 2, 3, 255] }) }
    }
    #[test]
    fn roundtrip_and_stale_activation() {
        let scene = Scene { revision: 4, nodes: vec![node()] };
        let mut wire = Vec::new();
        write_scene(&mut wire, &scene).unwrap();
        assert_eq!(read_scene(&wire[..]).unwrap(), scene);
        assert!(scene.actionable(Command { revision: 4, node: 1 }));
        assert!(!scene.actionable(Command { revision: 3, node: 1 }));
        assert!(read_scene(&wire[..wire.len()-1]).is_err());
    }
    #[test]
    fn reject_duplicate_out_of_bounds_and_oversized_images() {
        assert!(Scene { revision: 1, nodes: vec![node(), node()] }.validate().is_err());
        let mut n = node(); n.rect[0] = 999;
        assert!(n.validate().is_err());
        let mut n = node(); n.elevation = 0; n.yaw = 25;
        assert!(n.validate().is_err());
        let mut n = node(); n.preview.as_mut().unwrap().width = 257;
        assert!(n.validate().is_err());
    }
    #[test]
    fn bounded_commands() {
        let mut wire = vec![];
        write_command(&mut wire, Command::INITIAL).unwrap();
        assert_eq!(read_command(&wire[..]).unwrap(), Some(Command::INITIAL));
        assert!(write_command(Vec::new(), Command { revision: 1, node: 0 }).is_err());
    }
}
