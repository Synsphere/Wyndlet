//! Shared spatial TimelineSequence projection with local scratch cues. Input is an explicitly
//! selected local evidence document, never an executable project or media URL.
mod timeline_session;
use serde_json::Value as J;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use wyndlet_native_apps::timeline_transport::{Pcm, Transport};
use wyndlet_surface::{
    spatial_controls::{Axis, ScrollBar3D, ScrollView3D, SplitPane3D},
    spatial_pointer::{Kind as PointerKind, PointerType, Target},
    spatial_pointer_wire::{
        self as pointer, DeltaMode, NavigationKey, PointerFrame, Request, RootInput, ScrollRegion,
    },
    spatial_ui::{self as wire, Command, Node, Preview, Scene},
};

const SCRUB: u32 = pointer::DRAG_CONTROL_BASE + 16;
const MOVE_ITEM: u32 = pointer::DRAG_CONTROL_BASE + 20;
const TRIM_START: u32 = pointer::DRAG_CONTROL_BASE + 21;
const TRIM_END: u32 = pointer::DRAG_CONTROL_BASE + 22;
const REDO: u32 = 16;
fn item_control(id: u32) -> bool {
    matches!(id, MOVE_ITEM | TRIM_START | TRIM_END)
}
const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_EVENTS: usize = 100_000;
const MAX_LANES: usize = 512;
const MAX_TIME: f64 = 604_800.;
const BINS: usize = 8;
const TRACK_SCROLL: u32 = pointer::DRAG_CONTROL_BASE + 17;
const HEADER_SPLIT: u32 = pointer::DRAG_CONTROL_BASE + 18;
const TRACK_HEIGHT: u32 = pointer::DRAG_CONTROL_BASE + 19;
const TRACK_TOP: u16 = 160;
const TRACK_BOTTOM: u16 = 446;
const TRACK_VIEW: u16 = TRACK_BOTTOM - TRACK_TOP;
const TRACK_GAP: u16 = 22;
const TIMELINE_RIGHT: u16 = 980;
const BAR_RECT: [u16; 4] = [984, TRACK_TOP, 12, TRACK_VIEW];
fn layout_control(id: u32) -> bool {
    matches!(id, TRACK_SCROLL | HEADER_SPLIT | TRACK_HEIGHT)
}
const DARK: [u8; 3] = [32, 49, 67];
const CONTROL: [u8; 3] = [49, 82, 109];
const GOLD: [u8; 3] = [204, 153, 63];
const LOOP_TOGGLE: u32 = 13;
const SNAP_TOGGLE: u32 = 14;
const RANGE_CLEAR: u32 = 15;
// The existing transport is polled, not an audio callback. Do not promise
// frame-sized audition loops until the audio transport supports them.
const MIN_LOOP_SECONDS: f64 = 0.1;
const SNAP_RADIUS: f64 = 8.;
const COLORS: [[u8; 3]; 5] = [
    [53, 124, 154],
    [74, 144, 112],
    [151, 94, 164],
    [174, 109, 65],
    [103, 120, 182],
];

fn bad(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn arr<'a>(j: &'a J, name: &str) -> io::Result<&'a [J]> {
    j.as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| bad(format!("Missing array: {name}")))
}
fn num(j: &J, name: &str) -> io::Result<f64> {
    j.as_f64()
        .filter(|v| v.is_finite())
        .ok_or_else(|| bad(format!("Invalid number: {name}")))
}
fn integer(j: &J, name: &str, max: u64) -> io::Result<u64> {
    j.as_u64()
        .filter(|n| *n <= max)
        .ok_or_else(|| bad(format!("Invalid integer: {name}")))
}
fn text<'a>(j: &'a J, name: &str) -> io::Result<&'a str> {
    j.as_str()
        .filter(|v| v.len() <= 4096)
        .ok_or_else(|| bad(format!("Invalid text: {name}")))
}
fn name(j: &J, fallback: &str) -> String {
    j.as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .chars()
        .take(256)
        .collect()
}
fn label(s: &str) -> String {
    s.chars()
        .take(wire::MAX_LABEL)
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c
            } else {
                '?'
            }
        })
        .collect()
}
fn hash(j: &J) -> bool {
    j.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
fn load(path: &Path) -> io::Result<J> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(bad("Timeline must be a bounded regular JSON file"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(bad("Reparse point refused"));
        }
    }
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > MAX_BYTES {
        return Err(bad("Timeline size limit"));
    }
    serde_json::from_slice(&data).map_err(|e| bad(format!("Invalid timeline JSON: {e}")))
}
fn artifact(root: &Path, relative: &str) -> io::Result<Option<J>> {
    // The only relatives are fixed adapter constants. Never follow paths in JSON.
    let mut path = root.to_path_buf();
    for component in relative.split('/') {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(bad("Linked timeline artifact refused"));
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if meta.file_attributes() & 0x400 != 0 {
                        return Err(bad("Reparse artifact refused"));
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    if !path.canonicalize()?.starts_with(root) {
        return Err(bad("Timeline artifact escaped root"));
    }
    load(&path).map(Some)
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
enum Kind {
    Block,
    Point,
    Note(u8),
    Value(f64),
    Wave(f64),
    Gain(f64),
    Balance(f64),
    Zoom(f64),
}
impl Kind {
    // Value is an observed/derived display value (e.g. BPM), not a parameter.
    fn editable_value(self) -> bool {
        matches!(
            self,
            Self::Note(_) | Self::Gain(_) | Self::Balance(_) | Self::Zoom(_)
        )
    }
    fn fraction(self) -> Option<f64> {
        Some(
            match self {
                Self::Value(v) => v,
                Self::Gain(db) => (db + 96.) / 108.,
                Self::Balance(v) => (v + 1.) / 2.,
                Self::Zoom(z) => (z.log2() + 8.) / 32.,
                _ => return None,
            }
            .clamp(0., 1.),
        )
    }
    fn value_label(self) -> Option<String> {
        Some(match self {
            Self::Note(p) => format!("MIDI {p}"),
            Self::Gain(db) => format!("{db:.2} dB"),
            Self::Balance(v) => format!("Balance {v:.3}"),
            Self::Zoom(z) => format!("Zoom {z:.5}x"),
            _ => return None,
        })
    }
    // Same vertical scale as the solid projection, expressed in the original
    // 132-unit track. Invert the y axis. Never modify derived observations.
    fn vertical(self, delta: f32, height: u16) -> Self {
        if !delta.is_finite() || delta.abs() < 0.5 || height == 0 {
            return self;
        }
        let d = -f64::from(delta) * 132. / f64::from(height);
        match self {
            Self::Note(p) => {
                Self::Note((f64::from(p) + d * 127. / 100.).round().clamp(0., 127.) as u8)
            }
            Self::Gain(db) => Self::Gain((db + d * 108. / 115.).clamp(-96., 12.)),
            Self::Balance(v) => Self::Balance((v + d * 2. / 115.).clamp(-1., 1.)),
            // Use a logarithmic axis. Preserve imported zooms outside the
            // editable display interval instead of silently clamping them.
            Self::Zoom(z) if (-8. ..=24.).contains(&z.log2()) => {
                Self::Zoom((z.log2() + d * 32. / 115.).clamp(-8., 24.).exp2())
            }
            _ => self,
        }
    }
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    start: f64,
    end: f64,
    title: String,
    detail: String,
    kind: Kind,
    transferable: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
enum TrackRole {
    Fixed,
    Midi,
    Audio,
    Video,
}
#[derive(Clone, Debug, serde::Serialize)]
struct Lane {
    title: String,
    events: Vec<Event>,
    role: TrackRole,
}
#[derive(Clone, Debug, serde::Serialize)]
struct Timeline {
    title: String,
    clock: String,
    duration: f64,
    lanes: Vec<Lane>,
    edit_step: f64,
}
impl Timeline {
    fn new(title: String, clock: String, duration: f64) -> io::Result<Self> {
        if !duration.is_finite() || duration <= 0. || duration > MAX_TIME {
            return Err(bad("Invalid or unsupported timeline duration"));
        }
        Ok(Self {
            title,
            clock,
            duration,
            lanes: vec![],
            edit_step: 0.001,
        })
    }
    fn lane(&mut self, title: impl Into<String>, mut events: Vec<Event>) -> io::Result<()> {
        if self.lanes.len() >= MAX_LANES
            || events.len() + self.lanes.iter().map(|l| l.events.len()).sum::<usize>() > MAX_EVENTS
        {
            return Err(bad("Timeline event/lane budget exceeded"));
        }
        for e in &events {
            if !e.start.is_finite()
                || !e.end.is_finite()
                || e.start < 0.
                || e.end < e.start
                || e.end > self.duration + 1e-7
            {
                return Err(bad("Event outside its declared clock"));
            }
        }
        events.sort_by(|a, b| a.start.total_cmp(&b.start));
        self.lanes.push(Lane {
            title: title.into(),
            events,
            role: TrackRole::Fixed,
        });
        Ok(())
    }
    fn typed_lane(
        &mut self,
        title: impl Into<String>,
        events: Vec<Event>,
        role: TrackRole,
    ) -> io::Result<()> {
        self.lane(title, events)?;
        self.lanes.last_mut().expect("added lane").role = role;
        Ok(())
    }
}
fn event(
    start: f64,
    end: f64,
    title: impl Into<String>,
    detail: impl Into<String>,
    kind: Kind,
) -> Event {
    Event {
        start,
        end,
        title: title.into(),
        detail: detail.into(),
        kind,
        transferable: true,
    }
}
fn timed(j: &J, title: &str, kind: Kind) -> io::Result<Event> {
    let start = num(&j["start"], "start")?;
    let end = if j.get("end").is_some() {
        num(&j["end"], "end")?
    } else {
        start
    };
    Ok(event(
        start,
        end,
        name(&j["label"], title),
        format!("{start:.6} - {end:.6} s"),
        kind,
    ))
}

fn stem_map(j: &J) -> io::Result<Timeline> {
    if j["schema"] != "stemlab.beat-timeline.v1"
        || j["pips_per_beat"] != 64
        || !hash(&j["source_audio"]["sha256"])
        || !hash(&j["consensus_sha256"])
    {
        return Err(bad("Expected source-bound StemLab beat map"));
    }
    let rate = integer(&j["source_audio"]["sample_rate"], "sample rate", 768000)?;
    let frames = integer(
        &j["source_audio"]["num_frames"],
        "source frames",
        10_000_000_000_000,
    )?;
    if rate == 0 || frames < 2 {
        return Err(bad("Empty master clock"));
    }
    let origin = integer(&j["origin_beat"], "Beat 1", 1_000_000_000)?;
    let review = text(&j["review_status"], "review status")?;
    let mut t = Timeline::new(
        "StemLab corrected beat timeline".into(),
        format!("{rate} Hz / {review}"),
        frames as f64 / rate as f64,
    )?;
    t.edit_step = 1. / rate as f64;
    let rows = arr(&j["beats"], "beats")?;
    if !(2..=25000).contains(&rows.len()) {
        return Err(bad("Invalid beat count"));
    }
    let mut beats = vec![];
    let mut bpm = vec![];
    let mut previous: Option<(u64, u64)> = None;
    let mut has_origin = false;
    for row in rows {
        let frame = integer(&row["frame"], "beat frame", frames - 1)?;
        let beat = integer(&row["beat"], "beat index", 1_000_000_000)?;
        if let Some((pf, pb)) = previous {
            if frame <= pf || beat <= pb {
                return Err(bad("Beat anchors must increase"));
            }
            let tempo = (beat - pb) as f64 * 60. * rate as f64 / (frame - pf) as f64;
            bpm.push(event(
                pf as f64 / rate as f64,
                frame as f64 / rate as f64,
                format!("{tempo:.2} BPM"),
                format!("samples {pf}..{frame}"),
                Kind::Value((tempo / 240.).clamp(0., 1.)),
            ));
        }
        let seconds = frame as f64 / rate as f64;
        let title = if beat == origin {
            has_origin = true;
            "BEAT 1".into()
        } else {
            format!("Beat {beat}")
        };
        let pip = (beat as i64 - origin as i64) * 64;
        beats.push(event(
            seconds,
            seconds,
            title,
            format!("sample {frame} / pip {pip}"),
            Kind::Point,
        ));
        previous = Some((frame, beat));
    }
    if !has_origin {
        return Err(bad("Beat 1 not present"));
    }
    t.lane("Corrected beats", beats)?;
    t.lane("Local BPM", bpm)?;
    Ok(t)
}
fn stem_export(root: &Path) -> io::Result<Timeline> {
    let root = root.canonicalize()?;
    let j = artifact(&root, "data/timeline.json")?
        .ok_or_else(|| bad("Expected StemLab export data/timeline.json"))?;
    if !hash(&j["hash"]) {
        return Err(bad("Missing saved master identity"));
    }
    let mut t = Timeline::new(
        name(&j["canonical"]["title"], "StemLab saved analysis"),
        "Source seconds / saved evidence".into(),
        num(&j["duration_seconds"], "duration")?,
    )?;
    // StemLab's static export uses SHA256('__source__')[:24] for the master envelope.
    if let Some(w) = artifact(&root, "waveforms/a25432e2fa3d9592565f4995.json")? {
        let lo = arr(&w["min"], "waveform min")?;
        let hi = arr(&w["max"], "waveform max")?;
        let frames = integer(&w["frames"], "frames", 10_000_000_000_000)?;
        let rate = integer(&w["sample_rate"], "sample rate", 768000)?;
        if lo.is_empty()
            || lo.len() != hi.len()
            || lo.len() > 20000
            || rate == 0
            || frames == 0
            || (frames as f64 / rate as f64 - t.duration).abs() > 1e-6
        {
            return Err(bad("Waveform clock mismatch"));
        }
        // Upstream computes buckets with ceil(frames / requested_points), then
        // emits only bucket count; the final bucket may be shorter. Its exact
        // original bucket width is not exported. Use its stated duration as a
        // presentation-only envelope, not as sample-exact timing evidence.
        let mut wave = vec![];
        for (i, (a, b)) in lo.iter().zip(hi).enumerate() {
            let low = num(a, "min")?;
            let high = num(b, "max")?;
            if low > high {
                return Err(bad("Reversed envelope"));
            }
            let start = t.duration * i as f64 / lo.len() as f64;
            let end = t.duration * (i + 1) as f64 / lo.len() as f64;
            wave.push(event(
                start,
                end,
                "Envelope",
                format!("min {low:.3} / max {high:.3}"),
                Kind::Wave(low.abs().max(high.abs()).min(1.)),
            ));
        }
        t.lane("Master envelope (display)", wave)?;
    }
    for (file, title) in [
        ("data/beats/consensus.json", "Consensus"),
        ("data/beats/beatnet.json", "BeatNet"),
        ("data/beats/beat_this.json", "BeatThis"),
        ("data/beats/beat_transformer.json", "BeatTransformer"),
    ] {
        if let Some(d) = artifact(&root, file)? {
            let mut events = vec![];
            for (i, b) in arr(&d["beats"], "detector beats")?.iter().enumerate() {
                let s = num(b, "beat seconds")?;
                events.push(event(
                    s,
                    s,
                    format!("Beat {}", i + 1),
                    format!("observed {s:.6} s"),
                    Kind::Point,
                ));
            }
            t.lane(title, events)?;
            if let Some(rows) = d.get("downbeats") {
                let mut events = vec![];
                for b in arr(rows, "downbeats")? {
                    let s = num(b, "downbeat")?;
                    events.push(event(s, s, "Downbeat", format!("{s:.6} s"), Kind::Point));
                }
                t.lane(format!("{title} downbeats"), events)?;
            }
        }
    }
    if let Some(l) = artifact(&root, "data/lyric-audition.json")? {
        if l["source_sha256"] != j["hash"] {
            return Err(bad("Lyrics source identity mismatch"));
        }
        let mut lines = vec![];
        for row in arr(&l["items"], "lyric lines")? {
            lines.push(timed(row, "Line", Kind::Block)?);
        }
        t.lane("Lyric lines", lines)?;
        if let Some(words) = l.get("words") {
            let mut events = vec![];
            for row in arr(words, "words")? {
                events.push(timed(row, "Word", Kind::Block)?);
            }
            t.lane("Lyric words", events)?;
        }
    }
    if t.lanes.is_empty() {
        return Err(bad("No supported saved timeline evidence"));
    }
    Ok(t)
}

fn frame_manifest(j: &J) -> io::Result<Timeline> {
    if j["schema"] != "framerudiments.timeline-interchange.v1" {
        return Err(bad("Expected FrameRudiments interchange v1"));
    }
    let fps = arr(&j["fps"], "fps rational")?;
    if fps.len() != 2 {
        return Err(bad("Expected rational fps"));
    }
    let n = integer(&fps[0], "fps numerator", 1_000_000)?;
    let d = integer(&fps[1], "fps denominator", 1_000_000)?;
    if n == 0 || d == 0 || n as f64 / d as f64 > 120. {
        return Err(bad("Unsupported output rate"));
    }
    let seconds = |f: u64| f as f64 * d as f64 / n as f64;
    let tracks = arr(&j["tracks"], "tracks")?;
    if tracks.is_empty() || tracks.len() > 32 {
        return Err(bad("Invalid track count"));
    }
    let mut lanes = vec![];
    let mut total = 0u64;
    for track in tracks {
        let id = text(&track["id"], "track id")?;
        let kind = text(&track["kind"], "track kind")?;
        if !matches!(kind, "audio" | "video") {
            return Err(bad("Unsupported track kind"));
        }
        let items = arr(&track["items"], "items")?;
        if items.len() > 16384 {
            return Err(bad("Too many track items"));
        }
        let mut at = 0u64;
        let mut events = vec![];
        let mut transitions = vec![];
        for (i, row) in items.iter().enumerate() {
            match text(&row["type"], "item type")? {
                "clip" | "gap" => {
                    let len = integer(&row["duration_frames"], "duration frames", 5_184_000)?;
                    if len == 0 {
                        return Err(bad("Zero-length item"));
                    }
                    let end = at.checked_add(len).ok_or_else(|| bad("Frame overflow"))?;
                    let gap = row["type"] == "gap";
                    let title = if gap {
                        "GAP (no media)".into()
                    } else {
                        name(&row["name"], "Clip")
                    };
                    // Display the edit range; never open a clip URI or execute effects.
                    let mut e = event(
                        seconds(at),
                        seconds(end),
                        title,
                        format!("output frames {at}..{end}"),
                        Kind::Block,
                    );
                    e.transferable = !gap;
                    events.push(e);
                    at = end;
                }
                "transition" => {
                    if i == 0
                        || i + 1 >= items.len()
                        || items[i - 1]["type"] != "clip"
                        || items[i + 1]["type"] != "clip"
                    {
                        return Err(bad("Transition must be between clips"));
                    }
                    let a = integer(&row["in_frames"], "transition in", 5_184_000)?;
                    let b = integer(&row["out_frames"], "transition out", 5_184_000)?;
                    let prev =
                        integer(&items[i - 1]["duration_frames"], "previous clip", 5_184_000)?;
                    let next = integer(&items[i + 1]["duration_frames"], "next clip", 5_184_000)?;
                    if a > prev || b > next || a + b == 0 {
                        return Err(bad("Invalid transition overlap"));
                    }
                    transitions.push(event(
                        seconds(at - a),
                        seconds(at + b),
                        name(&row["style"], "Transition"),
                        format!("cut {at} / {a}+{b} frames"),
                        Kind::Block,
                    ));
                }
                _ => return Err(bad("Unsupported interchange item")),
            }
        }
        let role = if kind == "audio" {
            TrackRole::Audio
        } else {
            TrackRole::Video
        };
        total = total.max(at);
        lanes.push((format!("{id} {kind}"), events, role));
        if !transitions.is_empty() {
            lanes.push((format!("{id} transitions"), transitions, TrackRole::Fixed));
        }
    }
    if seconds(total) > 43_200. {
        return Err(bad("Interchange duration exceeds 12 hours"));
    }
    let mut t = Timeline::new(
        name(&j["name"], "FrameRudiments timeline"),
        format!("Output {n}/{d} fps"),
        seconds(total),
    )?;
    t.edit_step = d as f64 / n as f64;
    for (title, events, role) in lanes {
        t.typed_lane(title, events, role)?;
    }
    let mut markers = vec![];
    if let Some(rows) = j.get("markers") {
        for row in arr(rows, "markers")? {
            let f = integer(&row["frame"], "marker frame", total)?;
            let len = integer(&row["duration_frames"], "marker duration", total - f)?;
            markers.push(event(
                seconds(f),
                seconds(f + len),
                name(&row["name"], "Marker"),
                format!("output frame {f}"),
                if len == 0 { Kind::Point } else { Kind::Block },
            ));
        }
    }
    if !markers.is_empty() {
        t.lane("Markers / cues", markers)?;
    }
    Ok(t)
}
fn frame_camera(j: &J) -> io::Result<Timeline> {
    let keys = &j["field_camera_timeline"];
    if keys["clock"] != "output_seconds" {
        return Err(bad("Expected output-seconds field camera report"));
    }
    let fps = num(&j["fps"], "fps")?;
    let frames = integer(&j["frame_count"], "frame count", 5_184_000)?;
    if fps <= 0. || fps > 120. {
        return Err(bad("Invalid frame rate"));
    }
    let mut t = Timeline::new(
        "FrameRudiments field camera".into(),
        format!("Output seconds / {fps} fps"),
        frames as f64 / fps,
    )?;
    t.edit_step = 1. / fps;
    let mut zoom = vec![];
    let mut center = vec![];
    for row in arr(&keys["keyframes"], "camera keyframes")? {
        let at = num(&row["at"], "at")?;
        let z = num(&row["zoom"], "zoom")?;
        let c = arr(&row["center"], "center")?;
        if c.len() != 2 || z <= 0. {
            return Err(bad("Invalid camera key"));
        }
        let x = num(&c[0], "center x")?;
        let y = num(&c[1], "center y")?;
        zoom.push(event(
            at,
            at,
            format!("{z:.2}x"),
            format!("{at:.6}s / zoom {z:.5}"),
            Kind::Zoom(z),
        ));
        center.push(event(
            at,
            at,
            format!("X {x:.2} Y {y:.2}"),
            format!("{at:.6}s / center {x:.5},{y:.5}"),
            Kind::Point,
        ));
    }
    t.lane("Camera zoom keys", zoom)?;
    t.lane("Camera centre keys", center)?;
    Ok(t)
}
fn tune(j: &J) -> io::Result<Timeline> {
    if j["schema_version"] != 1 {
        return Err(bad("Expected TuneMoves timeline snapshot 1"));
    }
    let _ = text(&j["project_id"], "project ID")?;
    let revision = integer(&j["revision"], "revision", 9_007_199_254_740_991)?;
    let duration = num(&j["duration_seconds"], "duration")?;
    if duration < 0. {
        return Err(bad("Negative project duration"));
    }
    let mut t = Timeline::new(
        name(&j["title"], "TuneMoves"),
        format!("Project seconds / revision {revision}"),
        duration.max(1.),
    )?;
    let mut ids = BTreeSet::new();
    for lane in arr(&j["lanes"], "lanes")? {
        let id = text(&lane["id"], "lane ID")?;
        if id.is_empty()
            || !ids.insert(id)
            || lane["kind"] != "midi"
            || lane["content"]["type"] != "notes"
        {
            return Err(bad("Invalid or duplicate TuneMoves lane"));
        }
        let title = name(&lane["title"], "MIDI");
        let mut notes = vec![];
        for row in arr(&lane["content"]["items"], "notes")? {
            let pitch = integer(&row["value"], "pitch", 127)? as u8;
            let mut e = timed(row, &format!("Note {pitch}"), Kind::Note(pitch))?;
            if let (Some(a), Some(b)) = (row.get("start_tick"), row.get("end_tick")) {
                let a = integer(a, "start tick", 9_007_199_254_740_991)?;
                let b = integer(b, "end tick", 9_007_199_254_740_991)?;
                if b < a {
                    return Err(bad("Reversed ticks"));
                }
                e.detail = format!("MIDI {pitch} / ticks {a}..{b}");
            }
            notes.push(e);
        }
        if !notes.is_empty() || lane.get("audio_clips").is_none() {
            t.typed_lane(title.clone(), notes, TrackRole::Midi)?;
        }
        if let Some(rows) = lane.get("audio_clips") {
            let mut clips = vec![];
            for row in arr(rows, "audio clips")? {
                clips.push(timed(row, "Audio clip", Kind::Block)?);
            }
            t.typed_lane(format!("{title} audio"), clips, TrackRole::Audio)?;
        }
    }
    let mut grid = vec![];
    for row in arr(&j["grid"], "grid")? {
        let s = num(&row["time"], "grid time")?;
        grid.push(event(
            s,
            s,
            name(&row["label"], "Quarter"),
            format!("{s:.6} s"),
            Kind::Point,
        ));
    }
    t.lane("Quarter-note grid", grid)?;
    if let Some(rows) = j.get("sections") {
        let mut sections = vec![];
        for row in arr(rows, "sections")? {
            sections.push(timed(row, &name(&row["name"], "Section"), Kind::Block)?);
        }
        t.lane("Sections", sections)?;
    }
    if let Some(a) = j.get("automation") {
        if let Some(omitted) = a.get("omitted") {
            let count = integer(omitted, "omitted automation", 1_000_000)?;
            if count > 0 {
                t.clock
                    .push_str(&format!(" / {count} curves omitted upstream"));
            }
        }
        let rate = integer(&j["sample_rate"], "sample rate", 384000)?;
        if rate < 8000 {
            return Err(bad("Invalid automation clock"));
        }
        for curve in arr(&a["curves"], "curves")? {
            let parameter = text(&curve["parameter"], "parameter")?;
            let mut events = vec![];
            for p in arr(&curve["points"], "points")? {
                let sample = integer(&p["sample"], "automation sample", 232_243_200_000)?;
                let v = num(&p["value"], "automation value")?;
                let kind = match parameter {
                    "gain" if (-96.0..=12.0).contains(&v) => Kind::Gain(v),
                    "balance" if (-1.0..=1.0).contains(&v) => Kind::Balance(v),
                    _ => return Err(bad("Unknown/out-of-range automation")),
                };
                let s = sample as f64 / rate as f64;
                events.push(event(
                    s,
                    s,
                    format!("{v:.2}"),
                    format!("sample {sample} / {parameter} {v:.3}"),
                    kind,
                ));
            }
            t.lane(
                format!(
                    "{} {}{}",
                    name(&curve["title"], "Automation"),
                    parameter,
                    if curve["disabled"].as_bool() == Some(true) {
                        " (disabled)"
                    } else {
                        ""
                    }
                ),
                events,
            )?;
        }
    }
    Ok(t)
}

#[derive(Clone, Debug)]
enum Select {
    Seek(f64),
    Event(usize, usize),
    Bin(usize, f64, f64, usize),
}
#[derive(Clone, Debug)]
struct Scrub {
    pointer: u32,
    before: f64,
    resume: bool,
    selection: Option<Select>,
    range_anchor: Option<f64>,
    previous_range: Option<(f64, f64)>,
    previous_loop: bool,
}
#[derive(Clone, Copy, Debug)]
enum LayoutAnchor {
    Scroll(ScrollBar3D, f32),
    Header(SplitPane3D, f32),
    Height,
}
#[derive(Clone, Copy, Debug)]
struct LayoutDrag {
    target: u32,
    anchor: LayoutAnchor,
    before: (f64, u16, u16),
}
type ItemKey = (usize, usize);
type TimeRange = (f64, f64);
// Source timestamps, parameter values and provenance remain immutable.
// Store timing, value and destination overrides in atomic history records.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
// CueLane remains readable for v1 sessions; new edits use compact per-event deltas.
enum Undo {
    CueLane(usize, Vec<Event>),
    CueEvent(usize, usize, Option<Event>),
    Item(ItemKey, Option<TimeRange>, Option<Kind>),
    Track(ItemKey, Option<usize>),
    Group(Vec<Undo>),
}
impl Undo {
    // Group records are stored in edit order and applied in reverse. For an
    // immutable item key, the earliest saved override is the only one that
    // survives replay. Track and item overrides are independent; cue indices
    // are mutable, so every cue operation must remain in its original order.
    fn coalesced(self) -> Self {
        fn collect(
            change: Undo,
            items: &mut BTreeSet<ItemKey>,
            tracks: &mut BTreeSet<ItemKey>,
            out: &mut Vec<Undo>,
        ) {
            match change {
                Undo::Group(children) => {
                    for child in children {
                        collect(child, items, tracks, out);
                    }
                }
                Undo::Item(key, ..) if !items.insert(key) => {}
                Undo::Track(key, ..) if !tracks.insert(key) => {}
                other => out.push(other),
            }
        }
        match self {
            Self::Group(children) => {
                let mut items = BTreeSet::new();
                let mut tracks = BTreeSet::new();
                let mut out = Vec::with_capacity(children.len());
                for child in children {
                    collect(child, &mut items, &mut tracks, &mut out);
                }
                Self::Group(out)
            }
            other => other,
        }
    }
}
const GROUP_TOGGLE: u32 = 17;
const OVERLAP_TOGGLE: u32 = 18;
const SPLIT_RANGE: u32 = 19;
const LIFT_RANGE: u32 = 24;
const EXTRACT_RANGE: u32 = 25;
const MAX_FRAGMENTS: usize = 256;
const MAX_GROUP_ITEMS: usize = 256;
#[derive(Clone, Copy, Debug)]
struct ItemDrag {
    target: u32,
    key: ItemKey,
    before: TimeRange,
    preview: TimeRange,
    press: f32,
    resume: bool,
    before_kind: Kind,
    preview_kind: Kind,
    press_y: f32,
    before_lane: usize,
    preview_lane: usize,
    cross_track: bool,
    valid_destination: bool,
}
struct Browser {
    timeline: Timeline,
    first: f64,
    span: f64,
    cursor: f64,
    page: usize,
    selected: Option<Select>,
    actions: BTreeMap<u32, Select>,
    transport: Transport,
    cues: Option<usize>,
    undo: Vec<Undo>,
    scrub: Option<Scrub>,
    track_offset: f64,
    header_width: u16,
    track_height: u16,
    layout_drag: Option<LayoutDrag>,
    local_times: BTreeMap<ItemKey, TimeRange>,
    local_values: BTreeMap<ItemKey, Kind>,
    item_drag: Option<ItemDrag>,
    redo: Vec<Undo>,
    local_lanes: BTreeMap<ItemKey, usize>,
    // Append-only fragment keys retain their immutable root source identity.
    fragment_sources: BTreeMap<ItemKey, ItemKey>,
    group_lanes: BTreeMap<ItemKey, usize>,
    reject_overlap: bool,
    ripple: bool,
    overwrite: bool,
    ripple_preview: BTreeMap<ItemKey, TimeRange>,
    fragment_preview: Vec<(ItemKey, TimeRange)>,
    group: BTreeSet<ItemKey>,
    group_before: BTreeMap<ItemKey, TimeRange>,
    group_delta: f64,
    group_overflow: bool,
    range: Option<(f64, f64)>,
    loop_enabled: bool,
    snap_enabled: bool,
    snap_points: Vec<f64>,
    session: Option<timeline_session::Session>,
    edit_generation: u64,
}
fn solid(
    id: u32,
    rect: [u16; 4],
    title: &str,
    colour: [u8; 3],
    actionable: bool,
    depth: u16,
    elevation: u16,
) -> Node {
    Node {
        id,
        parent: 0,
        rect,
        actionable,
        depth,
        elevation,
        yaw: 0,
        colour,
        label: label(title),
        preview: None,
    }
}
// The ruler uses the same bounded preview texture as other native controls.
// Its visible playhead does not own a separate collider or block dragging.
fn ruler_preview(fraction: Option<f64>, range: Option<(f64, f64)>, looping: bool) -> Preview {
    const WIDTH: usize = 256;
    const HEIGHT: usize = 6;
    let marker = fraction.map(|f| (f.clamp(0., 1.) * (WIDTH - 1) as f64).round() as usize);
    let mut rgba = Vec::with_capacity(WIDTH * HEIGHT * 4);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let rgb = if marker.is_some_and(|m| m.abs_diff(x) <= 1) {
                GOLD
            } else if range.is_some_and(|(a, b)| {
                let t = x as f64 / (WIDTH - 1) as f64;
                t >= a && t <= b
            }) {
                if looping {
                    [56, 152, 113]
                } else {
                    [44, 108, 145]
                }
            } else if y >= HEIGHT / 2 && (x % 32 == 0 || x == WIDTH - 1) {
                [155, 180, 195]
            } else {
                [27, 43, 59]
            };
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    Preview {
        width: WIDTH as u16,
        height: HEIGHT as u16,
        rgba,
    }
}
impl Browser {
    fn new(timeline: Timeline) -> Self {
        let span = timeline.duration;
        // Source events are immutable. Index their exact times once, not on
        // every captured move. Envelope buckets are display-only, not cues.
        let mut snap_points = vec![0., span];
        for lane in &timeline.lanes {
            for e in &lane.events {
                if !matches!(e.kind, Kind::Wave(_)) {
                    snap_points.extend([e.start.clamp(0., span), e.end.clamp(0., span)]);
                }
            }
        }
        snap_points.sort_by(f64::total_cmp);
        snap_points.dedup();
        Self {
            timeline,
            first: 0.,
            span,
            cursor: 0.,
            page: 0,
            selected: None,
            actions: BTreeMap::new(),
            transport: Transport::new(span),
            cues: None,
            undo: vec![],
            scrub: None,
            track_offset: 0.,
            header_width: 200,
            track_height: 132,
            layout_drag: None,
            range: None,
            loop_enabled: false,
            snap_enabled: true,
            snap_points,
            local_times: BTreeMap::new(),
            local_values: BTreeMap::new(),
            item_drag: None,
            redo: vec![],
            local_lanes: BTreeMap::new(),
            fragment_sources: BTreeMap::new(),
            group_lanes: BTreeMap::new(),
            reject_overlap: false,
            ripple: false,
            overwrite: false,
            ripple_preview: BTreeMap::new(),
            fragment_preview: vec![],
            group: BTreeSet::new(),
            group_before: BTreeMap::new(),
            group_delta: 0.,
            group_overflow: false,
            session: None,
            edit_generation: 0,
        }
    }
    fn persist(&mut self) -> io::Result<()> {
        let Some(mut session) = self.session.take() else {
            return Ok(());
        };
        let result = session.save(self);
        self.session = Some(session);
        result
    }
    fn clamp(&mut self) {
        self.span = self
            .span
            .clamp(self.timeline.duration.min(0.05), self.timeline.duration);
        self.first = self
            .first
            .clamp(0., (self.timeline.duration - self.span).max(0.));
    }
    fn track_pitch(&self) -> u16 {
        self.track_height + TRACK_GAP
    }
    fn total_track_pixels(&self) -> usize {
        (self.timeline.lanes.len() * usize::from(self.track_pitch()))
            .saturating_sub(usize::from(TRACK_GAP))
    }
    fn track_view(&self) -> ScrollView3D {
        ScrollView3D::new(
            self.total_track_pixels(),
            usize::from(TRACK_VIEW),
            self.track_offset.round() as usize,
        )
    }
    fn track_stride(&self) -> f64 {
        f64::from(self.track_pitch())
            * f64::from(((TRACK_VIEW + TRACK_GAP) / self.track_pitch()).max(1))
    }
    fn scroll_tracks(&mut self, offset: f64) {
        self.track_offset = offset.clamp(0., self.track_view().max_offset() as f64);
        self.page = (self.track_offset / self.track_stride()).floor() as usize;
    }
    fn track_bar(&self) -> ScrollBar3D {
        ScrollBar3D::new(self.track_view(), Axis::Vertical, BAR_RECT[2], BAR_RECT[3])
            .with_offset(self.track_offset)
    }
    fn reveal_track(&mut self, lane: usize) {
        let start = lane as f64 * f64::from(self.track_pitch());
        let end = start + f64::from(self.track_height);
        if start < self.track_offset {
            self.scroll_tracks(start);
        } else if end > self.track_offset + f64::from(TRACK_VIEW) {
            self.scroll_tracks(end - f64::from(TRACK_VIEW));
        }
    }
    // Discard only the sub-ten-pixel fringe which cannot be a WYS2 solid.
    fn clip_track(x: u16, y: i32, w: u16, h: u16) -> Option<[u16; 4]> {
        let top = y.max(i32::from(TRACK_TOP));
        let bottom = (y + i32::from(h)).min(i32::from(TRACK_BOTTOM));
        (bottom - top >= 10 && w >= 10).then(|| [x, top as u16, w, (bottom - top) as u16])
    }
    fn visible_tracks(&self) -> Vec<(usize, i32)> {
        let pitch = f64::from(self.track_pitch());
        let first = (self.track_offset / pitch).floor() as usize;
        let mut rows = Vec::new();
        for lane in first..self.timeline.lanes.len() {
            let y = i32::from(TRACK_TOP) + (lane as f64 * pitch - self.track_offset).round() as i32;
            if y >= i32::from(TRACK_BOTTOM) {
                break;
            }
            if Self::clip_track(10, y, 10, self.track_height).is_some() {
                rows.push((lane, y));
            }
        }
        rows
    }
    fn finish_layout(&mut self, cancel: bool) {
        if let Some(drag) = self.layout_drag.take() {
            if cancel {
                let (offset, width, height) = drag.before;
                self.header_width = width;
                self.track_height = height;
                self.scroll_tracks(offset);
            }
        }
    }
    fn layout_pointer(&mut self, frame: PointerFrame) {
        let e = frame.event;
        let s = e.sample;
        let id = e.target.0;
        if !layout_control(id)
            || self.scrub.is_some()
            || s.pointer_id != 1
            || s.pointer_type != PointerType::Mouse
            || !s.is_primary
        {
            return;
        }
        let matching = self.layout_drag.is_some_and(|d| d.target == id);
        match e.kind {
            PointerKind::Down if self.layout_drag.is_none() && s.button == 0 && s.buttons == 1 => {
                let Some(g) = frame.geometry else {
                    return;
                };
                let anchor = match id {
                    TRACK_SCROLL => {
                        let bar = self.track_bar();
                        LayoutAnchor::Scroll(bar, bar.grab(g.offset[1]))
                    }
                    HEADER_SPLIT => LayoutAnchor::Header(
                        SplitPane3D::new(self.header_width, 140, 350, false),
                        g.offset[0],
                    ),
                    TRACK_HEIGHT => LayoutAnchor::Height,
                    _ => return,
                };
                self.layout_drag = Some(LayoutDrag {
                    target: id,
                    anchor,
                    before: (self.track_offset, self.header_width, self.track_height),
                });
            }
            PointerKind::Move if matching && s.buttons == 1 => {}
            PointerKind::Up if matching && s.button == 0 && s.buttons == 0 => {}
            PointerKind::Cancel | PointerKind::LostCapture if matching => {
                self.finish_layout(true);
                return;
            }
            _ => return,
        }
        if let (Some(g), Some(drag)) = (frame.geometry, self.layout_drag) {
            match drag.anchor {
                LayoutAnchor::Scroll(bar, grab) => {
                    self.scroll_tracks(bar.offset_at_fractional(g.offset[1], grab))
                }
                LayoutAnchor::Header(pane, press) => {
                    self.header_width = pane.resized(g.offset[0] - press)
                }
                LayoutAnchor::Height => {
                    // Keep the same track/fraction at the top while changing pitch.
                    let top = drag.before.0 / f64::from(drag.before.2 + TRACK_GAP);
                    self.track_height =
                        (72. + 192. * (g.offset[0] / 150.).clamp(0., 1.)).round() as u16;
                    self.scroll_tracks(top * f64::from(self.track_pitch()));
                }
            }
        }
        if e.kind == PointerKind::Up {
            self.finish_layout(false);
        }
    }
    fn push_history(stack: &mut Vec<Undo>, change: Undo) {
        if stack.len() == timeline_session::MAX_HISTORY {
            stack.remove(0);
        }
        stack.push(change.coalesced());
    }
    fn push_undo(&mut self, change: Undo) {
        self.edit_generation = self.edit_generation.wrapping_add(1);
        self.redo.clear();
        Self::push_history(&mut self.undo, change);
    }
    fn remember_cue(&mut self, lane: usize, index: usize) {
        let previous = self.timeline.lanes[lane].events.get(index).cloned();
        self.push_undo(Undo::CueEvent(lane, index, previous));
    }
    // Swapping a state with the current state produces its exact inverse.
    // Redo must not clear the rest of its stack like a fresh edit does.
    fn swap_history(&mut self, change: Undo) -> Undo {
        match change {
            Undo::CueLane(lane, old) => Undo::CueLane(
                lane,
                std::mem::replace(&mut self.timeline.lanes[lane].events, old),
            ),
            Undo::CueEvent(lane, index, old) => {
                let events = &mut self.timeline.lanes[lane].events;
                let current = match old {
                    Some(event) if index == events.len() => {
                        events.push(event);
                        None
                    }
                    Some(event) => Some(std::mem::replace(&mut events[index], event)),
                    None => Some(events.pop().expect("validated scratch-cue removal")),
                };
                Undo::CueEvent(lane, index, current)
            }
            Undo::Item(key, old, old_kind) => {
                let previous = match old {
                    Some(times) => self.local_times.insert(key, times),
                    None => self.local_times.remove(&key),
                };
                let previous_kind = match old_kind {
                    Some(kind) => self.local_values.insert(key, kind),
                    None => self.local_values.remove(&key),
                };
                Undo::Item(key, previous, previous_kind)
            }
            Undo::Track(key, old) => {
                let previous = match old {
                    Some(lane) => self.local_lanes.insert(key, lane),
                    None => self.local_lanes.remove(&key),
                };
                Undo::Track(key, previous)
            }
            Undo::Group(changes) => Undo::Group(
                changes
                    .into_iter()
                    .rev()
                    .map(|change| self.swap_history(change))
                    .collect(),
            ),
        }
    }
    fn undo_edit(&mut self) {
        let Some(change) = self.undo.pop() else {
            return;
        };
        let inverse = self.swap_history(change);
        Self::push_history(&mut self.redo, inverse);
        self.edit_generation = self.edit_generation.wrapping_add(1);
        self.selected = None;
        self.clear_group();
    }
    fn redo_edit(&mut self) {
        let Some(change) = self.redo.pop() else {
            return;
        };
        let inverse = self.swap_history(change);
        Self::push_history(&mut self.undo, inverse);
        self.edit_generation = self.edit_generation.wrapping_add(1);
        self.selected = None;
        self.clear_group();
    }
    fn selected_item(&self) -> Option<ItemKey> {
        let Some(Select::Event(l, i)) = self.selected.as_ref() else {
            return None;
        };
        let e = self.timeline.lanes.get(*l)?.events.get(*i)?;
        (!matches!(e.kind, Kind::Wave(_)) && self.event_visible((*l, *i))).then_some((*l, *i))
    }
    fn clear_group(&mut self) {
        self.group.clear();
        self.group_overflow = false;
    }
    fn group_active(&self) -> bool {
        self.group.len() > 1
            && self
                .selected_item()
                .is_some_and(|key| self.group.contains(&key))
    }
    fn toggle_group(&mut self) {
        if !self.group.is_empty() {
            self.clear_group();
            return;
        }
        self.group_overflow = false;
        let Some((a, b)) = self.range.filter(|(a, b)| b > a) else {
            return;
        };
        let mut group = BTreeSet::new();
        for (l, lane) in self.timeline.lanes.iter().enumerate() {
            for (i, e) in lane.events.iter().enumerate() {
                if matches!(e.kind, Kind::Wave(_)) {
                    continue;
                }
                let key = (l, i);
                if !self.event_visible(key) {
                    continue;
                }
                let (start, end) = self.event_times(key);
                // Half-open selection: include points at the left edge, and
                // duration-bearing items overlapping the interior.
                if start < b && (end > a || start >= a) {
                    group.insert(key);
                    if group.len() > MAX_GROUP_ITEMS {
                        self.group_overflow = true;
                        return;
                    }
                }
            }
        }
        if let Some(&key) = group.iter().next() {
            let primary = self
                .selected_item()
                .filter(|k| group.contains(k))
                .unwrap_or(key);
            self.selected = Some(Select::Event(primary.0, primary.1));
            self.reveal_track(self.event_lane(primary));
        }
        self.group = group;
    }
    fn group_shift(&self, anchor: TimeRange, delta: f32) -> f64 {
        if !delta.is_finite() || delta.abs() < 0.5 || self.group_before.is_empty() {
            return 0.;
        }
        let earliest = self
            .group_before
            .values()
            .map(|r| r.0)
            .fold(f64::INFINITY, f64::min);
        let latest = self
            .group_before
            .values()
            .map(|r| r.1)
            .fold(f64::NEG_INFINITY, f64::max);
        let lo = -earliest.max(0.);
        let hi = (self.timeline.duration - latest).max(0.);
        let request =
            anchor.0 + f64::from(delta) * self.span / f64::from(TIMELINE_RIGHT - self.header_width);
        // Snap only the primary anchor, never quantize members separately.
        (self.snap_in_bounds(request, anchor.0 + lo, anchor.0 + hi) - anchor.0).clamp(lo, hi)
    }
    fn shifted(&self, times: TimeRange) -> TimeRange {
        (
            (times.0 + self.group_delta).clamp(0., self.timeline.duration),
            (times.1 + self.group_delta).clamp(0., self.timeline.duration),
        )
    }
    fn committed_lane(&self, key: ItemKey) -> usize {
        self.local_lanes.get(&key).copied().unwrap_or(key.0)
    }
    fn committed_times(&self, key: ItemKey) -> TimeRange {
        self.local_times.get(&key).copied().unwrap_or_else(|| {
            let e = &self.timeline.lanes[key.0].events[key.1];
            (e.start, e.end)
        })
    }
    fn event_lane(&self, key: ItemKey) -> usize {
        if let Some(&lane) = self.group_lanes.get(&key) {
            return lane;
        }
        if let Some(d) = self.item_drag.filter(|d| d.key == key && d.cross_track) {
            return d.preview_lane;
        }
        self.committed_lane(key)
    }
    fn compatible_lane(&self, key: ItemKey, destination: usize) -> bool {
        let Some(lane) = self.timeline.lanes.get(destination) else {
            return false;
        };
        let source = &self.timeline.lanes[key.0];
        let e = &source.events[key.1];
        e.transferable
            && source.role != TrackRole::Fixed
            && source.role == lane.role
            && matches!(
                (source.role, e.kind),
                (TrackRole::Midi, Kind::Note(_))
                    | (TrackRole::Audio | TrackRole::Video, Kind::Block)
            )
    }
    fn lane_at_delta(&self, key: ItemKey, from: usize, delta: f32) -> Option<usize> {
        if !delta.is_finite() {
            return None;
        }
        let shift = (f64::from(delta) / f64::from(self.track_pitch())).round();
        let destination = from as f64 + shift;
        if destination < 0. || destination >= self.timeline.lanes.len() as f64 {
            return None;
        }
        let lane = destination as usize;
        self.compatible_lane(key, lane).then_some(lane)
    }
    fn group_destinations(&self, delta: f32) -> Option<BTreeMap<ItemKey, usize>> {
        if !delta.is_finite() {
            return None;
        }
        let unchanged = (f64::from(delta) / f64::from(self.track_pitch())).round() == 0.;
        self.group_before
            .keys()
            .map(|&key| {
                let from = self.committed_lane(key);
                let lane = if unchanged {
                    Some(from)
                } else {
                    self.lane_at_delta(key, from, delta)
                }?;
                Some((key, lane))
            })
            .collect()
    }
    fn media_clip(&self, key: ItemKey) -> bool {
        let source = &self.timeline.lanes[key.0];
        let e = &source.events[key.1];
        e.transferable
            && matches!(source.role, TrackRole::Audio | TrackRole::Video)
            && matches!(e.kind, Kind::Block)
    }
    // Half-open intervals: touching edits are valid. Existing overlaps between
    // stationary clips are not a reason to reject an unrelated movement.
    // Check all affected destination lanes, including offscreen items.
    fn collision_free(&self, proposed: &BTreeMap<ItemKey, (usize, TimeRange)>) -> bool {
        if !self.reject_overlap {
            return true;
        }
        let changed: BTreeSet<_> = proposed
            .iter()
            .filter_map(|(&key, &(lane, times))| {
                (self.media_clip(key)
                    && (lane != self.committed_lane(key) || times != self.committed_times(key)))
                .then_some(key)
            })
            .collect();
        if changed.is_empty() {
            return true;
        }
        let affected: BTreeSet<_> = changed.iter().map(|key| proposed[key].0).collect();
        let mut intervals: BTreeMap<usize, Vec<(f64, f64, bool)>> = BTreeMap::new();
        for (l, lane) in self.timeline.lanes.iter().enumerate() {
            for i in 0..lane.events.len() {
                let key = (l, i);
                if !self.media_clip(key) {
                    continue;
                }
                let (destination, (a, b)) = proposed
                    .get(&key)
                    .copied()
                    .unwrap_or_else(|| (self.committed_lane(key), self.committed_times(key)));
                if affected.contains(&destination) && b > a {
                    intervals
                        .entry(destination)
                        .or_default()
                        .push((a, b, changed.contains(&key)));
                }
            }
        }
        for lane in intervals.values_mut() {
            lane.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut all_end, mut changed_end) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
            for &(start, end, moving) in lane.iter() {
                // A small tolerance absorbs floating-point clock arithmetic.
                if (moving && all_end > start + 1e-9) || (!moving && changed_end > start + 1e-9) {
                    return false;
                }
                all_end = all_end.max(end);
                if moving {
                    changed_end = changed_end.max(end);
                }
            }
        }
        true
    }
    // A ripple insertion pins the selected intervals, then pushes complete
    // stationary clips rightward. No splitting, deletion, or source mutation.
    // Bound the history as well as the wire/UI budget.
    fn ripple_plan(
        &self,
        proposed: &BTreeMap<ItemKey, (usize, TimeRange)>,
    ) -> Option<BTreeMap<ItemKey, TimeRange>> {
        const EPS: f64 = 1e-9;
        let affected: BTreeSet<_> = proposed
            .iter()
            .filter_map(|(&key, &(lane, times))| {
                (self.media_clip(key)
                    && (lane != self.committed_lane(key) || times != self.committed_times(key)))
                .then_some(lane)
            })
            .collect();
        if affected.is_empty() {
            return Some(BTreeMap::new());
        }
        let mut pinned: BTreeMap<usize, Vec<TimeRange>> = BTreeMap::new();
        for (&key, &(lane, (a, b))) in proposed {
            if self.media_clip(key) && affected.contains(&lane) && b > a {
                pinned.entry(lane).or_default().push((a, b));
            }
        }
        let mut stationary: BTreeMap<usize, Vec<(ItemKey, TimeRange)>> = BTreeMap::new();
        for (l, lane) in self.timeline.lanes.iter().enumerate() {
            for i in 0..lane.events.len() {
                let key = (l, i);
                if proposed.contains_key(&key) || !self.media_clip(key) {
                    continue;
                }
                let destination = self.committed_lane(key);
                let times = self.committed_times(key);
                if affected.contains(&destination) && times.1 > times.0 {
                    stationary
                        .entry(destination)
                        .or_default()
                        .push((key, times));
                }
            }
        }
        let mut result = BTreeMap::new();
        for lane in affected {
            let mut fixed = pinned.remove(&lane).unwrap_or_default();
            fixed.sort_by(|a, b| a.0.total_cmp(&b.0));
            if fixed.windows(2).any(|w| w[0].1 > w[1].0 + EPS) {
                return None;
            }
            let mut clips = stationary.remove(&lane).unwrap_or_default();
            clips.sort_by(|a, b| a.1.0.total_cmp(&b.1.0).then_with(|| a.0.cmp(&b.0)));
            // Existing ambiguous overlaps are not silently reordered.
            if clips.windows(2).any(|w| w[0].1.1 > w[1].1.0 + EPS) {
                return None;
            }
            let mut shift = 0.;
            let mut cursor = 0;
            for (key, (start, end)) in clips {
                while cursor < fixed.len() {
                    let (a, b) = fixed[cursor];
                    if b <= start + shift + EPS {
                        cursor += 1;
                        continue;
                    }
                    if a >= end + shift - EPS {
                        break;
                    }
                    shift = b - start;
                    cursor += 1;
                }
                if shift > 0. {
                    if end + shift > self.timeline.duration || result.len() >= MAX_GROUP_ITEMS {
                        return None;
                    }
                    result.insert(key, (start + shift, end + shift));
                }
            }
        }
        Some(result)
    }
    // Select a media clip after defining a ruler range. Its left edge is
    // the razor position, already expressed in the source timeline clock.
    fn split_target(&self) -> Option<(ItemKey, f64)> {
        let key = self.selected_item()?;
        if self.group_active()
            || !self.media_clip(key)
            || timeline_session::fragment_capacity_for_edit(self) == 0
        {
            return None;
        }
        let cut = self.range?.0;
        let (start, end) = self.committed_times(key);
        let step = self.timeline.edit_step;
        (cut.is_finite()
            && cut > start
            && cut < end
            && cut - start + 1e-9 >= step
            && end - cut + 1e-9 >= step)
            .then_some((key, cut))
    }
    fn split_selected(&mut self) {
        let Some((key, cut)) = self.split_target() else {
            return;
        };
        let (start, end) = self.committed_times(key);
        let lane = self.committed_lane(key);
        let previous = self.local_times.insert(key, (start, cut));
        let mut changes = vec![Undo::Item(
            key,
            previous,
            self.local_values.get(&key).copied(),
        )];
        let fragment = self.append_fragment(key, (cut, end), lane, &mut changes);
        // Undo hides the new sibling via the existing media tombstone. Never
        // delete or recycle a key; redo and later edits may still refer to it.
        self.push_undo(Undo::Group(changes));
        self.clear_group();
        self.selected = Some(Select::Event(fragment.0, fragment.1));
        self.transport.seek(cut);
        self.cursor = cut;
    }
    // Call only after preflighting both post-commit budgets. A fresh edit
    // may temporarily hold redo-only tombstones alongside new fragments;
    // the committed request boundary compacts them before publishing IDs.
    fn append_fragment(
        &mut self,
        key: ItemKey,
        times: TimeRange,
        lane: usize,
        changes: &mut Vec<Undo>,
    ) -> ItemKey {
        let source = self.fragment_sources.get(&key).copied().unwrap_or(key);
        let copy = self.timeline.lanes[key.0].events[key.1].clone();
        let fragment = (key.0, self.timeline.lanes[key.0].events.len());
        self.timeline.lanes[key.0].events.push(copy);
        self.fragment_sources.insert(fragment, source);
        self.local_times.insert(fragment, times);
        changes.push(Undo::Item(fragment, Some((times.0, times.0)), None));
        if lane != fragment.0 {
            self.local_lanes.insert(fragment, lane);
            changes.push(Undo::Track(fragment, None));
        }
        fragment
    }
    // A fully covered positive-length source clip is represented by a
    // zero-width local timing override. It is not removed from source storage.
    // Ordinary trims cannot create this tombstone; undo restores the interval.
    fn event_visible(&self, key: ItemKey) -> bool {
        if !self.media_clip(key) {
            return true;
        }
        let e = &self.timeline.lanes[key.0].events[key.1];
        if e.end <= e.start {
            return true;
        }
        let (a, b) = self.event_times(key);
        b > a
    }
    // Subtract sorted, disjoint covering intervals. The earliest remainder
    // keeps the existing key; subsequent remainders become new siblings.
    fn overwrite_parts(times: TimeRange, cover: &[TimeRange]) -> Vec<TimeRange> {
        const EPS: f64 = 1e-9;
        let (start, end) = times;
        let mut cursor = start;
        let mut parts = Vec::new();
        for &(a, b) in cover {
            if b <= cursor + EPS {
                continue;
            }
            if a >= end - EPS {
                break;
            }
            if a > cursor + EPS {
                parts.push((cursor, a.min(end)));
            }
            cursor = cursor.max(b.min(end));
            if cursor >= end - EPS {
                break;
            }
        }
        if end > cursor + EPS {
            parts.push((cursor, end));
        }
        parts
    }
    // Lift removes the chosen interval on one media track; extract also
    // translates everything after its right edge. Source duration is fixed.
    fn range_edit_plan(
        &self,
        extract: bool,
    ) -> Option<(BTreeMap<ItemKey, TimeRange>, Vec<(ItemKey, TimeRange)>)> {
        let selected = self.selected_item()?;
        if self.group_active() || self.item_drag.is_some() || !self.media_clip(selected) {
            return None;
        }
        let (a, b) = self.range?;
        if !a.is_finite()
            || !b.is_finite()
            || a < 0.
            || b > self.timeline.duration
            || b - a + 1e-9 < self.timeline.edit_step
        {
            return None;
        }
        let track = self.committed_lane(selected);
        let capacity = timeline_session::fragment_capacity_for_edit(self);
        let mut updates = BTreeMap::new();
        let mut fragments = Vec::new();
        for (l, lane) in self.timeline.lanes.iter().enumerate() {
            for i in 0..lane.events.len() {
                let key = (l, i);
                if !self.media_clip(key) || self.committed_lane(key) != track {
                    continue;
                }
                let times = self.committed_times(key);
                if times.1 <= times.0 || times.1 <= a {
                    continue;
                }
                let mut parts = Self::overwrite_parts(times, &[(a, b)]);
                if extract {
                    for part in &mut parts {
                        if part.0 >= b {
                            // Express relative to b to avoid rounding below a.
                            *part = (a + (part.0 - b), a + (part.1 - b));
                        }
                    }
                }
                let first = parts.first().copied().unwrap_or((times.0, times.0));
                if first == times && parts.len() == 1 {
                    continue;
                }
                if updates.len() >= MAX_GROUP_ITEMS
                    || parts.len().saturating_sub(1) > capacity.saturating_sub(fragments.len())
                {
                    return None;
                }
                updates.insert(key, first);
                fragments.extend(parts.into_iter().skip(1).map(|part| (key, part)));
            }
        }
        (!updates.is_empty()).then_some((updates, fragments))
    }
    fn apply_range_edit(&mut self, extract: bool) {
        let Some((updates, fragments)) = self.range_edit_plan(extract) else {
            return;
        };
        let at = self.range.expect("validated range").0;
        let mut changes = Vec::new();
        self.transport.pause();
        for (key, times) in updates {
            let e = &self.timeline.lanes[key.0].events[key.1];
            let old = if times == (e.start, e.end) {
                self.local_times.remove(&key)
            } else {
                self.local_times.insert(key, times)
            };
            changes.push(Undo::Item(key, old, self.local_values.get(&key).copied()));
        }
        for (key, times) in fragments {
            let lane = self.committed_lane(key);
            self.append_fragment(key, times, lane, &mut changes);
        }
        self.push_undo(Undo::Group(changes));
        self.clear_range();
        self.selected = None;
        self.transport.seek(at);
        self.cursor = at;
    }
    fn overwrite_plan(
        &self,
        proposed: &BTreeMap<ItemKey, (usize, TimeRange)>,
    ) -> Option<(BTreeMap<ItemKey, TimeRange>, Vec<(ItemKey, TimeRange)>)> {
        const EPS: f64 = 1e-9;
        let affected: BTreeSet<_> = proposed
            .iter()
            .filter_map(|(&key, &(lane, times))| {
                (self.media_clip(key)
                    && (lane != self.committed_lane(key) || times != self.committed_times(key)))
                .then_some(lane)
            })
            .collect();
        if affected.is_empty() {
            return Some((BTreeMap::new(), vec![]));
        }
        let mut pinned: BTreeMap<usize, Vec<TimeRange>> = BTreeMap::new();
        for (&key, &(lane, (a, b))) in proposed {
            if self.media_clip(key) && affected.contains(&lane) && b > a {
                pinned.entry(lane).or_default().push((a, b));
            }
        }
        for intervals in pinned.values_mut() {
            intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
            if intervals.windows(2).any(|w| w[0].1 > w[1].0 + EPS) {
                return None;
            }
        }
        let mut result = BTreeMap::new();
        let mut fragments = Vec::new();
        let capacity = timeline_session::fragment_capacity_for_edit(self);
        for (l, lane) in self.timeline.lanes.iter().enumerate() {
            for i in 0..lane.events.len() {
                let key = (l, i);
                if proposed.contains_key(&key) || !self.media_clip(key) {
                    continue;
                }
                let Some(cover) = pinned.get(&self.committed_lane(key)) else {
                    continue;
                };
                let times = self.committed_times(key);
                if times.1 <= times.0 {
                    continue;
                }
                let parts = Self::overwrite_parts(times, cover);
                let remaining = parts.first().copied().unwrap_or((times.0, times.0));
                let extra = parts.len().saturating_sub(1);
                if extra > capacity.saturating_sub(fragments.len()) {
                    return None;
                }
                fragments.extend(parts.into_iter().skip(1).map(|part| (key, part)));
                if remaining != times {
                    if result.len() >= MAX_GROUP_ITEMS {
                        return None;
                    }
                    result.insert(key, remaining);
                }
            }
        }
        Some((result, fragments))
    }
    fn plan_drop(
        &self,
        proposed: &BTreeMap<ItemKey, (usize, TimeRange)>,
    ) -> Option<(BTreeMap<ItemKey, TimeRange>, Vec<(ItemKey, TimeRange)>)> {
        if self.overwrite {
            self.overwrite_plan(proposed)
        } else if self.ripple {
            self.ripple_plan(proposed).map(|plan| (plan, vec![]))
        } else {
            self.collision_free(proposed)
                .then(|| (BTreeMap::new(), vec![]))
        }
    }
    // Only overrides need an incoming index. Unmoved items stay in the
    // immutable source lane; neither sorting nor reparenting changes keys.
    fn incoming_items(&self) -> BTreeMap<usize, Vec<ItemKey>> {
        let mut incoming: BTreeMap<usize, Vec<ItemKey>> = BTreeMap::new();
        let mut keys: BTreeSet<_> = self
            .local_lanes
            .keys()
            .chain(self.group_lanes.keys())
            .copied()
            .collect();
        if let Some(d) = self.item_drag.filter(|d| d.cross_track) {
            keys.insert(d.key);
        }
        for key in keys {
            let lane = self.event_lane(key);
            if lane != key.0 {
                incoming.entry(lane).or_default().push(key);
            }
        }
        incoming
    }
    fn event_times(&self, key: ItemKey) -> TimeRange {
        if let Some(&times) = self.ripple_preview.get(&key) {
            return times;
        }
        if let Some(&times) = self.group_before.get(&key) {
            return self.shifted(times);
        }
        if let Some(d) = self.item_drag.filter(|d| d.key == key) {
            return d.preview;
        }
        if let Some(&times) = self.local_times.get(&key) {
            return times;
        }
        let e = &self.timeline.lanes[key.0].events[key.1];
        (e.start, e.end)
    }
    fn event_kind(&self, key: ItemKey) -> Kind {
        if let Some(d) = self.item_drag.filter(|d| d.key == key) {
            return d.preview_kind;
        }
        self.local_values
            .get(&key)
            .copied()
            .unwrap_or(self.timeline.lanes[key.0].events[key.1].kind)
    }
    fn can_trim(&self, key: ItemKey) -> bool {
        let e = &self.timeline.lanes[key.0].events[key.1];
        // Point markers, derived analysis values and scratch cues have no
        // editable media length. Keep their source semantics unchanged.
        matches!(e.kind, Kind::Block | Kind::Note(_)) && e.end > e.start
    }
    fn snap_in_bounds(&self, requested: f64, lo: f64, hi: f64) -> f64 {
        let requested = requested.clamp(lo, hi);
        let mut at = self.quantize(requested).clamp(lo, hi);
        if self.snap_enabled {
            let first = self.snap_points.partition_point(|&t| t < lo);
            let last = self.snap_points.partition_point(|&t| t <= hi);
            let points = &self.snap_points[first..last];
            let i = points.partition_point(|&t| t < requested);
            let nearest = i
                .checked_sub(1)
                .and_then(|j| points.get(j))
                .into_iter()
                .chain(points.get(i))
                .copied()
                .min_by(|a, b| (a - requested).abs().total_cmp(&(b - requested).abs()));
            let radius = self.span * SNAP_RADIUS / f64::from(TIMELINE_RIGHT - self.header_width);
            if let Some(t) = nearest.filter(|t| (t - requested).abs() <= radius) {
                at = t;
            }
        }
        at
    }
    fn trim_preview(&self, target: u32, before: TimeRange, delta: f32) -> TimeRange {
        if !delta.is_finite() || delta.abs() < 0.5 {
            return before;
        }
        let (start, end) = (
            before.0.clamp(0., self.timeline.duration),
            before.1.clamp(0., self.timeline.duration),
        );
        let minimum = self.timeline.edit_step.min(end - start).max(0.);
        let dt = f64::from(delta) * self.span / f64::from(TIMELINE_RIGHT - self.header_width);
        match target {
            TRIM_START if dt > 0. => (
                self.snap_in_bounds(start + dt, start, (end - minimum).max(start)),
                end,
            ),
            TRIM_END if dt < 0. => (
                start,
                self.snap_in_bounds(end + dt, (start + minimum).min(end), end),
            ),
            _ => before,
        }
    }
    fn item_preview(&self, before: TimeRange, delta: f32) -> TimeRange {
        if !delta.is_finite() || delta.abs() < 0.5 {
            return before;
        }
        let width = f64::from(TIMELINE_RIGHT - self.header_width);
        let duration = (before.1 - before.0).clamp(0., self.timeline.duration);
        let limit = (self.timeline.duration - duration).max(0.);
        let requested = (before.0 + f64::from(delta) / width * self.span).clamp(0., limit);
        let mut start = self.quantize(requested).clamp(0., limit);
        if self.snap_enabled {
            // The source index remains stable during a local edit. Bound the
            // search to legal starts so snapping cannot shorten a clip.
            let allowed = self.snap_points.partition_point(|&t| t <= limit);
            let points = &self.snap_points[..allowed];
            let i = points.partition_point(|&t| t < requested);
            let nearest = i
                .checked_sub(1)
                .and_then(|j| points.get(j))
                .into_iter()
                .chain(points.get(i))
                .copied()
                .min_by(|a, b| (a - requested).abs().total_cmp(&(b - requested).abs()));
            if let Some(t) =
                nearest.filter(|t| (t - requested).abs() <= self.span * SNAP_RADIUS / width)
            {
                start = t;
            }
        }
        (start, (start + duration).min(self.timeline.duration))
    }
    fn finish_item_drag(&mut self, cancel: bool, resume: bool) {
        let Some(d) = self.item_drag.take() else {
            return;
        };
        let destinations = std::mem::take(&mut self.group_lanes);
        let ripple = std::mem::take(&mut self.ripple_preview);
        let fragments = std::mem::take(&mut self.fragment_preview);
        let mut changes = Vec::new();
        if !self.group_before.is_empty() {
            let before = std::mem::take(&mut self.group_before);
            let lane_changed = destinations
                .iter()
                .any(|(&key, &lane)| lane != self.committed_lane(key));
            if !cancel && d.valid_destination && (self.group_delta != 0. || lane_changed) {
                for (key, times) in before {
                    let shifted = self.shifted(times);
                    if self.cues == Some(key.0) {
                        if shifted != times {
                            let e = &mut self.timeline.lanes[key.0].events[key.1];
                            changes.push(Undo::CueEvent(key.0, key.1, Some(e.clone())));
                            e.start = shifted.0;
                            e.end = shifted.1;
                            e.detail = format!("Local cue {:.6}s", e.start);
                        }
                    } else {
                        if shifted != times {
                            let e = &self.timeline.lanes[key.0].events[key.1];
                            let old = if shifted == (e.start, e.end) {
                                self.local_times.remove(&key)
                            } else {
                                self.local_times.insert(key, shifted)
                            };
                            changes.push(Undo::Item(
                                key,
                                old,
                                self.local_values.get(&key).copied(),
                            ));
                        }
                        if let Some(&lane) = destinations
                            .get(&key)
                            .filter(|&&lane| lane != self.committed_lane(key))
                        {
                            let old = if lane == key.0 {
                                self.local_lanes.remove(&key)
                            } else {
                                self.local_lanes.insert(key, lane)
                            };
                            changes.push(Undo::Track(key, old));
                        }
                    }
                }
            }
            self.group_delta = 0.;
        } else if !cancel
            && d.valid_destination
            && (d.preview != d.before
                || d.preview_kind != d.before_kind
                || d.preview_lane != d.before_lane)
        {
            if self.cues == Some(d.key.0) {
                let e = &mut self.timeline.lanes[d.key.0].events[d.key.1];
                changes.push(Undo::CueEvent(d.key.0, d.key.1, Some(e.clone())));
                e.start = d.preview.0;
                e.end = d.preview.1;
                e.detail = format!("Local cue {:.6}s", e.start);
            } else {
                let previous = self.local_times.get(&d.key).copied();
                let previous_kind = self.local_values.get(&d.key).copied();
                let item = Undo::Item(d.key, previous, previous_kind);
                changes.push(item);
                if d.preview_lane != d.before_lane {
                    let old = if d.preview_lane == d.key.0 {
                        self.local_lanes.remove(&d.key)
                    } else {
                        self.local_lanes.insert(d.key, d.preview_lane)
                    };
                    changes.push(Undo::Track(d.key, old));
                }
                let e = &self.timeline.lanes[d.key.0].events[d.key.1];
                if d.preview == (e.start, e.end) {
                    self.local_times.remove(&d.key);
                } else {
                    self.local_times.insert(d.key, d.preview);
                }
                if d.preview_kind == e.kind {
                    self.local_values.remove(&d.key);
                } else {
                    self.local_values.insert(d.key, d.preview_kind);
                }
            }
        }
        if !cancel && d.valid_destination {
            for (key, times) in ripple {
                let e = &self.timeline.lanes[key.0].events[key.1];
                let old = if times == (e.start, e.end) {
                    self.local_times.remove(&key)
                } else {
                    self.local_times.insert(key, times)
                };
                changes.push(Undo::Item(key, old, self.local_values.get(&key).copied()));
            }
        }
        if !cancel && d.valid_destination {
            for (key, times) in fragments {
                let lane = self.committed_lane(key);
                self.append_fragment(key, times, lane, &mut changes);
            }
        }
        if changes.len() == 1 {
            self.push_undo(changes.pop().expect("one edit"));
        } else if !changes.is_empty() {
            self.push_undo(Undo::Group(changes));
        }
        if resume && d.resume {
            self.play_transport();
        }
    }
    fn item_pointer(&mut self, frame: PointerFrame) {
        let e = frame.event;
        let sample = e.sample;
        let target = e.target.0;
        if !item_control(target)
            || self.scrub.is_some()
            || self.layout_drag.is_some()
            || sample.pointer_id != 1
            || sample.pointer_type != PointerType::Mouse
            || !sample.is_primary
        {
            return;
        }
        if self.item_drag.is_some_and(|d| d.target != target) {
            return;
        }
        match e.kind {
            PointerKind::Down
                if self.item_drag.is_none() && sample.button == 0 && sample.buttons == 1 =>
            {
                let Some((key, g)) = self.selected_item().zip(frame.geometry) else {
                    return;
                };
                if target != MOVE_ITEM && (!self.can_trim(key) || self.group_active()) {
                    return;
                }
                let before = self.event_times(key);
                let before_kind = self.event_kind(key);
                if target == MOVE_ITEM && self.group_active() {
                    self.group_before = self
                        .group
                        .iter()
                        .map(|&key| (key, self.event_times(key)))
                        .collect();
                    self.group_delta = 0.;
                }
                let resume = self.transport.playing();
                self.transport.pause();
                let before_lane = self.event_lane(key);
                let cross_track = target == MOVE_ITEM && sample.modifiers & 1 != 0;
                self.item_drag = Some(ItemDrag {
                    target,
                    key,
                    before,
                    preview: before,
                    press: g.offset[0],
                    resume,
                    before_kind,
                    preview_kind: before_kind,
                    press_y: g.offset[1],
                    before_lane,
                    preview_lane: before_lane,
                    cross_track,
                    valid_destination: true,
                });
            }
            PointerKind::Move if self.item_drag.is_some() && sample.buttons == 1 => {}
            PointerKind::Up
                if self.item_drag.is_some() && sample.button == 0 && sample.buttons == 0 => {}
            PointerKind::Cancel | PointerKind::LostCapture => {
                self.finish_item_drag(true, true);
                return;
            }
            _ => return,
        }
        if let (Some(g), Some(d)) = (frame.geometry, self.item_drag) {
            let delta = g.offset[0] - d.press;
            let dy = g.offset[1] - d.press_y;
            let grouped = !self.group_before.is_empty();
            let mut ripple = BTreeMap::new();
            let mut fragments = vec![];
            let (preview, kind, destination) = if grouped {
                self.group_delta = self.group_shift(d.before, delta);
                let lanes = if d.cross_track {
                    self.group_destinations(dy)
                } else {
                    Some(
                        self.group_before
                            .keys()
                            .map(|&key| (key, self.committed_lane(key)))
                            .collect(),
                    )
                };
                let valid = lanes.and_then(|lanes| {
                    let proposed = self
                        .group_before
                        .iter()
                        .map(|(&key, &times)| (key, (lanes[&key], self.shifted(times))))
                        .collect();
                    (ripple, fragments) = self.plan_drop(&proposed)?;
                    Some(lanes)
                });
                let destination = valid.as_ref().map(|lanes| lanes[&d.key]);
                self.group_lanes = valid.unwrap_or_default();
                if destination.is_none() {
                    self.group_delta = 0.;
                }
                (self.shifted(d.before), d.before_kind, destination)
            } else {
                let (preview, kind) = if d.cross_track {
                    (self.item_preview(d.before, delta), d.before_kind)
                } else if d.target == MOVE_ITEM {
                    (
                        self.item_preview(d.before, delta),
                        d.before_kind.vertical(dy, self.track_height),
                    )
                } else {
                    (self.trim_preview(d.target, d.before, delta), d.before_kind)
                };
                let destination = if d.cross_track {
                    self.lane_at_delta(d.key, d.before_lane, dy)
                } else {
                    Some(d.before_lane)
                };
                let destination = destination.and_then(|lane| {
                    if d.target == MOVE_ITEM {
                        (ripple, fragments) =
                            self.plan_drop(&BTreeMap::from([(d.key, (lane, preview))]))?;
                    }
                    Some(lane)
                });
                (preview, kind, destination)
            };
            self.ripple_preview = ripple;
            self.fragment_preview = fragments;
            if let Some(active) = &mut self.item_drag {
                active.valid_destination = destination.is_some();
                active.preview_lane = destination.unwrap_or(d.before_lane);
                active.preview = if destination.is_some() {
                    preview
                } else {
                    d.before
                };
                active.preview_kind = if destination.is_some() {
                    kind
                } else {
                    d.before_kind
                };
            }
        }
        if e.kind == PointerKind::Up {
            self.finish_item_drag(false, true);
        }
    }
    fn quantize(&self, value: f64) -> f64 {
        let step = self.timeline.edit_step;
        (value / step)
            .round()
            .max(0.)
            .min((self.timeline.duration / step).floor())
            * step
    }
    fn pointer_time(&self, offset: f32) -> f64 {
        let width = f64::from(TIMELINE_RIGHT - self.header_width);
        let time = (self.first + (f64::from(offset) / width).clamp(0., 1.) * self.span)
            .clamp(0., self.timeline.duration);
        if self.snap_enabled {
            let i = self.snap_points.partition_point(|&t| t < time);
            let visible = |t: &f64| *t >= self.first && *t <= self.first + self.span;
            let before = i
                .checked_sub(1)
                .and_then(|j| self.snap_points.get(j))
                .copied()
                .filter(visible);
            let after = self.snap_points.get(i).copied().filter(visible);
            let nearest = match (before, after) {
                (Some(a), Some(b)) => Some(if time - a <= b - time { a } else { b }),
                (a, b) => a.or(b),
            };
            if let Some(t) = nearest.filter(|t| (t - time).abs() <= self.span * SNAP_RADIUS / width)
            {
                return t;
            }
        }
        // Retain sample/frame quantisation even with event snapping disabled.
        self.quantize(time)
    }
    fn loop_bounds(&self) -> Option<(f64, f64)> {
        self.range.filter(|(a, b)| {
            a.is_finite()
                && b.is_finite()
                && *a >= 0.
                && *b <= self.timeline.duration
                && b - a >= MIN_LOOP_SECONDS
        })
    }
    fn clear_range(&mut self) {
        self.range = None;
        self.loop_enabled = false;
        self.clear_group();
    }
    fn range_fraction(&self) -> Option<(f64, f64)> {
        let (a, b) = self.range?;
        if b < self.first || a > self.first + self.span {
            return None;
        }
        Some((
            ((a - self.first) / self.span).clamp(0., 1.),
            ((b - self.first) / self.span).clamp(0., 1.),
        ))
    }
    fn play_transport(&mut self) {
        if self.loop_enabled {
            if let Some((a, b)) = self.loop_bounds() {
                let at = self.transport.pos();
                if at < a || at >= b {
                    self.transport.pause();
                    self.transport.seek(a);
                }
            }
        }
        self.transport.play();
    }
    fn loop_restart((a, b): (f64, f64), at: f64) -> Option<f64> {
        if at < a {
            return Some(a);
        }
        if at < b {
            return None;
        }
        let next = a + (at - b).rem_euclid(b - a);
        Some(if next >= b { a } else { next })
    }
    fn tick_transport(&mut self) -> f64 {
        let playing = self.transport.playing();
        let at = self.transport.tick();
        if playing && self.loop_enabled {
            if let Some(next) = self
                .loop_bounds()
                .and_then(|range| Self::loop_restart(range, at))
            {
                // Carry polling overshoot into the next pass. This also
                // restarts playback at the natural end of the source.
                self.transport.pause();
                self.transport.seek(next);
                self.transport.play();
                return self.transport.pos();
            }
        }
        at
    }
    fn seek_cursor(&mut self, time: f64) {
        let at = self.quantize(time);
        self.transport.seek(at);
        self.cursor = at;
        self.selected = Some(Select::Seek(at));
        self.clear_group();
    }
    fn seek_visible(&mut self, time: f64) {
        self.seek_cursor(time);
        if self.cursor < self.first {
            self.first = self.cursor;
        }
        if self.cursor > self.first + self.span {
            self.first = self.cursor - self.span;
        }
        self.clamp();
    }
    fn zoom(&mut self, factor: f64) {
        let center = self.cursor.clamp(self.first, self.first + self.span);
        let fraction = (center - self.first) / self.span;
        self.span =
            (self.span * factor).clamp(self.timeline.duration.min(0.05), self.timeline.duration);
        self.first = center - fraction * self.span;
        self.clamp();
    }
    fn finish_scrub(&mut self, cancel: bool, resume: bool) {
        if let Some(held) = self.scrub.take() {
            if cancel {
                self.transport.seek(held.before);
                self.cursor = held.before;
                self.selected = held.selection;
                self.range = held.previous_range;
                self.loop_enabled = held.previous_loop;
            } else if held.range_anchor.is_some() {
                if self.range.is_none_or(|(a, b)| b <= a) {
                    self.clear_range();
                }
                if self.loop_bounds().is_none() {
                    self.loop_enabled = false;
                }
            }
            if !cancel {
                self.clear_group();
            }
            if resume && held.resume && (self.cursor < self.timeline.duration || self.loop_enabled)
            {
                self.play_transport();
            }
        }
    }
    fn pointer(&mut self, frame: PointerFrame) {
        let e = frame.event;
        let s = e.sample;
        if item_control(e.target.0) {
            self.item_pointer(frame);
            return;
        }
        if self.item_drag.is_some() {
            return;
        }
        if layout_control(e.target.0) {
            self.layout_pointer(frame);
            return;
        }
        if self.layout_drag.is_some()
            || e.target != Target(SCRUB)
            || s.pointer_id != 1
            || s.pointer_type != PointerType::Mouse
            || !s.is_primary
        {
            return;
        }
        let matching = self
            .scrub
            .as_ref()
            .is_some_and(|h| h.pointer == s.pointer_id);
        match e.kind {
            PointerKind::Down
                if self.scrub.is_none()
                    && s.button == 0
                    && s.buttons == 1
                    && frame.geometry.is_some() =>
            {
                let resume = self.transport.playing();
                self.transport.pause();
                let range_anchor = if s.modifiers & 1 != 0 {
                    frame.geometry.map(|g| self.pointer_time(g.offset[0]))
                } else {
                    None
                };
                self.scrub = Some(Scrub {
                    pointer: s.pointer_id,
                    before: self.transport.pos(),
                    resume,
                    selection: self.selected.clone(),
                    range_anchor,
                    previous_range: self.range,
                    previous_loop: self.loop_enabled,
                });
            }
            PointerKind::Move if matching && s.buttons == 1 => {}
            PointerKind::Up if matching && s.button == 0 && s.buttons == 0 => {}
            PointerKind::Cancel | PointerKind::LostCapture if matching => {
                self.finish_scrub(true, true);
                return;
            }
            _ => return,
        }
        if let Some(g) = frame.geometry {
            // The ruler face fills the same horizontal extent as its solid
            // and the timeline lanes, so visual time and hit time agree.
            let at = self.pointer_time(g.offset[0]);
            if let Some(anchor) = self.scrub.as_ref().and_then(|h| h.range_anchor) {
                self.range = Some((anchor.min(at), anchor.max(at)));
                self.selected = None;
            } else {
                // A saved source anchor can be more precise than the nominal
                // adapter edit step. Do not quantize it a second time.
                self.transport.seek(at);
                self.cursor = at;
                self.selected = Some(Select::Seek(at));
            }
        }
        if e.kind == PointerKind::Up {
            self.finish_scrub(false, true);
        }
    }
    fn root_input(&mut self, event: RootInput) {
        self.cursor = self.tick_transport();
        match event {
            RootInput::Wheel {
                region,
                mode,
                delta,
                modifiers,
                ..
            } if modifiers & 14 == 0 => {
                let scale = match mode {
                    DeltaMode::Pixel => 1. / 120.,
                    DeltaMode::Line => 1.,
                    DeltaMode::Page => 6.,
                };
                let x = (f64::from(delta[0]) * scale).clamp(-32., 32.);
                let y = (f64::from(delta[1]) * scale).clamp(-32., 32.);
                if modifiers & 1 != 0 {
                    self.zoom(2f64.powf((if y != 0. { y } else { x }) / 4.));
                } else if region == ScrollRegion::Tree && y != 0. {
                    let pixels = match mode {
                        DeltaMode::Pixel => f64::from(delta[1]),
                        DeltaMode::Line => y * 48.,
                        DeltaMode::Page => y / 6. * f64::from(TRACK_VIEW),
                    };
                    self.scroll_tracks(self.track_offset + pixels);
                } else {
                    self.first += (if x != 0. { x } else { y }) * self.span / 12.;
                }
            }
            RootInput::Key {
                key,
                down: true,
                repeat,
                modifiers,
            } if modifiers & 14 == 0 => match key {
                NavigationKey::ArrowLeft | NavigationKey::ArrowRight => {
                    let direction = if key == NavigationKey::ArrowLeft {
                        -1.
                    } else {
                        1.
                    };
                    let step = if modifiers & 1 != 0 {
                        self.timeline.edit_step
                    } else {
                        (self.span / 100.).max(self.timeline.edit_step)
                    };
                    self.seek_visible(self.cursor + direction * step);
                }
                NavigationKey::ArrowUp => {
                    self.scroll_tracks(self.track_offset - f64::from(self.track_pitch()))
                }
                NavigationKey::ArrowDown => {
                    self.scroll_tracks(self.track_offset + f64::from(self.track_pitch()))
                }
                NavigationKey::PageUp => self.activate(4),
                NavigationKey::PageDown => self.activate(5),
                NavigationKey::Home => self.seek_visible(0.),
                NavigationKey::End => self.seek_visible(self.timeline.duration),
                NavigationKey::Space if !repeat => self.activate(8),
                NavigationKey::Backspace if !repeat => self.clear_range(),
                _ => {}
            },
            _ => {}
        }
        self.clamp();
    }
    fn activate(&mut self, id: u32) {
        self.cursor = self.tick_transport();
        match id {
            1 => {
                self.first = 0.;
                self.span = self.timeline.duration;
            }
            2 | 3 => {
                let center = self.cursor.clamp(self.first, self.first + self.span);
                self.span *= if id == 2 { 0.5 } else { 2. };
                self.first = center - self.span / 2.;
            }
            4 => self.first -= self.span / 2.,
            5 => self.first += self.span / 2.,
            6 => self.scroll_tracks(self.track_offset - self.track_stride()),
            7 => self.scroll_tracks(self.track_offset + self.track_stride()),
            8 => {
                if self.transport.playing() {
                    self.transport.pause();
                } else {
                    self.play_transport();
                }
            }
            LOOP_TOGGLE => {
                if self.loop_bounds().is_some() {
                    self.loop_enabled = !self.loop_enabled;
                }
            }
            SNAP_TOGGLE => self.snap_enabled = !self.snap_enabled,
            RANGE_CLEAR => {
                self.clear_range();
                self.clear_group();
            }
            GROUP_TOGGLE => self.toggle_group(),
            SPLIT_RANGE => self.split_selected(),
            LIFT_RANGE => self.apply_range_edit(false),
            EXTRACT_RANGE => self.apply_range_edit(true),
            OVERLAP_TOGGLE => {
                if self.overwrite {
                    self.overwrite = false;
                    self.reject_overlap = false;
                } else if self.ripple {
                    self.ripple = false;
                    self.overwrite = true;
                } else if self.reject_overlap {
                    self.ripple = true;
                } else {
                    self.reject_overlap = true;
                }
            }
            9 => {
                self.clear_group();
                if self.cues.is_none() && self.timeline.lanes.len() < MAX_LANES {
                    self.cues = Some(self.timeline.lanes.len());
                    self.timeline.lanes.push(Lane {
                        title: "Scratch cues".into(),
                        events: vec![],
                        role: TrackRole::Fixed,
                    });
                }
                if let Some(l) = self.cues {
                    if self.timeline.lanes[l].events.len() < 256
                        && self
                            .timeline
                            .lanes
                            .iter()
                            .map(|lane| lane.events.len())
                            .sum::<usize>()
                            < MAX_EVENTS
                    {
                        let at = self.quantize(self.cursor);
                        let i = self.timeline.lanes[l].events.len();
                        self.remember_cue(l, i);
                        self.timeline.lanes[l].events.push(event(
                            at,
                            at,
                            "Cue",
                            format!("Local cue {at:.6}s"),
                            Kind::Point,
                        ));
                        self.selected = Some(Select::Event(l, i));
                        self.reveal_track(l);
                    }
                }
            }
            10 | 11 if !self.group_active() => {
                if let (Some(l), Some(Select::Event(sl, i))) = (self.cues, self.selected.clone()) {
                    if l == sl && i < self.timeline.lanes[l].events.len() {
                        self.remember_cue(l, i);
                        let delta = if id == 10 {
                            -self.timeline.edit_step
                        } else {
                            self.timeline.edit_step
                        };
                        let at = self.quantize(self.timeline.lanes[l].events[i].start + delta);
                        let e = &mut self.timeline.lanes[l].events[i];
                        e.start = at;
                        e.end = at;
                        e.detail = format!("Local cue {at:.6}s");
                        self.transport.seek(at);
                        self.cursor = at;
                    }
                }
            }
            12 => self.undo_edit(),
            REDO => self.redo_edit(),
            wire::POLL_NODE => {}
            _ => {
                if let Some(s) = self.actions.get(&id).cloned() {
                    if !matches!(&s,Select::Event(l,i) if self.group.contains(&(*l,*i))) {
                        self.clear_group();
                    }
                    self.cursor = match &s {
                        Select::Seek(t) => *t,
                        Select::Event(l, i) => self.event_times((*l, *i)).0,
                        Select::Bin(_, a, b, _) => (a + b) / 2.,
                    };
                    self.transport.seek(self.cursor);
                    self.selected = Some(s);
                }
            }
        }
        self.cursor = self.tick_transport();
        self.clamp();
    }
    fn scene(&mut self, revision: u64) -> Scene {
        self.cursor = self.tick_transport();
        let mut actions = BTreeMap::new();
        let mut nodes = vec![];
        self.scroll_tracks(self.track_offset);
        let x = self.header_width;
        let w = TIMELINE_RIGHT - x;
        let last = (self.first + self.span).min(self.timeline.duration);
        nodes.push(solid(
            if self.transport.playing() {
                wire::POLL_NODE
            } else {
                20
            },
            [10, 10, 170, 42],
            &format!("{} | SOURCE READ ONLY", self.timeline.title),
            DARK,
            false,
            12,
            0,
        ));
        let group_label = if self.group_overflow {
            "GROUP >256".into()
        } else if self.group.is_empty() {
            "GROUP RANGE".into()
        } else {
            format!("GROUP {} / CLEAR", self.group.len())
        };
        nodes.push(solid(
            GROUP_TOGGLE,
            [190, 10, 120, 42],
            &group_label,
            if self.group.is_empty() { CONTROL } else { GOLD },
            self.range.is_some() || !self.group.is_empty(),
            18,
            0,
        ));
        nodes.push(solid(
            LOOP_TOGGLE,
            [320, 10, 100, 42],
            if self.loop_enabled {
                "LOOP ON"
            } else {
                "LOOP OFF"
            },
            if self.loop_enabled { GOLD } else { CONTROL },
            self.loop_bounds().is_some(),
            18,
            0,
        ));
        nodes.push(solid(
            SNAP_TOGGLE,
            [430, 10, 100, 42],
            if self.snap_enabled {
                "SNAP ON"
            } else {
                "SNAP OFF"
            },
            if self.snap_enabled { GOLD } else { CONTROL },
            true,
            18,
            0,
        ));
        nodes.push(solid(
            RANGE_CLEAR,
            [540, 10, 90, 42],
            if self.range.is_some() {
                "CLEAR RANGE"
            } else {
                "SHIFT+DRAG"
            },
            CONTROL,
            self.range.is_some(),
            18,
            0,
        ));
        nodes.push(solid(
            pointer::ROOT_INPUT_NODE,
            [800, 10, 190, 42],
            "TIMELINE INPUT1",
            DARK,
            false,
            8,
            0,
        ));
        nodes.push(solid(
            TRACK_HEIGHT,
            [640, 10, 150, 42],
            &format!("DRAG HEIGHT {}", self.track_height),
            CONTROL,
            true,
            18,
            0,
        ));
        nodes.push(solid(
            HEADER_SPLIT,
            [x - 10, 112, 10, TRACK_BOTTOM - 112],
            "",
            CONTROL,
            true,
            26,
            0,
        ));
        let mut bar = solid(
            TRACK_SCROLL,
            BAR_RECT,
            "",
            CONTROL,
            self.track_view().max_offset() > 0,
            18,
            0,
        );
        bar.preview = Some(self.track_bar().preview());
        nodes.push(bar);
        for (i, title) in [
            "FIT", "ZOOM +", "ZOOM -", "PAN <", "PAN >", "LANES <", "LANES >",
        ]
        .iter()
        .enumerate()
        {
            let enabled = match i {
                5 => self.track_offset > 0.,
                6 => self.track_offset < self.track_view().max_offset() as f64,
                _ => true,
            };
            nodes.push(solid(
                i as u32 + 1,
                [10 + i as u16 * 140, 60, 130, 42],
                title,
                if enabled { CONTROL } else { DARK },
                enabled,
                22,
                0,
            ));
        }
        // Four discrete seek ticks retain the legacy activation path; the
        // continuous ruler and input badge use the two freed node slots.
        for k in 0..4u16 {
            let a = self.first + self.span * f64::from(k) / 4.;
            let b = self.first + self.span * f64::from(k + 1) / 4.;
            let id = 30 + u32::from(k);
            actions.insert(id, Select::Seek(a));
            nodes.push(solid(
                id,
                [x + k * (w / 4), 112, w / 4 - 4, 18],
                &format!("{a:.2}s"),
                if self.cursor >= a && self.cursor < b {
                    GOLD
                } else {
                    CONTROL
                },
                true,
                14,
                0,
            ));
        }
        let mut ruler = solid(SCRUB, [x, 132, w, 24], "", CONTROL, true, 14, 0);
        let fraction = (self.cursor - self.first) / self.span;
        ruler.preview = Some(ruler_preview(
            (0. ..=1.).contains(&fraction).then_some(fraction),
            self.range_fraction(),
            self.loop_enabled,
        ));
        actions.insert(SCRUB, Select::Seek(self.first + self.span / 2.));
        nodes.push(ruler);
        nodes.push(solid(
            21,
            [10, 112, x - 20, 35],
            &format!("{:.3}s", self.cursor),
            GOLD,
            false,
            20,
            0,
        ));
        let rows = self.visible_tracks();
        let selected_item = self.selected_item();
        let can_move = selected_item.is_some();
        let can_trim = !self.group_active() && selected_item.is_some_and(|key| self.can_trim(key));
        let mut body_emitted = false;
        // Reserve the footer including redo, both trim controls, and a
        // fallback move handle even if the selected body moves offscreen.
        let slots = rows.len();
        let available = wire::MAX_NODES
            .saturating_sub(nodes.len() + 9 + can_move as usize + 2 * can_trim as usize + slots);
        let bins = (available / slots.max(1)).min(BINS);
        let incoming = self.incoming_items();
        for (slot, (li, y)) in rows.into_iter().enumerate() {
            let lane = &self.timeline.lanes[li];
            let h = self.track_height;
            let color = COLORS[li % COLORS.len()];
            let keys = lane
                .events
                .iter()
                .enumerate()
                .map(|(i, _)| (li, i))
                .filter(|&key| self.event_lane(key) == li)
                .chain(incoming.get(&li).into_iter().flatten().copied());
            let mut vis: Vec<_> = keys
                .filter(|&key| self.event_visible(key))
                .map(|key| {
                    (
                        key,
                        &self.timeline.lanes[key.0].events[key.1],
                        self.event_times(key),
                        None,
                    )
                })
                .chain(
                    self.fragment_preview
                        .iter()
                        .enumerate()
                        .filter(|(_, (key, _))| self.committed_lane(*key) == li)
                        .map(|(index, &(key, times))| {
                            (
                                key,
                                &self.timeline.lanes[key.0].events[key.1],
                                times,
                                Some(index),
                            )
                        }),
                )
                .filter(|(_, _, (a, b), _)| *a <= last && *b >= self.first)
                .collect();
            vis.sort_by(|a, b| {
                a.2.0
                    .total_cmp(&b.2.0)
                    .then_with(|| a.0.cmp(&b.0))
                    .then_with(|| a.3.cmp(&b.3))
            });
            let dense = vis.len() > bins
                || vis
                    .iter()
                    .any(|(_, e, _, _)| matches!(e.kind, Kind::Wave(_)));
            let heading = Self::clip_track(10, y, x - 20, h).expect("visible track");
            nodes.push(solid(
                40 + slot as u32,
                heading,
                &format!("{} {}", lane.title, if dense { "BINS" } else { "" }),
                color,
                false,
                14,
                0,
            ));
            if dense {
                for bin in 0..bins {
                    let a = self.first + self.span * bin as f64 / bins as f64;
                    let b = self.first + self.span * (bin + 1) as f64 / bins as f64;
                    let selected: Vec<_> = vis
                        .iter()
                        .filter(|(_, _, (start, end), _)| {
                            *start < b && (*end > a || *start == a)
                                || bin + 1 == bins && *start == b
                        })
                        .collect();
                    if selected.is_empty() {
                        continue;
                    }
                    let count = selected.len();
                    let id = 100_000_000 + slot as u32 * 10 + bin as u32;
                    let amp = selected
                        .iter()
                        .filter_map(|(_, e, _, _)| {
                            if let Kind::Wave(v) = e.kind {
                                Some(v)
                            } else {
                                None
                            }
                        })
                        .reduce(f64::max);
                    let height = ((f64::from(h)
                        * amp.map_or((35. + count.min(12) as f64 * 6.) / 132., |v| {
                            (10. + v * 110.) / 132.
                        }))
                    .round() as u16)
                        .clamp(10, h);
                    let left = x + ((usize::from(w) * bin) / bins) as u16;
                    let right = x + ((usize::from(w) * (bin + 1)) / bins) as u16;
                    let title = if let Some(v) = amp {
                        format!("{v:.2}")
                    } else {
                        format!("{count} items")
                    };
                    if let Some(rect) =
                        Self::clip_track(left, y + i32::from(h - height), right - left - 4, height)
                    {
                        actions.insert(id, Select::Bin(li, a, b, count));
                        let grouped = selected.iter().any(|(i, _, _, _)| self.group.contains(i));
                        nodes.push(solid(
                            id,
                            rect,
                            &title,
                            if grouped { [109, 166, 213] } else { color },
                            true,
                            20 + (count.min(12) as u16) * 2,
                            0,
                        ));
                    }
                }
            } else {
                for (key, e, (start, end), provisional) in vis {
                    let chosen = provisional.is_none() && selected_item == Some(key);
                    // Keep the activation ID anchored to source identity,
                    // even when the item is rendered in a different lane.
                    let direct = chosen;
                    let id = if let Some(index) = provisional {
                        200_000_000 + index as u32
                    } else if direct {
                        MOVE_ITEM
                    } else {
                        1000 + key.0 as u32 * MAX_EVENTS as u32 + key.1 as u32
                    };
                    let x1 = ((start - self.first) / self.span * f64::from(w))
                        .clamp(0., f64::from(w - 10)) as u16;
                    let x2 = ((end - self.first) / self.span * f64::from(w)).clamp(0., f64::from(w))
                        as u16;
                    let width = x2.saturating_sub(x1).max(10).min(w - x1);
                    let kind = self.event_kind(key);
                    let (offset, height, depth) = match kind {
                        Kind::Note(p) => {
                            (110 - (u16::from(p) * 100 / 127), 18, 26 + u16::from(p) / 5)
                        }
                        k if k.fraction().is_some() => {
                            let height = 10 + (k.fraction().unwrap() * 115.) as u16;
                            (132 - height, height, 24)
                        }
                        Kind::Point => (10, 112, 34),
                        _ => (32, 72, 32),
                    };
                    let height = ((u32::from(height) * u32::from(h) / 132) as u16).clamp(10, h);
                    let offset = ((u32::from(offset) * u32::from(h) / 132) as u16).min(h - height);
                    if let Some(rect) =
                        Self::clip_track(x + x1, y + i32::from(offset), width, height)
                    {
                        if provisional.is_none() {
                            actions.insert(id, Select::Event(key.0, key.1));
                        }
                        body_emitted |= direct;
                        let moved = provisional.is_some()
                            || self.ripple_preview.contains_key(&key)
                            || li != key.0
                            || self.local_times.contains_key(&key)
                            || kind != e.kind
                            || self
                                .item_drag
                                .is_some_and(|d| d.key == key && d.before != d.preview);
                        let title = if kind != e.kind {
                            kind.value_label().unwrap_or_else(|| e.title.clone())
                        } else {
                            e.title.clone()
                        };
                        nodes.push(solid(
                            id,
                            rect,
                            &title,
                            if chosen {
                                GOLD
                            } else if self.group.contains(&key) {
                                [109, 166, 213]
                            } else if moved {
                                [48, 147, 133]
                            } else {
                                color
                            },
                            provisional.is_none(),
                            depth,
                            if chosen { 18 } else { 0 },
                        ));
                    }
                }
            }
        }
        let detail = if self.item_drag.is_some_and(|d| !d.valid_destination) {
            if self.overwrite {
                "INVALID OVERWRITE: TRACK / BUDGET | CANCELS".into()
            } else {
                "INVALID DROP: TRACK OR OVERLAP | RELEASE CANCELS".into()
            }
        } else if !self.fragment_preview.is_empty() {
            format!(
                "OVERWRITE {} CLIPS | {} NEW FRAGMENTS",
                self.ripple_preview.len(),
                self.fragment_preview.len()
            )
        } else if !self.ripple_preview.is_empty() {
            format!(
                "{} {} CLIPS | RELEASE TO COMMIT",
                if self.overwrite {
                    "OVERWRITE"
                } else {
                    "RIPPLE PUSH"
                },
                self.ripple_preview.len()
            )
        } else if self.group_active() {
            format!(
                "GROUP {} ITEMS | MOVE TOGETHER | DELTA {:+.6}s",
                self.group.len(),
                self.group_delta
            )
        } else {
            match &self.selected {
                Some(Select::Event(l, i)) => {
                    let e = &self.timeline.lanes[*l].events[*i];
                    let key = (*l, *i);
                    let kind = self.event_kind(key);
                    let lane = self.event_lane(key);
                    if self
                        .item_drag
                        .is_some_and(|d| d.key == key && !d.valid_destination)
                    {
                        "INCOMPATIBLE TRACK - MOVE CANCELLED ON RELEASE".into()
                    } else if self.local_times.contains_key(&key)
                        || kind != e.kind
                        || lane != key.0
                        || self.item_drag.is_some_and(|d| d.key == key)
                    {
                        let (a, b) = self.event_times(key);
                        let value = kind.value_label().unwrap_or_else(|| e.title.clone());
                        if lane != key.0
                            || self
                                .item_drag
                                .is_some_and(|d| d.key == key && d.cross_track)
                        {
                            format!("LOCAL TRACK {} | {a:.3}-{b:.3}s | {value}", lane + 1)
                        } else {
                            format!("LOCAL {a:.6}-{b:.6}s | {value}")
                        }
                    } else {
                        format!("{} | {}", e.detail, e.title)
                    }
                }
                Some(Select::Bin(l, a, b, n)) => format!(
                    "{}: {n} items / {a:.3}-{b:.3}s - ZOOM IN",
                    self.timeline.lanes[*l].title
                ),
                Some(Select::Seek(s)) => format!("Cursor {s:.6} s | {}", self.transport.label()),
                None => {
                    if let Some((a, b)) = self.range {
                        format!(
                            "RANGE {a:.6}-{b:.6}s | {:.6}s{}",
                            b - a,
                            if self.loop_enabled { " LOOP" } else { "" }
                        )
                    } else {
                        format!("{} | {}", self.transport.label(), self.timeline.clock)
                    }
                }
            }
        };
        let fallback = can_move && !body_emitted;
        let detail_width = 980 - 220 * (fallback as u16) - 260 * (can_trim as u16);
        nodes.push(solid(
            22,
            [10, 458, detail_width, 42],
            &detail,
            DARK,
            false,
            10,
            0,
        ));
        let mut control_x = 10 + detail_width + 10;
        if fallback {
            // Keep the same target alive even when dragging beyond the
            // visible time window or into a dense aggregate bin.
            let (l, i) = selected_item.expect("selected item");
            actions.insert(MOVE_ITEM, Select::Event(l, i));
            let title = if self.group_active() {
                "DRAG GROUP"
            } else if self.event_kind((l, i)).editable_value() {
                "DRAG TIME / VALUE"
            } else {
                "DRAG LOCAL MOVE"
            };
            nodes.push(solid(
                MOVE_ITEM,
                [control_x, 458, 210, 42],
                title,
                CONTROL,
                true,
                18,
                0,
            ));
            control_x += 220;
        }
        if can_trim {
            for (i, (id, title)) in [(TRIM_START, "DRAG IN"), (TRIM_END, "DRAG OUT")]
                .into_iter()
                .enumerate()
            {
                let active = self.item_drag.is_some_and(|d| d.target == id);
                nodes.push(solid(
                    id,
                    [control_x + i as u16 * 130, 458, 120, 42],
                    title,
                    if active { GOLD } else { CONTROL },
                    true,
                    18,
                    0,
                ));
            }
        }
        nodes.push(solid(
            23,
            [10, 510, 215, 40],
            &format!(
                "{:.2}-{:.2}s / track {}",
                self.first,
                last,
                self.track_offset as usize / usize::from(self.track_pitch()) + 1
            ),
            DARK,
            false,
            8,
            0,
        ));
        nodes.push(solid(
            OVERLAP_TOGGLE,
            [235, 510, 110, 40],
            if self.overwrite {
                "OVERWRITE"
            } else if self.ripple {
                "RIPPLE PUSH"
            } else if self.reject_overlap {
                "NO OVERLAP"
            } else {
                "OVERLAP OK"
            },
            if self.reject_overlap { GOLD } else { CONTROL },
            true,
            18,
            0,
        ));
        let cue_selected =
            matches!((&self.selected,self.cues),(Some(Select::Event(l,_)),Some(c)) if *l==c);
        let media_selected = selected_item.is_some_and(|key| self.media_clip(key));
        let split = self.split_target();
        let split_label = split.map_or_else(
            || "SET RANGE".to_string(),
            |(_, cut)| format!("SPLIT {cut:.2}"),
        );
        let cue_or_split = if media_selected {
            (SPLIT_RANGE, split_label.as_str())
        } else {
            (10, "CUE -")
        };
        let range_tools = media_selected && self.range.is_some() && !self.group_active();
        let lift = if range_tools {
            (LIFT_RANGE, "LIFT RANGE")
        } else {
            (9, "ADD CUE")
        };
        let extract = if range_tools {
            (EXTRACT_RANGE, "EXTRACT")
        } else {
            (11, "CUE +")
        };
        for (i, (id, title)) in [
            (
                8,
                if self.transport.playing() {
                    "PAUSE"
                } else {
                    "PLAY"
                },
            ),
            lift,
            cue_or_split,
            extract,
            (12, "UNDO"),
            (REDO, "REDO"),
        ]
        .into_iter()
        .enumerate()
        {
            let enabled = match id {
                SPLIT_RANGE => split.is_some(),
                LIFT_RANGE => self.range_edit_plan(false).is_some(),
                EXTRACT_RANGE => self.range_edit_plan(true).is_some(),
                10 | 11 => cue_selected && !self.group_active(),
                12 => !self.undo.is_empty(),
                REDO => !self.redo.is_empty(),
                _ => true,
            };
            nodes.push(solid(
                id,
                [350 + i as u16 * 107, 510, 102, 40],
                title,
                if enabled { CONTROL } else { DARK },
                enabled,
                18,
                0,
            ));
        }
        let capture = pointer::capture_marker(
            self.scrub
                .as_ref()
                .map(|_| Target(SCRUB))
                .or_else(|| self.layout_drag.map(|d| Target(d.target)))
                .or_else(|| self.item_drag.map(|d| Target(d.target))),
        )
        .expect("stable timeline control");
        self.actions = actions;
        Scene {
            revision,
            groups: vec![capture],
            nodes,
        }
    }
}
fn serve(
    browser: &mut Browser,
    mut input: impl Read,
    mut output: impl io::Write,
) -> io::Result<()> {
    browser.finish_scrub(true, false);
    browser.finish_layout(true);
    browser.finish_item_drag(true, false);
    let result = (|| {
        let mut current: Option<Scene> = None;
        while let Some(request) = pointer::read_request(&mut input)? {
            let before_generation = browser.edit_generation;
            let revision = if let Some(scene) = &current {
                match request {
                    Request::Activation(command) => {
                        let poll = scene.revision == command.revision
                            && command.node == wire::POLL_NODE
                            && scene
                                .nodes
                                .iter()
                                .any(|n| n.id == wire::POLL_NODE && !n.actionable);
                        if browser.scrub.is_some()
                            || browser.layout_drag.is_some()
                            || browser.item_drag.is_some()
                            || (!scene.actionable(command) && !poll)
                        {
                            return Err(bad("Stale or disabled timeline action"));
                        }
                        browser.activate(command.node);
                    }
                    Request::Pointer(frame) => {
                        if !frame.admitted(scene)
                            || (frame.event.target != Target(SCRUB)
                                && !item_control(frame.event.target.0)
                                && !layout_control(frame.event.target.0))
                        {
                            return Err(bad("Invalid timeline pointer"));
                        }
                        browser.pointer(frame);
                    }
                    Request::Input(frame) => {
                        if !frame.valid()
                            || frame.revision != scene.revision
                            || browser.scrub.is_some()
                            || browser.layout_drag.is_some()
                            || browser.item_drag.is_some()
                            || !matches!(
                                frame.event,
                                RootInput::Wheel { .. } | RootInput::Key { .. }
                            )
                        {
                            return Err(bad("Invalid timeline root input"));
                        }
                        browser.root_input(frame.event);
                    }
                }
                scene
                    .revision
                    .checked_add(1)
                    .ok_or_else(|| bad("Revision exhausted"))?
            } else {
                if request != Request::Activation(Command::INITIAL) {
                    return Err(bad("Initial command required"));
                }
                1
            };
            // A committed edit may abandon redo or expire the oldest undo.
            // Reclaim unreachable fragments before publishing new scene IDs;
            // transport polls and active pointer previews do not compact.
            if current.is_none() || before_generation != browser.edit_generation {
                timeline_session::compact_live_fragments(browser);
            }
            // Persist only committed generations, before acknowledging an edit.
            browser.persist()?;
            let scene = browser.scene(revision);
            wire::write_scene(&mut output, &scene)?;
            current = Some(scene);
        }
        Ok(())
    })();
    browser.finish_scrub(true, false);
    browser.finish_layout(true);
    browser.finish_item_drag(true, false);
    result
}
fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let adapter = args
        .next()
        .ok_or_else(|| bad("Explicit adapter required"))?;
    let path = PathBuf::from(
        args.next()
            .ok_or_else(|| bad("Explicit local evidence path required"))?,
    );
    let (mut audio, mut session) = (None, None);
    while let Some(flag) = args.next() {
        if flag == "--audio" && audio.is_none() {
            audio = Some(PathBuf::from(
                args.next().ok_or_else(|| bad("Expected explicit WAV"))?,
            ));
        } else if flag == "--session" && session.is_none() {
            session = Some(PathBuf::from(
                args.next()
                    .ok_or_else(|| bad("Expected explicit session directory"))?,
            ));
        } else {
            return Err(bad("Unexpected or duplicate timeline argument"));
        }
    }
    let meta = fs::symlink_metadata(&path)?;
    if meta.file_type().is_symlink() {
        return Err(bad("Linked source refused"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(bad("Reparse source refused"));
        }
    }
    let timeline = match adapter.to_str() {
        Some("--stemlab-timeline") if meta.is_dir() => stem_export(&path)?,
        Some("--stemlab-timeline") => stem_map(&load(&path)?)?,
        Some("--framerudiments-timeline") => {
            let j = load(&path)?;
            if j["schema"] == "framerudiments.timeline-interchange.v1" {
                frame_manifest(&j)?
            } else {
                frame_camera(&j)?
            }
        }
        Some("--tunemoves-timeline") => tune(&load(&path)?)?,
        _ => return Err(bad("Unknown timeline adapter")),
    };
    let mut browser = Browser::new(timeline);
    if let Some(path) = audio {
        browser.transport.set_audio(Pcm::read(&path)?)?;
    }
    if let Some(path) = session {
        let recovery = timeline_session::Session::open(
            &path,
            adapter.to_str().expect("validated adapter"),
            &mut browser,
        )?;
        browser.session = Some(recovery);
        browser.persist()?;
    }
    if let Some(host) = wyndlet_surface::attachment::Host::from_env()? {
        host.serve(|stream| {
            let result = serve(&mut browser, stream.try_clone()?, &stream);
            browser.transport.pause();
            result
        })
    } else {
        serve(&mut browser, io::stdin().lock(), io::stdout().lock())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lift_extract_and_gap_closing_are_track_local_and_atomic() {
        let mut t = Timeline::new("Range edit".into(), "Seconds".into(), 20.).unwrap();
        t.edit_step = 0.01;
        t.typed_lane(
            "Video A",
            vec![
                event(1., 9., "A", "Source", Kind::Block),
                event(11., 13., "B", "Source", Kind::Block),
            ],
            TrackRole::Video,
        )
        .unwrap();
        t.typed_lane(
            "Video B",
            vec![event(4., 5., "Other", "Source", Kind::Block)],
            TrackRole::Video,
        )
        .unwrap();
        let mut b = Browser::new(t);
        b.selected = Some(Select::Event(0, 0));
        b.range = Some((3., 6.));
        let before = b.scene(1);
        before.validate().unwrap();
        assert!(
            before
                .nodes
                .iter()
                .any(|n| n.id == LIFT_RANGE && n.actionable)
        );
        assert!(
            before
                .nodes
                .iter()
                .any(|n| n.id == EXTRACT_RANGE && n.actionable)
        );
        b.activate(LIFT_RANGE);
        assert_eq!(b.event_times((0, 0)), (1., 3.));
        assert_eq!(b.event_times((0, 2)), (6., 9.));
        assert_eq!(b.event_times((0, 1)), (11., 13.));
        assert_eq!(b.event_times((1, 0)), (4., 5.));
        assert_eq!(b.fragment_sources[&(0, 2)], (0, 0));
        assert_eq!(b.undo.len(), 1);
        b.undo_edit();
        assert_eq!(b.event_times((0, 0)), (1., 9.));
        assert!(!b.event_visible((0, 2)));
        b.redo_edit();
        assert!(b.event_visible((0, 2)));
        b.undo_edit();
        b.selected = Some(Select::Event(0, 0));
        b.range = Some((3., 6.));
        b.activate(EXTRACT_RANGE);
        assert_eq!(b.event_times((0, 0)), (1., 3.));
        assert_eq!(b.event_times((0, 3)), (3., 6.));
        assert_eq!(b.event_times((0, 1)), (8., 10.));
        assert_eq!(b.event_times((1, 0)), (4., 5.));
        assert_eq!(b.timeline.lanes[0].events[0].end, 9.);
        assert_eq!(b.undo.len(), 1);
        assert!(!b.event_visible((0, 2)));
        assert!(b.redo.is_empty());
        b.scene(2).validate().unwrap();
        b.selected = Some(Select::Event(0, 0));
        b.range = Some((6., 8.));
        assert!(b.range_edit_plan(false).is_none());
        b.activate(EXTRACT_RANGE);
        assert_eq!(b.event_times((0, 1)), (6., 8.));
        assert_eq!(b.undo.len(), 2);
        b.undo_edit();
        assert_eq!(b.event_times((0, 1)), (8., 10.));
        b.undo_edit();
        assert_eq!(b.event_times((0, 0)), (1., 9.));
        assert!(!b.event_visible((0, 3)));
        b.redo_edit();
        assert_eq!(b.event_times((0, 3)), (3., 6.));
        b.scene(3).validate().unwrap();
    }

    #[test]
    fn razor_split_keeps_identity_and_atomic_history() {
        let mut t = Timeline::new("Razor".into(), "Seconds".into(), 10.).unwrap();
        t.edit_step = 0.01;
        t.typed_lane(
            "Video A",
            vec![event(1., 7., "Clip", "Source frames", Kind::Block)],
            TrackRole::Video,
        )
        .unwrap();
        t.typed_lane("Video B", vec![], TrackRole::Video).unwrap();
        let mut b = Browser::new(t);
        b.local_lanes.insert((0, 0), 1);
        b.selected = Some(Select::Event(0, 0));
        b.range = Some((3., 5.));
        assert!(
            b.scene(1)
                .nodes
                .iter()
                .any(|n| n.id == SPLIT_RANGE && n.actionable)
        );
        b.activate(SPLIT_RANGE);
        assert_eq!(b.event_times((0, 0)), (1., 3.));
        assert_eq!(b.event_times((0, 1)), (3., 7.));
        assert_eq!(b.event_lane((0, 1)), 1);
        assert_eq!(b.fragment_sources[&(0, 1)], (0, 0));
        assert_eq!(b.timeline.lanes[0].events[0].end, 7.);
        assert_eq!(b.timeline.lanes[0].events[1].detail, "Source frames");
        assert_eq!(b.undo.len(), 1);
        b.scene(2).validate().unwrap();
        b.activate(12);
        assert_eq!(b.event_times((0, 0)), (1., 7.));
        assert!(!b.event_visible((0, 1)));
        b.activate(REDO);
        assert!(b.event_visible((0, 1)));
        assert_eq!(b.event_lane((0, 1)), 1);
        b.selected = Some(Select::Event(0, 1));
        b.range = Some((5., 6.));
        b.activate(SPLIT_RANGE);
        assert_eq!(b.fragment_sources[&(0, 2)], (0, 0));
        assert_eq!(b.event_times((0, 2)), (5., 7.));
        b.activate(12);
        assert!(!b.event_visible((0, 2)));
        b.selected = Some(Select::Event(0, 1));
        b.range = Some((6., 6.5));
        b.activate(SPLIT_RANGE);
        assert_eq!(b.event_times((0, 3)), (6., 7.));
        assert!(!b.event_visible((0, 2)));
        assert!(b.redo.is_empty());
        b.range = Some((6., 7.));
        assert!(b.split_target().is_none());
        b.scene(3).validate().unwrap();
    }

    #[test]
    fn overwrite_middle_creates_siblings_only_on_commit() {
        let mut t = Timeline::new("Middle overwrite".into(), "Seconds".into(), 12.).unwrap();
        t.edit_step = 0.01;
        t.typed_lane(
            "Video A",
            vec![event(0., 2., "Moving", "Source", Kind::Block)],
            TrackRole::Video,
        )
        .unwrap();
        t.typed_lane(
            "Video B",
            vec![event(2., 10., "Long clip", "Source", Kind::Block)],
            TrackRole::Video,
        )
        .unwrap();
        let mut b = Browser::new(t);
        b.snap_enabled = false;
        b.overwrite = true;
        b.scene(1);
        b.activate(1000);
        let frame = |kind, button, buttons, offset, modifiers| PointerFrame {
            revision: 2,
            event: wyndlet_surface::spatial_pointer::Event {
                kind,
                target: Target(MOVE_ITEM),
                related_target: None,
                sample: wyndlet_surface::spatial_pointer::Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [0.; 2],
                    canvas: [0.; 2],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers,
                    timestamp_ms: 0.,
                },
            },
            geometry: Some(pointer::HitGeometry {
                offset,
                position: [0.; 3],
                normal: [0., 0., 1.],
            }),
        };
        let pitch = f32::from(b.track_pitch());
        let down = frame(PointerKind::Down, 0, 1, [5., 5.], 1);
        assert!(down.admitted(&b.scene(2)));
        b.pointer(down);
        b.pointer(frame(PointerKind::Move, -1, 1, [265., 5. + pitch], 0));
        assert_eq!(b.event_times((1, 0)), (2., 4.));
        assert_eq!(b.fragment_preview, vec![((1, 0), (6., 10.))]);
        assert!(b.fragment_sources.is_empty());
        assert_eq!(b.timeline.lanes[1].events.len(), 1);
        b.scene(3).validate().unwrap();
        b.pointer(frame(PointerKind::Cancel, -1, 0, [265., 5. + pitch], 0));
        assert!(b.fragment_preview.is_empty() && b.undo.is_empty());
        assert_eq!(b.event_times((1, 0)), (2., 10.));
        b.pointer(down);
        b.pointer(frame(PointerKind::Up, 0, 0, [265., 5. + pitch], 0));
        assert_eq!(b.event_times((1, 1)), (6., 10.));
        assert_eq!(b.fragment_sources[&(1, 1)], (1, 0));
        assert_eq!(b.undo.len(), 1);
        assert_eq!(b.event_lane((0, 0)), 1);
        b.activate(12);
        assert!(!b.event_visible((1, 1)));
        assert_eq!(b.event_times((1, 0)), (2., 10.));
        b.activate(REDO);
        assert!(b.event_visible((1, 1)));
        assert_eq!(b.event_times((1, 1)), (6., 10.));
        assert_eq!(b.timeline.lanes[1].events[0].end, 10.);
        b.scene(4).validate().unwrap();
    }

    #[test]
    fn overwrite_trims_and_hides_without_mutating_source() {
        assert_eq!(
            Browser::overwrite_parts((2., 8.), &[(0., 4.)]),
            vec![(4., 8.)]
        );
        assert_eq!(
            Browser::overwrite_parts((2., 8.), &[(6., 9.)]),
            vec![(2., 6.)]
        );
        assert!(Browser::overwrite_parts((2., 8.), &[(0., 9.)]).is_empty());
        assert_eq!(
            Browser::overwrite_parts((2., 8.), &[(4., 6.)]),
            vec![(2., 4.), (6., 8.)]
        );
        assert_eq!(
            Browser::overwrite_parts((2., 8.), &[(0., 2.), (8., 9.)]),
            vec![(2., 8.)]
        );
        let mut t = Timeline::new("Overwrite".into(), "Seconds".into(), 12.).unwrap();
        t.edit_step = 0.01;
        t.typed_lane(
            "Video",
            vec![
                event(0., 3., "Moving", "Source", Kind::Block),
                event(4., 6., "Covered", "Source", Kind::Block),
                event(6., 9., "Trimmed", "Source", Kind::Block),
            ],
            TrackRole::Video,
        )
        .unwrap();
        let mut b = Browser::new(t);
        b.snap_enabled = false;
        for _ in 0..3 {
            b.activate(OVERLAP_TOGGLE);
        }
        assert!(b.overwrite);
        b.scene(1);
        b.activate(1000);
        let frame = |kind, button, buttons, x| PointerFrame {
            revision: 2,
            event: wyndlet_surface::spatial_pointer::Event {
                kind,
                target: Target(MOVE_ITEM),
                related_target: None,
                sample: wyndlet_surface::spatial_pointer::Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [0.; 2],
                    canvas: [0.; 2],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers: 0,
                    timestamp_ms: 0.,
                },
            },
            geometry: Some(pointer::HitGeometry {
                offset: [x, 0.],
                position: [0.; 3],
                normal: [0., 0., 1.],
            }),
        };
        let down = frame(PointerKind::Down, 0, 1, 5.);
        assert!(down.admitted(&b.scene(2)));
        b.pointer(down);
        b.pointer(frame(PointerKind::Move, -1, 1, 265.));
        assert_eq!(b.event_times((0, 0)), (4., 7.));
        assert!(!b.event_visible((0, 1)));
        assert_eq!(b.event_times((0, 2)), (7., 9.));
        assert!(b.local_times.is_empty());
        b.scene(3).validate().unwrap();
        b.pointer(frame(PointerKind::Cancel, -1, 0, 265.));
        assert!(b.event_visible((0, 1)) && b.undo.is_empty());
        b.pointer(down);
        b.pointer(frame(PointerKind::Up, 0, 0, 265.));
        assert_eq!(b.undo.len(), 1);
        assert!(!b.event_visible((0, 1)));
        assert_eq!(b.timeline.lanes[0].events[1].end, 6.);
        b.activate(12);
        assert!(b.event_visible((0, 1)) && b.local_times.is_empty());
        b.activate(REDO);
        assert!(!b.event_visible((0, 1)));
        b.scene(4).validate().unwrap();
        b.range = Some((4., 6.));
        b.toggle_group();
        assert!(!b.group.contains(&(0, 1)));
    }

    #[test]
    fn ripple_push_previews_commits_and_reverts_as_one_transaction() {
        let mut t = Timeline::new("Ripple".into(), "Seconds".into(), 12.).unwrap();
        t.edit_step = 0.01;
        t.typed_lane(
            "Video",
            vec![
                event(1., 3., "A", "Source", Kind::Block),
                event(4., 6., "B", "Source", Kind::Block),
                event(7., 8., "C", "Source", Kind::Block),
            ],
            TrackRole::Video,
        )
        .unwrap();
        let mut b = Browser::new(t);
        b.snap_enabled = false;
        b.activate(OVERLAP_TOGGLE);
        b.activate(OVERLAP_TOGGLE);
        assert!(b.ripple);
        b.scene(1);
        b.activate(1000);
        let frame = |kind, button, buttons, x| PointerFrame {
            revision: 2,
            event: wyndlet_surface::spatial_pointer::Event {
                kind,
                target: Target(MOVE_ITEM),
                related_target: None,
                sample: wyndlet_surface::spatial_pointer::Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [0.; 2],
                    canvas: [0.; 2],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers: 0,
                    timestamp_ms: 0.,
                },
            },
            geometry: Some(pointer::HitGeometry {
                offset: [x, 0.],
                position: [0.; 3],
                normal: [0., 0., 1.],
            }),
        };
        let down = frame(PointerKind::Down, 0, 1, 5.);
        assert!(down.admitted(&b.scene(2)));
        b.pointer(down);
        b.pointer(frame(PointerKind::Move, -1, 1, 200.));
        assert_eq!(b.event_times((0, 0)), (4., 6.));
        assert_eq!(b.event_times((0, 1)), (6., 8.));
        assert_eq!(b.event_times((0, 2)), (9., 10.));
        assert!(b.local_times.is_empty());
        b.scene(3).validate().unwrap();
        b.pointer(frame(PointerKind::Cancel, -1, 0, 200.));
        assert!(b.ripple_preview.is_empty() && b.undo.is_empty());
        assert_eq!(b.event_times((0, 1)), (4., 6.));
        b.pointer(down);
        b.pointer(frame(PointerKind::Up, 0, 0, 200.));
        assert_eq!(b.undo.len(), 1);
        assert_eq!(b.event_times((0, 2)), (9., 10.));
        assert_eq!(b.timeline.lanes[0].events[1].start, 4.);
        b.activate(12);
        assert!(b.local_times.is_empty());
        b.activate(REDO);
        assert_eq!(b.event_times((0, 1)), (6., 8.));
        b.activate(12);
        assert!(
            b.ripple_plan(&BTreeMap::from([((0, 0), (0, (7., 12.)))]))
                .is_none()
        );
        b.activate(OVERLAP_TOGGLE);
        assert!(b.overwrite && !b.ripple);
        b.activate(OVERLAP_TOGGLE);
        assert!(!b.overwrite && !b.ripple && !b.reject_overlap);
    }

    #[test]
    fn group_transfer_and_collision_policy_are_atomic() {
        let mut t = Timeline::new("Group tracks".into(), "Seconds".into(), 10.).unwrap();
        t.edit_step = 0.01;
        t.typed_lane(
            "Video A",
            vec![
                event(1., 2., "A", "Source", Kind::Block),
                event(3., 4., "B", "Source", Kind::Block),
            ],
            TrackRole::Video,
        )
        .unwrap();
        t.typed_lane(
            "Video B",
            vec![event(5., 6., "Stationary", "Source", Kind::Block)],
            TrackRole::Video,
        )
        .unwrap();
        t.typed_lane("MIDI", vec![], TrackRole::Midi).unwrap();
        let mut b = Browser::new(t);
        b.snap_enabled = false;
        b.range = Some((0.5, 4.5));
        b.toggle_group();
        assert_eq!(b.group.len(), 2);
        b.activate(OVERLAP_TOGGLE);
        let frame = |kind, button, buttons, offset, modifiers| PointerFrame {
            revision: 2,
            event: wyndlet_surface::spatial_pointer::Event {
                kind,
                target: Target(MOVE_ITEM),
                related_target: None,
                sample: wyndlet_surface::spatial_pointer::Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [0.; 2],
                    canvas: [0.; 2],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers,
                    timestamp_ms: 0.,
                },
            },
            geometry: Some(pointer::HitGeometry {
                offset,
                position: [0.; 3],
                normal: [0., 0., 1.],
            }),
        };
        let pitch = f32::from(b.track_pitch());
        let down = frame(PointerKind::Down, 0, 1, [5., 5.], 1);
        assert!(down.admitted(&b.scene(2)));
        b.pointer(down);
        b.pointer(frame(PointerKind::Move, -1, 1, [161., 5. + pitch], 0)); // B overlaps stationary clip
        assert!(!b.item_drag.unwrap().valid_destination);
        assert_eq!(b.event_lane((0, 0)), 0);
        b.pointer(frame(PointerKind::Up, 0, 0, [161., 5. + pitch], 0));
        assert!(b.undo.is_empty());
        b.pointer(down);
        b.pointer(frame(PointerKind::Up, 0, 0, [5., 5. + 2. * pitch], 0));
        assert!(b.undo.is_empty());
        b.pointer(down);
        b.pointer(frame(PointerKind::Move, -1, 1, [83., 5. + pitch], 0)); // B touches at 5
        assert_eq!(b.event_lane((0, 0)), 1);
        assert_eq!(b.event_lane((0, 1)), 1);
        assert_eq!(b.event_times((0, 1)), (4., 5.));
        assert!(b.local_lanes.is_empty());
        b.scene(3).validate().unwrap();
        b.pointer(frame(PointerKind::Cancel, -1, 0, [83., 5. + pitch], 0));
        assert!(b.local_lanes.is_empty() && b.undo.is_empty());
        b.pointer(down);
        b.pointer(frame(PointerKind::Up, 0, 0, [83., 5. + pitch], 0));
        assert_eq!(b.local_lanes.len(), 2);
        assert_eq!(b.undo.len(), 1);
        assert_eq!(b.event_times((0, 0)), (2., 3.));
        b.activate(12);
        assert!(b.local_lanes.is_empty() && b.local_times.is_empty());
        b.activate(REDO);
        assert_eq!(b.event_lane((0, 1)), 1);
        assert_eq!(b.event_times((0, 1)), (4., 5.));
        assert_eq!(b.timeline.lanes[0].events[1].start, 3.);
        b.scene(4).validate().unwrap();
    }

    #[test]
    fn cross_track_drag_preserves_source_key_and_rejects_wrong_role() {
        let mut t = Timeline::new("Transfer".into(), "Seconds".into(), 10.).unwrap();
        t.edit_step = 0.01;
        t.typed_lane(
            "MIDI A",
            vec![event(2., 4., "Note", "Source", Kind::Note(60))],
            TrackRole::Midi,
        )
        .unwrap();
        t.typed_lane("MIDI B", vec![], TrackRole::Midi).unwrap();
        t.typed_lane("Audio", vec![], TrackRole::Audio).unwrap();
        let mut b = Browser::new(t);
        b.snap_enabled = false;
        b.scene(1);
        b.activate(1000);
        let frame = |kind, button, buttons, offset, modifiers| PointerFrame {
            revision: 2,
            event: wyndlet_surface::spatial_pointer::Event {
                kind,
                target: Target(MOVE_ITEM),
                related_target: None,
                sample: wyndlet_surface::spatial_pointer::Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [0.; 2],
                    canvas: [0.; 2],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers,
                    timestamp_ms: 0.,
                },
            },
            geometry: Some(pointer::HitGeometry {
                offset,
                position: [0.; 3],
                normal: [0., 0., 1.],
            }),
        };
        let pitch = f32::from(b.track_pitch());
        let down = frame(PointerKind::Down, 0, 1, [5., 5.], 1);
        let scene = b.scene(2);
        scene.validate().unwrap();
        assert!(down.admitted(&scene));
        b.pointer(down);
        b.pointer(frame(PointerKind::Move, -1, 1, [83., 5. + pitch], 0));
        assert_eq!(b.event_lane((0, 0)), 1);
        assert_eq!(b.event_times((0, 0)), (3., 5.));
        assert_eq!(b.event_kind((0, 0)), Kind::Note(60));
        assert!(b.local_lanes.is_empty());
        let preview = b.scene(3);
        preview.validate().unwrap();
        assert_eq!(
            pointer::capture_intent(&preview).unwrap(),
            pointer::CaptureIntent::Requested(Target(MOVE_ITEM))
        );
        b.pointer(frame(PointerKind::Cancel, -1, 0, [83., 5. + pitch], 0));
        assert_eq!(b.event_lane((0, 0)), 0);
        assert!(b.undo.is_empty());
        b.pointer(down);
        b.pointer(frame(PointerKind::Up, 0, 0, [83., 5. + 2. * pitch], 0));
        assert_eq!(b.event_lane((0, 0)), 0);
        assert_eq!(b.event_times((0, 0)), (2., 4.));
        assert!(b.undo.is_empty());
        b.pointer(down);
        b.pointer(frame(PointerKind::Up, 0, 0, [83., 5. + pitch], 0));
        assert_eq!(b.event_lane((0, 0)), 1);
        assert_eq!(b.event_times((0, 0)), (3., 5.));
        assert_eq!(b.undo.len(), 1);
        assert_eq!(b.timeline.lanes[0].events[0].start, 2.);
        assert!(b.timeline.lanes[1].events.is_empty());
        b.activate(12);
        assert_eq!(b.event_lane((0, 0)), 0);
        assert_eq!(b.event_times((0, 0)), (2., 4.));
        b.activate(REDO);
        assert_eq!(b.event_lane((0, 0)), 1);
        assert_eq!(b.event_times((0, 0)), (3., 5.));
        let scene = b.scene(4);
        scene.validate().unwrap();
        assert_eq!(scene.nodes.iter().filter(|n| n.id == 1000).count(), 1);
        b.activate(1000);
        assert_eq!(b.selected_item(), Some((0, 0)));
        b.pointer(down);
        b.pointer(frame(PointerKind::Up, 0, 0, [5., 5. - pitch], 0));
        assert_eq!(b.event_lane((0, 0)), 0);
        assert!(b.local_lanes.is_empty());
        assert_eq!(b.event_times((0, 0)), (3., 5.));
        b.scene(5).validate().unwrap();
    }

    #[test]
    fn range_group_drag_is_atomic_and_keeps_spacing() {
        let mut t = Timeline::new("Group".into(), "Seconds".into(), 10.).unwrap();
        t.edit_step = 0.01;
        t.lane("Clips", vec![event(2., 4., "Clip", "Source", Kind::Block)])
            .unwrap();
        t.lane(
            "MIDI",
            vec![
                event(3., 3.5, "Note", "Source", Kind::Note(60)),
                event(5., 5., "Edge", "Source", Kind::Point),
            ],
        )
        .unwrap();
        t.lane(
            "Wave",
            vec![event(1., 4., "Wave", "Display", Kind::Wave(0.5))],
        )
        .unwrap();
        let mut b = Browser::new(t);
        b.snap_enabled = false;
        b.transport.seek(4.5);
        b.activate(9);
        let cue = (b.cues.unwrap(), 0);
        b.selected = None;
        b.range = Some((1., 5.));
        b.activate(GROUP_TOGGLE);
        assert_eq!(b.group.len(), 3);
        assert!(b.group.contains(&cue));
        assert!(!b.group.contains(&(1, 1)));
        assert!(!b.group.contains(&(2, 0)));
        let frame = |kind, button, buttons, offset| PointerFrame {
            revision: 1,
            event: wyndlet_surface::spatial_pointer::Event {
                kind,
                target: Target(MOVE_ITEM),
                related_target: None,
                sample: wyndlet_surface::spatial_pointer::Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [0.; 2],
                    canvas: [0.; 2],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers: 0,
                    timestamp_ms: 0.,
                },
            },
            geometry: Some(pointer::HitGeometry {
                offset,
                position: [0.; 3],
                normal: [0., 0., 1.],
            }),
        };
        let scene = b.scene(1);
        scene.validate().unwrap();
        let down = frame(PointerKind::Down, 0, 1, [10., 10.]);
        assert!(down.admitted(&scene));
        let history = b.undo.len();
        b.pointer(down);
        b.pointer(frame(PointerKind::Move, -1, 1, [166., -50.]));
        assert_eq!(b.event_times((0, 0)), (4., 6.));
        assert_eq!(b.event_times((1, 0)), (5., 5.5));
        assert_eq!(b.event_times(cue), (6.5, 6.5));
        assert_eq!(b.event_kind((1, 0)), Kind::Note(60));
        assert!(b.local_times.is_empty());
        assert_eq!(b.undo.len(), history);
        assert_eq!(
            pointer::capture_intent(&b.scene(2)).unwrap(),
            pointer::CaptureIntent::Requested(Target(MOVE_ITEM))
        );
        b.pointer(frame(PointerKind::Cancel, -1, 0, [166., -50.]));
        assert_eq!(b.event_times((0, 0)), (2., 4.));
        assert_eq!(b.event_times(cue), (4.5, 4.5));
        assert_eq!(b.undo.len(), history);
        assert!(b.group_before.is_empty());
        b.pointer(down);
        b.pointer(frame(PointerKind::Up, 0, 0, [166., -50.]));
        assert_eq!(b.event_times((0, 0)), (4., 6.));
        assert_eq!(b.undo.len(), history + 1);
        assert_eq!(b.timeline.lanes[0].events[0].start, 2.);
        b.activate(12);
        assert_eq!(b.event_times((0, 0)), (2., 4.));
        assert_eq!(b.event_times(cue), (4.5, 4.5));
        b.activate(REDO);
        assert_eq!(b.event_times((0, 0)), (4., 6.));
        assert_eq!(b.event_times(cue), (6.5, 6.5));
        b.scene(3).validate().unwrap();
    }

    #[test]
    fn range_group_refuses_unbounded_selection() {
        let mut t = Timeline::new("Dense".into(), "Seconds".into(), 10.).unwrap();
        t.lane(
            "Points",
            (0..257)
                .map(|i| {
                    event(
                        i as f64 / 100.,
                        i as f64 / 100.,
                        "Point",
                        "Source",
                        Kind::Point,
                    )
                })
                .collect(),
        )
        .unwrap();
        let mut b = Browser::new(t);
        b.range = Some((0., 3.));
        b.activate(GROUP_TOGGLE);
        assert!(b.group.is_empty() && b.group_overflow);
        b.range = Some((0., 1.));
        b.activate(GROUP_TOGGLE);
        assert_eq!(b.group.len(), 100);
        assert!(!b.group_overflow);
        b.scene(1).validate().unwrap();
    }

    #[test]
    fn typed_vertical_edits_are_bounded_and_atomic_with_time() {
        assert_eq!(Kind::Note(60).vertical(-100., 132), Kind::Note(127));
        assert_eq!(Kind::Note(60).vertical(100., 132), Kind::Note(0));
        assert_eq!(Kind::Gain(-10.).vertical(-115., 132), Kind::Gain(12.));
        assert_eq!(Kind::Gain(-10.).vertical(115., 132), Kind::Gain(-96.));
        assert_eq!(Kind::Balance(0.).vertical(115., 132), Kind::Balance(-1.));
        assert_eq!(Kind::Value(0.5).vertical(-115., 132), Kind::Value(0.5));
        assert_eq!(
            Kind::Zoom(1.).vertical(-115., 132),
            Kind::Zoom(2f64.powi(24))
        );
        assert_eq!(Kind::Zoom(1e12).vertical(-115., 132), Kind::Zoom(1e12));
        assert_eq!(Kind::Note(60).vertical(f32::NAN, 132), Kind::Note(60));
        let mut t = Timeline::new("Notes".into(), "Seconds".into(), 10.).unwrap();
        t.edit_step = 0.01;
        t.lane(
            "MIDI",
            vec![event(2., 4., "Note 60", "Original", Kind::Note(60))],
        )
        .unwrap();
        let mut b = Browser::new(t);
        b.snap_enabled = false;
        b.scene(1);
        b.activate(1000);
        let frame = |kind, button, buttons, offset| PointerFrame {
            revision: 2,
            event: wyndlet_surface::spatial_pointer::Event {
                kind,
                target: Target(MOVE_ITEM),
                related_target: None,
                sample: wyndlet_surface::spatial_pointer::Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [0.; 2],
                    canvas: [0.; 2],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers: 0,
                    timestamp_ms: 0.,
                },
            },
            geometry: Some(pointer::HitGeometry {
                offset,
                position: [0.; 3],
                normal: [0., 0., 1.],
            }),
        };
        let scene = b.scene(2);
        let down = frame(PointerKind::Down, 0, 1, [0., 0.]);
        assert!(down.admitted(&scene));
        b.pointer(down);
        b.pointer(frame(PointerKind::Move, -1, 1, [78., -10.]));
        assert_eq!(b.event_times((0, 0)), (3., 5.));
        assert_eq!(b.event_kind((0, 0)), Kind::Note(73));
        assert!(b.local_times.is_empty() && b.local_values.is_empty());
        b.scene(3).validate().unwrap();
        b.pointer(frame(PointerKind::Cancel, -1, 0, [78., -10.]));
        assert_eq!(b.event_kind((0, 0)), Kind::Note(60));
        assert!(b.undo.is_empty());
        b.pointer(down);
        b.pointer(frame(PointerKind::Up, 0, 0, [78., -10.]));
        assert_eq!(b.undo.len(), 1);
        assert_eq!(b.event_times((0, 0)), (3., 5.));
        assert_eq!(b.event_kind((0, 0)), Kind::Note(73));
        assert_eq!(b.timeline.lanes[0].events[0].kind, Kind::Note(60));
        assert_eq!(b.timeline.lanes[0].events[0].start, 2.);
        b.activate(12);
        assert_eq!(b.event_times((0, 0)), (2., 4.));
        assert_eq!(b.event_kind((0, 0)), Kind::Note(60));
        b.activate(REDO);
        assert_eq!(b.event_times((0, 0)), (3., 5.));
        assert_eq!(b.event_kind((0, 0)), Kind::Note(73));
        b.scene(4).validate().unwrap();
    }

    #[test]
    fn local_item_drag_is_transactional_and_source_stays_immutable() {
        let mut t = Timeline::new("Local edits".into(), "Seconds".into(), 10.).unwrap();
        t.edit_step = 0.01;
        t.lane(
            "Clips",
            vec![event(2., 4., "Clip", "Source frames", Kind::Block)],
        )
        .unwrap();
        t.lane(
            "Markers",
            vec![event(5.05, 5.05, "Marker", "Source", Kind::Point)],
        )
        .unwrap();
        let mut b = Browser::new(t);
        b.scene(1);
        b.activate(1000);
        let frame = |kind, button, buttons, offset| PointerFrame {
            revision: 2,
            event: wyndlet_surface::spatial_pointer::Event {
                kind,
                target: Target(MOVE_ITEM),
                related_target: None,
                sample: wyndlet_surface::spatial_pointer::Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [0.; 2],
                    canvas: [0.; 2],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers: 0,
                    timestamp_ms: 0.,
                },
            },
            geometry: Some(pointer::HitGeometry {
                offset: [offset, 0.],
                position: [0.; 3],
                normal: [0., 0., 1.],
            }),
        };
        let scene = b.scene(2);
        scene.validate().unwrap();
        let down = frame(PointerKind::Down, 0, 1, 50.);
        assert!(down.admitted(&scene));
        b.pointer(down);
        b.pointer(frame(PointerKind::Move, -1, 1, 284.));
        assert!(
            (b.event_times((0, 0)).0 - 5.05).abs() < 1e-9
                && (b.event_times((0, 0)).1 - 7.05).abs() < 1e-9
        );
        assert!(b.local_times.is_empty());
        assert_eq!(
            pointer::capture_intent(&b.scene(3)).unwrap(),
            pointer::CaptureIntent::Requested(Target(MOVE_ITEM))
        );
        b.pointer(frame(PointerKind::Cancel, -1, 0, 284.));
        assert_eq!(b.event_times((0, 0)), (2., 4.));
        assert!(b.undo.is_empty());
        b.pointer(down);
        b.pointer(frame(PointerKind::Up, 0, 0, 284.));
        assert!(
            (b.event_times((0, 0)).0 - 5.05).abs() < 1e-9
                && (b.event_times((0, 0)).1 - 7.05).abs() < 1e-9
        );
        assert_eq!(b.undo.len(), 1);
        assert_eq!(b.timeline.lanes[0].events[0].start, 2.);
        assert_eq!(b.timeline.lanes[0].events[0].detail, "Source frames");
        b.scene(4).validate().unwrap();
        b.activate(12);
        assert!(b.local_times.is_empty());
        assert_eq!(b.event_times((0, 0)), (2., 4.));
        assert_eq!(b.item_preview((2., 4.), 10000.), (8., 10.));
        assert_eq!(b.item_preview((2., 4.), -10000.), (0., 2.));
        b.activate(REDO);
        assert!((b.event_times((0, 0)).0 - 5.05).abs() < 1e-9);
        b.activate(12);
        assert_eq!(b.event_times((0, 0)), (2., 4.));
    }

    #[test]
    fn trim_controls_are_transactional_and_redo_is_invalidated_by_new_edits() {
        let mut t = Timeline::new("Trim".into(), "Seconds".into(), 10.).unwrap();
        t.edit_step = 0.01;
        t.lane("Clips", vec![event(2., 6., "Clip", "Source", Kind::Block)])
            .unwrap();
        let mut b = Browser::new(t);
        b.snap_enabled = false;
        b.scene(1);
        b.activate(1000);
        let scene = b.scene(2);
        scene.validate().unwrap();
        assert!(
            scene
                .nodes
                .iter()
                .any(|n| n.id == MOVE_ITEM && n.rect[1] >= TRACK_TOP && n.rect[1] < TRACK_BOTTOM)
        );
        let frame = |target, kind, button, buttons, offset| PointerFrame {
            revision: 2,
            event: wyndlet_surface::spatial_pointer::Event {
                kind,
                target: Target(target),
                related_target: None,
                sample: wyndlet_surface::spatial_pointer::Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [0.; 2],
                    canvas: [0.; 2],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers: 0,
                    timestamp_ms: 0.,
                },
            },
            geometry: Some(pointer::HitGeometry {
                offset: [offset, 0.],
                position: [0.; 3],
                normal: [0., 0., 1.],
            }),
        };
        let down = frame(TRIM_START, PointerKind::Down, 0, 1, 10.);
        assert!(down.admitted(&scene));
        b.pointer(down);
        b.pointer(frame(TRIM_START, PointerKind::Move, -1, 1, 88.));
        assert_eq!(b.event_times((0, 0)), (3., 6.));
        assert!(b.local_times.is_empty());
        assert_eq!(
            pointer::capture_intent(&b.scene(3)).unwrap(),
            pointer::CaptureIntent::Requested(Target(TRIM_START))
        );
        // Unrelated lifecycle events cannot cancel another captured control.
        b.pointer(frame(TRIM_END, PointerKind::Cancel, -1, 0, 88.));
        assert!(b.item_drag.is_some());
        b.pointer(frame(TRIM_START, PointerKind::Cancel, -1, 0, 88.));
        assert_eq!(b.event_times((0, 0)), (2., 6.));
        assert!(b.undo.is_empty());
        b.pointer(down);
        b.pointer(frame(TRIM_START, PointerKind::Up, 0, 0, 88.));
        assert_eq!(b.event_times((0, 0)), (3., 6.));
        assert_eq!(b.undo.len(), 1);
        b.activate(12);
        assert_eq!(b.event_times((0, 0)), (2., 6.));
        b.activate(REDO);
        assert_eq!(b.event_times((0, 0)), (3., 6.));
        b.activate(12);
        assert_eq!(b.redo.len(), 1);
        b.scene(4);
        b.activate(1000);
        b.pointer(frame(TRIM_END, PointerKind::Down, 0, 1, 100.));
        b.pointer(frame(TRIM_END, PointerKind::Up, 0, 0, 22.));
        assert_eq!(b.event_times((0, 0)), (2., 5.));
        assert!(b.redo.is_empty());
        assert_eq!(b.timeline.lanes[0].events[0].end, 6.);
        let (a, z) = b.trim_preview(TRIM_START, (2., 6.), 1e6);
        assert!(a >= 2. && z == 6. && z - a >= 0.009999);
        assert_eq!(b.trim_preview(TRIM_END, (2., 6.), 10000.), (2., 6.));
        b.first = 8.;
        b.span = 2.;
        let offscreen = b.scene(5);
        offscreen.validate().unwrap();
        assert!(
            offscreen
                .nodes
                .iter()
                .any(|n| n.id == MOVE_ITEM && n.rect[1] == 458)
        );
    }

    #[test]
    fn range_drag_snaps_and_restores_on_cancel() {
        let mut t = Timeline::new("Ranges".into(), "Seconds".into(), 10.).unwrap();
        t.edit_step = 0.01;
        t.lane(
            "Beats",
            vec![
                event(2.05, 2.05, "Beat", "Saved", Kind::Point),
                event(7.0, 7.0, "Beat", "Saved", Kind::Point),
            ],
        )
        .unwrap();
        t.lane(
            "Envelope",
            vec![event(4.05, 4.05, "Wave", "Display", Kind::Wave(0.5))],
        )
        .unwrap();
        let mut b = Browser::new(t);
        let frame = |kind, button, buttons, offset, mods| PointerFrame {
            revision: 1,
            event: wyndlet_surface::spatial_pointer::Event {
                kind,
                target: Target(SCRUB),
                related_target: None,
                sample: wyndlet_surface::spatial_pointer::Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [0.; 2],
                    canvas: [0.; 2],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers: mods,
                    timestamp_ms: 0.,
                },
            },
            geometry: Some(pointer::HitGeometry {
                offset: [offset, 0.],
                position: [0.; 3],
                normal: [0., 0., 1.],
            }),
        };
        assert_eq!(b.pointer_time(156.), 2.05);
        assert_eq!(b.pointer_time(312.), 4.0); // display envelope is not a snap point
        b.pointer(frame(PointerKind::Down, 0, 1, 546., 1));
        b.pointer(frame(PointerKind::Move, -1, 1, 156., 0)); // modifiers latched at press
        assert_eq!(b.range, Some((2.05, 7.0)));
        assert_eq!(b.cursor, 0.);
        let scene = b.scene(2);
        scene.validate().unwrap();
        assert_eq!(
            pointer::capture_intent(&scene).unwrap(),
            pointer::CaptureIntent::Requested(Target(SCRUB))
        );
        b.pointer(frame(PointerKind::Up, 0, 0, 156., 0));
        b.activate(LOOP_TOGGLE);
        assert!(b.loop_enabled);
        b.pointer(frame(PointerKind::Down, 0, 1, 312., 1));
        b.pointer(frame(PointerKind::Cancel, -1, 0, 0., 0));
        assert_eq!(b.range, Some((2.05, 7.0)));
        assert!(b.loop_enabled);
        b.activate(SNAP_TOGGLE);
        assert_eq!(b.pointer_time(156.), 2.0);
        b.activate(RANGE_CLEAR);
        assert!(b.range.is_none() && !b.loop_enabled);
        b.scene(3).validate().unwrap();
    }

    #[test]
    fn looping_restarts_after_transport_end_and_clear_stops_wrapping() {
        let t = Timeline::new("Loop".into(), "Seconds".into(), 10.).unwrap();
        let mut b = Browser::new(t);
        b.range = Some((2., 4.));
        b.activate(LOOP_TOGGLE);
        b.transport.seek(8.);
        b.activate(8);
        assert!(b.transport.playing());
        assert!((2. ..4.).contains(&b.transport.pos()));
        // Simulate a delayed poll beyond the selected end; no sleeping needed.
        b.transport.seek(5.);
        let at = b.tick_transport();
        assert!((2.9..4.).contains(&at));
        b.activate(RANGE_CLEAR);
        b.transport.seek(5.);
        assert!(b.tick_transport() >= 5.);
        b.transport.pause();
        // The same wrap calculation handles a natural end at duration.
        assert_eq!(Browser::loop_restart((9., 10.), 10.), Some(9.));
        assert_eq!(Browser::loop_restart((2., 4.), 5.), Some(3.));
        assert_eq!(Browser::loop_restart((2., 4.), 9.), Some(3.));
        assert_eq!(Browser::loop_restart((2., 4.), 1.), Some(2.));
        assert_eq!(Browser::loop_restart((2., 4.), 3.), None);
    }

    #[test]
    fn track_viewport_preserves_budget_and_clips_partial_rows() {
        let mut t = Timeline::new("Tracks".into(), "Seconds".into(), 100.).unwrap();
        for i in 0..12 {
            t.lane(
                format!("Lane {i}"),
                (0..100)
                    .map(|j| event(j as f64, j as f64, "Beat", "Observed", Kind::Point))
                    .collect(),
            )
            .unwrap();
        }
        let mut b = Browser::new(t);
        for height in [72, 100, 132, 200, 264] {
            b.track_height = height;
            for width in [140, 200, 350] {
                b.header_width = width;
                for offset in [0., 11.5, 72., 153.25, 400., 99999.] {
                    b.scroll_tracks(offset);
                    let scene = b.scene(1);
                    scene.validate().unwrap();
                    assert!(scene.nodes.len() <= wire::MAX_NODES);
                    assert!(b.track_offset <= b.track_view().max_offset() as f64);
                    let ruler = scene.nodes.iter().find(|n| n.id == SCRUB).unwrap();
                    assert_eq!(ruler.rect, [width, 132, TIMELINE_RIGHT - width, 24]);
                    for n in scene.nodes.iter().filter(|n| {
                        (40..=45).contains(&n.id) || (1000..=100_000_059).contains(&n.id)
                    }) {
                        assert!(n.rect[1] >= TRACK_TOP && n.rect[1] + n.rect[3] <= TRACK_BOTTOM);
                    }
                }
            }
        }
        b.header_width = 200;
        b.track_height = 132;
        b.scroll_tracks(0.);
        b.reveal_track(11);
        assert!(b.visible_tracks().iter().any(|(lane, _)| *lane == 11));
    }

    #[test]
    fn layout_drag_capture_commit_and_cancel() {
        let mut t = Timeline::new("Layout".into(), "Seconds".into(), 100.).unwrap();
        for i in 0..12 {
            t.lane(format!("Lane {i}"), vec![]).unwrap();
        }
        let mut b = Browser::new(t);
        let frame = |target, kind, button, buttons, offset| PointerFrame {
            revision: 1,
            event: wyndlet_surface::spatial_pointer::Event {
                kind,
                target: Target(target),
                related_target: None,
                sample: wyndlet_surface::spatial_pointer::Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [0.; 2],
                    canvas: [0.; 2],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers: 0,
                    timestamp_ms: 0.,
                },
            },
            geometry: Some(pointer::HitGeometry {
                offset,
                position: [0.; 3],
                normal: [0., 0., 1.],
            }),
        };
        let initial = b.scene(1);
        let down = frame(HEADER_SPLIT, PointerKind::Down, 0, 1, [5., 40.]);
        assert!(down.admitted(&initial));
        b.pointer(down);
        assert_eq!(
            pointer::capture_intent(&b.scene(2)).unwrap(),
            pointer::CaptureIntent::Requested(Target(HEADER_SPLIT))
        );
        b.pointer(frame(HEADER_SPLIT, PointerKind::Move, -1, 1, [105., 40.]));
        assert_eq!(b.header_width, 300);
        b.pointer(frame(HEADER_SPLIT, PointerKind::Cancel, -1, 0, [105., 40.]));
        assert_eq!(b.header_width, 200);
        assert_eq!(
            pointer::capture_intent(&b.scene(3)).unwrap(),
            pointer::CaptureIntent::Released
        );
        b.pointer(frame(TRACK_HEIGHT, PointerKind::Down, 0, 1, [0., 10.]));
        b.pointer(frame(TRACK_HEIGHT, PointerKind::Up, 0, 0, [150., 10.]));
        assert_eq!(b.track_height, 264);
        b.pointer(frame(TRACK_SCROLL, PointerKind::Down, 0, 1, [5., 30.]));
        b.pointer(frame(TRACK_SCROLL, PointerKind::Move, -1, 1, [5., 999.]));
        assert_eq!(b.track_offset, b.track_view().max_offset() as f64);
        b.pointer(frame(
            TRACK_SCROLL,
            PointerKind::LostCapture,
            -1,
            0,
            [5., 999.],
        ));
        assert_eq!(b.track_offset, 0.);
        assert!(b.layout_drag.is_none());
        b.scene(4).validate().unwrap();
    }

    #[test]
    fn continuous_timeline_inputs_are_bounded_and_revision_checked() {
        let mut t = Timeline::new("Test".into(), "Seconds".into(), 100.).unwrap();
        t.edit_step = 0.01;
        for i in 0..8 {
            t.lane(format!("Lane {i}"), vec![]).unwrap();
        }
        let mut b = Browser::new(t);
        let key = |key| RootInput::Key {
            key,
            down: true,
            repeat: false,
            modifiers: 0,
        };
        b.root_input(key(NavigationKey::End));
        assert_eq!(b.cursor, 100.);
        b.root_input(key(NavigationKey::Home));
        assert_eq!(b.cursor, 0.);
        b.root_input(RootInput::Wheel {
            region: ScrollRegion::Gallery,
            mode: DeltaMode::Line,
            delta: [0., -4.],
            client: [0.; 2],
            modifiers: 1,
        });
        assert_eq!(b.span, 50.);
        b.root_input(RootInput::Wheel {
            region: ScrollRegion::Gallery,
            mode: DeltaMode::Line,
            delta: [12., 0.],
            client: [0.; 2],
            modifiers: 0,
        });
        assert_eq!(b.first, 50.);
        b.root_input(RootInput::Wheel {
            region: ScrollRegion::Tree,
            mode: DeltaMode::Line,
            delta: [0., 32.],
            client: [0.; 2],
            modifiers: 0,
        });
        assert_eq!(b.page, 3);
        let scene = b.scene(1);
        scene.validate().unwrap();
        let frame = |kind, button, buttons, offset| PointerFrame {
            revision: 1,
            event: wyndlet_surface::spatial_pointer::Event {
                kind,
                target: Target(SCRUB),
                related_target: None,
                sample: wyndlet_surface::spatial_pointer::Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [0.; 2],
                    canvas: [0.; 2],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers: 0,
                    timestamp_ms: 0.,
                },
            },
            geometry: Some(pointer::HitGeometry {
                offset: [offset, 0.],
                position: [0.; 3],
                normal: [0., 0., 1.],
            }),
        };
        let down = frame(PointerKind::Down, 0, 1, 390.);
        assert!(down.admitted(&scene));
        b.pointer(down);
        assert_eq!(b.cursor, 75.);
        assert_eq!(
            pointer::capture_intent(&b.scene(2)).unwrap(),
            pointer::CaptureIntent::Requested(Target(SCRUB))
        );
        b.pointer(frame(PointerKind::Move, -1, 1, 2000.));
        assert_eq!(b.cursor, 100.);
        b.pointer(frame(PointerKind::Cancel, -1, 0, 0.));
        assert_eq!(b.cursor, 0.);
        assert!(b.scrub.is_none());
        b.pointer(down);
        b.pointer(frame(PointerKind::Up, 0, 0, 0.));
        assert_eq!(b.cursor, 50.);
        assert_eq!(
            pointer::capture_intent(&b.scene(3)).unwrap(),
            pointer::CaptureIntent::Released
        );
        let mut input = Vec::new();
        pointer::write_request(&mut input, Request::Activation(Command::INITIAL)).unwrap();
        pointer::write_request(
            &mut input,
            Request::Input(pointer::InputFrame {
                revision: 9,
                event: key(NavigationKey::Home),
            }),
        )
        .unwrap();
        assert!(serve(&mut b, input.as_slice(), Vec::new()).is_err());
    }

    #[test]
    fn corrected_frames_are_authoritative_and_beat_one_is_not_first_anchor() {
        let hash = "a".repeat(64);
        let doc = json!({"schema":"stemlab.beat-timeline.v1","pips_per_beat":64,
            "source_audio":{"sha256":hash,"sample_rate":48000,"num_frames":480000,"num_channels":2},
            "consensus_sha256":"b".repeat(64),"origin_beat":1,"review_status":"estimated",
            "beats":[{"frame":2400,"beat":0},{"frame":26400,"beat":1},{"frame":55200,"beat":2}]});
        let t = stem_map(&doc).unwrap();
        assert_eq!(t.lanes[0].events[0].detail, "sample 2400 / pip -64");
        assert_eq!(t.lanes[0].events[1].title, "BEAT 1");
        assert_eq!(t.lanes[1].events[0].title, "120.00 BPM");
        assert_eq!(t.lanes[1].events[1].title, "100.00 BPM");
        let mut browser = Browser::new(t);
        browser.scene(1).validate().unwrap();
        browser.activate(1001);
        let selected = browser.scene(2);
        selected.validate().unwrap();
        assert!(
            selected
                .nodes
                .iter()
                .any(|n| n.id == MOVE_ITEM && n.elevation == 18)
        );
        assert!(
            selected
                .nodes
                .iter()
                .any(|n| n.id == 22 && n.label.contains("sample 26400"))
        );
    }

    #[test]
    fn rational_interchange_transition_does_not_extend_programme() {
        let doc = json!({"schema":"framerudiments.timeline-interchange.v1","name":"Edit","fps":[30000,1001],"tracks":[{"id":"V1","kind":"video","items":[{"type":"clip","duration_frames":150},{"type":"transition","in_frames":15,"out_frames":15,"style":"dissolve"},{"type":"clip","duration_frames":150}]}]});
        let t = frame_manifest(&doc).unwrap();
        assert!((t.duration - 10.01).abs() < 1e-10);
        assert_eq!(t.lanes[1].events[0].detail, "cut 150 / 15+15 frames");
        assert!((t.lanes[1].events[0].start - 4.5045).abs() < 1e-10);
        let mut browser = Browser::new(t);
        browser.scene(1).validate().unwrap();
        browser.activate(2);
        browser.scene(2).validate().unwrap();
    }

    #[test]
    fn midi_pitches_have_distinct_solid_heights_and_read_only_detail() {
        let doc = json!({"schema_version":1,"project_id":"fixture","revision":2,"title":"Score","duration_seconds":2,"lanes":[{"id":"notes","title":"Notes","kind":"midi","content":{"type":"notes","items":[{"start":0,"end":0.5,"value":24,"start_tick":0,"end_tick":480},{"start":0.7,"end":1.2,"value":84,"start_tick":672,"end_tick":1152}]}}],"grid":[{"time":0},{"time":1}]});
        let mut browser = Browser::new(tune(&doc).unwrap());
        let scene = browser.scene(1);
        scene.validate().unwrap();
        let a = scene.nodes.iter().find(|n| n.id == 1000).unwrap();
        let b = scene.nodes.iter().find(|n| n.id == 1001).unwrap();
        assert!(a.rect[1] > b.rect[1] && a.depth < b.depth);
        browser.activate(1001);
        let selected = browser.scene(2);
        selected.validate().unwrap();
        assert!(
            selected
                .nodes
                .iter()
                .any(|n| n.id == 22 && n.label.contains("ticks 672..1152"))
        );
    }

    #[test]
    fn dense_lanes_fit_the_wire_budget_at_all_zoom_levels() {
        let mut timeline = Timeline::new("Dense".into(), "Seconds".into(), 100.).unwrap();
        for lane in 0..4 {
            timeline
                .lane(
                    format!("Lane {lane}"),
                    (0..1000)
                        .map(|i| {
                            event(
                                i as f64 / 10.,
                                i as f64 / 10.,
                                "Point",
                                "Observed",
                                Kind::Point,
                            )
                        })
                        .collect(),
                )
                .unwrap();
        }
        let mut browser = Browser::new(timeline);
        for revision in 1..40 {
            browser.scene(revision).validate().unwrap();
            browser.activate([2, 2, 5, 3, 7, 6, 4, 1][revision as usize % 8]);
        }
    }
}
