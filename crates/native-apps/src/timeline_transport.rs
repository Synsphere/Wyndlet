//! Shared local timeline transport. Explicit PCM WAV only; no project media
//! references are resolved and no plugin is loaded. Without WAV, run a labelled
//! silent rehearsal clock. Playback is paused when a viewer detaches.
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player, Source, buffer::SamplesBuffer};
use std::{
    fs,
    io::{self, Read},
    num::{NonZeroU16, NonZeroU32},
    path::Path,
    time::{Duration, Instant},
};

const MAX_WAV: u64 = 128 * 1024 * 1024;
fn invalid(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}

pub struct Pcm {
    rate: NonZeroU32,
    channels: NonZeroU16,
    samples: Vec<f32>,
}
impl Pcm {
    pub fn read(path: &Path) -> io::Result<Self> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() || meta.len() > MAX_WAV {
            return Err(invalid("Expected bounded regular WAV"));
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(invalid("Reparse WAV refused"));
            }
        }
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(MAX_WAV + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_WAV {
            return Err(invalid("WAV size limit"));
        }
        Self::decode(&bytes)
    }
    fn decode(b: &[u8]) -> io::Result<Self> {
        let u16at = |b: &[u8], p| {
            b.get(p..p + 2)
                .map(|v| u16::from_le_bytes(v.try_into().unwrap()))
                .ok_or_else(|| invalid("Truncated WAV"))
        };
        let u32at = |b: &[u8], p| {
            b.get(p..p + 4)
                .map(|v| u32::from_le_bytes(v.try_into().unwrap()))
                .ok_or_else(|| invalid("Truncated WAV"))
        };
        if b.get(..4) != Some(b"RIFF")
            || b.get(8..12) != Some(b"WAVE")
            || u32at(b, 4)? as usize + 8 != b.len()
        {
            return Err(invalid("Expected RIFF/WAVE with exact length"));
        }
        let mut offset = 12usize;
        let mut fmt = None;
        let mut data = None;
        while offset < b.len() {
            let id = b
                .get(offset..offset + 4)
                .ok_or_else(|| invalid("Truncated WAV chunk"))?;
            let size = u32at(b, offset + 4)? as usize;
            offset += 8;
            let end = offset
                .checked_add(size)
                .ok_or_else(|| invalid("WAV overflow"))?;
            let chunk = b
                .get(offset..end)
                .ok_or_else(|| invalid("Truncated WAV payload"))?;
            match id {
                b"fmt " if fmt.is_none() => fmt = Some(chunk),
                b"data" if data.is_none() => data = Some(chunk),
                b"fmt " | b"data" => return Err(invalid("Duplicate WAV chunk")),
                _ => {}
            }
            offset = end + (size & 1);
            if offset > b.len() {
                return Err(invalid("Missing WAV padding"));
            }
        }
        let f = fmt.ok_or_else(|| invalid("WAV lacks format"))?;
        let data = data.ok_or_else(|| invalid("WAV lacks data"))?;
        let format = u16at(f, 0)?;
        let channels = u16at(f, 2)?;
        let rate = u32at(f, 4)?;
        let bits = u16at(f, 14)?;
        if !(1..=2).contains(&channels)
            || !(8000..=192000).contains(&rate)
            || !matches!((format, bits), (1, 16) | (1, 24) | (1, 32) | (3, 32))
        {
            return Err(invalid("Use mono/stereo PCM16/24/32 or float32 WAV"));
        }
        let width = usize::from(bits / 8);
        let align = width * usize::from(channels);
        if usize::from(u16at(f, 12)?) != align
            || u32at(f, 8)? != rate * align as u32
            || data.is_empty()
            || data.len() % align != 0
            || data.len() / width > 32_000_000
        {
            return Err(invalid("Invalid WAV frame layout or sample budget"));
        }
        let samples = data
            .chunks_exact(width)
            .map(|s| match (format, bits) {
                (1, 16) => i16::from_le_bytes(s.try_into().unwrap()) as f32 / 32768.,
                (1, 24) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8388608.,
                (1, 32) => i32::from_le_bytes(s.try_into().unwrap()) as f32 / 2147483648.,
                (3, 32) => f32::from_le_bytes(s.try_into().unwrap()),
                _ => unreachable!(),
            })
            .map(|v| {
                if v.is_finite() {
                    Ok(v.clamp(-1., 1.))
                } else {
                    Err(invalid("Non-finite WAV sample"))
                }
            })
            .collect::<io::Result<Vec<_>>>()?;
        Ok(Self {
            rate: NonZeroU32::new(rate).unwrap(),
            channels: NonZeroU16::new(channels).unwrap(),
            samples,
        })
    }
    pub fn duration(&self) -> f64 {
        self.samples.len() as f64 / f64::from(self.rate.get()) / f64::from(self.channels.get())
    }
    pub fn rate(&self) -> u32 {
        self.rate.get()
    }
    fn buffer(self) -> SamplesBuffer {
        SamplesBuffer::new(self.channels, self.rate, self.samples)
    }
}
struct Audio {
    source: SamplesBuffer,
    player: Option<Player>,
    device: Option<MixerDeviceSink>,
}
pub struct Transport {
    audio: Option<Audio>,
    started: Option<Instant>,
    offset: f64,
    duration: f64,
    error: Option<String>,
}
impl Transport {
    pub fn new(duration: f64) -> Self {
        Self {
            audio: None,
            started: None,
            offset: 0.,
            duration,
            error: None,
        }
    }
    pub fn set_audio(&mut self, pcm: Pcm) -> io::Result<()> {
        if (pcm.duration() - self.duration).abs() > 1. / f64::from(pcm.rate()) {
            return Err(invalid(
                "Explicit audition WAV duration differs from timeline",
            ));
        }
        self.audio = Some(Audio {
            source: pcm.buffer(),
            player: None,
            device: None,
        });
        Ok(())
    }
    pub fn playing(&self) -> bool {
        self.started.is_some()
    }
    pub fn pos(&self) -> f64 {
        let elapsed = if let Some(audio) = &self.audio {
            audio
                .player
                .as_ref()
                .map_or(0., |p| p.get_pos().as_secs_f64())
        } else {
            self.started.map_or(0., |t| t.elapsed().as_secs_f64())
        };
        (self.offset + elapsed).min(self.duration)
    }
    pub fn tick(&mut self) -> f64 {
        let end = self.pos();
        if self.playing()
            && (end >= self.duration
                || self
                    .audio
                    .as_ref()
                    .and_then(|a| a.player.as_ref())
                    .is_some_and(Player::empty))
        {
            self.pause();
            self.offset = self.duration;
        }
        self.pos()
    }
    pub fn pause(&mut self) {
        let at = self.pos();
        if let Some(audio) = &mut self.audio {
            audio.player = None;
        }
        self.offset = at;
        self.started = None;
    }
    pub fn seek(&mut self, at: f64) {
        let resume = self.playing();
        self.pause();
        self.offset = at.clamp(0., self.duration);
        if resume && self.offset < self.duration {
            self.play();
        }
    }
    pub fn play(&mut self) {
        if self.playing() {
            return;
        }
        if self.offset >= self.duration {
            self.offset = 0.;
        }
        self.error = None;
        if let Some(audio) = &mut self.audio {
            if audio.device.is_none() {
                match DeviceSinkBuilder::open_default_sink() {
                    Ok(s) => audio.device = Some(s),
                    Err(e) => {
                        self.error = Some(format!("Audio unavailable: {e}"));
                        return;
                    }
                }
            }
            let mut src = audio.source.clone();
            if src.try_seek(Duration::from_secs_f64(self.offset)).is_err() {
                self.error = Some("Audio seek failed".into());
                return;
            }
            let player = Player::connect_new(audio.device.as_ref().unwrap().mixer());
            player.append(src);
            audio.player = Some(player);
        }
        self.started = Some(Instant::now());
    }
    pub fn toggle(&mut self) {
        if self.playing() {
            self.pause();
        } else {
            self.play();
        }
    }
    pub fn label(&self) -> &str {
        if let Some(error) = &self.error {
            error
        } else if self.audio.is_some() {
            "AUDITION WAV (unverified source)"
        } else {
            "SILENT CLOCK (no audio)"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn silent_seek_and_pause() {
        let mut t = Transport::new(10.);
        t.seek(3.);
        t.play();
        assert!(t.playing());
        t.pause();
        assert!(!t.playing());
        assert!(t.pos() >= 3. && t.pos() < 4.);
        t.seek(10.);
        t.play();
        assert!(t.pos() < 1.);
    }
    #[test]
    fn validates_pcm_and_rejects_truncation() {
        let mut b=b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x04\0\0\0\0\0\xff\x7f".to_vec();
        assert!(Pcm::decode(&b).is_ok());
        b.pop();
        assert!(Pcm::decode(&b).is_err());
    }
}
