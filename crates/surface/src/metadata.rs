//! Immutable connection-scoped window metadata. No external images or paths.
use crate::invalid;
use std::io::{self, Read, Write};

pub const MAX_TITLE: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    pub title: String,
    /// Eight rows, MSB is the left pixel. All-zero means no icon.
    pub icon: [u8; 8],
    /// Normal-mode shell bounds, percent of the reference shell:
    /// min width, max width, min height, max height.
    pub limits: [u8; 4],
}

impl Default for Metadata {
    fn default() -> Self {
        Self {
            title: "Application".into(),
            icon: [0; 8],
            limits: [75, 155, 55, 155],
        }
    }
}

impl Metadata {
    pub fn validate(&self) -> io::Result<()> {
        let [min_w, max_w, min_h, max_h] = self.limits;
        if self.title.is_empty()
            || self.title.len() > MAX_TITLE
            || self.title.trim() != self.title
            || !self
                .title
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b' ' || b == b'-')
            || min_w < 75
            || max_w > 155
            || min_w > max_w
            || min_h < 55
            || max_h > 155
            || min_h > max_h
        {
            return Err(invalid("invalid window metadata"));
        }
        Ok(())
    }
}

pub(crate) fn write_metadata(
    mut writer: impl Write,
    metadata: Option<&Metadata>,
) -> io::Result<()> {
    if let Some(m) = metadata {
        m.validate()?;
        writer.write_all(&[m.title.len() as u8])?;
        writer.write_all(m.title.as_bytes())?;
        writer.write_all(&m.icon)?;
        writer.write_all(&m.limits)
    } else {
        writer.write_all(&[0])
    }
}

pub(crate) fn read_metadata(mut reader: impl Read) -> io::Result<Option<Metadata>> {
    let mut len = [0];
    reader.read_exact(&mut len)?;
    if len[0] == 0 {
        return Ok(None);
    }
    let n = usize::from(len[0]);
    if n > MAX_TITLE {
        return Err(invalid("oversized window title"));
    }
    let mut title = [0; MAX_TITLE];
    let mut icon = [0; 8];
    let mut limits = [0; 4];
    reader.read_exact(&mut title[..n])?;
    reader.read_exact(&mut icon)?;
    reader.read_exact(&mut limits)?;
    let title =
        String::from_utf8(title[..n].to_vec()).map_err(|_| invalid("invalid window title"))?;
    let metadata = Metadata {
        title,
        icon,
        limits,
    };
    metadata.validate()?;
    Ok(Some(metadata))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_round_trip_and_rejects_invalid() {
        let m = Metadata {
            title: "Xeyes About".into(),
            icon: [0x42; 8],
            limits: [90, 135, 80, 130],
        };
        let mut bytes = Vec::new();
        write_metadata(&mut bytes, Some(&m)).unwrap();
        assert_eq!(read_metadata(bytes.as_slice()).unwrap(), Some(m.clone()));
        assert!(read_metadata(&bytes[..bytes.len() - 1]).is_err());
        assert!(read_metadata(&[21][..]).is_err());
        assert!(
            Metadata {
                title: "a\nb".into(),
                ..m.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            Metadata {
                limits: [110, 90, 80, 130],
                ..m
            }
            .validate()
            .is_err()
        );
    }
}
