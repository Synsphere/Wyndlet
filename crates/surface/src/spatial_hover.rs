//! HPR1: negotiated, revision-neutral hover enrichment. An inert scene marker
//! advertises a reserved WYC1 query namespace; WYR1 replies are not scenes.
//! Never carry paths, executable data or unbounded source images to the host.
use crate::{
    spatial_graph::Group,
    spatial_pointer_wire::Request,
    spatial_ui::{self, Command, Preview, Scene},
};
use std::io::{self, Read, Write};

pub const MAX_EDGE: u16 = 768;
pub const MAX_TEXT: usize = 96;
const MARKER: u32 = 0x5100_0000;
const QUERY: u32 = 0x5200_0000;
const MAGIC: &[u8; 4] = b"WYR1";
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid HPR1 hover reply or request",
    )
}
pub fn eligible(node: u16) -> bool {
    (100..=111).contains(&node) || (200..=206).contains(&node)
}
pub fn marker() -> Group {
    Group {
        id: MARKER,
        parent: 0,
        pivot: [0; 3],
        translation: [0; 3],
        angles: [0; 3],
    }
}
pub fn advertised(scene: &Scene) -> bool {
    scene.groups.iter().any(|g| *g == marker())
        && !scene.groups.iter().any(|g| g.parent == MARKER)
        && !scene
            .nodes
            .iter()
            .any(|n| n.parent == MARKER || n.id == MARKER)
}
pub fn request(revision: u64, node: u16) -> Request {
    Request::Activation(Command {
        revision,
        node: QUERY | u32::from(node),
    })
}
pub fn request_node(request: Request) -> Option<u16> {
    let Request::Activation(c) = request else {
        return None;
    };
    let node = (c.node & 0xffff) as u16;
    (c.node & 0xffff_0000 == QUERY && c.revision != 0 && eligible(node)).then_some(node)
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverReply {
    pub revision: u64,
    pub node: u16,
    pub pending: bool,
    pub name: String,
    pub details: String,
    pub preview: Option<Preview>,
}
fn text_ok(s: &str) -> bool {
    s.len() <= MAX_TEXT && s.bytes().all(|b| (32..=126).contains(&b))
}
fn pixels(w: u16, h: u16) -> io::Result<usize> {
    if w == 0 || h == 0 || w > MAX_EDGE || h > MAX_EDGE {
        return Err(invalid());
    }
    Ok(usize::from(w) * usize::from(h) * 4)
}
impl HoverReply {
    pub fn valid(&self) -> bool {
        self.revision != 0
            && eligible(self.node)
            && text_ok(&self.name)
            && text_ok(&self.details)
            && (!self.pending || self.preview.is_none())
            && self
                .preview
                .as_ref()
                .is_none_or(|p| pixels(p.width, p.height).is_ok_and(|n| n == p.rgba.len()))
    }
    pub fn matches(&self, revision: u64, node: u16) -> bool {
        self.revision == revision && self.node == node
    }
}
pub fn write_reply(mut w: impl Write, reply: &HoverReply) -> io::Result<()> {
    if !reply.valid() {
        return Err(invalid());
    }
    w.write_all(MAGIC)?;
    w.write_all(&reply.revision.to_le_bytes())?;
    w.write_all(&reply.node.to_le_bytes())?;
    w.write_all(&[
        u8::from(reply.pending),
        reply.name.len() as u8,
        reply.details.len() as u8,
    ])?;
    let (width, height) = reply
        .preview
        .as_ref()
        .map_or((0, 0), |p| (p.width, p.height));
    w.write_all(&width.to_le_bytes())?;
    w.write_all(&height.to_le_bytes())?;
    w.write_all(reply.name.as_bytes())?;
    w.write_all(reply.details.as_bytes())?;
    if let Some(p) = &reply.preview {
        w.write_all(&p.rgba)?;
    }
    w.flush()
}
fn take<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b)?;
    Ok(b)
}
fn read_body(mut r: impl Read) -> io::Result<HoverReply> {
    let revision = u64::from_le_bytes(take(&mut r)?);
    let node = u16::from_le_bytes(take(&mut r)?);
    let [pending, n, d] = take(&mut r)?;
    let w = u16::from_le_bytes(take(&mut r)?);
    let h = u16::from_le_bytes(take(&mut r)?);
    if revision == 0
        || !eligible(node)
        || pending > 1
        || usize::from(n) > MAX_TEXT
        || usize::from(d) > MAX_TEXT
    {
        return Err(invalid());
    }
    let size = if w == 0 && h == 0 { 0 } else { pixels(w, h)? };
    if pending == 1 && size != 0 {
        return Err(invalid());
    }
    let mut read_text = |length: u8| -> io::Result<String> {
        let mut b = vec![0; usize::from(length)];
        r.read_exact(&mut b)?;
        let s = String::from_utf8(b).map_err(|_| invalid())?;
        if !text_ok(&s) {
            return Err(invalid());
        }
        Ok(s)
    };
    let name = read_text(n)?;
    let details = read_text(d)?;
    let preview = if size == 0 {
        None
    } else {
        let mut rgba = vec![0; size];
        r.read_exact(&mut rgba)?;
        Some(Preview {
            width: w,
            height: h,
            rgba,
        })
    };
    Ok(HoverReply {
        revision,
        node,
        pending: pending == 1,
        name,
        details,
        preview,
    })
}
#[derive(Debug)]
pub enum Packet {
    Scene(Scene),
    Hover(HoverReply),
}
pub fn read_packet(mut r: impl Read) -> io::Result<Packet> {
    let magic = take::<4>(&mut r)?;
    if &magic == MAGIC {
        read_body(r).map(Packet::Hover)
    } else {
        spatial_ui::read_scene(io::Cursor::new(magic).chain(r)).map(Packet::Scene)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hover_reply_roundtrip_and_bounds() {
        let frame = HoverReply {
            revision: 7,
            node: 100,
            pending: false,
            name: "file.png".into(),
            details: "PNG | 10 B".into(),
            preview: Some(Preview {
                width: 2,
                height: 1,
                rgba: vec![42; 8],
            }),
        };
        let mut b = Vec::new();
        write_reply(&mut b, &frame).unwrap();
        let Packet::Hover(got) = read_packet(b.as_slice()).unwrap() else {
            panic!()
        };
        assert_eq!(got, frame);
        assert!(got.matches(7, 100));
        assert!(!got.matches(8, 100));
        for n in 0..b.len() {
            assert!(read_packet(&b[..n]).is_err());
        }
        // width starts at byte 17; reject before allocating payload.
        b[17..19].copy_from_slice(&769u16.to_le_bytes());
        assert!(read_packet(b.as_slice()).is_err());
        let mut bad = frame.clone();
        bad.pending = true;
        assert!(write_reply(Vec::new(), &bad).is_err());
        bad = frame;
        bad.name = "\n".into();
        assert!(write_reply(Vec::new(), &bad).is_err());
    }
    #[test]
    fn query_namespace_is_bounded() {
        assert_eq!(request_node(request(7, 100)), Some(100));
        assert_eq!(request_node(request(0, 100)), None);
        assert_eq!(request_node(request(7, 323)), None);
        assert_eq!(
            request_node(Request::Activation(Command {
                revision: 7,
                node: 100
            })),
            None
        );
    }
}
