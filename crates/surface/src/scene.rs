//! Transport-neutral, decoded surface boundary. Backend adapters validate their
//! own wire messages and admission before constructing these values. No socket,
//! OS process, renderer, credential or input-authority dependency belongs here.
use crate::{DamageRect, Update, invalid};
use std::{collections::BTreeMap, io};

/// Bounds for decoded RGBA8 data, independent of the native density tiers.
/// A 4K raster fits; a malicious dimension cannot request an unbounded allocation.
pub const MAX_DIMENSION: u32 = 8192;
pub const MAX_RASTER_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_SURFACES_PER_CONNECTION: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BackendKind {
    LocalProcess,
    AdmittedStream,
}

/// Host-assigned source identifier, never a PID, ticket, credential or raw
/// remote window ID. A reconnect increments the epoch; source IDs must be
/// allocated uniquely within their backend by the embedding compositor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConnectionKey {
    pub backend: BackendKind,
    pub source: u64,
    pub epoch: u64,
}

/// Raw backend IDs may be reused only with a new monotonically allocated
/// incarnation. Native wire IDs already increase, so they serve both purposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceKey {
    pub connection: ConnectionKey,
    pub id: u64,
    pub incarnation: u64,
}

impl ConnectionKey {
    pub fn surface(self, id: u64, incarnation: u64) -> SurfaceKey {
        SurfaceKey {
            connection: self,
            id,
            incarnation,
        }
    }
}

/// A bounded live directory for exactly one admitted connection. Generic
/// adapter state is carried alongside parent links. Closing the directory is
/// terminal: a fresh epoch requires a new directory. No retired-ID tombstone
/// collection grows with the number of windows opened over time.
pub struct SurfaceTree<T> {
    connection: ConnectionKey,
    capacity: usize,
    highest: u64,
    live: BTreeMap<u64, Entry<T>>,
    disconnected: bool,
}

struct Entry<T> {
    key: SurfaceKey,
    parent: Option<SurfaceKey>,
    state: T,
}

impl<T> SurfaceTree<T> {
    pub fn new(connection: ConnectionKey, capacity: usize) -> io::Result<Self> {
        if connection.source == 0
            || connection.epoch == 0
            || capacity == 0
            || capacity > MAX_SURFACES_PER_CONNECTION
        {
            return Err(invalid("invalid surface connection or capacity"));
        }
        Ok(Self {
            connection,
            capacity,
            highest: 0,
            live: BTreeMap::new(),
            disconnected: false,
        })
    }

    pub fn len(&self) -> usize {
        self.live.len()
    }
    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    pub fn key_for(&self, id: u64) -> Option<SurfaceKey> {
        self.live.get(&id).map(|entry| entry.key)
    }

    pub fn get(&self, key: SurfaceKey) -> Option<&T> {
        self.live
            .get(&key.id)
            .filter(|entry| entry.key == key)
            .map(|entry| &entry.state)
    }

    pub fn get_mut(&mut self, key: SurfaceKey) -> Option<&mut T> {
        self.live
            .get_mut(&key.id)
            .filter(|entry| entry.key == key)
            .map(|entry| &mut entry.state)
    }

    pub fn parent(&self, key: SurfaceKey) -> Option<SurfaceKey> {
        self.live
            .get(&key.id)
            .filter(|entry| entry.key == key)
            .and_then(|entry| entry.parent)
    }

    pub fn check_open(&self, key: SurfaceKey, parent: Option<SurfaceKey>) -> io::Result<()> {
        if self.disconnected
            || key.connection != self.connection
            || key.id == 0
            || key.incarnation <= self.highest
            || self.live.contains_key(&key.id)
            || self.live.len() >= self.capacity
            || parent.is_some_and(|p| self.get(p).is_none())
        {
            return Err(invalid(
                "invalid, stale or over-capacity surface announcement",
            ));
        }
        Ok(())
    }

    pub fn open(
        &mut self,
        key: SurfaceKey,
        parent: Option<SurfaceKey>,
        state: T,
    ) -> io::Result<()> {
        self.check_open(key, parent)?;
        self.highest = key.incarnation;
        self.live.insert(key.id, Entry { key, parent, state });
        Ok(())
    }

    pub fn check_retire(&self, key: SurfaceKey) -> io::Result<()> {
        if self.get(key).is_none() || self.live.values().any(|entry| entry.parent == Some(key)) {
            return Err(invalid("unknown surface or live descendants"));
        }
        Ok(())
    }

    /// Retire leaf first. The adapter must translate backend-specific parent
    /// closure into ordered descendant retirement or whole-session disconnect.
    pub fn retire(&mut self, key: SurfaceKey) -> io::Result<T> {
        self.check_retire(key)?;
        Ok(self
            .live
            .remove(&key.id)
            .expect("checked live surface")
            .state)
    }

    /// Reject a stale disconnect instead of retiring a replacement connection.
    pub fn disconnect(&mut self, connection: ConnectionKey) -> io::Result<()> {
        if connection != self.connection || self.disconnected {
            return Err(invalid("stale surface disconnect"));
        }
        self.live.clear();
        self.disconnected = true;
        Ok(())
    }
}

/// Checked non-empty raster extent with a hard per-surface allocation bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RasterSize {
    width: u32,
    height: u32,
}

impl RasterSize {
    pub fn new(width: u32, height: u32) -> io::Result<Self> {
        let bytes = u64::from(width) * u64::from(height);
        if width == 0
            || height == 0
            || width > MAX_DIMENSION
            || height > MAX_DIMENSION
            || bytes > (MAX_RASTER_BYTES / 4) as u64
        {
            return Err(invalid("invalid or oversized decoded raster"));
        }
        Ok(Self { width, height })
    }

    pub fn width(self) -> u32 {
        self.width
    }
    pub fn height(self) -> u32 {
        self.height
    }
    pub fn byte_len(self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    pub fn damage_len(self, rect: DamageRect) -> io::Result<usize> {
        if rect.width == 0
            || rect.height == 0
            || rect
                .x
                .checked_add(rect.width)
                .is_none_or(|x| x > self.width)
            || rect
                .y
                .checked_add(rect.height)
                .is_none_or(|y| y > self.height)
        {
            return Err(invalid("damage outside decoded raster"));
        }
        Ok(rect.width as usize * rect.height as usize * 4)
    }

    /// Tightly packed top-left-origin RGBA8; validate the complete patch
    /// before writing any destination bytes, even for malformed rectangles.
    pub fn apply_damage(self, rect: DamageRect, pixels: &[u8], dest: &mut [u8]) -> io::Result<()> {
        let length = self.damage_len(rect)?;
        if pixels.len() != length || dest.len() != self.byte_len() {
            return Err(invalid("damage buffer length mismatch"));
        }
        let stride = self.width as usize * 4;
        let row_bytes = rect.width as usize * 4;
        for (row, patch) in pixels.chunks_exact(row_bytes).enumerate() {
            let offset = (rect.y as usize + row) * stride + rect.x as usize * 4;
            dest[offset..offset + row_bytes].copy_from_slice(patch);
        }
        Ok(())
    }
}

/// Validated decoded update, with a compositor-side per-surface revision.
/// Adapter wire sequence counters are *not* revisions; command and async
/// event streams must be serialised before incrementing this counter.
#[derive(Debug, PartialEq, Eq)]
pub struct RasterUpdate {
    revision: u64,
    size: RasterSize,
    update: Update,
}

impl RasterUpdate {
    pub fn new(revision: u64, size: RasterSize, update: Update) -> io::Result<Self> {
        let valid = match &update {
            Update::Full(pixels) => pixels.len() == size.byte_len(),
            Update::Damage(rect, pixels) => pixels.len() == size.damage_len(*rect)?,
            // An unchanged acknowledgement does not consume a pixel revision.
            Update::Unchanged => false,
        };
        if revision == 0 || !valid {
            return Err(invalid("invalid decoded pixel update"));
        }
        Ok(Self {
            revision,
            size,
            update,
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn size(&self) -> RasterSize {
        self.size
    }
    pub fn is_full(&self) -> bool {
        matches!(&self.update, Update::Full(_))
    }
    pub fn into_update(self) -> Update {
        self.update
    }
}

/// A renderer acknowledges an update only after installing its pixels. A
/// missing update, changed dimensions without a full baseline, or discarded
/// texture cannot be repaired by a delta. A newer full frame can bridge a gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RasterDecision {
    Apply,
    IgnoreStale,
    NeedFull,
}

#[derive(Debug, Default)]
pub struct RasterBaseline {
    revision: u64,
    size: Option<RasterSize>,
}

impl RasterBaseline {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn inspect(&self, raster: &RasterUpdate) -> RasterDecision {
        if raster.revision <= self.revision {
            RasterDecision::IgnoreStale
        } else if raster.is_full()
            || (self.size == Some(raster.size)
                && self.revision.checked_add(1) == Some(raster.revision))
        {
            RasterDecision::Apply
        } else {
            RasterDecision::NeedFull
        }
    }

    /// Call only after successful installation, never on a dropped update.
    pub fn installed(&mut self, revision: u64, size: RasterSize) {
        debug_assert!(revision > self.revision);
        self.revision = revision;
        self.size = Some(size);
    }

    pub fn invalidate(&mut self) {
        self.size = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn connection(backend: BackendKind, source: u64, epoch: u64) -> ConnectionKey {
        ConnectionKey {
            backend,
            source,
            epoch,
        }
    }

    #[test]
    fn reused_ids_require_new_incarnation_and_scope() {
        let c = connection(BackendKind::AdmittedStream, 7, 1);
        let other = connection(BackendKind::AdmittedStream, 8, 1);
        let next = connection(BackendKind::AdmittedStream, 7, 2);
        let mut tree = SurfaceTree::new(c, 2).unwrap();
        let root = c.surface(42, 1);
        let child = c.surface(90, 2);
        tree.open(root, None, "root").unwrap();
        assert!(tree.open(child, Some(other.surface(42, 1)), "bad").is_err());
        tree.open(child, Some(root), "child").unwrap();
        assert_eq!(tree.parent(child), Some(root));
        assert!(tree.open(c.surface(91, 3), None, "over capacity").is_err());
        assert!(tree.retire(root).is_err());
        assert_eq!(tree.retire(child).unwrap(), "child");
        assert!(tree.open(child, Some(root), "stale").is_err());
        let replacement = c.surface(90, 3);
        tree.open(replacement, Some(root), "replacement").unwrap();
        assert!(tree.get(child).is_none());
        assert_eq!(tree.get(replacement), Some(&"replacement"));
        assert!(tree.disconnect(next).is_err());
        assert_eq!(tree.len(), 2);
        tree.disconnect(c).unwrap();
        assert!(tree.is_empty());
        assert!(tree.open(c.surface(99, 4), None, "disconnected").is_err());
        let mut fresh = SurfaceTree::new(next, 2).unwrap();
        fresh.open(next.surface(42, 1), None, "new epoch").unwrap();
        assert!(fresh.get(root).is_none());
        assert!(fresh.disconnect(c).is_err());
    }

    #[test]
    fn arbitrary_raster_bounds_and_transactional_damage() {
        assert!(RasterSize::new(3840, 2160).is_ok());
        assert!(RasterSize::new(8192, 8192).is_err());
        assert!(RasterSize::new(u32::MAX, u32::MAX).is_err());
        assert!(RasterSize::new(0, 100).is_err());
        let size = RasterSize::new(7, 3).unwrap();
        let mut pixels = vec![0; size.byte_len()];
        let rect = DamageRect {
            x: 5,
            y: 1,
            width: 2,
            height: 2,
        };
        assert!(size.apply_damage(rect, &[1; 15], &mut pixels).is_err());
        assert!(
            size.apply_damage(
                DamageRect {
                    x: u32::MAX,
                    ..rect
                },
                &[1; 16],
                &mut pixels
            )
            .is_err()
        );
        assert!(pixels.iter().all(|&p| p == 0));
        size.apply_damage(rect, &[1; 16], &mut pixels).unwrap();
        assert_eq!(&pixels[48..56], &[1; 8]);
        assert_eq!(&pixels[76..84], &[1; 8]);
        assert_eq!(pixels.iter().filter(|&&p| p == 1).count(), 16);
    }

    #[test]
    fn revisions_reject_gaps_stale_and_unbased_resize() {
        let size = RasterSize::new(5, 3).unwrap();
        let resized = RasterSize::new(6, 4).unwrap();
        let full = |revision, size: RasterSize| {
            RasterUpdate::new(revision, size, Update::Full(vec![0; size.byte_len()])).unwrap()
        };
        let delta = |revision, size| {
            RasterUpdate::new(
                revision,
                size,
                Update::Damage(
                    DamageRect {
                        x: 0,
                        y: 0,
                        width: 1,
                        height: 1,
                    },
                    vec![7; 4],
                ),
            )
            .unwrap()
        };
        let mut baseline = RasterBaseline::default();
        assert_eq!(baseline.inspect(&delta(1, size)), RasterDecision::NeedFull);
        assert_eq!(baseline.inspect(&full(1, size)), RasterDecision::Apply);
        baseline.installed(1, size);
        assert_eq!(baseline.inspect(&delta(2, size)), RasterDecision::Apply);
        assert_eq!(baseline.inspect(&delta(3, size)), RasterDecision::NeedFull);
        assert_eq!(
            baseline.inspect(&delta(2, resized)),
            RasterDecision::NeedFull
        );
        assert_eq!(
            baseline.inspect(&full(1, size)),
            RasterDecision::IgnoreStale
        );
        baseline.invalidate();
        assert_eq!(baseline.inspect(&delta(2, size)), RasterDecision::NeedFull);
        assert_eq!(baseline.inspect(&full(9, resized)), RasterDecision::Apply);
        baseline.installed(9, resized);
        assert_eq!(baseline.inspect(&delta(10, resized)), RasterDecision::Apply);
        assert_eq!(
            baseline.inspect(&delta(8, resized)),
            RasterDecision::IgnoreStale
        );
        assert!(RasterUpdate::new(1, size, Update::Unchanged).is_err());
        assert!(RasterUpdate::new(1, size, Update::Full(vec![0; 2])).is_err());
    }
}
