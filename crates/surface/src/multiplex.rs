//! WYM7 reply and WYE7 event envelopes around bounded WYAP/4 pixel messages. Surface IDs belong to
//! one process connection; a fresh connection starts at PRIMARY. IDs are
//! never recycled within that connection. Each process can own four auxiliary
//! surfaces; every live configured surface may request another via user input.
//! The primary may also announce a child on its independent event sequence.
use super::{
    Frame, Input, Resolution, Update, difference, invalid, read_frame, read_input, write_frame,
    write_input,
};
use crate::metadata::{Metadata, read_metadata, write_metadata};
use crate::scene::{BackendKind, ConnectionKey, SurfaceKey, SurfaceTree};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
};

const MAGIC: [u8; 4] = *b"WYM7";
const EVENT_MAGIC: [u8; 4] = *b"WYE7";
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

fn envelope(
    mut writer: impl Write,
    magic: [u8; 4],
    surface: SurfaceId,
    opened: SurfaceId,
) -> io::Result<()> {
    if surface == 0 {
        return Err(invalid("zero surface id"));
    }
    writer.write_all(&magic)?;
    writer.write_all(&surface.to_le_bytes())?;
    writer.write_all(&opened.to_le_bytes())
}

fn read_envelope(mut reader: impl Read) -> io::Result<Option<([u8; 4], SurfaceId, SurfaceId)>> {
    let mut bytes = [0; 12];
    if reader.read(&mut bytes[..1])? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut bytes[1..])?;
    let magic: [u8; 4] = bytes[..4].try_into().unwrap();
    if magic != MAGIC && magic != EVENT_MAGIC {
        return Err(invalid("invalid multiplex header; rebuild all executables"));
    }
    let surface = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let opened = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    if surface == 0 {
        return Err(invalid("zero surface id"));
    }
    Ok(Some((magic, surface, opened)))
}

pub fn write_request(mut writer: impl Write, seq: u32, request: Request) -> io::Result<()> {
    envelope(&mut writer, MAGIC, request.surface, 0)?;
    write_input(writer, seq, request.input)
}

pub fn read_request(mut reader: impl Read) -> io::Result<Option<(u32, Request)>> {
    let Some((magic, surface, reserved)) = read_envelope(&mut reader)? else {
        return Ok(None);
    };
    if magic != MAGIC || reserved != 0 {
        return Err(invalid("request cannot announce surface"));
    }
    let (seq, input) = read_input(reader)?.ok_or_else(|| invalid("missing multiplex command"))?;
    Ok(Some((seq, Request { surface, input })))
}

/// Replies acknowledge commands; events have their own connection-wide sequence.
/// Both travel on the same ordered stream and use the same raster baseline.
#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    Reply(Reply),
    Event(Reply),
}

fn write_message(mut writer: impl Write, magic: [u8; 4], reply: &Reply) -> io::Result<()> {
    envelope(&mut writer, magic, reply.surface, reply.opened.unwrap_or(0))?;
    write_metadata(&mut writer, reply.metadata.as_ref())?;
    write_frame(writer, &reply.frame)
}

pub fn write_reply(writer: impl Write, reply: &Reply) -> io::Result<()> {
    write_message(writer, MAGIC, reply)
}

pub fn write_event(writer: impl Write, event: &Reply) -> io::Result<()> {
    if event.metadata.is_some()
        || (event.opened.is_none() && matches!(&event.frame.update, Update::Unchanged))
    {
        return Err(invalid("invalid unsolicited surface event"));
    }
    write_message(writer, EVENT_MAGIC, event)
}

pub fn read_message(mut reader: impl Read) -> io::Result<Message> {
    let (magic, surface, opened) =
        read_envelope(&mut reader)?.ok_or_else(|| invalid("missing multiplex message"))?;
    let message = Reply {
        surface,
        opened: (opened != 0).then_some(opened),
        metadata: read_metadata(&mut reader)?,
        frame: read_frame(reader)?,
    };
    Ok(if magic == MAGIC {
        Message::Reply(message)
    } else {
        Message::Event(message)
    })
}

pub fn read_reply(reader: impl Read) -> io::Result<Reply> {
    match read_message(reader)? {
        Message::Reply(reply) => Ok(reply),
        Message::Event(_) => Err(invalid("expected command reply, received event")),
    }
}

/// Supervisor-side connection state. Validation is transactional: an invalid
/// message cannot introduce a new surface or advance any surface baseline.
pub struct SurfaceBook {
    connection: ConnectionKey,
    live: SurfaceTree<WireSurface>,
    next_event: u32,
}

#[derive(Default)]
struct WireSurface {
    resolution: Option<Resolution>,
    metadata: Option<Metadata>,
}

impl SurfaceBook {
    /// Standalone protocol verifier; actual supervisors use for_connection
    /// with a host-assigned identity and epoch.
    pub fn new(allow_auxiliary: bool) -> Self {
        Self::for_connection(
            ConnectionKey {
                backend: BackendKind::LocalProcess,
                source: 1,
                epoch: 1,
            },
            allow_auxiliary,
        )
        .expect("fixed standalone connection")
    }

    pub fn for_connection(connection: ConnectionKey, allow_auxiliary: bool) -> io::Result<Self> {
        if connection.backend != BackendKind::LocalProcess {
            return Err(invalid("native wire requires a local process connection"));
        }
        let capacity = if allow_auxiliary {
            MAX_AUXILIARY + 1
        } else {
            1
        };
        let mut live = SurfaceTree::new(connection, capacity)?;
        live.open(
            connection.surface(u64::from(PRIMARY), u64::from(PRIMARY)),
            None,
            WireSurface::default(),
        )?;
        Ok(Self {
            connection,
            live,
            next_event: 1,
        })
    }

    fn key(&self, id: SurfaceId) -> SurfaceKey {
        self.connection.surface(u64::from(id), u64::from(id))
    }

    pub fn check_request(&self, request: Request) -> io::Result<()> {
        let key = self.key(request.surface);
        let previous = self
            .live
            .get(key)
            .ok_or_else(|| invalid("unknown or retired surface"))?;
        match request.input {
            Input::CloseSurface if request.surface == PRIMARY => {
                Err(invalid("cannot close primary via surface command"))
            }
            Input::CloseSurface => self.live.check_retire(key),
            Input::Configure(_) => Ok(()),
            _ if previous.resolution.is_none() => {
                Err(invalid("Configure required before surface input"))
            }
            _ => Ok(()),
        }
    }

    pub fn accept(&mut self, seq: u32, request: Request, reply: &Reply) -> io::Result<()> {
        self.check_request(request)?;
        if reply.surface != request.surface || reply.frame.seq != seq {
            return Err(invalid("reply addressed to wrong surface or sequence"));
        }
        let key = self.key(request.surface);
        let previous = self.live.get(key).expect("checked request");
        if request.input == Input::CloseSurface {
            if reply.metadata.is_some()
                || reply.opened.is_some()
                || !matches!(&reply.frame.update, Update::Unchanged)
                || reply.frame.size != previous.resolution.unwrap_or_default()
            {
                return Err(invalid("invalid surface close acknowledgement"));
            }
            self.live.retire(key)?;
            return Ok(());
        }
        reply
            .frame
            .validate_reply(seq, request.input, previous.resolution)?;
        match (&reply.metadata, request.input) {
            (Some(metadata), Input::Configure(_)) => {
                metadata.validate()?;
                if previous
                    .metadata
                    .as_ref()
                    .is_some_and(|old| old != metadata)
                {
                    return Err(invalid("metadata changed during surface lifetime"));
                }
            }
            (None, Input::Configure(_)) => {
                return Err(invalid("missing configured surface metadata"));
            }
            (Some(_), _) => return Err(invalid("unexpected window metadata")),
            (None, _) => {}
        }
        if let Some(id) = reply.opened {
            if !matches!(
                request.input,
                Input::Left(..)
                    | Input::Right(..)
                    | Input::Text(_)
                    | Input::Key { pressed: true, .. }
            ) {
                return Err(invalid("invalid auxiliary announcement"));
            }
            self.live.check_open(self.key(id), Some(key))?;
        }
        // All fallible message checks precede mutations. The directory's
        // parent/capacity/incarnation checks are shared with other adapters.
        let state = self.live.get_mut(key).expect("checked request");
        if let Some(metadata) = &reply.metadata {
            state.metadata = Some(metadata.clone());
        }
        state.resolution = Some(reply.frame.size);
        if let Some(id) = reply.opened {
            let child = self.key(id);
            self.live
                .open(child, Some(key), WireSurface::default())
                .expect("checked announcement");
        }
        Ok(())
    }

    /// An event cannot acknowledge a command, configure or revive a surface.
    /// Check the global event sequence and live baseline before changing state.
    pub fn accept_event(&mut self, event: &Reply) -> io::Result<()> {
        if event.frame.seq != self.next_event || event.metadata.is_some() {
            return Err(invalid("invalid event sequence or metadata"));
        }
        let key = self.key(event.surface);
        if self.live.get(key).and_then(|state| state.resolution) != Some(event.frame.size) {
            return Err(invalid(
                "event for unknown, unconfigured or retired surface",
            ));
        }
        if event.opened.is_none() && matches!(&event.frame.update, Update::Unchanged) {
            return Err(invalid("empty unsolicited event"));
        }
        if let Some(id) = event.opened {
            if event.surface != PRIMARY {
                return Err(invalid("invalid unsolicited auxiliary announcement"));
            }
            self.live.check_open(self.key(id), Some(key))?;
        }
        let next = self
            .next_event
            .checked_add(1)
            .ok_or_else(|| invalid("event sequence exhausted"))?;
        if let Some(id) = event.opened {
            let child = self.key(id);
            self.live
                .open(child, Some(key), WireSurface::default())
                .expect("checked announcement");
        }
        self.next_event = next;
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

/// One serial owner of all raster baselines, IDs and event sequence numbers.
struct Server {
    surfaces: BTreeMap<SurfaceId, Raster>,
    expected: u32,
    highest: SurfaceId,
    next_event: u32,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            surfaces: BTreeMap::from([(PRIMARY, Raster::default())]),
            expected: 1,
            highest: PRIMARY,
            next_event: 1,
        }
    }
}

impl Server {
    fn open(&mut self, parent: SurfaceId, requested: bool) -> io::Result<Option<SurfaceId>> {
        if !requested || self.surfaces.len() > MAX_AUXILIARY {
            return Ok(None);
        }
        self.highest = self
            .highest
            .checked_add(1)
            .ok_or_else(|| invalid("surface id exhausted"))?;
        self.surfaces.insert(
            self.highest,
            Raster {
                parent: Some(parent),
                ..Raster::default()
            },
        );
        Ok(Some(self.highest))
    }

    fn respond(
        &mut self,
        seq: u32,
        request: Request,
        metadata: &impl Fn(SurfaceId) -> Metadata,
        draw: &mut impl FnMut(SurfaceId, Option<Input>, Resolution, &mut [u8]) -> Option<bool>,
    ) -> io::Result<Reply> {
        if seq != self.expected {
            return Err(invalid("unexpected multiplex command sequence"));
        }
        let next = self
            .expected
            .checked_add(1)
            .ok_or_else(|| invalid("sequence exhausted"))?;
        if request.input == Input::CloseSurface
            && self
                .surfaces
                .values()
                .any(|r| r.parent == Some(request.surface))
        {
            return Err(invalid("retire descendants first"));
        }
        let raster = self
            .surfaces
            .get_mut(&request.surface)
            .ok_or_else(|| invalid("unknown or retired surface"))?;
        let reply = if request.input == Input::CloseSurface {
            if request.surface == PRIMARY {
                return Err(invalid("cannot close primary via surface command"));
            }
            let size = raster.size.unwrap_or_default();
            self.surfaces.remove(&request.surface);
            Reply {
                surface: request.surface,
                opened: None,
                metadata: None,
                frame: Frame {
                    seq,
                    size,
                    update: Update::Unchanged,
                },
            }
        } else if request.input == Input::Resync {
            let size = raster
                .size
                .ok_or_else(|| invalid("Configure required before Resync"))?;
            Reply {
                surface: request.surface,
                opened: None,
                metadata: None,
                frame: Frame {
                    seq,
                    size,
                    update: Update::Full(raster.previous.clone()),
                },
            }
        } else {
            let configured = if let Input::Configure(size) = request.input {
                raster.size = Some(size);
                raster.pixels.resize(size.byte_len(), 0);
                true
            } else {
                false
            };
            let size = raster
                .size
                .ok_or_else(|| invalid("Configure required before surface input"))?;
            let open = draw(
                request.surface,
                Some(request.input),
                size,
                &mut raster.pixels,
            )
            .ok_or_else(|| invalid("application must draw a command reply"))?;
            let update = if configured {
                Update::Full(raster.pixels.clone())
            } else {
                difference(size, &raster.previous, &raster.pixels)
            };
            std::mem::swap(&mut raster.previous, &mut raster.pixels);
            raster.pixels.resize(size.byte_len(), 0);
            let opened = self.open(
                request.surface,
                open && matches!(
                    request.input,
                    Input::Left(..)
                        | Input::Right(..)
                        | Input::Text(_)
                        | Input::Key { pressed: true, .. }
                ),
            )?;
            Reply {
                surface: request.surface,
                opened,
                metadata: configured.then(|| metadata(request.surface)),
                frame: Frame { seq, size, update },
            }
        };
        self.expected = next;
        Ok(reply)
    }

    fn tick(
        &mut self,
        mut writer: impl Write,
        draw: &mut impl FnMut(SurfaceId, Option<Input>, Resolution, &mut [u8]) -> Option<bool>,
    ) -> io::Result<()> {
        // Snapshot only configured surfaces; newly announced surfaces must
        // receive Configure before they can publish anything.
        let ids: Vec<_> = self.surfaces.keys().copied().collect();
        for id in ids {
            let raster = self.surfaces.get_mut(&id).expect("live raster");
            let Some(size) = raster.size else {
                continue;
            };
            let Some(open) = draw(id, None, size, &mut raster.pixels) else {
                continue;
            };
            let update = difference(size, &raster.previous, &raster.pixels);
            std::mem::swap(&mut raster.previous, &mut raster.pixels);
            raster.pixels.resize(size.byte_len(), 0);
            // Timer-created windows belong to the primary. This avoids a
            // new descendant racing an in-flight CloseSurface on an auxiliary.
            let opened = self.open(id, open && id == PRIMARY)?;
            if opened.is_none() && matches!(&update, Update::Unchanged) {
                continue;
            }
            let seq = self.next_event;
            self.next_event = seq
                .checked_add(1)
                .ok_or_else(|| invalid("event sequence exhausted"))?;
            write_event(
                &mut writer,
                &Reply {
                    surface: id,
                    opened,
                    metadata: None,
                    frame: Frame { seq, size, update },
                },
            )?;
        }
        Ok(())
    }
}

/// Input-driven applications retain their application closure across local
/// attachment sessions. Raster baselines and auxiliary surface IDs are scoped
/// to each connection, not to the lifetime of the process.
pub fn serve_multi(
    metadata: impl Fn(SurfaceId) -> Metadata,
    mut draw: impl FnMut(SurfaceId, Input, Resolution, &mut [u8]) -> bool,
) -> io::Result<()> {
    let mut adapt = |id, input: Option<Input>, size, pixels: &mut [u8]| {
        input.map(|input| draw(id, input, size, pixels))
    };
    if let Some(host) = crate::attachment::Host::from_env()? {
        host.serve(|stream| {
            let result = serve_stream(stream.try_clone()?, &stream, &metadata, &mut adapt);
            clear_focus(&mut adapt);
            result
        })
    } else {
        serve_stream(
            io::stdin().lock(),
            io::stdout().lock(),
            &metadata,
            &mut adapt,
        )
    }
}

fn clear_focus(
    draw: &mut impl FnMut(SurfaceId, Option<Input>, Resolution, &mut [u8]) -> Option<bool>,
) {
    let size = Resolution::Standard;
    let mut scratch = vec![0; size.byte_len()];
    let _ = draw(PRIMARY, Some(Input::Focus(false)), size, &mut scratch);
    let _ = draw(PRIMARY, Some(Input::PointerGone), size, &mut scratch);
}

fn serve_stream(
    mut reader: impl Read,
    mut writer: impl Write,
    metadata: &impl Fn(SurfaceId) -> Metadata,
    draw: &mut impl FnMut(SurfaceId, Option<Input>, Resolution, &mut [u8]) -> Option<bool>,
) -> io::Result<()> {
    let mut server = Server::default();
    while let Some((seq, request)) = read_request(&mut reader)? {
        write_reply(&mut writer, &server.respond(seq, request, metadata, draw)?)?;
    }
    Ok(())
}

/// Opt-in app-owned timer. One writer serializes events and replies. On a
/// detached connection the timer pauses; no stale commands or auxiliary
/// announcements are replayed when a new viewer connects.
pub fn serve_multi_timed(
    interval: std::time::Duration,
    metadata: impl Fn(SurfaceId) -> Metadata,
    mut draw: impl FnMut(SurfaceId, Option<Input>, Resolution, &mut [u8]) -> Option<bool>,
) -> io::Result<()> {
    use std::time::Duration;
    if !(Duration::from_millis(33)..=Duration::from_secs(60)).contains(&interval) {
        return Err(invalid("timer interval outside supported range"));
    }
    if let Some(host) = crate::attachment::Host::from_env()? {
        host.serve(|stream| {
            let result = serve_timed_stream(
                stream.try_clone()?,
                &stream,
                interval,
                &metadata,
                &mut draw,
                || {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                },
                true,
            );
            clear_focus(&mut draw);
            result
        })
    } else {
        // An inherited stdin cannot be cancelled on an output error. The
        // original one-shot executable exits rather than joining that reader.
        serve_timed_stream(
            io::stdin(),
            io::stdout().lock(),
            interval,
            &metadata,
            &mut draw,
            || {},
            false,
        )
    }
}

fn serve_timed_stream(
    mut reader: impl Read + Send + 'static,
    mut writer: impl Write,
    interval: std::time::Duration,
    metadata: &impl Fn(SurfaceId) -> Metadata,
    draw: &mut impl FnMut(SurfaceId, Option<Input>, Resolution, &mut [u8]) -> Option<bool>,
    cancel: impl FnOnce(),
    join_reader: bool,
) -> io::Result<()> {
    use std::{sync::mpsc, thread, time::Instant};
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = thread::Builder::new()
        .name("wyndlet-command-reader".into())
        .spawn(move || {
            loop {
                let request = read_request(&mut reader);
                let terminal = !matches!(&request, Ok(Some(_)));
                if tx.send(request).is_err() || terminal {
                    break;
                }
            }
        })?;
    let result = (|| {
        let mut server = Server::default();
        let mut deadline = Instant::now() + interval;
        loop {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Ok(Some((seq, request)))) => {
                    write_reply(&mut writer, &server.respond(seq, request, metadata, draw)?)?
                }
                Ok(Ok(None)) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Ok(Err(error)) => return Err(error),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if Instant::now() >= deadline {
                server.tick(&mut writer, draw)?;
                deadline = Instant::now() + interval;
            }
        }
    })();
    drop(rx);
    cancel();
    if join_reader {
        let _ = reader.join();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_updates_share_baseline_and_do_not_consume_command_sequence() {
        let mut server = Server::default();
        let mut book = SurfaceBook::new(true);
        let mut colour = 0_u8;
        let mut draw = |id, input: Option<Input>, _: Resolution, pixels: &mut [u8]| {
            if input.is_none() && id != PRIMARY {
                return None;
            }
            if input.is_none() {
                colour += 1;
            }
            pixels.fill(colour);
            Some(input.is_none() && colour == 2)
        };
        let configure = Request {
            surface: PRIMARY,
            input: Input::Configure(Resolution::Standard),
        };
        let reply = server
            .respond(1, configure, &|_| Metadata::default(), &mut draw)
            .unwrap();
        book.accept(1, configure, &reply).unwrap();
        let mut events = Vec::new();
        server.tick(&mut events, &mut draw).unwrap();
        server.tick(&mut events, &mut draw).unwrap();
        let mut stream = events.as_slice();
        for seq in 1..=2 {
            let Message::Event(event) = read_message(&mut stream).unwrap() else {
                panic!("expected timer event");
            };
            assert_eq!(event.frame.seq, seq);
            assert_eq!(event.opened, (seq == 2).then_some(2));
            book.accept_event(&event).unwrap();
            assert!(book.accept_event(&event).is_err());
        }
        assert!(stream.is_empty());
        let render = Request {
            surface: PRIMARY,
            input: Input::Render,
        };
        let reply = server
            .respond(2, render, &|_| Metadata::default(), &mut draw)
            .unwrap();
        assert_eq!(reply.frame.update, Update::Unchanged);
        book.accept(2, render, &reply).unwrap();
        let configure = Request {
            surface: 2,
            input: Input::Configure(Resolution::Double),
        };
        let reply = server
            .respond(3, configure, &|_| Metadata::default(), &mut draw)
            .unwrap();
        book.accept(3, configure, &reply).unwrap();
        let close = Request {
            surface: 2,
            input: Input::CloseSurface,
        };
        let reply = server
            .respond(4, close, &|_| Metadata::default(), &mut draw)
            .unwrap();
        book.accept(4, close, &reply).unwrap();
        let stale = Reply {
            surface: 2,
            opened: None,
            metadata: None,
            frame: Frame {
                seq: 3,
                size: Resolution::Double,
                update: Update::Full(vec![3; Resolution::Double.byte_len()]),
            },
        };
        assert!(book.accept_event(&stale).is_err());
    }

    #[test]
    fn timer_event_validation_rejects_missing_baseline_and_child_announcements() {
        let mut book = SurfaceBook::new(true);
        let size = Resolution::Standard;
        let event = Reply {
            surface: PRIMARY,
            opened: Some(2),
            metadata: None,
            frame: Frame {
                seq: 1,
                size,
                update: Update::Unchanged,
            },
        };
        assert!(book.accept_event(&event).is_err());
        let request = Request {
            surface: PRIMARY,
            input: Input::Configure(size),
        };
        let reply = Reply {
            surface: PRIMARY,
            opened: None,
            metadata: Some(Metadata::default()),
            frame: Frame {
                seq: 1,
                size,
                update: Update::Full(vec![0; size.byte_len()]),
            },
        };
        book.accept(1, request, &reply).unwrap();
        book.accept_event(&event).unwrap();
        let request = Request {
            surface: 2,
            input: Input::Configure(size),
        };
        let reply = Reply {
            surface: 2,
            opened: None,
            metadata: Some(Metadata::default()),
            frame: Frame {
                seq: 2,
                size,
                update: Update::Full(vec![0; size.byte_len()]),
            },
        };
        book.accept(2, request, &reply).unwrap();
        let nested = Reply {
            surface: 2,
            opened: Some(3),
            metadata: None,
            frame: Frame {
                seq: 2,
                size,
                update: Update::Unchanged,
            },
        };
        assert!(book.accept_event(&nested).is_err());
        let valid = Reply {
            surface: 2,
            opened: None,
            metadata: None,
            frame: Frame {
                seq: 2,
                size,
                update: Update::Full(vec![1; size.byte_len()]),
            },
        };
        book.accept_event(&valid).unwrap();
    }

    #[test]
    fn resync_copies_latest_published_raster_without_redrawing_or_opening() {
        let size = Resolution::Standard;
        let mut server = Server::default();
        let mut book = SurfaceBook::new(true);
        let configure = Request {
            surface: PRIMARY,
            input: Input::Configure(size),
        };
        let refresh = Request {
            surface: PRIMARY,
            input: Input::Resync,
        };
        assert!(book.check_request(refresh).is_err());
        let mut draws = 0_u8;
        let mut draw = |_: SurfaceId, input: Option<Input>, _: Resolution, pixels: &mut [u8]| {
            assert_ne!(input, Some(Input::Resync));
            draws += 1;
            pixels.fill(draws);
            Some(false)
        };
        let reply = server
            .respond(1, configure, &|_| Metadata::default(), &mut draw)
            .unwrap();
        book.accept(1, configure, &reply).unwrap();
        let mut events = Vec::new();
        server.tick(&mut events, &mut draw).unwrap();
        let Message::Event(event) = read_message(events.as_slice()).unwrap() else {
            panic!("expected timer event");
        };
        book.accept_event(&event).unwrap();
        let mut reply = server
            .respond(2, refresh, &|_| Metadata::default(), &mut draw)
            .unwrap();
        assert!(reply.opened.is_none() && reply.metadata.is_none());
        assert!(
            matches!(&reply.frame.update, Update::Full(pixels) if pixels.len() == size.byte_len() && pixels.iter().all(|p| *p == 2))
        );
        book.accept(2, refresh, &reply).unwrap();
        reply.frame.update = Update::Unchanged;
        assert!(book.accept(2, refresh, &reply).is_err());
        events.clear();
        server.tick(&mut events, &mut draw).unwrap();
        let Message::Event(later) = read_message(events.as_slice()).unwrap() else {
            panic!("expected later event");
        };
        assert_eq!(later.frame.seq, 2);
        book.accept_event(&later).unwrap();
        assert_eq!(draws, 3);
    }

    #[test]
    fn independent_baselines_and_monotonic_reopen() {
        use Input::*;
        use Resolution::*;
        let requests = [
            (1, Configure(Standard)),
            (1, Left(1, 1)),
            (2, Configure(Double)),
            (1, Render),
            (2, Render),
            (2, CloseSurface),
            (1, Left(1, 1)),
            (3, Configure(Standard)),
        ];
        let mut bytes = Vec::new();
        for (i, (surface, input)) in requests.into_iter().enumerate() {
            write_request(&mut bytes, i as u32 + 1, Request { surface, input }).unwrap();
        }
        let mut replies = Vec::new();
        serve_stream(
            bytes.as_slice(),
            &mut replies,
            &|_| Metadata::default(),
            &mut |id, input, _, pixels| {
                pixels.fill(id as u8);
                Some(matches!(input, Some(Left(..))))
            },
        )
        .unwrap();
        let mut stream = replies.as_slice();
        let mut book = SurfaceBook::new(true);
        for (i, (surface, input)) in requests.into_iter().enumerate() {
            let reply = read_reply(&mut stream).unwrap();
            book.accept(i as u32 + 1, Request { surface, input }, &reply)
                .unwrap();
            match i {
                1 => assert_eq!(reply.opened, Some(2)),
                2 => assert!(
                    matches!(reply.frame.update, Update::Full(p) if p[0] == 2 && p.len() == Double.byte_len())
                ),
                3 | 4 | 5 => assert_eq!(reply.frame.update, Update::Unchanged),
                6 => assert_eq!(reply.opened, Some(3)),
                _ => {}
            }
        }
        assert!(stream.is_empty());
        assert!(
            book.check_request(Request {
                surface: 2,
                input: Render
            })
            .is_err()
        );
        assert!(
            book.check_request(Request {
                surface: 1,
                input: CloseSurface
            })
            .is_err()
        );
    }

    #[test]
    fn several_live_surfaces_allow_nested_requests_and_enforce_capacity() {
        let size = Resolution::Standard;
        let mut book = SurfaceBook::new(true);
        let mut seq = 1;
        let configure = |seq, id| Reply {
            surface: id,
            opened: None,
            metadata: Some(Metadata::default()),
            frame: Frame {
                seq,
                size,
                update: Update::Full(vec![0; size.byte_len()]),
            },
        };
        book.accept(
            seq,
            Request {
                surface: PRIMARY,
                input: Input::Configure(size),
            },
            &configure(seq, PRIMARY),
        )
        .unwrap();
        let input = Input::Left(1, 1);
        for id in 2..=5 {
            seq += 1;
            let owner = if id == 2 { PRIMARY } else { 2 };
            let reply = Reply {
                surface: owner,
                opened: Some(id),
                metadata: None,
                frame: Frame {
                    seq,
                    size,
                    update: Update::Unchanged,
                },
            };
            book.accept(
                seq,
                Request {
                    surface: owner,
                    input,
                },
                &reply,
            )
            .unwrap();
            seq += 1;
            book.accept(
                seq,
                Request {
                    surface: id,
                    input: Input::Configure(size),
                },
                &configure(seq, id),
            )
            .unwrap();
        }
        seq += 1;
        let open = Reply {
            surface: PRIMARY,
            opened: Some(6),
            metadata: None,
            frame: Frame {
                seq,
                size,
                update: Update::Unchanged,
            },
        };
        assert!(
            book.accept(
                seq,
                Request {
                    surface: PRIMARY,
                    input
                },
                &open
            )
            .is_err()
        );
        assert!(
            book.check_request(Request {
                surface: 6,
                input: Input::Configure(size)
            })
            .is_err()
        );
        assert!(
            book.check_request(Request {
                surface: 2,
                input: Input::CloseSurface
            })
            .is_err()
        );
        let close = Reply {
            surface: 3,
            opened: None,
            metadata: None,
            frame: Frame {
                seq,
                size,
                update: Update::Unchanged,
            },
        };
        book.accept(
            seq,
            Request {
                surface: 3,
                input: Input::CloseSurface,
            },
            &close,
        )
        .unwrap();
        seq += 1;
        let open = Reply {
            surface: PRIMARY,
            opened: Some(6),
            metadata: None,
            frame: Frame {
                seq,
                size,
                update: Update::Unchanged,
            },
        };
        book.accept(
            seq,
            Request {
                surface: PRIMARY,
                input,
            },
            &open,
        )
        .unwrap();
        assert!(
            book.check_request(Request {
                surface: 3,
                input: Input::Render
            })
            .is_err()
        );
    }

    #[test]
    fn rejects_cross_surface_stale_and_unapproved_announcements() {
        let size = Resolution::Standard;
        let req = Request {
            surface: PRIMARY,
            input: Input::Configure(size),
        };
        let mut book = SurfaceBook::new(true);
        let mut reply = Reply {
            surface: 2,
            opened: None,
            metadata: Some(Metadata::default()),
            frame: Frame {
                seq: 1,
                size,
                update: Update::Full(vec![0; size.byte_len()]),
            },
        };
        assert!(book.accept(1, req, &reply).is_err());
        reply.surface = PRIMARY;
        book.accept(1, req, &reply).unwrap();
        let req = Request {
            surface: PRIMARY,
            input: Input::Left(1, 1),
        };
        reply.frame.seq = 2;
        reply.metadata = None;
        reply.frame.update = Update::Unchanged;
        reply.opened = Some(2);
        book.accept(2, req, &reply).unwrap();
        assert!(book.accept(2, req, &reply).is_err());
        assert!(
            book.check_request(Request {
                surface: 2,
                input: Input::Render
            })
            .is_err()
        );
        let mut no_aux = SurfaceBook::new(false);
        reply.frame.seq = 1;
        reply.metadata = Some(Metadata::default());
        reply.opened = None;
        reply.frame.update = Update::Full(vec![0; size.byte_len()]);
        no_aux
            .accept(
                1,
                Request {
                    surface: PRIMARY,
                    input: Input::Configure(size),
                },
                &reply,
            )
            .unwrap();
        reply.frame.seq = 2;
        reply.metadata = None;
        reply.frame.update = Update::Unchanged;
        reply.opened = Some(2);
        assert!(no_aux.accept(2, req, &reply).is_err());
    }
}
