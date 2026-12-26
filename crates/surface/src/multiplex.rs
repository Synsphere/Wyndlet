//! WYM5 envelope around bounded WYAP/3 pixel messages. Surface IDs belong to
//! one process connection; a fresh connection starts at PRIMARY. IDs are
//! never recycled within that connection. Each process can own four auxiliary
//! surfaces; every live configured surface may request another via user input.
use super::{Frame, Input, Resolution, Update, difference, invalid, read_frame, read_input, write_frame, write_input};
use std::{collections::BTreeMap, io::{self, Read, Write}};
use crate::metadata::{Metadata, read_metadata, write_metadata};

const MAGIC: [u8; 4] = *b"WYM5";
pub type SurfaceId = u32;
pub const PRIMARY: SurfaceId = 1;
pub const MAX_AUXILIARY: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub surface: SurfaceId,
    pub input: Input,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Reply {
    pub surface: SurfaceId,
    pub opened: Option<SurfaceId>,
    pub metadata: Option<Metadata>,
    pub frame: Frame,
}

fn envelope(mut writer: impl Write, surface: SurfaceId, opened: SurfaceId) -> io::Result<()> {
    if surface == 0 { return Err(invalid("zero surface id")); }
    writer.write_all(&MAGIC)?;
    writer.write_all(&surface.to_le_bytes())?;
    writer.write_all(&opened.to_le_bytes())
}

fn read_envelope(mut reader: impl Read) -> io::Result<Option<(SurfaceId, SurfaceId)>> {
    let mut bytes = [0; 12];
    if reader.read(&mut bytes[..1])? == 0 { return Ok(None); }
    reader.read_exact(&mut bytes[1..])?;
    if bytes[..4] != MAGIC { return Err(invalid("invalid multiplex header; rebuild all executables")); }
    let surface = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let opened = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    if surface == 0 { return Err(invalid("zero surface id")); }
    Ok(Some((surface, opened)))
}

pub fn write_request(mut writer: impl Write, seq: u32, request: Request) -> io::Result<()> {
    envelope(&mut writer, request.surface, 0)?;
    write_input(writer, seq, request.input)
}

pub fn read_request(mut reader: impl Read) -> io::Result<Option<(u32, Request)>> {
    let Some((surface, reserved)) = read_envelope(&mut reader)? else { return Ok(None); };
    if reserved != 0 { return Err(invalid("request cannot announce surface")); }
    let (seq, input) = read_input(reader)?.ok_or_else(|| invalid("missing multiplex command"))?;
    Ok(Some((seq, Request { surface, input })))
}

pub fn write_reply(mut writer: impl Write, reply: &Reply) -> io::Result<()> {
    envelope(&mut writer, reply.surface, reply.opened.unwrap_or(0))?;
    write_metadata(&mut writer, reply.metadata.as_ref())?;
    write_frame(writer, &reply.frame)
}

pub fn read_reply(mut reader: impl Read) -> io::Result<Reply> {
    let (surface, opened) = read_envelope(&mut reader)?.ok_or_else(|| invalid("missing multiplex reply"))?;
    Ok(Reply { surface, opened: (opened != 0).then_some(opened), metadata: read_metadata(&mut reader)?, frame: read_frame(reader)? })
}

/// Supervisor-side connection state. Validation is transactional: an invalid
/// message cannot introduce a new surface or advance any surface baseline.
pub struct SurfaceBook {
    live: BTreeMap<SurfaceId, Option<Resolution>>,
    highest: SurfaceId,
    parents: BTreeMap<SurfaceId, SurfaceId>,
    metadata: BTreeMap<SurfaceId, Metadata>,
    allow_auxiliary: bool,
}

impl SurfaceBook {
    pub fn new(allow_auxiliary: bool) -> Self {
        Self { live: BTreeMap::from([(PRIMARY, None)]), highest: PRIMARY, parents: BTreeMap::new(), metadata: BTreeMap::new(), allow_auxiliary }
    }

    pub fn check_request(&self, request: Request) -> io::Result<()> {
        let previous = self.live.get(&request.surface).ok_or_else(|| invalid("unknown or retired surface"))?;
        match request.input {
            Input::CloseSurface if request.surface == PRIMARY => Err(invalid("cannot close primary via surface command")),
            Input::CloseSurface if self.parents.values().any(|&parent| parent == request.surface) => Err(invalid("retire descendants first")),
            Input::Configure(_) | Input::CloseSurface => Ok(()),
            _ if previous.is_none() => Err(invalid("Configure required before surface input")),
            _ => Ok(()),
        }
    }

    pub fn accept(&mut self, seq: u32, request: Request, reply: &Reply) -> io::Result<()> {
        self.check_request(request)?;
        if reply.surface != request.surface || reply.frame.seq != seq {
            return Err(invalid("reply addressed to wrong surface or sequence"));
        }
        let previous = self.live[&request.surface];
        if request.input == Input::CloseSurface {
            if reply.metadata.is_some() || reply.opened.is_some() || !matches!(&reply.frame.update, Update::Unchanged)
                || reply.frame.size != previous.unwrap_or_default() {
                return Err(invalid("invalid surface close acknowledgement"));
            }
            self.live.remove(&request.surface);
            self.parents.remove(&request.surface);
            self.metadata.remove(&request.surface);
            return Ok(());
        }
        reply.frame.validate_reply(seq, request.input, previous)?;
        match (&reply.metadata, request.input) {
            (Some(metadata), Input::Configure(_)) => {
                metadata.validate()?;
                if self.metadata.get(&request.surface).is_some_and(|old| old != metadata) {
                    return Err(invalid("metadata changed during surface lifetime"));
                }
            }
            (None, Input::Configure(_)) => return Err(invalid("missing configured surface metadata")),
            (Some(_), _) => return Err(invalid("unexpected window metadata")),
            (None, _) => {}
        }
        if let Some(id) = reply.opened {
            if !self.allow_auxiliary || self.live.len() > MAX_AUXILIARY
                || id <= self.highest || !matches!(request.input, Input::Left(..) | Input::Right(..) | Input::Text(_) | Input::Key { pressed: true, .. }) {
                return Err(invalid("invalid auxiliary announcement"));
            }
        }
        if let Some(metadata) = &reply.metadata { self.metadata.insert(request.surface, metadata.clone()); }
        self.live.insert(request.surface, Some(reply.frame.size));
        if let Some(id) = reply.opened {
            self.live.insert(id, None);
            self.parents.insert(id, request.surface);
            self.highest = id;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Raster {
    parent: Option<SurfaceId>,
    size: Option<Resolution>,
    previous: Vec<u8>,
    pixels: Vec<u8>,
}

/// Return true from a draw callback to request an auxiliary window.
/// Only the application decides when to make this request. The compositor
/// supplies its own shell, routes by ID, and may decline when capacity is full.
pub fn serve_multi(metadata: impl Fn(SurfaceId) -> Metadata, draw: impl FnMut(SurfaceId, Input, Resolution, &mut [u8]) -> bool) -> io::Result<()> {
    serve_stream(io::stdin().lock(), io::stdout().lock(), metadata, draw)
}

fn serve_stream(mut reader: impl Read, mut writer: impl Write, metadata: impl Fn(SurfaceId) -> Metadata, mut draw: impl FnMut(SurfaceId, Input, Resolution, &mut [u8]) -> bool) -> io::Result<()> {
    let mut surfaces = BTreeMap::from([(PRIMARY, Raster::default())]);
    let mut expected = 1_u32;
    let mut highest = PRIMARY;
    while let Some((seq, request)) = read_request(&mut reader)? {
        if seq != expected { return Err(invalid("unexpected multiplex command sequence")); }
        if request.input == Input::CloseSurface && surfaces.values().any(|r| r.parent == Some(request.surface)) {
            return Err(invalid("retire descendants first"));
        }
        let raster = surfaces.get_mut(&request.surface).ok_or_else(|| invalid("unknown or retired surface"))?;
        let reply = if request.input == Input::CloseSurface {
            if request.surface == PRIMARY { return Err(invalid("cannot close primary via surface command")); }
            let size = raster.size.unwrap_or_default();
            surfaces.remove(&request.surface);
            Reply { surface: request.surface, opened: None, metadata: None, frame: Frame { seq, size, update: Update::Unchanged } }
        } else {
            let configured = if let Input::Configure(size) = request.input {
                raster.size = Some(size);
                raster.pixels.resize(size.byte_len(), 0);
                true
            } else { false };
            let size = raster.size.ok_or_else(|| invalid("Configure required before surface input"))?;
            let open = draw(request.surface, request.input, size, &mut raster.pixels);
            let update = if configured { Update::Full(raster.pixels.clone()) } else { difference(size, &raster.previous, &raster.pixels) };
            std::mem::swap(&mut raster.previous, &mut raster.pixels);
            raster.pixels.resize(size.byte_len(), 0);
            let opened = if open && surfaces.len() <= MAX_AUXILIARY
                && matches!(request.input, Input::Left(..) | Input::Right(..) | Input::Text(_) | Input::Key { pressed: true, .. }) {
                highest = highest.checked_add(1).ok_or_else(|| invalid("surface id exhausted"))?;
                surfaces.insert(highest, Raster { parent: Some(request.surface), ..Raster::default() });
                Some(highest)
            } else { None };
            Reply { surface: request.surface, opened, metadata: configured.then(|| metadata(request.surface)), frame: Frame { seq, size, update } }
        };
        write_reply(&mut writer, &reply)?;
        expected = expected.checked_add(1).ok_or_else(|| invalid("sequence exhausted"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_baselines_and_monotonic_reopen() {
        use Input::*;
        use Resolution::*;
        let requests = [(1, Configure(Standard)), (1, Left(1, 1)), (2, Configure(Double)),
            (1, Render), (2, Render), (2, CloseSurface), (1, Left(1, 1)), (3, Configure(Standard))];
        let mut bytes = Vec::new();
        for (i, (surface, input)) in requests.into_iter().enumerate() {
            write_request(&mut bytes, i as u32 + 1, Request { surface, input }).unwrap();
        }
        let mut replies = Vec::new();
        serve_stream(bytes.as_slice(), &mut replies, |_| Metadata::default(), |id, input, _, pixels| {
            pixels.fill(id as u8);
            matches!(input, Left(..))
        }).unwrap();
        let mut stream = replies.as_slice();
        let mut book = SurfaceBook::new(true);
        for (i, (surface, input)) in requests.into_iter().enumerate() {
            let reply = read_reply(&mut stream).unwrap();
            book.accept(i as u32 + 1, Request { surface, input }, &reply).unwrap();
            match i {
                1 => assert_eq!(reply.opened, Some(2)),
                2 => assert!(matches!(reply.frame.update, Update::Full(p) if p[0] == 2 && p.len() == Double.byte_len())),
                3 | 4 | 5 => assert_eq!(reply.frame.update, Update::Unchanged),
                6 => assert_eq!(reply.opened, Some(3)),
                _ => {}
            }
        }
        assert!(stream.is_empty());
        assert!(book.check_request(Request { surface: 2, input: Render }).is_err());
        assert!(book.check_request(Request { surface: 1, input: CloseSurface }).is_err());
    }

    #[test]
    fn several_live_surfaces_allow_nested_requests_and_enforce_capacity() {
        let size = Resolution::Standard;
        let mut book = SurfaceBook::new(true);
        let mut seq = 1;
        let configure = |seq, id| Reply { surface: id, opened: None, metadata: Some(Metadata::default()), frame: Frame { seq, size, update: Update::Full(vec![0; size.byte_len()]) } };
        book.accept(seq, Request { surface: PRIMARY, input: Input::Configure(size) }, &configure(seq, PRIMARY)).unwrap();
        let input = Input::Left(1, 1);
        for id in 2..=5 {
            seq += 1;
            let owner = if id == 2 { PRIMARY } else { 2 };
            let reply = Reply { surface: owner, opened: Some(id), metadata: None, frame: Frame { seq, size, update: Update::Unchanged } };
            book.accept(seq, Request { surface: owner, input }, &reply).unwrap();
            seq += 1;
            book.accept(seq, Request { surface: id, input: Input::Configure(size) }, &configure(seq, id)).unwrap();
        }
        seq += 1;
        let open = Reply { surface: PRIMARY, opened: Some(6), metadata: None, frame: Frame { seq, size, update: Update::Unchanged } };
        assert!(book.accept(seq, Request { surface: PRIMARY, input }, &open).is_err());
        assert!(book.check_request(Request { surface: 6, input: Input::Configure(size) }).is_err());
        assert!(book.check_request(Request { surface: 2, input: Input::CloseSurface }).is_err());
        let close = Reply { surface: 3, opened: None, metadata: None, frame: Frame { seq, size, update: Update::Unchanged } };
        book.accept(seq, Request { surface: 3, input: Input::CloseSurface }, &close).unwrap();
        seq += 1;
        let open = Reply { surface: PRIMARY, opened: Some(6), metadata: None, frame: Frame { seq, size, update: Update::Unchanged } };
        book.accept(seq, Request { surface: PRIMARY, input }, &open).unwrap();
        assert!(book.check_request(Request { surface: 3, input: Input::Render }).is_err());
    }

    #[test]
    fn rejects_cross_surface_stale_and_unapproved_announcements() {
        let size = Resolution::Standard;
        let req = Request { surface: PRIMARY, input: Input::Configure(size) };
        let mut book = SurfaceBook::new(true);
        let mut reply = Reply { surface: 2, opened: None, metadata: Some(Metadata::default()), frame: Frame { seq: 1, size, update: Update::Full(vec![0; size.byte_len()]) } };
        assert!(book.accept(1, req, &reply).is_err());
        reply.surface = PRIMARY;
        book.accept(1, req, &reply).unwrap();
        let req = Request { surface: PRIMARY, input: Input::Left(1, 1) };
        reply.frame.seq = 2;
        reply.metadata = None;
        reply.frame.update = Update::Unchanged;
        reply.opened = Some(2);
        book.accept(2, req, &reply).unwrap();
        assert!(book.accept(2, req, &reply).is_err());
        assert!(book.check_request(Request { surface: 2, input: Input::Render }).is_err());
        let mut no_aux = SurfaceBook::new(false);
        reply.frame.seq = 1;
        reply.metadata = Some(Metadata::default());
        reply.opened = None;
        reply.frame.update = Update::Full(vec![0; size.byte_len()]);
        no_aux.accept(1, Request { surface: PRIMARY, input: Input::Configure(size) }, &reply).unwrap();
        reply.frame.seq = 2;
        reply.metadata = None;
        reply.frame.update = Update::Unchanged;
        reply.opened = Some(2);
        assert!(no_aux.accept(2, req, &reply).is_err());
    }
}
