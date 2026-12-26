//! Native surface protocol v4. Private inherited pipes, fixed-size commands,
//! negotiated raster density, bounded damage rectangles and strict correlation.
//! Logical input coordinates are independent of the negotiated pixel density.
use std::io::{self, Read, Write};

pub mod admitted_xpra;
pub mod attachment;
pub mod metadata;
pub mod multiplex;
pub mod scene;
pub mod spatial_clip;
pub mod spatial_controls;
pub mod spatial_events;
pub mod spatial_graph;
pub mod spatial_hover;
pub mod spatial_motion;
pub mod spatial_pointer;
pub mod spatial_pointer_wire;
pub mod spatial_ui;

pub const WIDTH: u32 = 480;
pub const HEIGHT: u32 = 280;
pub const RGBA_LEN: usize = WIDTH as usize * HEIGHT as usize * 4;
const MAGIC: [u8; 4] = *b"WYAP";
const VERSION: u8 = 4;
pub const FRAME_HEADER_LEN: usize = 40;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    #[default]
    Standard,
    Double,
}

impl Resolution {
    pub const fn scale(self) -> u32 {
        match self {
            Self::Standard => 1,
            Self::Double => 2,
        }
    }
    pub const fn width(self) -> u32 {
        WIDTH * self.scale()
    }
    pub const fn height(self) -> u32 {
        HEIGHT * self.scale()
    }
    pub const fn byte_len(self) -> usize {
        self.width() as usize * self.height() as usize * 4
    }
    pub fn raster_size(self) -> scene::RasterSize {
        scene::RasterSize::new(self.width(), self.height()).expect("fixed native resolution")
    }
    fn from_dimensions(width: u32, height: u32) -> io::Result<Self> {
        for resolution in [Self::Standard, Self::Double] {
            if (width, height) == (resolution.width(), resolution.height()) {
                return Ok(resolution);
            }
        }
        Err(invalid("unsupported native surface dimensions"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Render,
    Pointer(i32, i32),
    PointerGone,
    Left(i32, i32),
    Right(i32, i32),
    Configure(Resolution),
    /// Release a secondary surface, not its owning application.
    CloseSurface,
    /// USB HID keyboard usage, independent of the platform's keycode enum.
    Key {
        usage: u16,
        pressed: bool,
        repeat: bool,
    },
    /// One committed Unicode scalar (not a physical key).
    Text(char),
    /// Scroll displacement in 1/120th of a logical wheel line.
    Wheel(i32, i32),
    /// Focus loss clears all held application keys.
    Focus(bool),
    /// Return the last complete published raster without running application input.
    Resync,
}

pub fn valid_usage(usage: u16) -> bool {
    matches!(usage, 0x04..=0x73 | 0xe0..=0xe7)
}

impl Input {
    pub fn is_keyboard_or_wheel(self) -> bool {
        matches!(
            self,
            Self::Key { .. } | Self::Text(_) | Self::Wheel(..) | Self::Focus(_)
        )
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn int(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("four bytes"))
}

fn header(kind: u8, seq: u32) -> [u8; 12] {
    let mut bytes = [0; 12];
    bytes[..4].copy_from_slice(&MAGIC);
    bytes[4] = VERSION;
    bytes[5] = kind;
    bytes[8..12].copy_from_slice(&seq.to_le_bytes());
    bytes
}

fn validate_header(bytes: &[u8]) -> io::Result<u32> {
    if bytes[..4] != MAGIC || bytes[4] != VERSION || bytes[6..8] != [0, 0] {
        return Err(invalid(
            "invalid native surface header (rebuild all executables together)",
        ));
    }
    let seq = int(&bytes[8..12]);
    if seq == 0 {
        return Err(invalid("zero sequence"));
    }
    Ok(seq)
}

fn in_surface(x: i32, y: i32) -> bool {
    (0..WIDTH as i32).contains(&x) && (0..HEIGHT as i32).contains(&y)
}

pub fn write_input(mut writer: impl Write, seq: u32, input: Input) -> io::Result<()> {
    if seq == 0 {
        return Err(invalid("zero sequence"));
    }
    let (kind, x, y) = match input {
        Input::Render => (1, 0, 0),
        Input::Pointer(x, y) => (2, x, y),
        Input::PointerGone => (3, 0, 0),
        Input::Left(x, y) => (4, x, y),
        Input::Right(x, y) => (5, x, y),
        Input::Configure(size) => (6, size.width() as i32, size.height() as i32),
        Input::CloseSurface => (7, 0, 0),
        Input::Key {
            usage,
            pressed,
            repeat,
        } if valid_usage(usage) && (!repeat || pressed) => {
            (8, i32::from(usage), pressed as i32 | ((repeat as i32) << 1))
        }
        Input::Text(ch) if !ch.is_control() => (9, ch as i32, 0),
        Input::Wheel(x, y) if (-960..=960).contains(&x) && (-960..=960).contains(&y) => (10, x, y),
        Input::Focus(focused) => (11, focused as i32, 0),
        Input::Resync => (12, 0, 0),
        _ => return Err(invalid("invalid extended input")),
    };
    writer.write_all(&header(kind, seq))?;
    writer.write_all(&x.to_le_bytes())?;
    writer.write_all(&y.to_le_bytes())?;
    writer.flush()
}

/// EOF between commands is orderly shutdown; truncated commands are errors.
pub fn read_input(mut reader: impl Read) -> io::Result<Option<(u32, Input)>> {
    let mut bytes = [0; 20];
    if reader.read(&mut bytes[..1])? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut bytes[1..])?;
    let seq = validate_header(&bytes)?;
    let x = int(&bytes[12..16]) as i32;
    let y = int(&bytes[16..20]) as i32;
    let input = match bytes[5] {
        1 if x == 0 && y == 0 => Input::Render,
        2 if (-1920..=1920).contains(&x) && (-1120..=1120).contains(&y) => Input::Pointer(x, y),
        3 if x == 0 && y == 0 => Input::PointerGone,
        4 if in_surface(x, y) => Input::Left(x, y),
        5 if in_surface(x, y) => Input::Right(x, y),
        6 => Input::Configure(Resolution::from_dimensions(x as u32, y as u32)?),
        7 if x == 0 && y == 0 => Input::CloseSurface,
        8 if (0..=u16::MAX as i32).contains(&x)
            && valid_usage(x as u16)
            && matches!(y, 0 | 1 | 3) =>
        {
            Input::Key {
                usage: x as u16,
                pressed: y & 1 != 0,
                repeat: y & 2 != 0,
            }
        }
        9 if y == 0 => Input::Text(
            char::from_u32(x as u32)
                .filter(|ch| !ch.is_control())
                .ok_or_else(|| invalid("invalid Unicode scalar"))?,
        ),
        10 if (-960..=960).contains(&x) && (-960..=960).contains(&y) => Input::Wheel(x, y),
        11 if matches!(x, 0 | 1) && y == 0 => Input::Focus(x == 1),
        12 if x == 0 && y == 0 => Input::Resync,
        _ => return Err(invalid("unknown input or invalid coordinates")),
    };
    Ok(Some((seq, input)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl DamageRect {
    fn full(size: Resolution) -> Self {
        Self {
            x: 0,
            y: 0,
            width: size.width(),
            height: size.height(),
        }
    }
    fn empty() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        }
    }
    fn byte_len(self, size: Resolution) -> io::Result<usize> {
        size.raster_size().damage_len(self)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Update {
    Full(Vec<u8>),
    Damage(DamageRect, Vec<u8>),
    Unchanged,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Frame {
    pub seq: u32,
    pub size: Resolution,
    pub update: Update,
}

impl Frame {
    pub fn payload_len(&self) -> usize {
        match &self.update {
            Update::Full(pixels) | Update::Damage(_, pixels) => pixels.len(),
            Update::Unchanged => 0,
        }
    }

    /// Apply a validated delta to an existing, same-resolution RGBA buffer.
    /// Validate all bounds and lengths before touching the destination.
    pub fn apply_damage(
        size: Resolution,
        rect: DamageRect,
        pixels: &[u8],
        dest: &mut [u8],
    ) -> io::Result<()> {
        size.raster_size().apply_damage(rect, pixels, dest)
    }

    /// Enforce stream semantics beyond message-level bounds. A Configure is
    /// acknowledged with a complete baseline; no delta may precede it.
    pub fn validate_reply(
        &self,
        seq: u32,
        command: Input,
        previous: Option<Resolution>,
    ) -> io::Result<()> {
        if self.seq != seq {
            return Err(invalid("out-of-order native surface reply"));
        }
        if let Input::Configure(requested) = command {
            if self.size != requested || !matches!(&self.update, Update::Full(_)) {
                return Err(invalid("Configure requires a full negotiated baseline"));
            }
        } else if previous != Some(self.size) {
            return Err(invalid("unexpected surface size or missing baseline"));
        } else if command == Input::Resync && !matches!(&self.update, Update::Full(_)) {
            return Err(invalid("Resync requires a full existing baseline"));
        }
        Ok(())
    }
}

pub fn write_frame(mut writer: impl Write, frame: &Frame) -> io::Result<()> {
    let (kind, rect, pixels): (u8, DamageRect, &[u8]) = match &frame.update {
        Update::Full(pixels) => (128, DamageRect::full(frame.size), pixels),
        Update::Damage(rect, pixels) => (129, *rect, pixels),
        Update::Unchanged => (130, DamageRect::empty(), &[]),
    };
    let expected = if kind == 130 {
        0
    } else {
        rect.byte_len(frame.size)?
    };
    if frame.seq == 0 || expected != pixels.len() {
        return Err(invalid("invalid frame size or sequence"));
    }
    writer.write_all(&header(kind, frame.seq))?;
    for value in [
        frame.size.width(),
        frame.size.height(),
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        expected as u32,
    ] {
        writer.write_all(&value.to_le_bytes())?;
    }
    writer.write_all(pixels)?;
    writer.flush()
}

pub fn read_frame(mut reader: impl Read) -> io::Result<Frame> {
    let mut bytes = [0; FRAME_HEADER_LEN];
    reader.read_exact(&mut bytes)?;
    let seq = validate_header(&bytes)?;
    let size = Resolution::from_dimensions(int(&bytes[12..16]), int(&bytes[16..20]))?;
    let rect = DamageRect {
        x: int(&bytes[20..24]),
        y: int(&bytes[24..28]),
        width: int(&bytes[28..32]),
        height: int(&bytes[32..36]),
    };
    let kind = bytes[5];
    let len = match kind {
        128 if rect == DamageRect::full(size) => rect.byte_len(size)?,
        129 => rect.byte_len(size)?,
        130 if rect == DamageRect::empty() => 0,
        _ => return Err(invalid("invalid frame kind or rectangle")),
    };
    if int(&bytes[36..40]) as usize != len {
        return Err(invalid("invalid native surface payload length"));
    }
    // The only allocations possible here are bounded by an approved size.
    let mut pixels = vec![0; len];
    reader.read_exact(&mut pixels)?;
    let update = match kind {
        128 => Update::Full(pixels),
        129 => Update::Damage(rect, pixels),
        130 => Update::Unchanged,
        _ => unreachable!(),
    };
    Ok(Frame { seq, size, update })
}

/// Find a conservative bounding rectangle of changed pixels. Unchanged
/// rows are skipped as byte slices, then changed rows are refined by pixel.
fn difference(size: Resolution, previous: &[u8], current: &[u8]) -> Update {
    let stride = size.width() as usize * 4;
    let (mut left, mut top, mut right, mut bottom) = (size.width(), size.height(), 0, 0);
    for (y, (a, b)) in previous
        .chunks_exact(stride)
        .zip(current.chunks_exact(stride))
        .enumerate()
    {
        if a == b {
            continue;
        }
        for (x, (old, new)) in a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate() {
            if old != new {
                left = left.min(x as u32);
                right = right.max(x as u32 + 1);
                top = top.min(y as u32);
                bottom = bottom.max(y as u32 + 1);
            }
        }
    }
    if right == 0 {
        return Update::Unchanged;
    }
    let rect = DamageRect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    };
    if rect == DamageRect::full(size) {
        return Update::Full(current.to_vec());
    }
    let mut pixels = Vec::with_capacity(rect.byte_len(size).expect("computed bounds"));
    for y in top..bottom {
        let row = y as usize * stride;
        pixels.extend_from_slice(&current[row + left as usize * 4..row + right as usize * 4]);
    }
    Update::Damage(rect, pixels)
}

/// The executable owns its state, input handling and drawing. Configure
/// changes raster density, not logical dimensions or application state.
pub fn serve(draw: impl FnMut(Input, Resolution, &mut [u8])) -> io::Result<()> {
    serve_stream(io::stdin().lock(), io::stdout().lock(), draw)
}

fn serve_stream(
    mut reader: impl Read,
    mut writer: impl Write,
    mut draw: impl FnMut(Input, Resolution, &mut [u8]),
) -> io::Result<()> {
    let mut resolution = None;
    let mut previous = Vec::new();
    let mut pixels = Vec::new();
    let mut expected = 1;
    while let Some((seq, input)) = read_input(&mut reader)? {
        if seq != expected {
            return Err(invalid("unexpected command sequence"));
        }
        if input == Input::CloseSurface {
            return Err(invalid("CloseSurface requires multiplex transport"));
        }
        let configured = if let Input::Configure(size) = input {
            resolution = Some(size);
            pixels.resize(size.byte_len(), 0);
            true
        } else {
            false
        };
        let size = resolution.ok_or_else(|| invalid("Configure must precede input"))?;
        if input == Input::Resync {
            write_frame(
                &mut writer,
                &Frame {
                    seq,
                    size,
                    update: Update::Full(previous.clone()),
                },
            )?;
            expected = expected
                .checked_add(1)
                .ok_or_else(|| invalid("sequence exhausted"))?;
            continue;
        }
        draw(input, size, &mut pixels);
        let update = if configured {
            Update::Full(pixels.clone())
        } else {
            difference(size, &previous, &pixels)
        };
        write_frame(&mut writer, &Frame { seq, size, update })?;
        // Reuse both buffers rather than allocating a new full frame per input.
        std::mem::swap(&mut previous, &mut pixels);
        pixels.resize(size.byte_len(), 0);
        expected = expected
            .checked_add(1)
            .ok_or_else(|| invalid("sequence exhausted"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_round_trip_and_eof() {
        let mut bytes = Vec::new();
        let inputs = [
            Input::Configure(Resolution::Double),
            Input::Render,
            Input::Pointer(-30, 40),
            Input::Right(479, 279),
            Input::PointerGone,
            Input::Key {
                usage: 0x4f,
                pressed: true,
                repeat: true,
            },
            Input::Key {
                usage: 0x4f,
                pressed: false,
                repeat: false,
            },
            Input::Text('é'),
            Input::Text('🦀'),
            Input::Wheel(-120, 360),
            Input::Focus(false),
            Input::Resync,
        ];
        for (i, input) in inputs.into_iter().enumerate() {
            write_input(&mut bytes, i as u32 + 1, input).unwrap();
        }
        let mut stream = bytes.as_slice();
        for (i, input) in inputs.into_iter().enumerate() {
            assert_eq!(
                read_input(&mut stream).unwrap(),
                Some((i as u32 + 1, input))
            );
        }
        assert_eq!(read_input(&mut stream).unwrap(), None);
    }

    #[test]
    fn rejects_malformed_commands() {
        let mut bytes = Vec::new();
        write_input(&mut bytes, 1, Input::Left(480, 1)).unwrap();
        assert!(read_input(bytes.as_slice()).is_err());
        assert!(read_input(&bytes[..8]).is_err());
        bytes[5] = 6;
        assert!(read_input(bytes.as_slice()).is_err());
        bytes[5] = 255;
        assert!(read_input(bytes.as_slice()).is_err());
    }

    #[test]
    fn rejects_malformed_extended_input() {
        for input in [
            Input::Key {
                usage: 0,
                pressed: true,
                repeat: false,
            },
            Input::Key {
                usage: 0x04,
                pressed: false,
                repeat: true,
            },
            Input::Text('\0'),
            Input::Wheel(961, 0),
        ] {
            assert!(write_input(Vec::new(), 1, input).is_err());
        }
        let mut bytes = Vec::new();
        write_input(&mut bytes, 1, Input::Text('a')).unwrap();
        bytes[12..16].copy_from_slice(&0xd800_u32.to_le_bytes());
        assert!(read_input(bytes.as_slice()).is_err());
        bytes[12..16].copy_from_slice(&0x110000_u32.to_le_bytes());
        assert!(read_input(bytes.as_slice()).is_err());
    }

    #[test]
    fn damage_round_trip_reconstructs_exact_pixels() {
        let size = Resolution::Double;
        let mut old = vec![0; size.byte_len()];
        let mut new = old.clone();
        for (x, y) in [(100, 10), (105, 19), (103, 12)] {
            new[(y * size.width() as usize + x) * 4] = 200;
        }
        let frame = Frame {
            seq: 7,
            size,
            update: difference(size, &old, &new),
        };
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &frame).unwrap();
        let received = read_frame(bytes.as_slice()).unwrap();
        assert_eq!(received, frame);
        assert_eq!(received.payload_len(), 6 * 10 * 4);
        let Update::Damage(rect, pixels) = received.update else {
            panic!("expected delta")
        };
        Frame::apply_damage(size, rect, &pixels, &mut old).unwrap();
        assert_eq!(old, new);
        assert_eq!(difference(size, &old, &new), Update::Unchanged);
    }

    #[test]
    fn rejects_invalid_damage_before_allocating_or_writing() {
        let size = Resolution::Standard;
        let rect = DamageRect {
            x: 4,
            y: 4,
            width: 2,
            height: 2,
        };
        let frame = Frame {
            seq: 1,
            size,
            update: Update::Damage(rect, vec![3; 16]),
        };
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &frame).unwrap();
        bytes[36..40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_frame(&bytes[..40]).is_err());
        bytes[36..40].copy_from_slice(&16_u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_frame(bytes.as_slice()).is_err());
        assert!(read_frame(&bytes[..12]).is_err());
        let mut dest = vec![0; size.byte_len()];
        let overflow = DamageRect {
            x: u32::MAX,
            ..rect
        };
        assert!(Frame::apply_damage(size, overflow, &[3; 16], &mut dest).is_err());
        assert!(dest.iter().all(|&b| b == 0));
    }

    #[test]
    fn configure_requires_full_baseline_and_retains_state() {
        let inputs = [
            Input::Configure(Resolution::Standard),
            Input::Left(1, 1),
            Input::Render,
            Input::Configure(Resolution::Double),
            Input::Render,
        ];
        let mut commands = Vec::new();
        for (i, input) in inputs.into_iter().enumerate() {
            write_input(&mut commands, i as u32 + 1, input).unwrap();
        }
        let mut result = Vec::new();
        let mut state = 0;
        serve_stream(commands.as_slice(), &mut result, |input, _, pixels| {
            if let Input::Left(..) = input {
                state += 1;
            }
            pixels.fill(0);
            pixels[0] = state;
        })
        .unwrap();
        let mut stream = result.as_slice();
        let mut previous = None;
        for (i, input) in inputs.into_iter().enumerate() {
            let frame = read_frame(&mut stream).unwrap();
            frame.validate_reply(i as u32 + 1, input, previous).unwrap();
            match (i, frame.update) {
                (0, Update::Full(pixels)) => assert_eq!(pixels[0], 0),
                (1, Update::Damage(rect, pixels)) => {
                    assert_eq!(rect.width, 1);
                    assert_eq!(pixels[0], 1);
                }
                (2 | 4, Update::Unchanged) => {}
                (3, Update::Full(pixels)) => {
                    assert_eq!(pixels.len(), Resolution::Double.byte_len());
                    assert_eq!(pixels[0], 1);
                }
                _ => panic!("unexpected reply"),
            }
            previous = Some(frame.size);
        }
        assert!(stream.is_empty());
        let delta = Frame {
            seq: 1,
            size: Resolution::Double,
            update: Update::Unchanged,
        };
        assert!(
            delta
                .validate_reply(1, Input::Configure(Resolution::Double), None)
                .is_err()
        );
        assert!(delta.validate_reply(1, Input::Render, None).is_err());
        let mut commands = Vec::new();
        write_input(&mut commands, 1, Input::Render).unwrap();
        assert!(serve_stream(commands.as_slice(), Vec::new(), |_, _, _| {}).is_err());
    }
}
