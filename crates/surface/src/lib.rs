//! Native surface protocol v1. Private inherited pipes, fixed-size commands,
//! bounded RGBA replies, strict correlation. No platform/windowing dependency.
use std::io::{self, Read, Write};

pub const WIDTH: u32 = 480;
pub const HEIGHT: u32 = 280;
pub const RGBA_LEN: usize = WIDTH as usize * HEIGHT as usize * 4;
const MAGIC: [u8; 4] = *b"WYAP";
const VERSION: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Render,
    Pointer(i32, i32),
    PointerGone,
    Left(i32, i32),
    Right(i32, i32),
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
        return Err(invalid("invalid native surface header"));
    }
    let seq = int(&bytes[8..12]);
    if seq == 0 { return Err(invalid("zero sequence")); }
    Ok(seq)
}

fn in_surface(x: i32, y: i32) -> bool {
    (0..WIDTH as i32).contains(&x) && (0..HEIGHT as i32).contains(&y)
}

pub fn write_input(mut writer: impl Write, seq: u32, input: Input) -> io::Result<()> {
    let (kind, x, y) = match input {
        Input::Render => (1, 0, 0),
        Input::Pointer(x, y) => (2, x, y),
        Input::PointerGone => (3, 0, 0),
        Input::Left(x, y) => (4, x, y),
        Input::Right(x, y) => (5, x, y),
    };
    writer.write_all(&header(kind, seq))?;
    writer.write_all(&x.to_le_bytes())?;
    writer.write_all(&y.to_le_bytes())?;
    writer.flush()
}

/// EOF between commands is orderly shutdown; truncated commands are errors.
pub fn read_input(mut reader: impl Read) -> io::Result<Option<(u32, Input)>> {
    let mut bytes = [0; 20];
    if reader.read(&mut bytes[..1])? == 0 { return Ok(None); }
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
        _ => return Err(invalid("unknown input or invalid coordinates")),
    };
    Ok(Some((seq, input)))
}

#[derive(Debug)]
pub struct Frame {
    pub seq: u32,
    pub rgba: Vec<u8>,
}

pub fn write_frame(mut writer: impl Write, seq: u32, rgba: &[u8]) -> io::Result<()> {
    if rgba.len() != RGBA_LEN || seq == 0 { return Err(invalid("invalid frame size or sequence")); }
    writer.write_all(&header(128, seq))?;
    writer.write_all(&WIDTH.to_le_bytes())?;
    writer.write_all(&HEIGHT.to_le_bytes())?;
    writer.write_all(&(RGBA_LEN as u32).to_le_bytes())?;
    writer.write_all(rgba)?;
    writer.flush()
}

pub fn read_frame(mut reader: impl Read) -> io::Result<Frame> {
    let mut bytes = [0; 24];
    reader.read_exact(&mut bytes)?;
    let seq = validate_header(&bytes)?;
    if bytes[5] != 128 || int(&bytes[12..16]) != WIDTH || int(&bytes[16..20]) != HEIGHT
        || int(&bytes[20..24]) as usize != RGBA_LEN {
        return Err(invalid("invalid frame header or dimensions"));
    }
    let mut rgba = vec![0; RGBA_LEN];
    reader.read_exact(&mut rgba)?;
    Ok(Frame { seq, rgba })
}

/// The executable owns its state, input handling and drawing. The shell only
/// transports pixels; no callbacks into the app implementation are required.
pub fn serve(mut draw: impl FnMut(Input, &mut [u8])) -> io::Result<()> {
    let mut reader = io::stdin().lock();
    let mut writer = io::stdout().lock();
    let mut pixels = vec![0; RGBA_LEN];
    let mut expected = 1;
    while let Some((seq, input)) = read_input(&mut reader)? {
        if seq != expected { return Err(invalid("unexpected command sequence")); }
        draw(input, &mut pixels);
        write_frame(&mut writer, seq, &pixels)?;
        expected = expected.checked_add(1).ok_or_else(|| invalid("sequence exhausted"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_eof() {
        let mut bytes = Vec::new();
        for (i, input) in [Input::Render, Input::Pointer(-30, 40), Input::Right(479, 279), Input::PointerGone].into_iter().enumerate() {
            write_input(&mut bytes, i as u32 + 1, input).unwrap();
        }
        let mut input = bytes.as_slice();
        assert_eq!(read_input(&mut input).unwrap(), Some((1, Input::Render)));
        assert_eq!(read_input(&mut input).unwrap(), Some((2, Input::Pointer(-30, 40))));
        assert_eq!(read_input(&mut input).unwrap(), Some((3, Input::Right(479, 279))));
        assert_eq!(read_input(&mut input).unwrap(), Some((4, Input::PointerGone)));
        assert_eq!(read_input(&mut input).unwrap(), None);
    }

    #[test]
    fn rejects_truncation_unknown_commands_and_invalid_click() {
        let mut bytes = Vec::new();
        write_input(&mut bytes, 1, Input::Left(480, 1)).unwrap();
        assert!(read_input(bytes.as_slice()).is_err());
        assert!(read_input(&bytes[..8]).is_err());
        bytes[5] = 255;
        assert!(read_input(bytes.as_slice()).is_err());
    }

    #[test]
    fn rejects_oversized_frames_before_allocating() {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, 7, &vec![42; RGBA_LEN]).unwrap();
        let frame = read_frame(bytes.as_slice()).unwrap();
        assert_eq!(frame.seq, 7);
        assert_eq!(frame.rgba, vec![42; RGBA_LEN]);
        bytes[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_frame(&bytes[..24]).is_err());
        assert!(read_frame(&bytes[..10]).is_err());
    }
}
