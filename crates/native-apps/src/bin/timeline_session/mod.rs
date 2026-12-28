//! Source-projection-bound recovery for explicitly selected local edit sessions.
//! Committed state and bounded Undo/Redo history are persisted; transient interaction state is not.
use super::*;
use serde::{Deserialize, Serialize};
use std::io::Write;

const SCHEMA_V1: &str = "wyndlet.timeline-session.v1";
const SCHEMA_V2: &str = "wyndlet.timeline-session.v2";
const SCHEMA: &str = SCHEMA_V2;
const SLOTS: [&str; 2] = ["snapshot-a.json", "snapshot-b.json"];
pub(super) const MAX_HISTORY: usize = 32;
// Bound 32 worst-case grouped overwrites: item/track pairs, trims, fragments,
// per-cue deltas and each enclosing Group record.
const MAX_HISTORY_RECORDS: usize = MAX_HISTORY * (3 * MAX_GROUP_ITEMS + MAX_FRAGMENTS + 2);
const MAX_HISTORY_DEPTH: usize = 16;
const MAX_SCRATCH_CUES: usize = 256;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    schema: String,
    source: String,
    sequence: u64,
    fragments: Vec<(ItemKey, ItemKey)>,
    times: Vec<(ItemKey, TimeRange)>,
    values: Vec<(ItemKey, Kind)>,
    lanes: Vec<(ItemKey, usize)>,
    cues: Option<Vec<f64>>,
    #[serde(default)]
    undo: Vec<Undo>,
    #[serde(default)]
    redo: Vec<Undo>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    checksum: String,
    payload: String,
}

fn json_error(e: serde_json::Error) -> io::Error {
    bad(format!("Session JSON: {e}"))
}

fn regular(path: &Path, directory: bool) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if (directory && !meta.is_dir())
        || (!directory && !meta.is_file())
        || meta.file_type().is_symlink()
    {
        return Err(bad("Session must use regular files and a real directory"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(bad("Session reparse point refused"));
        }
    }
    Ok(())
}

fn fingerprint(adapter: &str, timeline: &Timeline) -> io::Result<String> {
    let bytes = serde_json::to_vec(&(adapter, timeline)).map_err(json_error)?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

fn decode(path: &Path) -> io::Result<Snapshot> {
    regular(path, false)?;
    let envelope: Envelope = serde_json::from_value(load(path)?).map_err(json_error)?;
    if blake3::hash(envelope.payload.as_bytes()).to_hex().as_str() != envelope.checksum {
        return Err(bad("Session checksum mismatch"));
    }
    serde_json::from_str(&envelope.payload).map_err(json_error)
}

fn valid_history_kind(original: Kind, candidate: Kind) -> bool {
    match (original, candidate) {
        (Kind::Note(_), Kind::Note(p)) => p <= 127,
        (Kind::Gain(_), Kind::Gain(v)) => (-96. ..=12.).contains(&v),
        (Kind::Balance(_), Kind::Balance(v)) => (-1. ..=1.).contains(&v),
        (Kind::Zoom(_), Kind::Zoom(v)) => (2f64.powi(-8)..=2f64.powi(24)).contains(&v),
        _ => false,
    }
}

fn valid_cue_event(candidate: &Event, duration: f64) -> bool {
    candidate.kind == Kind::Point
        && candidate.start.is_finite()
        && candidate.start >= 0.
        && candidate.start == candidate.end
        && candidate.end <= duration
        && candidate.title.len() <= 4096
        && candidate.detail.len() <= 4096
}

// Only scratch-cue edits change lane contents. All other history variants
// change override maps, which do not affect item identity or compatibility.
// Validate immutable source items directly and simulate only the cue count,
// in the same pop order as Browser::swap_history (including reversed groups).
fn validate_history(
    change: &Undo,
    browser: &Browser,
    cue_count: &mut usize,
    depth: usize,
    records: &mut usize,
) -> io::Result<()> {
    if depth > MAX_HISTORY_DEPTH {
        return Err(bad("Session history nesting limit"));
    }
    *records = (*records)
        .checked_add(1)
        .ok_or_else(|| bad("Session history count overflow"))?;
    if *records > MAX_HISTORY_RECORDS {
        return Err(bad("Session history record limit"));
    }
    match change {
        Undo::CueLane(lane, events) => {
            if Some(*lane) != browser.cues
                || browser.timeline.lanes.get(*lane).is_none()
                || events.len() > MAX_SCRATCH_CUES
                || events
                    .iter()
                    .any(|e| !valid_cue_event(e, browser.timeline.duration))
            {
                return Err(bad("Invalid legacy scratch-cue undo state"));
            }
            *cue_count = events.len();
        }
        Undo::CueEvent(lane, index, event) => {
            if Some(*lane) != browser.cues || browser.timeline.lanes.get(*lane).is_none() {
                return Err(bad("Unknown scratch-cue history lane"));
            }
            match event {
                Some(candidate) => {
                    if *index > *cue_count || !valid_cue_event(candidate, browser.timeline.duration)
                    {
                        return Err(bad("Invalid scratch-cue history delta order"));
                    }
                    if *index == *cue_count {
                        if *cue_count >= MAX_SCRATCH_CUES {
                            return Err(bad("Session scratch-cue history limit"));
                        }
                        *cue_count += 1;
                    }
                }
                None => {
                    if index.checked_add(1) != Some(*cue_count) {
                        return Err(bad("Invalid scratch-cue history delta order"));
                    }
                    *cue_count -= 1;
                }
            }
        }
        Undo::Item(key, times, kind) => {
            if Some(key.0) == browser.cues {
                return Err(bad("Scratch cues require dedicated history records"));
            }
            let original = browser
                .timeline
                .lanes
                .get(key.0)
                .and_then(|l| l.events.get(key.1))
                .ok_or_else(|| bad("Unknown session history item"))?
                .kind;
            if matches!(original, Kind::Wave(_)) {
                return Err(bad("Derived waveform cannot appear in edit history"));
            }
            if let Some((a, b)) = times {
                if !a.is_finite()
                    || !b.is_finite()
                    || *a < 0.
                    || *b < *a
                    || *b > browser.timeline.duration + 1e-7
                {
                    return Err(bad("Invalid session history timing"));
                }
            }
            if let Some(candidate) = kind {
                if !valid_history_kind(original, *candidate) {
                    return Err(bad("Invalid session history value"));
                }
            }
        }
        Undo::Track(key, lane) => {
            if Some(key.0) == browser.cues {
                return Err(bad("Scratch cues require dedicated history records"));
            }
            let original = browser
                .timeline
                .lanes
                .get(key.0)
                .and_then(|l| l.events.get(key.1))
                .ok_or_else(|| bad("Unknown session history track item"))?
                .kind;
            if matches!(original, Kind::Wave(_)) {
                return Err(bad("Derived waveform cannot appear in edit history"));
            }
            if let Some(destination) = lane {
                if !browser.compatible_lane(*key, *destination) {
                    return Err(bad("Invalid session history destination"));
                }
            }
        }
        Undo::Group(changes) => {
            if changes.is_empty() || changes.len() > MAX_HISTORY_RECORDS {
                return Err(bad("Invalid session history group"));
            }
            for child in changes.iter().rev() {
                validate_history(child, browser, cue_count, depth + 1, records)?;
            }
        }
    }
    Ok(())
}

// Only Item and Track records address fragment keys. Cue indices and lane
// destinations use a different namespace and are never renumbered here.
fn history_items(change: &Undo, items: &mut BTreeSet<ItemKey>) {
    match change {
        Undo::Item(key, ..) | Undo::Track(key, ..) => {
            items.insert(*key);
        }
        Undo::Group(changes) => {
            for child in changes {
                history_items(child, items);
            }
        }
        Undo::CueLane(..) | Undo::CueEvent(..) => {}
    }
}

fn remap_history(change: &mut Undo, remap: &BTreeMap<ItemKey, ItemKey>) {
    match change {
        Undo::Item(key, ..) | Undo::Track(key, ..) => {
            if let Some(&replacement) = remap.get(key) {
                *key = replacement;
            }
        }
        Undo::Group(changes) => {
            for child in changes {
                remap_history(child, remap);
            }
        }
        Undo::CueLane(..) | Undo::CueEvent(..) => {}
    }
}

fn compact_overrides<T>(
    overrides: &mut Vec<(ItemKey, T)>,
    removed: &BTreeSet<ItemKey>,
    remap: &BTreeMap<ItemKey, ItemKey>,
) {
    overrides.retain_mut(|(key, _)| {
        if removed.contains(key) {
            return false;
        }
        if let Some(&replacement) = remap.get(key) {
            *key = replacement;
        }
        true
    });
}

// A fresh committed edit discards redo, but planning or cancellation must
// leave both stacks and every live key untouched. Conservatively retain all
// undo references, even the oldest record that might expire on commit.
fn unreachable_fragments(browser: &Browser, keep_redo: bool) -> BTreeSet<ItemKey> {
    let mut removed: BTreeSet<_> = browser
        .fragment_sources
        .keys()
        .copied()
        .filter(|key| {
            browser
                .local_times
                .get(key)
                .is_some_and(|(start, end)| start == end)
        })
        .collect();
    if removed.is_empty() {
        return removed;
    }
    let mut referenced = BTreeSet::new();
    for change in &browser.undo {
        history_items(change, &mut referenced);
    }
    if keep_redo {
        for change in &browser.redo {
            history_items(change, &mut referenced);
        }
    }
    removed.retain(|key| !referenced.contains(key));
    removed
}

pub(super) fn fragment_capacity_for_edit(browser: &Browser) -> usize {
    let reclaimed = unreachable_fragments(browser, false).len();
    let events = browser
        .timeline
        .lanes
        .iter()
        .map(|lane| lane.events.len())
        .sum::<usize>();
    MAX_FRAGMENTS
        .saturating_sub(browser.fragment_sources.len().saturating_sub(reclaimed))
        .min(MAX_EVENTS.saturating_sub(events.saturating_sub(reclaimed)))
}

struct FragmentCompaction {
    removed: BTreeSet<ItemKey>,
    remap: BTreeMap<ItemKey, ItemKey>,
}

impl FragmentCompaction {
    fn new(browser: &Browser) -> Option<Self> {
        let removed = unreachable_fragments(browser, true);
        if removed.is_empty() {
            return None;
        }
        // Keys are contiguous after each lane's immutable source prefix.
        let mut next = BTreeMap::new();
        let mut remap = BTreeMap::new();
        for &key in browser.fragment_sources.keys() {
            let index = next.entry(key.0).or_insert(key.1);
            if removed.contains(&key) {
                continue;
            }
            let replacement = (key.0, *index);
            *index += 1;
            if key != replacement {
                remap.insert(key, replacement);
            }
        }
        Some(Self { removed, remap })
    }

    fn key(&self, key: ItemKey) -> Option<ItemKey> {
        (!self.removed.contains(&key)).then(|| self.remap.get(&key).copied().unwrap_or(key))
    }

    fn map<T>(&self, entries: &mut BTreeMap<ItemKey, T>) {
        *entries = std::mem::take(entries)
            .into_iter()
            .filter_map(|(key, value)| self.key(key).map(|key| (key, value)))
            .collect();
    }
}

// Only run between admitted requests and publication of the next revision.
// Never recycle a scene target while a pointer capture or preview owns it.
pub(super) fn compact_live_fragments(browser: &mut Browser) -> bool {
    if browser.scrub.is_some()
        || browser.layout_drag.is_some()
        || browser.item_drag.is_some()
        || !browser.group_before.is_empty()
        || !browser.group_lanes.is_empty()
        || !browser.ripple_preview.is_empty()
        || !browser.fragment_preview.is_empty()
    {
        return false;
    }
    let Some(plan) = FragmentCompaction::new(browser) else {
        return false;
    };
    for (lane, track) in browser.timeline.lanes.iter_mut().enumerate() {
        if plan
            .removed
            .range((lane, 0)..=(lane, usize::MAX))
            .next()
            .is_none()
        {
            continue;
        }
        let mut index = 0;
        track.events.retain(|_| {
            let keep = !plan.removed.contains(&(lane, index));
            index += 1;
            keep
        });
    }
    plan.map(&mut browser.fragment_sources);
    plan.map(&mut browser.local_times);
    plan.map(&mut browser.local_values);
    plan.map(&mut browser.local_lanes);
    for change in browser.undo.iter_mut().chain(&mut browser.redo) {
        remap_history(change, &plan.remap);
    }
    browser.selected = match browser.selected.take() {
        Some(Select::Event(lane, index)) => plan
            .key((lane, index))
            .map(|(l, i)| Select::Event(l, i)),
        // A bin's aggregate count may have changed.
        Some(Select::Bin(..)) => None,
        other => other,
    };
    browser.group = std::mem::take(&mut browser.group)
        .into_iter()
        .filter_map(|key| plan.key(key))
        .collect();
    browser.actions.clear(); // rebuilt with the next scene revision
    browser.edit_generation = browser.edit_generation.wrapping_add(1);
    true
}

impl Snapshot {
    fn capture(browser: &Browser, source: String, sequence: u64) -> Self {
        let mut snapshot = Self {
            schema: SCHEMA.into(),
            source,
            sequence,
            fragments: browser
                .fragment_sources
                .iter()
                .map(|(&k, &v)| (k, v))
                .collect(),
            times: browser.local_times.iter().map(|(&k, &v)| (k, v)).collect(),
            values: browser.local_values.iter().map(|(&k, &v)| (k, v)).collect(),
            lanes: browser.local_lanes.iter().map(|(&k, &v)| (k, v)).collect(),
            cues: browser.cues.map(|l| {
                browser.timeline.lanes[l]
                    .events
                    .iter()
                    .map(|e| e.start)
                    .collect()
            }),
            undo: browser.undo.clone(),
            redo: browser.redo.clone(),
        };
        snapshot.compact_fragments(browser);
        snapshot
    }

    // Use the same reachability rules for checkpoints and live compaction.
    fn compact_fragments(&mut self, browser: &Browser) {
        let Some(plan) = FragmentCompaction::new(browser) else {
            return;
        };
        compact_overrides(&mut self.fragments, &plan.removed, &plan.remap);
        compact_overrides(&mut self.times, &plan.removed, &plan.remap);
        compact_overrides(&mut self.values, &plan.removed, &plan.remap);
        compact_overrides(&mut self.lanes, &plan.removed, &plan.remap);
        for change in self.undo.iter_mut().chain(&mut self.redo) {
            remap_history(change, &plan.remap);
        }
    }

    // Called on a fresh browser before admitting any viewer input. The source
    // projection is the authority: the sidecar cannot supply arbitrary events,
    // media paths, lane roles, or executable project data.
    fn restore(self, browser: &mut Browser) -> io::Result<()> {
        if self.schema != SCHEMA_V1 && self.schema != SCHEMA_V2 {
            return Err(bad("Unsupported session schema"));
        }
        let duration = browser.timeline.duration;
        let base: Vec<usize> = browser
            .timeline
            .lanes
            .iter()
            .map(|l| l.events.len())
            .collect();
        let count: usize = base.iter().sum();
        let cue_count = self.cues.as_ref().map_or(0, Vec::len);
        if self.fragments.len() > MAX_FRAGMENTS
            || cue_count > MAX_SCRATCH_CUES
            || count
                .saturating_add(self.fragments.len())
                .saturating_add(cue_count)
                > MAX_EVENTS
            || self.times.len() > MAX_EVENTS
            || self.values.len() > MAX_EVENTS
            || self.lanes.len() > MAX_EVENTS
        {
            return Err(bad("Session event budget exceeded"));
        }
        for (key, root) in self.fragments {
            let (l, i) = key;
            if root.0 != l
                || base.get(l).is_none_or(|&n| root.1 >= n)
                || i != browser.timeline.lanes[l].events.len()
                || !browser.media_clip(root)
            {
                return Err(bad("Invalid session fragment lineage"));
            }
            let copy = browser.timeline.lanes[l].events[root.1].clone();
            if copy.end <= copy.start {
                return Err(bad("Invalid fragment source duration"));
            }
            browser.timeline.lanes[l].events.push(copy);
            browser.fragment_sources.insert(key, root);
        }
        let get_event = |key: ItemKey, timeline: &Timeline| -> io::Result<Kind> {
            let e = timeline
                .lanes
                .get(key.0)
                .and_then(|l| l.events.get(key.1))
                .ok_or_else(|| bad("Unknown session event"))?;
            Ok(e.kind)
        };
        for (key, (a, b)) in self.times {
            if matches!(get_event(key, &browser.timeline)?, Kind::Wave(_))
                || !a.is_finite()
                || !b.is_finite()
                || a < 0.
                || b < a
                || b > duration + 1e-7
                || browser.local_times.insert(key, (a, b)).is_some()
            {
                return Err(bad("Invalid session timing override"));
            }
        }
        if browser
            .fragment_sources
            .keys()
            .any(|k| !browser.local_times.contains_key(k))
        {
            return Err(bad("Fragment lacks timing projection"));
        }
        for (key, kind) in self.values {
            let original = get_event(key, &browser.timeline)?;
            let valid = match (original, kind) {
                (Kind::Note(_), Kind::Note(p)) => p <= 127,
                (Kind::Gain(_), Kind::Gain(v)) => (-96. ..=12.).contains(&v),
                (Kind::Balance(_), Kind::Balance(v)) => (-1. ..=1.).contains(&v),
                (Kind::Zoom(_), Kind::Zoom(v)) => (2f64.powi(-8)..=2f64.powi(24)).contains(&v),
                _ => false,
            };
            if !valid || browser.local_values.insert(key, kind).is_some() {
                return Err(bad("Invalid session value override"));
            }
        }
        for (key, lane) in self.lanes {
            get_event(key, &browser.timeline)?;
            if !browser.compatible_lane(key, lane)
                || browser.local_lanes.insert(key, lane).is_some()
            {
                return Err(bad("Invalid session track override"));
            }
        }
        if let Some(cues) = self.cues {
            if browser.timeline.lanes.len() >= MAX_LANES {
                return Err(bad("Session lane budget exceeded"));
            }
            let mut events = Vec::new();
            for at in cues {
                if !at.is_finite() || at < 0. || at > duration {
                    return Err(bad("Invalid scratch cue time"));
                }
                events.push(event(
                    at,
                    at,
                    "Cue",
                    format!("Local cue {at:.6}s"),
                    Kind::Point,
                ));
            }
            browser.cues = Some(browser.timeline.lanes.len());
            // Keep insertion order: scratch cue indices are not sorted by time.
            browser.timeline.lanes.push(Lane {
                title: "Scratch cues".into(),
                events,
                role: TrackRole::Fixed,
            });
        }
        if self.undo.len() > MAX_HISTORY || self.redo.len() > MAX_HISTORY {
            return Err(bad("Session undo/redo history limit"));
        }
        let mut records = 0;
        let mut undo_cues = cue_count;
        for change in self.undo.iter().rev() {
            validate_history(change, browser, &mut undo_cues, 0, &mut records)?;
        }
        let mut redo_cues = cue_count;
        for change in self.redo.iter().rev() {
            validate_history(change, browser, &mut redo_cues, 0, &mut records)?;
        }
        // Validate the complete stored history before reducing it: otherwise
        // an invalid intermediate override could disappear during coalescing.
        browser.undo = self.undo.into_iter().map(Undo::coalesced).collect();
        browser.redo = self.redo.into_iter().map(Undo::coalesced).collect();
        Ok(())
    }
}

pub(super) struct Session {
    directory: PathBuf,
    _lock: fs::File,
    source: String,
    sequence: u64,
    saved_generation: Option<u64>,
}

impl Session {
    pub(super) fn open(path: &Path, adapter: &str, browser: &mut Browser) -> io::Result<Self> {
        let source = fingerprint(adapter, &browser.timeline)?;
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        regular(path, true)?;
        let directory = path.canonicalize()?;
        // Refuse an arbitrary existing populated directory. Known temporary
        // snapshot names can remain after a crash; never delete foreign files.
        for entry in fs::read_dir(&directory)? {
            let name = entry?.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| bad("Unexpected session directory entry"))?;
            if name != "session.lock" && !SLOTS.contains(&name) && !name.starts_with(".snapshot-") {
                return Err(bad("Session directory contains unrelated files"));
            }
        }
        let lock_path = directory.join("session.lock");
        match regular(&lock_path, false) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_path)?;
        lock.try_lock().map_err(|e| {
            bad(format!(
                "Session is already open or cannot be locked: {e:?}"
            ))
        })?;
        let mut snapshots = Vec::new();
        let mut present = false;
        for slot in SLOTS {
            let path = directory.join(slot);
            match regular(&path, false) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
                Ok(()) => present = true,
            }
            match decode(&path) {
                Ok(snapshot) => {
                    if (snapshot.schema != SCHEMA_V1 && snapshot.schema != SCHEMA_V2)
                        || snapshot.source != source
                        || snapshot.sequence == 0
                    {
                        eprintln!(
                            "Ignoring incompatible session slot {slot}: schema or source projection changed"
                        );
                        continue;
                    }
                    snapshots.push(snapshot);
                }
                Err(e) => eprintln!("Ignoring damaged session slot {slot}: {e}"),
            }
        }
        snapshots.sort_by_key(|snapshot| std::cmp::Reverse(snapshot.sequence));
        let mut sequence = 0;
        let mut saved_generation = None;
        let mut restored = false;
        for snapshot in snapshots {
            let candidate_sequence = snapshot.sequence;
            let candidate_schema = snapshot.schema.clone();
            // A checksum-valid snapshot can still contain an invalid projection
            // or executable Undo/Redo record. Restore into an isolated browser so
            // a rejected newest slot cannot poison fallback to the prior slot.
            let mut candidate = Browser::new(browser.timeline.clone());
            match snapshot.restore(&mut candidate) {
                Ok(()) => {
                    *browser = candidate;
                    sequence = candidate_sequence;
                    // Force a v1 checkpoint to be rewritten as v2 on the next
                    // save, while retaining the previous slot until publication.
                    saved_generation = if candidate_schema == SCHEMA_V1 {
                        None
                    } else {
                        Some(browser.edit_generation)
                    };
                    restored = true;
                    break;
                }
                Err(error) => eprintln!(
                    "Ignoring invalid session snapshot at sequence {candidate_sequence}: {error}"
                ),
            }
        }
        if !restored && present {
            return Err(bad("No valid session recovery snapshot"));
        }
        Ok(Self {
            directory,
            _lock: lock,
            source,
            sequence,
            saved_generation,
        })
    }

    pub(super) fn save(&mut self, browser: &Browser) -> io::Result<()> {
        if self.saved_generation == Some(browser.edit_generation) {
            return Ok(());
        }
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| bad("Session sequence exhausted"))?;
        let snapshot = Snapshot::capture(browser, self.source.clone(), sequence);
        let payload = serde_json::to_string(&snapshot).map_err(json_error)?;
        let envelope = Envelope {
            checksum: blake3::hash(payload.as_bytes()).to_hex().to_string(),
            payload,
        };
        let bytes = serde_json::to_vec(&envelope).map_err(json_error)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(bad("Session snapshot exceeds size limit"));
        }
        let slot = self.directory.join(SLOTS[(sequence % 2) as usize]);
        match regular(&slot, false) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        // No truncation of existing files, even if a previous crash left a
        // temporary file. Alternate slots preserve the previous checkpoint.
        let mut temporary = None;
        for attempt in 0..64 {
            let path = self.directory.join(format!(
                ".snapshot-{}-{sequence}-{attempt}",
                std::process::id()
            ));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => {
                    temporary = Some((path, file));
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        let (path, mut file) =
            temporary.ok_or_else(|| bad("No available session temporary file"))?;
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            // Test-only failpoint: terminate a real child process after the
            // temporary snapshot is durable but before it replaces the slot.
            #[cfg(test)]
            if std::env::var_os("WYNDLET_TEST_CRASH_AFTER_TEMP_SYNC").is_some() {
                std::process::exit(86);
            }
            drop(file);
            fs::rename(&path, &slot)?;
            #[cfg(unix)]
            {
                fs::File::open(&self.directory)?.sync_all()?;
            }
            Ok::<(), io::Error>(())
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        self.sequence = sequence;
        self.saved_generation = Some(browser.edit_generation);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fresh() -> Browser {
        let mut t = Timeline::new("Session".into(), "Seconds".into(), 10.).unwrap();
        t.typed_lane(
            "Video",
            vec![event(1., 7., "Clip", "Source", Kind::Block)],
            TrackRole::Video,
        )
        .unwrap();
        t.typed_lane("Video B", vec![], TrackRole::Video).unwrap();
        t.typed_lane(
            "MIDI",
            vec![event(1., 2., "Note", "Source", Kind::Note(60))],
            TrackRole::Midi,
        )
        .unwrap();
        Browser::new(t)
    }
    #[test]
    fn restores_committed_fragments_values_cues_and_previous_slot() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-session-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut b = fresh();
        let mut s = Session::open(&root, "test", &mut b).unwrap();
        s.save(&b).unwrap(); // empty baseline
        assert!(Session::open(&root, "test", &mut fresh()).is_err());
        b.selected = Some(Select::Event(0, 0));
        b.range = Some((3., 5.));
        b.split_selected();
        b.local_lanes.insert((0, 1), 1);
        b.local_values.insert((2, 0), Kind::Note(64));
        b.activate(9);
        s.save(&b).unwrap();
        let saved = s.sequence;
        b.undo_edit();
        s.save(&b).unwrap();
        let latest = root.join(SLOTS[(s.sequence % 2) as usize]);
        drop(s);
        fs::write(latest, b"damaged").unwrap();
        let mut reopened = fresh();
        let recovered = Session::open(&root, "test", &mut reopened).unwrap();
        assert_eq!(recovered.sequence, saved);
        assert_eq!(reopened.event_times((0, 0)), (1., 3.));
        assert_eq!(reopened.event_times((0, 1)), (3., 7.));
        assert_eq!(reopened.event_lane((0, 1)), 1);
        assert_eq!(reopened.event_kind((2, 0)), Kind::Note(64));
        assert_eq!(
            reopened.timeline.lanes[reopened.cues.unwrap()].events.len(),
            1
        );
        assert_eq!(reopened.undo.len(), 2);
        assert!(reopened.redo.is_empty());
        reopened.undo_edit();
        assert!(
            reopened.timeline.lanes[reopened.cues.unwrap()]
                .events
                .is_empty()
        );
        reopened.redo_edit();
        assert_eq!(
            reopened.timeline.lanes[reopened.cues.unwrap()].events.len(),
            1
        );
        reopened.undo_edit();
        reopened.undo_edit();
        assert!(!reopened.event_visible((0, 1)));
        reopened.redo_edit();
        assert!(reopened.event_visible((0, 1)));
        reopened.scene(1).validate().unwrap();
        drop(recovered);
        assert!(Session::open(&root, "different adapter", &mut fresh()).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persists_redo_after_restart_and_restores_fragment_visibility() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-history-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut b = fresh();
        let mut session = Session::open(&root, "test", &mut b).unwrap();
        session.save(&b).unwrap();
        b.selected = Some(Select::Event(0, 0));
        b.range = Some((3., 5.));
        b.split_selected();
        session.save(&b).unwrap();
        b.undo_edit();
        session.save(&b).unwrap();
        drop(session);
        let mut reopened = fresh();
        let recovered = Session::open(&root, "test", &mut reopened).unwrap();
        assert!(reopened.undo.is_empty());
        assert_eq!(reopened.redo.len(), 1);
        assert!(!reopened.event_visible((0, 1)));
        reopened.redo_edit();
        assert!(reopened.event_visible((0, 1)));
        reopened.undo_edit();
        assert!(!reopened.event_visible((0, 1)));
        drop(recovered);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn coalesces_nested_transactions_without_merging_user_edits() {
        let mut browser = fresh();
        let clip = (0, 0);
        let note = (2, 0);
        browser.local_times.insert(clip, (2., 6.));
        browser.local_lanes.insert(clip, 1);
        browser.local_times.insert(note, (2., 3.));
        browser.local_values.insert(note, Kind::Note(72));
        browser.push_undo(Undo::Group(vec![
            Undo::Item(clip, None, None),
            Undo::Track(clip, None),
            Undo::Group(vec![
                Undo::Item(note, None, None),
                Undo::Item(clip, Some((1., 6.)), None),
                Undo::Track(clip, Some(1)),
                Undo::Item(note, Some((1., 3.)), Some(Kind::Note(64))),
            ]),
        ]));
        assert!(matches!(&browser.undo[0], Undo::Group(records) if records.len() == 3));

        browser.local_values.insert(note, Kind::Note(74));
        browser.push_undo(Undo::Item(note, Some((2., 3.)), Some(Kind::Note(72))));
        assert_eq!(browser.undo.len(), 2);
        browser.undo_edit();
        assert_eq!(browser.local_values.get(&note), Some(&Kind::Note(72)));
        assert_eq!(browser.local_lanes.get(&clip), Some(&1));
        browser.undo_edit();
        assert!(browser.local_times.is_empty());
        assert!(browser.local_lanes.is_empty());
        assert!(browser.local_values.is_empty());
        browser.redo_edit();
        assert_eq!(browser.local_times.get(&clip), Some(&(2., 6.)));
        assert_eq!(browser.local_lanes.get(&clip), Some(&1));
        assert_eq!(browser.local_times.get(&note), Some(&(2., 3.)));
        assert_eq!(browser.local_values.get(&note), Some(&Kind::Note(72)));
        browser.redo_edit();
        assert_eq!(browser.local_values.get(&note), Some(&Kind::Note(74)));
    }

    #[test]
    fn recovered_transaction_preserves_order_dependent_cue_records() {
        let mut current = fresh();
        let lane = current.timeline.lanes.len();
        let key = (0, 0);
        current.local_times.insert(key, (3., 6.));
        let mut snapshot = Snapshot::capture(&current, "test".into(), 1);
        snapshot.cues = Some(vec![2.]);
        snapshot.undo = vec![Undo::Group(vec![
            Undo::CueEvent(lane, 0, None),
            Undo::Item(key, None, None),
            Undo::Group(vec![
                Undo::CueEvent(
                    lane,
                    0,
                    Some(event(1., 1., "Cue", "Local cue 1.000000s", Kind::Point)),
                ),
                Undo::Item(key, Some((2., 7.)), None),
            ]),
        ])];
        let mut restored = fresh();
        snapshot.restore(&mut restored).unwrap();
        assert!(matches!(&restored.undo[0], Undo::Group(records) if records.len() == 3));
        restored.undo_edit();
        assert!(restored.timeline.lanes[lane].events.is_empty());
        assert!(!restored.local_times.contains_key(&key));
        restored.redo_edit();
        assert_eq!(restored.timeline.lanes[lane].events.len(), 1);
        assert_eq!(restored.timeline.lanes[lane].events[0].start, 2.);
        assert_eq!(restored.local_times.get(&key), Some(&(3., 6.)));
    }

    #[test]
    fn recovery_validates_redundant_records_before_coalescing() {
        let mut browser = fresh();
        let key = (0, 0);
        let mut snapshot = Snapshot::capture(&browser, "test".into(), 1);
        snapshot.undo = vec![Undo::Group(vec![
            Undo::Item(key, None, None),
            Undo::Item(key, Some((7., 2.)), None),
        ])];
        assert!(snapshot.restore(&mut browser).is_err());
    }

    #[test]
    fn rejects_history_that_references_unknown_items() {
        let mut browser = fresh();
        let mut snapshot = Snapshot::capture(&browser, "test".into(), 1);
        snapshot.undo.push(Undo::Item((99, 0), None, None));
        assert!(snapshot.restore(&mut browser).is_err());
    }

    #[test]
    fn persists_track_undo_and_redo_across_restart() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-track-history-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut browser = fresh();
        let mut session = Session::open(&root, "test", &mut browser).unwrap();
        session.save(&browser).unwrap();
        browser.local_lanes.insert((0, 0), 1);
        browser.push_undo(Undo::Track((0, 0), None));
        session.save(&browser).unwrap();
        drop(session);

        let mut reopened = fresh();
        let recovered = Session::open(&root, "test", &mut reopened).unwrap();
        assert_eq!(reopened.event_lane((0, 0)), 1);
        assert_eq!(reopened.undo.len(), 1);
        reopened.undo_edit();
        assert_eq!(reopened.event_lane((0, 0)), 0);
        reopened.redo_edit();
        assert_eq!(reopened.event_lane((0, 0)), 1);
        drop(recovered);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_incompatible_track_history_destinations() {
        let mut browser = fresh();
        let mut snapshot = Snapshot::capture(&browser, "test".into(), 1);
        // The video clip cannot be moved to the MIDI lane.
        snapshot.undo.push(Undo::Track((0, 0), Some(2)));
        assert!(snapshot.restore(&mut browser).is_err());
    }

    #[test]
    fn rejects_oversized_and_deep_history_before_replay() {
        let mut oversized = fresh();
        let mut snapshot = Snapshot::capture(&oversized, "test".into(), 1);
        snapshot.undo = vec![Undo::Item((0, 0), None, None); MAX_HISTORY + 1];
        assert!(snapshot.restore(&mut oversized).is_err());

        let mut deeply_nested = fresh();
        let mut snapshot = Snapshot::capture(&deeply_nested, "test".into(), 1);
        let mut change = Undo::Item((0, 0), None, None);
        for _ in 0..=MAX_HISTORY_DEPTH {
            change = Undo::Group(vec![change]);
        }
        snapshot.undo.push(change);
        assert!(snapshot.restore(&mut deeply_nested).is_err());
    }

    #[test]
    fn falls_back_when_newest_checksum_valid_snapshot_has_invalid_history() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-semantic-fallback-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut browser = fresh();
        let mut session = Session::open(&root, "test", &mut browser).unwrap();
        session.save(&browser).unwrap(); // valid sequence 1 remains as fallback

        browser.selected = Some(Select::Event(0, 0));
        browser.range = Some((3., 5.));
        browser.split_selected();
        let mut invalid = Snapshot::capture(&browser, session.source.clone(), 2);
        // This slot has a valid envelope/checksum and committed fragment state,
        // but the history references an item outside the source projection.
        invalid.undo.push(Undo::Item((99, 0), None, None));
        let payload = serde_json::to_string(&invalid).unwrap();
        let envelope = Envelope {
            checksum: blake3::hash(payload.as_bytes()).to_hex().to_string(),
            payload,
        };
        let bytes = serde_json::to_vec(&envelope).unwrap();
        fs::write(root.join(SLOTS[(invalid.sequence % 2) as usize]), bytes).unwrap();
        drop(session);

        let mut reopened = fresh();
        let recovered = Session::open(&root, "test", &mut reopened).unwrap();
        assert_eq!(recovered.sequence, 1);
        assert_eq!(reopened.timeline.lanes[0].events.len(), 1);
        assert_eq!(reopened.event_times((0, 0)), (1., 7.));
        assert!(reopened.local_times.is_empty());
        assert!(reopened.undo.is_empty() && reopened.redo.is_empty());
        drop(recovered);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persists_grouped_edit_undo_and_redo_across_restart() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-group-history-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut timeline = Timeline::new("Grouped session".into(), "Seconds".into(), 10.).unwrap();
        timeline
            .typed_lane(
                "Video",
                vec![
                    event(1., 2., "A", "Source", Kind::Block),
                    event(3., 4., "B", "Source", Kind::Block),
                ],
                TrackRole::Video,
            )
            .unwrap();
        timeline
            .typed_lane("Video B", vec![], TrackRole::Video)
            .unwrap();
        let source = timeline.clone();
        let mut browser = Browser::new(timeline);
        let mut writer = Session::open(&root, "test", &mut browser).unwrap();
        writer.save(&browser).unwrap();

        browser.group_before = BTreeMap::from([((0, 0), (1., 2.)), ((0, 1), (3., 4.))]);
        browser.group_delta = 1.;
        browser.group_lanes = BTreeMap::from([((0, 0), 0), ((0, 1), 0)]);
        browser.item_drag = Some(ItemDrag {
            target: MOVE_ITEM,
            key: (0, 0),
            before: (1., 2.),
            preview: (2., 3.),
            press: 0.,
            resume: false,
            before_kind: Kind::Block,
            preview_kind: Kind::Block,
            press_y: 0.,
            before_lane: 0,
            preview_lane: 0,
            cross_track: false,
            valid_destination: true,
        });
        browser.finish_item_drag(false, false);
        assert!(matches!(browser.undo.first(),Some(Undo::Group(changes)) if changes.len()==2));
        assert_eq!(browser.event_times((0, 0)), (2., 3.));
        assert_eq!(browser.event_times((0, 1)), (4., 5.));
        writer.save(&browser).unwrap();
        drop(writer);

        let mut reopened = Browser::new(source.clone());
        let mut recovered = Session::open(&root, "test", &mut reopened).unwrap();
        assert_eq!(reopened.undo.len(), 1);
        assert_eq!(reopened.event_times((0, 0)), (2., 3.));
        assert_eq!(reopened.event_times((0, 1)), (4., 5.));
        reopened.undo_edit();
        assert_eq!(reopened.event_times((0, 0)), (1., 2.));
        assert_eq!(reopened.event_times((0, 1)), (3., 4.));
        recovered.save(&reopened).unwrap();
        drop(recovered);

        let mut replayed = Browser::new(source);
        let recovered = Session::open(&root, "test", &mut replayed).unwrap();
        assert!(replayed.undo.is_empty());
        assert_eq!(replayed.redo.len(), 1);
        replayed.redo_edit();
        assert_eq!(replayed.event_times((0, 0)), (2., 3.));
        assert_eq!(replayed.event_times((0, 1)), (4., 5.));
        drop(recovered);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persists_multi_fragment_overwrite_as_one_undo_redo_transaction() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-overwrite-history-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut timeline =
            Timeline::new("Overwrite session".into(), "Seconds".into(), 12.).unwrap();
        timeline
            .typed_lane(
                "Moving",
                vec![event(0., 2., "Moving", "Source", Kind::Block)],
                TrackRole::Video,
            )
            .unwrap();
        let underlying = (0..130)
            .map(|i| event(0., 10., format!("Underlying {i}"), "Source", Kind::Block))
            .collect();
        timeline
            .typed_lane("Destination", underlying, TrackRole::Video)
            .unwrap();
        let source = timeline.clone();
        let mut browser = Browser::new(timeline);
        browser.overwrite = true;
        let mut writer = Session::open(&root, "test", &mut browser).unwrap();
        writer.save(&browser).unwrap();

        let proposed = BTreeMap::from([((0, 0), (1, (4., 6.)))]);
        let (updates, fragments) = browser.overwrite_plan(&proposed).unwrap();
        assert_eq!(updates.len(), 130);
        assert_eq!(fragments.len(), 130);
        browser.item_drag = Some(ItemDrag {
            target: MOVE_ITEM,
            key: (0, 0),
            before: (0., 2.),
            preview: (4., 6.),
            press: 0.,
            resume: false,
            before_kind: Kind::Block,
            preview_kind: Kind::Block,
            press_y: 0.,
            before_lane: 0,
            preview_lane: 1,
            cross_track: true,
            valid_destination: true,
        });
        browser.ripple_preview = updates;
        browser.fragment_preview = fragments;
        browser.finish_item_drag(false, false);
        assert!(matches!(browser.undo.first(),Some(Undo::Group(changes)) if changes.len()==262));
        assert_eq!(browser.event_lane((0, 0)), 1);
        assert_eq!(browser.event_times((0, 0)), (4., 6.));
        assert_eq!(browser.event_times((1, 0)), (0., 4.));
        assert_eq!(browser.event_times((1, 129)), (0., 4.));
        assert_eq!(browser.event_times((1, 130)), (6., 10.));
        assert_eq!(browser.event_times((1, 259)), (6., 10.));
        assert_eq!(browser.timeline.lanes[1].events[0].end, 10.);
        writer.save(&browser).unwrap();
        drop(writer);

        let mut reopened = Browser::new(source.clone());
        let mut recovered = Session::open(&root, "test", &mut reopened).unwrap();
        assert_eq!(reopened.undo.len(), 1);
        assert_eq!(reopened.timeline.lanes[1].events.len(), 260);
        assert_eq!(reopened.event_lane((0, 0)), 1);
        assert_eq!(reopened.event_times((1, 130)), (6., 10.));
        assert_eq!(reopened.event_times((1, 259)), (6., 10.));
        assert_eq!(reopened.fragment_sources[&(1, 130)], (1, 0));
        assert_eq!(reopened.fragment_sources[&(1, 259)], (1, 129));
        assert!(reopened.event_visible((1, 130)) && reopened.event_visible((1, 259)));

        reopened.undo_edit();
        assert_eq!(reopened.event_lane((0, 0)), 0);
        assert_eq!(reopened.event_times((0, 0)), (0., 2.));
        assert_eq!(reopened.event_times((1, 0)), (0., 10.));
        assert_eq!(reopened.event_times((1, 129)), (0., 10.));
        assert!((130..260).all(|i| !reopened.event_visible((1, i))));
        recovered.save(&reopened).unwrap();
        drop(recovered);

        let mut replayed = Browser::new(source);
        let recovered = Session::open(&root, "test", &mut replayed).unwrap();
        assert!(replayed.undo.is_empty());
        assert_eq!(replayed.redo.len(), 1);
        assert!(!replayed.event_visible((1, 130)) && !replayed.event_visible((1, 259)));
        replayed.redo_edit();
        assert_eq!(replayed.event_lane((0, 0)), 1);
        assert_eq!(replayed.event_times((0, 0)), (4., 6.));
        assert!(replayed.event_visible((1, 130)) && replayed.event_visible((1, 259)));
        assert_eq!(replayed.event_times((1, 130)), (6., 10.));
        assert_eq!(replayed.event_times((1, 259)), (6., 10.));
        drop(recovered);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ignores_interrupted_temporary_write_and_retries_without_losing_checkpoint() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-interrupted-save-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut browser = fresh();
        let mut writer = Session::open(&root, "test", &mut browser).unwrap();
        writer.save(&browser).unwrap();
        assert_eq!(writer.sequence, 1);

        // Simulate a process dying after creating/writing its temporary file,
        // but before the atomic rename publishes the next checkpoint.
        let orphan = root.join(format!(".snapshot-{}-2-0", std::process::id()));
        fs::write(&orphan, b"partial snapshot").unwrap();
        drop(writer);

        let mut reopened = fresh();
        let mut recovered = Session::open(&root, "test", &mut reopened).unwrap();
        assert_eq!(recovered.sequence, 1);
        assert!(reopened.cues.is_none());
        reopened.activate(9);
        recovered.save(&reopened).unwrap();
        assert_eq!(recovered.sequence, 2);
        assert!(orphan.is_file());
        drop(recovered);

        let mut final_browser = fresh();
        let final_session = Session::open(&root, "test", &mut final_browser).unwrap();
        assert_eq!(final_session.sequence, 2);
        let cues = final_browser.cues.unwrap();
        assert_eq!(final_browser.timeline.lanes[cues].events.len(), 1);
        assert_eq!(final_browser.undo.len(), 1);
        drop(final_session);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retains_latest_history_window_and_replays_repeated_cycles_after_restart() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-history-window-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut browser = fresh();
        let mut writer = Session::open(&root, "test", &mut browser).unwrap();
        writer.save(&browser).unwrap();

        for _ in 0..40 {
            browser.activate(9);
        }
        let lane = browser.cues.unwrap();
        assert_eq!(browser.timeline.lanes[lane].events.len(), 40);
        assert_eq!(browser.undo.len(), MAX_HISTORY);
        assert!(browser.redo.is_empty());
        writer.save(&browser).unwrap();
        drop(writer);

        let mut undone = fresh();
        let mut recovery = Session::open(&root, "test", &mut undone).unwrap();
        assert_eq!(undone.undo.len(), MAX_HISTORY);
        for _ in 0..MAX_HISTORY {
            undone.undo_edit();
        }
        let lane = undone.cues.unwrap();
        assert_eq!(undone.timeline.lanes[lane].events.len(), 8);
        assert!(undone.undo.is_empty());
        assert_eq!(undone.redo.len(), MAX_HISTORY);
        recovery.save(&undone).unwrap();
        drop(recovery);

        let mut replayed = fresh();
        let mut recovery = Session::open(&root, "test", &mut replayed).unwrap();
        assert_eq!(replayed.redo.len(), MAX_HISTORY);
        for _ in 0..MAX_HISTORY {
            replayed.redo_edit();
        }
        let lane = replayed.cues.unwrap();
        assert_eq!(replayed.timeline.lanes[lane].events.len(), 40);
        assert_eq!(replayed.undo.len(), MAX_HISTORY);
        assert!(replayed.redo.is_empty());

        // Repeatedly swapping the same latest transaction must remain stable.
        for _ in 0..8 {
            replayed.undo_edit();
            replayed.redo_edit();
        }
        assert_eq!(replayed.timeline.lanes[lane].events.len(), 40);
        recovery.save(&replayed).unwrap();
        drop(recovery);

        let mut final_browser = fresh();
        let final_session = Session::open(&root, "test", &mut final_browser).unwrap();
        let lane = final_browser.cues.unwrap();
        assert_eq!(final_browser.timeline.lanes[lane].events.len(), 40);
        assert_eq!(final_browser.undo.len(), MAX_HISTORY);
        assert!(final_browser.redo.is_empty());
        drop(final_session);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn new_edit_after_restart_invalidates_persisted_redo() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-redo-invalidation-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut browser = fresh();
        let mut writer = Session::open(&root, "test", &mut browser).unwrap();
        writer.save(&browser).unwrap();
        for _ in 0..3 {
            browser.activate(9);
        }
        writer.save(&browser).unwrap();
        browser.undo_edit();
        writer.save(&browser).unwrap();
        drop(writer);

        let mut reopened = fresh();
        let mut recovery = Session::open(&root, "test", &mut reopened).unwrap();
        assert_eq!(reopened.redo.len(), 1);
        let lane = reopened.cues.unwrap();
        assert_eq!(reopened.timeline.lanes[lane].events.len(), 2);
        reopened.cursor = 2.;
        reopened.transport.seek(2.);
        reopened.activate(9);
        assert_eq!(reopened.timeline.lanes[lane].events.len(), 3);
        assert_eq!(reopened.timeline.lanes[lane].events[2].start, 2.);
        assert!(reopened.redo.is_empty());
        recovery.save(&reopened).unwrap();
        drop(recovery);

        let mut final_browser = fresh();
        let final_session = Session::open(&root, "test", &mut final_browser).unwrap();
        let lane = final_browser.cues.unwrap();
        assert_eq!(final_browser.timeline.lanes[lane].events.len(), 3);
        assert_eq!(final_browser.timeline.lanes[lane].events[2].start, 2.);
        assert!(final_browser.redo.is_empty());
        final_browser.undo_edit();
        assert_eq!(final_browser.timeline.lanes[lane].events.len(), 2);
        final_browser.redo_edit();
        assert_eq!(final_browser.timeline.lanes[lane].events.len(), 3);
        assert_eq!(final_browser.timeline.lanes[lane].events[2].start, 2.);
        drop(final_session);
        fs::remove_dir_all(root).unwrap();
    }

    // This test is also launched alone in a child test process by the parent
    // crash test. In the normal test run, the environment variable is absent.
    #[test]
    fn crash_child_after_temp_sync() {
        let Some(root) = std::env::var_os("WYNDLET_CRASH_SESSION_DIR") else {
            return;
        };
        let mut browser = fresh();
        let mut session = Session::open(&PathBuf::from(root), "test", &mut browser).unwrap();
        browser.activate(9);
        session.save(&browser).unwrap();
        panic!("snapshot crash failpoint did not terminate the child");
    }

    #[test]
    fn process_termination_after_snapshot_sync_preserves_previous_checkpoint() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-process-crash-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut browser = fresh();
        let mut initial = Session::open(&root, "test", &mut browser).unwrap();
        initial.save(&browser).unwrap();
        assert_eq!(initial.sequence, 1);
        browser.activate(9);
        initial.save(&browser).unwrap();
        assert_eq!(initial.sequence, 2);
        drop(initial);

        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("timeline_session::tests::crash_child_after_temp_sync")
            .arg("--nocapture")
            .env("WYNDLET_CRASH_SESSION_DIR", &root)
            .env("WYNDLET_TEST_CRASH_AFTER_TEMP_SYNC", "1")
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(86));

        // The child died while replacing the older alternate slot. Sequence 2
        // must recover intact, without the child's uncommitted second cue.
        let mut recovered_browser = fresh();
        let mut recovered = Session::open(&root, "test", &mut recovered_browser).unwrap();
        assert_eq!(recovered.sequence, 2);
        let lane = recovered_browser.cues.unwrap();
        assert_eq!(recovered_browser.timeline.lanes[lane].events.len(), 1);
        recovered_browser.cursor = 2.;
        recovered_browser.transport.seek(2.);
        recovered_browser.activate(9);
        recovered.save(&recovered_browser).unwrap();
        assert_eq!(recovered.sequence, 3);
        drop(recovered);

        let mut final_browser = fresh();
        let final_session = Session::open(&root, "test", &mut final_browser).unwrap();
        assert_eq!(final_session.sequence, 3);
        let lane = final_browser.cues.unwrap();
        assert_eq!(final_browser.timeline.lanes[lane].events.len(), 2);
        assert_eq!(final_browser.timeline.lanes[lane].events[1].start, 2.);
        assert_eq!(final_browser.undo.len(), 2);
        drop(final_session);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persists_compact_cue_insert_and_nudge_deltas_across_restart() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-cue-deltas-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut browser = fresh();
        let mut writer = Session::open(&root, "test", &mut browser).unwrap();
        writer.save(&browser).unwrap();

        for i in 0..64 {
            let at = i as f64 * 0.1;
            browser.cursor = at;
            browser.transport.seek(at);
            browser.activate(9);
        }
        browser.cursor = 7.;
        browser.transport.seek(7.);
        browser.activate(9);
        let lane = browser.cues.unwrap();
        assert!(matches!(browser.undo.last(),Some(Undo::CueEvent(l,64,None)) if *l==lane));
        let inserted = browser.timeline.lanes[lane].events[64].start;
        browser.activate(11);
        let nudged = browser.timeline.lanes[lane].events[64].start;
        assert!(nudged > inserted);
        assert!(matches!(browser.undo.last(),Some(Undo::CueEvent(l,64,Some(_))) if *l==lane));

        let compact = serde_json::to_vec(browser.undo.last().unwrap())
            .unwrap()
            .len();
        let legacy = serde_json::to_vec(&Undo::CueLane(
            lane,
            browser.timeline.lanes[lane].events.clone(),
        ))
        .unwrap()
        .len();
        assert!(
            compact * 8 < legacy,
            "per-cue delta ({compact} bytes) should be much smaller than lane snapshot ({legacy} bytes)"
        );

        writer.save(&browser).unwrap();
        drop(writer);
        let mut reopened = fresh();
        let mut recovered = Session::open(&root, "test", &mut reopened).unwrap();
        let lane = reopened.cues.unwrap();
        assert_eq!(reopened.timeline.lanes[lane].events.len(), 65);
        assert_eq!(reopened.timeline.lanes[lane].events[64].start, nudged);
        reopened.undo_edit();
        assert_eq!(reopened.timeline.lanes[lane].events[64].start, inserted);
        reopened.undo_edit();
        assert_eq!(reopened.timeline.lanes[lane].events.len(), 64);
        reopened.redo_edit();
        assert_eq!(reopened.timeline.lanes[lane].events.len(), 65);
        assert_eq!(reopened.timeline.lanes[lane].events[64].start, inserted);
        reopened.redo_edit();
        assert_eq!(reopened.timeline.lanes[lane].events[64].start, nudged);
        recovered.save(&reopened).unwrap();
        drop(recovered);

        let mut final_browser = fresh();
        let final_session = Session::open(&root, "test", &mut final_browser).unwrap();
        let lane = final_browser.cues.unwrap();
        assert_eq!(final_browser.timeline.lanes[lane].events[64].start, nudged);
        assert!(final_browser.redo.is_empty());
        drop(final_session);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persists_grouped_scratch_cue_deltas_across_restart() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-grouped-cue-deltas-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut browser = fresh();
        let mut writer = Session::open(&root, "test", &mut browser).unwrap();
        writer.save(&browser).unwrap();
        for at in [1., 2., 3.] {
            browser.cursor = at;
            browser.transport.seek(at);
            browser.activate(9);
        }
        let lane = browser.cues.unwrap();
        let before = (0..3)
            .map(|i| ((lane, i), browser.event_times((lane, i))))
            .collect();
        browser.group_before = before;
        browser.group_delta = 1.;
        browser.item_drag = Some(ItemDrag {
            target: MOVE_ITEM,
            key: (lane, 0),
            before: (1., 1.),
            preview: (2., 2.),
            press: 0.,
            resume: false,
            before_kind: Kind::Point,
            preview_kind: Kind::Point,
            press_y: 0.,
            before_lane: lane,
            preview_lane: lane,
            cross_track: false,
            valid_destination: true,
        });
        browser.finish_item_drag(false, false);
        assert!(matches!(browser.undo.last(),Some(Undo::Group(changes))
            if changes.len()==3 && changes.iter().all(|change|matches!(change,Undo::CueEvent(_,_,Some(_))))));
        writer.save(&browser).unwrap();
        drop(writer);

        let mut reopened = fresh();
        let mut recovered = Session::open(&root, "test", &mut reopened).unwrap();
        let lane = reopened.cues.unwrap();
        assert_eq!(
            (0..3)
                .map(|i| reopened.timeline.lanes[lane].events[i].start)
                .collect::<Vec<_>>(),
            vec![2., 3., 4.]
        );
        reopened.undo_edit();
        assert_eq!(
            (0..3)
                .map(|i| reopened.timeline.lanes[lane].events[i].start)
                .collect::<Vec<_>>(),
            vec![1., 2., 3.]
        );
        recovered.save(&reopened).unwrap();
        drop(recovered);

        let mut replayed = fresh();
        let recovered = Session::open(&root, "test", &mut replayed).unwrap();
        let lane = replayed.cues.unwrap();
        assert_eq!(
            replayed.timeline.lanes[lane]
                .events
                .iter()
                .map(|e| e.start)
                .collect::<Vec<_>>(),
            vec![1., 2., 3.]
        );
        replayed.redo_edit();
        assert_eq!(
            replayed.timeline.lanes[lane]
                .events
                .iter()
                .map(|e| e.start)
                .collect::<Vec<_>>(),
            vec![2., 3., 4.]
        );
        drop(recovered);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_out_of_order_scratch_cue_history_deltas() {
        let mut current = fresh();
        for at in [1., 2.] {
            current.cursor = at;
            current.transport.seek(at);
            current.activate(9);
        }
        let lane = current.cues.unwrap();
        let mut snapshot = Snapshot::capture(&current, "test".into(), 1);
        snapshot.undo = vec![Undo::CueEvent(lane, 1, None), Undo::CueEvent(lane, 0, None)];
        let mut candidate = fresh();
        assert!(snapshot.restore(&mut candidate).is_err());
    }

    #[test]
    fn compacts_abandoned_fragment_and_remaps_both_history_stacks() {
        let mut current = fresh();
        current.selected = Some(Select::Event(0, 0));
        current.range = Some((3., 5.));
        current.split_selected();
        current.undo_edit();
        assert!(!current.event_visible((0, 1)));

        // A different split abandons the old redo branch. Its live sibling
        // receives a new key, which must not change until the next restart.
        current.selected = Some(Select::Event(0, 0));
        current.range = Some((4., 5.));
        current.split_selected();
        current.local_lanes.insert((0, 2), 1);
        current.push_undo(Undo::Track((0, 2), None));
        current.undo_edit();
        assert_eq!(current.fragment_sources.len(), 2);
        assert_eq!(current.committed_times((0, 2)), (4., 7.));

        let snapshot = Snapshot::capture(&current, "test".into(), 1);
        assert_eq!(snapshot.fragments, vec![((0, 1), (0, 0))]);
        assert_eq!(current.fragment_sources.len(), 2);
        assert!(current.event_visible((0, 2)));

        let mut restored = fresh();
        snapshot.restore(&mut restored).unwrap();
        assert_eq!(restored.timeline.lanes[0].events.len(), 2);
        assert_eq!(restored.committed_times((0, 1)), (4., 7.));
        restored.redo_edit();
        assert_eq!(restored.committed_lane((0, 1)), 1);
        restored.undo_edit();
        assert_eq!(restored.committed_lane((0, 1)), 0);
        restored.undo_edit();
        assert_eq!(restored.committed_times((0, 0)), (1., 7.));
        assert!(!restored.event_visible((0, 1)));
        restored.redo_edit();
        assert_eq!(restored.committed_times((0, 1)), (4., 7.));
        assert!(restored.event_visible((0, 1)));
    }

    #[test]
    fn hidden_fragment_referenced_by_redo_survives_compaction() {
        let mut current = fresh();
        current.selected = Some(Select::Event(0, 0));
        current.range = Some((3., 5.));
        current.split_selected();
        current.undo_edit();
        let snapshot = Snapshot::capture(&current, "test".into(), 1);
        assert_eq!(snapshot.fragments, vec![((0, 1), (0, 0))]);
        let mut restored = fresh();
        snapshot.restore(&mut restored).unwrap();
        assert!(!restored.event_visible((0, 1)));
        restored.redo_edit();
        assert_eq!(restored.committed_times((0, 1)), (3., 7.));
        assert!(restored.event_visible((0, 1)));
    }

    // One atomic range edit consumes the entire fragment budget. Unlike
    // repeated individual splits, all of these siblings remain redoable.
    fn full_fragment_branch() -> Browser {
        let mut timeline = Timeline::new("Full branch".into(), "Seconds".into(), 10.).unwrap();
        timeline.edit_step = 0.01;
        timeline
            .typed_lane(
                "Video",
                (0..MAX_FRAGMENTS)
                    .map(|i| event(1., 7., format!("Clip {i}"), "Source", Kind::Block))
                    .collect(),
                TrackRole::Video,
            )
            .unwrap();
        timeline
            .typed_lane(
                "Mover",
                vec![event(1., 2., "Mover", "Source", Kind::Block)],
                TrackRole::Video,
            )
            .unwrap();
        let mut browser = Browser::new(timeline);
        browser.selected = Some(Select::Event(0, 0));
        browser.range = Some((3., 5.));
        browser.apply_range_edit(false);
        assert_eq!(browser.fragment_sources.len(), MAX_FRAGMENTS);
        assert_eq!(browser.undo.len(), 1);
        browser
    }

    #[test]
    fn full_redo_branch_admits_new_split_without_preflight_mutation() {
        let mut current = full_fragment_branch();
        assert_eq!(fragment_capacity_for_edit(&current), 0);
        current.undo_edit();
        assert_eq!(current.redo.len(), 1);
        assert!(!compact_live_fragments(&mut current));
        assert_eq!(fragment_capacity_for_edit(&current), MAX_FRAGMENTS);
        let before = current.edit_generation;
        current.selected = Some(Select::Event(0, 0));
        current.range = Some((0., 1.)); // invalid split must preserve redo
        current.split_selected();
        assert_eq!(current.edit_generation, before);
        assert_eq!(current.redo.len(), 1);
        assert_eq!(current.fragment_sources.len(), MAX_FRAGMENTS);

        current.range = Some((4., 5.));
        assert!(current.split_target().is_some());
        assert_eq!(current.edit_generation, before);
        assert_eq!(current.redo.len(), 1);
        current.split_selected();
        assert!(current.redo.is_empty());
        assert!(compact_live_fragments(&mut current));
        assert_eq!(current.fragment_sources.len(), 1);
        let key = (0, MAX_FRAGMENTS);
        assert_eq!(current.committed_times(key), (4., 7.));
        assert!(matches!(current.selected, Some(Select::Event(0, i)) if i == key.1));
        current.scene(1).validate().unwrap();
        current.undo_edit();
        assert!(!current.event_visible(key));
        current.redo_edit();
        assert_eq!(current.committed_times(key), (4., 7.));
    }

    #[test]
    fn full_redo_branch_admits_range_and_overwrite_fragment_plans() {
        let mut current = full_fragment_branch();
        current.undo_edit();
        current.selected = Some(Select::Event(0, 0));
        current.range = Some((2., 4.));
        let before = current.edit_generation;
        for extract in [false, true] {
            let (updates, fragments) = current.range_edit_plan(extract).unwrap();
            assert_eq!(updates.len(), MAX_FRAGMENTS);
            assert_eq!(fragments.len(), MAX_FRAGMENTS);
        }
        let proposed = BTreeMap::from([((1, 0), (0, (2., 4.)))]);
        let (updates, fragments) = current.overwrite_plan(&proposed).unwrap();
        assert_eq!(updates.len(), MAX_FRAGMENTS);
        assert_eq!(fragments.len(), MAX_FRAGMENTS);
        assert_eq!(current.edit_generation, before);
        assert_eq!(current.redo.len(), 1);
        assert_eq!(current.fragment_sources.len(), MAX_FRAGMENTS);

        current.apply_range_edit(true);
        assert!(current.redo.is_empty());
        assert!(compact_live_fragments(&mut current));
        assert_eq!(current.fragment_sources.len(), MAX_FRAGMENTS);
        assert_eq!(fragment_capacity_for_edit(&current), 0);
        let snapshot = Snapshot::capture(&current, "test".into(), 1);
        assert_eq!(snapshot.fragments.len(), MAX_FRAGMENTS);
        current.undo_edit();
        assert_eq!(fragment_capacity_for_edit(&current), MAX_FRAGMENTS);
    }

    #[test]
    fn redo_only_credit_also_applies_at_total_event_limit() {
        let mut timeline = fresh().timeline;
        timeline
            .lane(
                "Budget padding",
                vec![event(0., 0., "", "", Kind::Point); MAX_EVENTS - 3],
            )
            .unwrap();
        let mut current = Browser::new(timeline);
        assert_eq!(fragment_capacity_for_edit(&current), 1);
        current.selected = Some(Select::Event(0, 0));
        current.range = Some((3., 5.));
        current.split_selected();
        assert_eq!(fragment_capacity_for_edit(&current), 0);
        current.undo_edit();
        assert_eq!(fragment_capacity_for_edit(&current), 1);
        current.selected = Some(Select::Event(0, 0));
        current.range = Some((4., 5.));
        current.split_selected();
        assert!(compact_live_fragments(&mut current));
        assert_eq!(current.fragment_sources.len(), 1);
        assert_eq!(current.committed_times((0, 1)), (4., 7.));
        assert_eq!(
            current
                .timeline
                .lanes
                .iter()
                .map(|lane| lane.events.len())
                .sum::<usize>(),
            MAX_EVENTS
        );
    }

    #[test]
    fn hidden_fragments_still_reachable_from_undo_are_not_capacity_credit() {
        let mut current = full_fragment_branch();
        current.selected = Some(Select::Event(0, 0));
        current.range = Some((5., 7.));
        current.apply_range_edit(false);
        assert_eq!(current.fragment_sources.len(), MAX_FRAGMENTS);
        assert!(
            current
                .fragment_sources
                .keys()
                .all(|&key| !current.event_visible(key))
        );
        assert_eq!(current.undo.len(), 2);
        assert_eq!(fragment_capacity_for_edit(&current), 0);
        assert!(!compact_live_fragments(&mut current));
        current.selected = Some(Select::Event(0, 0));
        current.range = Some((2., 3.));
        assert!(current.split_target().is_none());
        current.undo_edit();
        assert!(
            current
                .fragment_sources
                .keys()
                .all(|&key| current.event_visible(key))
        );
    }

    #[test]
    fn live_compaction_reclaims_abandoned_fragments_over_long_sessions() {
        let mut current = fresh();
        for _ in 0..(MAX_FRAGMENTS + 8) {
            current.selected = Some(Select::Event(0, 0));
            current.range = Some((3., 5.));
            current.split_selected();
            compact_live_fragments(&mut current);
            assert_eq!(current.fragment_sources.len(), 1);
            assert!(matches!(current.selected, Some(Select::Event(0, 1))));
            assert_eq!(current.committed_times((0, 1)), (3., 7.));
            current.undo_edit();
            assert!(!compact_live_fragments(&mut current));
            assert_eq!(current.fragment_sources.len(), 1);
            assert!(!current.event_visible((0, 1)));
        }
        current.redo_edit();
        assert_eq!(current.committed_times((0, 1)), (3., 7.));
        assert!(current.event_visible((0, 1)));
    }

    #[test]
    fn live_compaction_remaps_selection_group_and_both_history_stacks() {
        let mut current = fresh();
        current.selected = Some(Select::Event(0, 0));
        current.range = Some((3., 5.));
        current.split_selected();
        current.undo_edit();
        current.selected = Some(Select::Event(0, 0));
        current.range = Some((4., 5.));
        current.split_selected();
        current.local_lanes.insert((0, 2), 1);
        current.push_undo(Undo::Track((0, 2), None));
        current.undo_edit();
        current.selected = Some(Select::Event(0, 2));
        current.group = BTreeSet::from([(0, 0), (0, 2)]);
        current.group_before.insert((0, 2), (4., 7.));
        assert!(!compact_live_fragments(&mut current));
        assert_eq!(current.fragment_sources.len(), 2);
        current.group_before.clear();
        assert!(compact_live_fragments(&mut current));
        assert_eq!(
            current.fragment_sources,
            BTreeMap::from([((0, 1), (0, 0))])
        );
        assert!(matches!(current.selected, Some(Select::Event(0, 1))));
        assert_eq!(current.group, BTreeSet::from([(0, 0), (0, 1)]));
        assert_eq!(current.committed_times((0, 1)), (4., 7.));
        current.scene(1).validate().unwrap();
        current.redo_edit();
        assert_eq!(current.committed_lane((0, 1)), 1);
        current.undo_edit();
        current.undo_edit();
        assert_eq!(current.committed_times((0, 0)), (1., 7.));
        assert!(!current.event_visible((0, 1)));
        assert!(!compact_live_fragments(&mut current));
        current.redo_edit();
        current.redo_edit();
        assert_eq!(current.committed_times((0, 1)), (4., 7.));
        assert_eq!(current.committed_lane((0, 1)), 1);
        let snapshot = Snapshot::capture(&current, "test".into(), 1);
        let mut restored = fresh();
        snapshot.restore(&mut restored).unwrap();
        assert_eq!(restored.committed_lane((0, 1)), 1);
        restored.undo_edit();
        assert_eq!(restored.committed_lane((0, 1)), 0);
    }

    #[test]
    fn bounds_cue_history_in_each_pop_order() {
        let base = fresh();
        let lane = base.timeline.lanes.len();
        let cue = || event(2., 2., "Cue", "Local cue 2.000000s", Kind::Point);
        let snapshot_at_limit = || {
            let mut snapshot = Snapshot::capture(&base, "test".into(), 1);
            snapshot.cues = Some(vec![1.; MAX_SCRATCH_CUES]);
            snapshot
        };

        let mut overflow = snapshot_at_limit();
        overflow
            .undo
            .push(Undo::CueEvent(lane, MAX_SCRATCH_CUES, Some(cue())));
        assert!(overflow.restore(&mut fresh()).is_err());

        // Undo's removal must not create capacity for the separate redo stack.
        let mut overflow = snapshot_at_limit();
        overflow
            .undo
            .push(Undo::CueEvent(lane, MAX_SCRATCH_CUES - 1, None));
        overflow
            .redo
            .push(Undo::CueEvent(lane, MAX_SCRATCH_CUES, Some(cue())));
        assert!(overflow.restore(&mut fresh()).is_err());

        // Within a group, removal before append is valid even at capacity.
        let mut valid = snapshot_at_limit();
        valid.undo.push(Undo::Group(vec![
            Undo::CueEvent(lane, MAX_SCRATCH_CUES - 1, Some(cue())),
            Undo::CueEvent(lane, MAX_SCRATCH_CUES - 1, None),
        ]));
        let mut restored = fresh();
        valid.restore(&mut restored).unwrap();
        restored.undo_edit();
        assert_eq!(
            restored.timeline.lanes[lane].events.len(),
            MAX_SCRATCH_CUES
        );
        assert_eq!(
            restored.timeline.lanes[lane].events.last().unwrap().start,
            2.
        );
        restored.redo_edit();
        assert_eq!(
            restored.timeline.lanes[lane].events.last().unwrap().start,
            1.
        );
    }

    #[test]
    fn rejects_override_history_on_mutable_cue_indices() {
        let base = fresh();
        let lane = base.timeline.lanes.len();
        for change in [
            Undo::Item((lane, 0), Some((2., 2.)), None),
            Undo::Track((lane, 0), None),
        ] {
            let mut snapshot = Snapshot::capture(&base, "test".into(), 1);
            snapshot.cues = Some(vec![1.]);
            snapshot.undo.push(change);
            assert!(snapshot.restore(&mut fresh()).is_err());
        }
    }

    #[test]
    fn recovers_v1_cue_lane_history_and_upgrades_to_v2_on_save() {
        let root = std::env::temp_dir().join(format!(
            "wyndlet-v1-cue-upgrade-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let mut current = fresh();
        let source = fingerprint("test", &current.timeline).unwrap();
        current.cursor = 2.;
        current.transport.seek(2.);
        current.activate(9);
        let lane = current.cues.unwrap();
        let mut legacy = Snapshot::capture(&current, source, 1);
        legacy.schema = SCHEMA_V1.into();
        legacy.undo = vec![Undo::CueLane(lane, Vec::new())];
        let payload = serde_json::to_string(&legacy).unwrap();
        let envelope = Envelope {
            checksum: blake3::hash(payload.as_bytes()).to_hex().to_string(),
            payload,
        };
        fs::write(root.join(SLOTS[1]), serde_json::to_vec(&envelope).unwrap()).unwrap();

        let mut reopened = fresh();
        let mut recovered = Session::open(&root, "test", &mut reopened).unwrap();
        let lane = reopened.cues.unwrap();
        assert_eq!(reopened.timeline.lanes[lane].events.len(), 1);
        assert!(matches!(reopened.undo.first(),Some(Undo::CueLane(_,events)) if events.is_empty()));
        reopened.undo_edit();
        assert!(reopened.timeline.lanes[lane].events.is_empty());
        recovered.save(&reopened).unwrap();
        assert_eq!(recovered.sequence, 2);
        drop(recovered);

        let upgraded = decode(&root.join(SLOTS[0])).unwrap();
        assert_eq!(upgraded.schema, SCHEMA_V2);
        let mut final_browser = fresh();
        let final_session = Session::open(&root, "test", &mut final_browser).unwrap();
        assert!(
            final_browser.timeline.lanes[final_browser.cues.unwrap()]
                .events
                .is_empty()
        );
        assert_eq!(final_browser.redo.len(), 1);
        final_browser.redo_edit();
        assert_eq!(
            final_browser.timeline.lanes[final_browser.cues.unwrap()]
                .events
                .len(),
            1
        );
        drop(final_session);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn accepts_legacy_v1_snapshots_without_history_fields() {
        let value = serde_json::json!({
            "schema":SCHEMA_V1,"source":"test","sequence":1,
            "fragments":[],"times":[],"values":[],"lanes":[],"cues":null
        });
        let snapshot: Snapshot = serde_json::from_value(value).unwrap();
        assert!(snapshot.undo.is_empty() && snapshot.redo.is_empty());
    }
}
