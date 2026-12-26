//! Decoded, admitted Xpra window events. The existing Potbot decoder remains
//! responsible for authentication, protocol decoding and server-side input
//! fencing. This directory never opens a socket or grants input authority.
use crate::{
    DamageRect, Update, invalid,
    scene::{
        BackendKind, ConnectionKey, RasterBaseline, RasterDecision, RasterSize, RasterUpdate,
        SurfaceKey, SurfaceTree,
    },
};
use std::{io, time::Instant};

pub const MAX_WINDOWS: usize = 32;
pub const MAX_WIDTH: u32 = 1920;
pub const MAX_HEIGHT: u32 = 1200;
pub const MAX_SESSION_BYTES: usize = 128 * 1024 * 1024;

/// Exact identity emitted by Potbot's pinned per-window bridge, not a shell ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowId {
    pub raw: u32,
    pub generation: u32,
}

impl WindowId {
    pub fn parse(id: &str, generation: u32) -> io::Result<Self> {
        let suffix = id
            .strip_prefix("xwin-")
            .ok_or_else(|| invalid("Xpra window ID"))?;
        if suffix.is_empty()
            || suffix.len() > 8
            || !suffix
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || generation == 0
            || generation > 0x7fff_ffff
        {
            return Err(invalid("Xpra window identity"));
        }
        let raw = u32::from_str_radix(suffix, 16).map_err(|_| invalid("Xpra window ID"))?;
        if raw == 0 || format!("xwin-{raw:x}") != id {
            return Err(invalid("noncanonical Xpra window ID"));
        }
        Ok(Self { raw, generation })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowMetadata {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
}

fn size(width: u32, height: u32) -> io::Result<RasterSize> {
    if width > MAX_WIDTH || height > MAX_HEIGHT {
        return Err(invalid("Xpra dimensions outside existing decoder limits"));
    }
    RasterSize::new(width, height)
}

impl WindowMetadata {
    fn checked(&self) -> io::Result<RasterSize> {
        if self.title.chars().count() > 120
            || self.title.chars().any(char::is_control)
            || self.x.unsigned_abs() > 32768
            || self.y.unsigned_abs() > 32768
        {
            return Err(invalid("Xpra metadata"));
        }
        size(self.width, self.height)
    }
}

struct WindowState {
    metadata: WindowMetadata,
    reserved: usize,
    baseline: RasterBaseline,
    pending: Option<(u64, RasterSize)>,
    visible: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Announcement {
    Open(SurfaceKey),
    Metadata(SurfaceKey),
}

pub struct DecodedFrame {
    pub window: WindowId,
    pub sequence: u64,
    pub full: bool,
    pub rect: DamageRect,
    pub surface_width: u32,
    pub surface_height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Debug)]
pub enum FrameDisposition {
    Apply {
        key: SurfaceKey,
        raster: RasterUpdate,
    },
    Ignore,
    NeedFull(SurfaceKey),
}

/// Local input lease *view*, supplied by the trusted adapter from a current
/// Potbot owner-control receipt. Constructing this is not a server grant.
/// Recheck server authority on every transport send as well.
#[derive(Clone, Copy, Debug)]
pub struct OwnerInput {
    pub connection: ConnectionKey,
    pub expires: Instant,
}

#[derive(Debug, PartialEq, Eq)]
pub struct InputTarget {
    pub key: SurfaceKey,
    pub window: WindowId,
    pub x: u32,
    pub y: u32,
}

/// One admitted decoder connection. New pop-ups are independent surfaces even
/// when the bridge does not report their transient parent. Closing one must
/// never end the session or close its siblings.
pub struct XpraWindows {
    connection: ConnectionKey,
    windows: SurfaceTree<WindowState>,
    bytes: usize,
    focus: Option<SurfaceKey>,
    live: bool,
}

impl XpraWindows {
    pub fn new(connection: ConnectionKey) -> io::Result<Self> {
        if connection.backend != BackendKind::AdmittedStream {
            return Err(invalid("Xpra requires an admitted stream"));
        }
        Ok(Self {
            connection,
            windows: SurfaceTree::new(connection, MAX_WINDOWS)?,
            bytes: 0,
            focus: None,
            live: true,
        })
    }

    fn key(&self, id: WindowId) -> SurfaceKey {
        self.connection
            .surface(u64::from(id.raw), u64::from(id.generation))
    }

    pub fn len(&self) -> usize {
        self.windows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }
    pub fn reserved_bytes(&self) -> usize {
        self.bytes
    }

    fn reserve(&self, old: usize, new: usize) -> io::Result<usize> {
        self.bytes
            .checked_sub(old)
            .and_then(|n| n.checked_add(new))
            .filter(|n| *n <= MAX_SESSION_BYTES)
            .ok_or_else(|| invalid("Xpra session pixel budget"))
    }

    pub fn announce(&mut self, id: WindowId, metadata: WindowMetadata) -> io::Result<Announcement> {
        if id.raw == 0 || id.generation == 0 || id.generation > 0x7fff_ffff {
            return Err(invalid("Xpra window identity"));
        }
        let required = metadata.checked()?.byte_len();
        let key = self.key(id);
        if let Some(state) = self.windows.get(key) {
            // The existing bridge emits 'open' again for metadata/resize.
            // Never allocate a second shell or discard the pixel baseline.
            let reserved = state.reserved.max(required);
            let total = self.reserve(state.reserved, reserved)?;
            let state = self.windows.get_mut(key).expect("checked live record");
            state.metadata = metadata;
            state.reserved = reserved;
            self.bytes = total;
            return Ok(Announcement::Metadata(key));
        }
        let total = self.reserve(0, required)?;
        self.windows.open(
            key,
            None,
            WindowState {
                metadata,
                reserved: required,
                baseline: RasterBaseline::default(),
                pending: None,
                visible: true,
            },
        )?;
        self.bytes = total;
        Ok(Announcement::Open(key))
    }

    /// Pure local visibility: no remote close or process lifecycle effect.
    /// The caller sends visibility and requests a full baseline on restore.
    pub fn visible(&mut self, key: SurfaceKey, visible: bool) -> io::Result<()> {
        let state = self
            .windows
            .get_mut(key)
            .ok_or_else(|| invalid("stale Xpra surface"))?;
        state.visible = visible;
        state.baseline.invalidate();
        state.pending = None;
        if !visible && self.focus == Some(key) {
            self.focus = None;
        }
        Ok(())
    }

    pub fn close(&mut self, id: WindowId) -> io::Result<SurfaceKey> {
        let key = self.key(id);
        let state = self.windows.retire(key)?;
        self.bytes -= state.reserved;
        if self.focus == Some(key) {
            self.focus = None;
        }
        Ok(key)
    }

    pub fn disconnect(&mut self, connection: ConnectionKey) -> io::Result<()> {
        self.windows.disconnect(connection)?;
        self.live = false;
        self.bytes = 0;
        self.focus = None;
        Ok(())
    }

    pub fn frame(&mut self, frame: DecodedFrame) -> io::Result<FrameDisposition> {
        let key = self.key(frame.window);
        let Some(state) = self.windows.get(key) else {
            return Ok(FrameDisposition::Ignore);
        };
        if !state.visible {
            return Ok(FrameDisposition::Ignore);
        }
        let extent = size(frame.surface_width, frame.surface_height)?;
        let rect = frame.rect;
        let update = if frame.full {
            if rect.x != 0
                || rect.y != 0
                || rect.width != extent.width()
                || rect.height != extent.height()
            {
                return Err(invalid("invalid full Xpra frame"));
            }
            Update::Full(frame.pixels)
        } else {
            Update::Damage(rect, frame.pixels)
        };
        let raster = RasterUpdate::new(frame.sequence, extent, update)?;
        let decision = state.baseline.inspect(&raster);
        if decision == RasterDecision::IgnoreStale {
            return Ok(FrameDisposition::Ignore);
        }
        if state.pending.is_some() || decision == RasterDecision::NeedFull {
            let state = self.windows.get_mut(key).expect("checked live record");
            state.baseline.invalidate();
            state.pending = None;
            return Ok(FrameDisposition::NeedFull(key));
        }
        let reserved = state.reserved.max(extent.byte_len());
        let total = self.reserve(state.reserved, reserved)?;
        let state = self.windows.get_mut(key).expect("checked live record");
        state.reserved = reserved;
        state.pending = Some((raster.revision(), extent));
        self.bytes = total;
        Ok(FrameDisposition::Apply { key, raster })
    }

    /// Only acknowledge after the compositor successfully installs pixels.
    /// Dropped/failed work must request a full frame, not advance the baseline.
    pub fn installed(&mut self, key: SurfaceKey, revision: u64, success: bool) -> io::Result<()> {
        let state = self
            .windows
            .get_mut(key)
            .ok_or_else(|| invalid("stale Xpra frame receipt"))?;
        let (expected, extent) = state
            .pending
            .ok_or_else(|| invalid("no pending Xpra frame"))?;
        if expected != revision {
            return Err(invalid("wrong Xpra frame receipt"));
        }
        state.pending = None;
        if success {
            state.baseline.installed(revision, extent);
            let next = state.metadata.checked()?.byte_len().max(extent.byte_len());
            self.bytes = self.bytes - state.reserved + next;
            state.reserved = next;
        } else {
            state.baseline.invalidate();
        }
        Ok(())
    }

    fn input_admitted(&self, permit: Option<OwnerInput>, now: Instant) -> bool {
        self.live && permit.is_some_and(|p| p.connection == self.connection && now < p.expires)
    }

    /// The caller must send blur/release-keys to the old focused surface
    /// before changing focus, and close the transport on revoke/disconnect.
    /// This method never synthesizes or replays remote input.
    pub fn focus(
        &mut self,
        key: SurfaceKey,
        permit: Option<OwnerInput>,
        now: Instant,
    ) -> io::Result<Option<SurfaceKey>> {
        if !self.input_admitted(permit, now)
            || !self.windows.get(key).is_some_and(|state| state.visible)
        {
            return Err(invalid("Xpra owner input not admitted"));
        }
        Ok(self.focus.replace(key))
    }

    pub fn revoke_input(&mut self) -> Option<SurfaceKey> {
        self.focus.take()
    }

    /// Validate focus and logical coordinates independently of the raster.
    /// The transport must preserve the full key and recheck the owner grant.
    pub fn pointer(
        &self,
        key: SurfaceKey,
        x: u32,
        y: u32,
        permit: Option<OwnerInput>,
        now: Instant,
    ) -> io::Result<InputTarget> {
        if self.focus != Some(key) || !self.input_admitted(permit, now) {
            return Err(invalid("Xpra owner input not focused or admitted"));
        }
        let state = self
            .windows
            .get(key)
            .ok_or_else(|| invalid("stale Xpra surface"))?;
        if !state.visible || x >= state.metadata.width || y >= state.metadata.height {
            return Err(invalid("Xpra pointer outside logical window"));
        }
        Ok(InputTarget {
            key,
            window: WindowId {
                raw: key.id as u32,
                generation: key.incarnation as u32,
            },
            x,
            y,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn connection(epoch: u64) -> ConnectionKey {
        ConnectionKey {
            backend: BackendKind::AdmittedStream,
            source: 17,
            epoch,
        }
    }
    fn window(raw: u32, generation: u32) -> WindowId {
        WindowId { raw, generation }
    }
    fn metadata(title: &str, width: u32, height: u32) -> WindowMetadata {
        WindowMetadata {
            title: title.into(),
            width,
            height,
            x: 10,
            y: 20,
        }
    }
    fn full(window: WindowId, sequence: u64) -> DecodedFrame {
        DecodedFrame {
            window,
            sequence,
            full: true,
            rect: DamageRect {
                x: 0,
                y: 0,
                width: 4,
                height: 3,
            },
            surface_width: 4,
            surface_height: 3,
            pixels: vec![42; 48],
        }
    }
    fn delta(window: WindowId, sequence: u64) -> DecodedFrame {
        DecodedFrame {
            window,
            sequence,
            full: false,
            rect: DamageRect {
                x: 1,
                y: 1,
                width: 1,
                height: 1,
            },
            surface_width: 4,
            surface_height: 3,
            pixels: vec![1; 4],
        }
    }
    #[test]
    fn popup_has_independent_metadata_pixels_focus_and_retirement() {
        let mut session = XpraWindows::new(connection(1)).unwrap();
        let main = window(5, 1);
        let popup = window(6, 2);
        assert_eq!(
            session
                .announce(main, metadata("DistroKid", 800, 600))
                .unwrap(),
            Announcement::Open(session.key(main))
        );
        assert_eq!(
            session
                .announce(popup, metadata("Google sign-in", 400, 500))
                .unwrap(),
            Announcement::Open(session.key(popup))
        );
        assert_eq!(
            session
                .announce(popup, metadata("Choose account", 400, 500))
                .unwrap(),
            Announcement::Metadata(session.key(popup))
        );
        let FrameDisposition::Apply { key, raster } = session.frame(full(popup, 1)).unwrap() else {
            panic!("popup frame absent")
        };
        assert_eq!(key, session.key(popup));
        session.installed(key, raster.revision(), true).unwrap();
        let now = Instant::now();
        let permit = Some(OwnerInput {
            connection: connection(1),
            expires: now + Duration::from_secs(10),
        });
        session.focus(session.key(main), permit, now).unwrap();
        assert_eq!(
            session.focus(key, permit, now).unwrap(),
            Some(session.key(main))
        );
        assert!(
            session
                .pointer(session.key(main), 1, 1, permit, now)
                .is_err()
        );
        assert_eq!(
            session.pointer(key, 20, 30, permit, now).unwrap().window,
            popup
        );
        session.close(popup).unwrap();
        assert_eq!(session.len(), 1);
        assert!(session.pointer(key, 20, 30, permit, now).is_err());
        assert!(matches!(
            session.frame(full(main, 1)).unwrap(),
            FrameDisposition::Apply { .. }
        ));
    }
    #[test]
    fn frame_gap_hidden_restore_and_failed_install_require_full() {
        let mut s = XpraWindows::new(connection(1)).unwrap();
        let id = window(3, 1);
        let key = s.key(id);
        s.announce(id, metadata("Browser", 4, 3)).unwrap();
        assert!(matches!(
            s.frame(delta(id, 1)).unwrap(),
            FrameDisposition::NeedFull(_)
        ));
        assert!(matches!(
            s.frame(full(id, 2)).unwrap(),
            FrameDisposition::Apply { .. }
        ));
        s.installed(key, 2, true).unwrap();
        assert!(matches!(
            s.frame(delta(id, 4)).unwrap(),
            FrameDisposition::NeedFull(_)
        ));
        assert!(matches!(
            s.frame(full(id, 5)).unwrap(),
            FrameDisposition::Apply { .. }
        ));
        s.installed(key, 5, false).unwrap();
        assert!(matches!(
            s.frame(delta(id, 6)).unwrap(),
            FrameDisposition::NeedFull(_)
        ));
        s.visible(key, false).unwrap();
        assert!(matches!(
            s.frame(full(id, 7)).unwrap(),
            FrameDisposition::Ignore
        ));
        s.visible(key, true).unwrap();
        assert!(matches!(
            s.frame(delta(id, 8)).unwrap(),
            FrameDisposition::NeedFull(_)
        ));
        assert!(matches!(
            s.frame(full(id, 9)).unwrap(),
            FrameDisposition::Apply { .. }
        ));
        s.installed(key, 9, true).unwrap();
        assert!(matches!(
            s.frame(delta(id, 10)).unwrap(),
            FrameDisposition::Apply { .. }
        ));
    }
    #[test]
    fn read_only_expired_foreign_generation_and_disconnect_fail_closed() {
        let mut s = XpraWindows::new(connection(1)).unwrap();
        let id = window(5, 1);
        let key = s.key(id);
        s.announce(id, metadata("Browser", 4, 3)).unwrap();
        let now = Instant::now();
        assert!(s.focus(key, None, now).is_err());
        for permit in [
            OwnerInput {
                connection: connection(2),
                expires: now + Duration::from_secs(1),
            },
            OwnerInput {
                connection: connection(1),
                expires: now,
            },
        ] {
            assert!(s.focus(key, Some(permit), now).is_err());
        }
        let permit = Some(OwnerInput {
            connection: connection(1),
            expires: now + Duration::from_secs(1),
        });
        s.focus(key, permit, now).unwrap();
        assert!(s.pointer(key, 4, 0, permit, now).is_err());
        assert!(
            s.pointer(key, 0, 0, permit, now + Duration::from_secs(2))
                .is_err()
        );
        s.close(id).unwrap();
        let reused = window(5, 2);
        s.announce(reused, metadata("New popup", 4, 3)).unwrap();
        assert!(matches!(
            s.frame(full(id, 1)).unwrap(),
            FrameDisposition::Ignore
        ));
        assert!(s.focus(key, permit, now).is_err());
        s.focus(s.key(reused), permit, now).unwrap();
        assert_eq!(s.revoke_input(), Some(s.key(reused)));
        assert!(s.pointer(s.key(reused), 0, 0, permit, now).is_err());
        assert!(s.disconnect(connection(2)).is_err());
        s.disconnect(connection(1)).unwrap();
        assert!(s.announce(window(9, 3), metadata("Late", 4, 3)).is_err());
    }
    #[test]
    fn checked_ids_metadata_budget_and_malformed_rasters() {
        assert_eq!(WindowId::parse("xwin-2a", 1).unwrap(), window(42, 1));
        for invalid_id in ["xwin-0", "xwin-02a", "xwin-2A", "xwin-123456789", "other"] {
            assert!(WindowId::parse(invalid_id, 1).is_err());
        }
        let mut s = XpraWindows::new(connection(1)).unwrap();
        assert!(
            s.announce(window(1, 1), metadata("Oversize", 1921, 10))
                .is_err()
        );
        s.announce(window(1, 1), metadata("Browser", 4, 3)).unwrap();
        let mut bad = full(window(1, 1), 1);
        bad.pixels.pop();
        assert!(s.frame(bad).is_err());
        for n in 2..=14 {
            s.announce(window(n, n), metadata("Window", MAX_WIDTH, MAX_HEIGHT))
                .unwrap();
        }
        let before = s.reserved_bytes();
        assert!(
            s.announce(
                window(15, 15),
                metadata("Over budget", MAX_WIDTH, MAX_HEIGHT)
            )
            .is_ok()
        );
        assert!(
            s.announce(
                window(16, 16),
                metadata("Over budget", MAX_WIDTH, MAX_HEIGHT)
            )
            .is_err()
        );
        s.close(window(15, 15)).unwrap();
        assert_eq!(s.reserved_bytes(), before);
    }
}
