//! Source-projection-bound recovery for explicitly selected local edit sessions.
//! Only committed state is persisted; transient drag state and history are not.
use super::*;
use serde::{Deserialize, Serialize};
use std::io::Write;

const SCHEMA: &str = "wyndlet.timeline-session.v1";
const SLOTS: [&str; 2] = ["snapshot-a.json", "snapshot-b.json"];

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
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    checksum: String,
    payload: String,
}

fn json_error(e: serde_json::Error) -> io::Error { bad(format!("Session JSON: {e}")) }

fn regular(path: &Path, directory: bool) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) || meta.file_type().is_symlink() {
        return Err(bad("Session must use regular files and a real directory"));
    }
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return Err(bad("Session reparse point refused")); }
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

impl Snapshot {
    fn capture(browser: &Browser, source: String, sequence: u64) -> Self {
        Self {
            schema: SCHEMA.into(), source, sequence,
            fragments: browser.fragment_sources.iter().map(|(&k,&v)|(k,v)).collect(),
            times: browser.local_times.iter().map(|(&k,&v)|(k,v)).collect(),
            values: browser.local_values.iter().map(|(&k,&v)|(k,v)).collect(),
            lanes: browser.local_lanes.iter().map(|(&k,&v)|(k,v)).collect(),
            cues: browser.cues.map(|l| browser.timeline.lanes[l].events.iter().map(|e|e.start).collect()),
        }
    }

    // Called on a fresh browser before admitting any viewer input. The source
    // projection is the authority: the sidecar cannot supply arbitrary events,
    // media paths, lane roles, or executable project data.
    fn restore(self, browser: &mut Browser) -> io::Result<()> {
        let duration = browser.timeline.duration;
        let base: Vec<usize> = browser.timeline.lanes.iter().map(|l|l.events.len()).collect();
        let count: usize = base.iter().sum();
        let cue_count = self.cues.as_ref().map_or(0, Vec::len);
        if self.fragments.len() > MAX_FRAGMENTS || cue_count > 256 ||
            count.saturating_add(self.fragments.len()).saturating_add(cue_count) > MAX_EVENTS ||
            self.times.len() > MAX_EVENTS || self.values.len() > MAX_EVENTS || self.lanes.len() > MAX_EVENTS {
            return Err(bad("Session event budget exceeded"));
        }
        for (key, root) in self.fragments {
            let (l,i) = key;
            if root.0 != l || base.get(l).is_none_or(|&n|root.1 >= n) ||
                i != browser.timeline.lanes[l].events.len() || !browser.media_clip(root) {
                return Err(bad("Invalid session fragment lineage"));
            }
            let copy = browser.timeline.lanes[l].events[root.1].clone();
            if copy.end <= copy.start { return Err(bad("Invalid fragment source duration")); }
            browser.timeline.lanes[l].events.push(copy);
            browser.fragment_sources.insert(key,root);
        }
        let get_event = |key: ItemKey, timeline: &Timeline| -> io::Result<Kind> {
            let e = timeline.lanes.get(key.0).and_then(|l|l.events.get(key.1)).ok_or_else(||bad("Unknown session event"))?;
            Ok(e.kind)
        };
        for (key,(a,b)) in self.times {
            if matches!(get_event(key,&browser.timeline)?,Kind::Wave(_)) ||
                !a.is_finite() || !b.is_finite() || a < 0. || b < a || b > duration+1e-7 ||
                browser.local_times.insert(key,(a,b)).is_some() {
                return Err(bad("Invalid session timing override"));
            }
        }
        if browser.fragment_sources.keys().any(|k|!browser.local_times.contains_key(k)) {
            return Err(bad("Fragment lacks timing projection"));
        }
        for (key,kind) in self.values {
            let original = get_event(key,&browser.timeline)?;
            let valid = match (original,kind) {
                (Kind::Note(_),Kind::Note(p)) => p<=127,
                (Kind::Gain(_),Kind::Gain(v)) => (-96. ..=12.).contains(&v),
                (Kind::Balance(_),Kind::Balance(v)) => (-1. ..=1.).contains(&v),
                (Kind::Zoom(_),Kind::Zoom(v)) => (2f64.powi(-8)..=2f64.powi(24)).contains(&v),
                _ => false,
            };
            if !valid || browser.local_values.insert(key,kind).is_some() { return Err(bad("Invalid session value override")); }
        }
        for (key,lane) in self.lanes {
            get_event(key,&browser.timeline)?;
            if !browser.compatible_lane(key,lane) || browser.local_lanes.insert(key,lane).is_some() {
                return Err(bad("Invalid session track override"));
            }
        }
        if let Some(cues) = self.cues {
            if browser.timeline.lanes.len() >= MAX_LANES { return Err(bad("Session lane budget exceeded")); }
            let mut events = Vec::new();
            for at in cues {
                if !at.is_finite() || at < 0. || at > duration { return Err(bad("Invalid scratch cue time")); }
                events.push(event(at,at,"Cue",format!("Local cue {at:.6}s"),Kind::Point));
            }
            browser.cues = Some(browser.timeline.lanes.len());
            // Keep insertion order: scratch cue indices are not sorted by time.
            browser.timeline.lanes.push(Lane {title:"Scratch cues".into(),events,role:TrackRole::Fixed});
        }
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
        let source = fingerprint(adapter,&browser.timeline)?;
        match fs::create_dir(path) {
            Ok(()) => {},
            Err(e) if e.kind()==io::ErrorKind::AlreadyExists => {},
            Err(e) => return Err(e),
        }
        regular(path,true)?;
        let directory = path.canonicalize()?;
        // Refuse an arbitrary existing populated directory. Known temporary
        // snapshot names can remain after a crash; never delete foreign files.
        for entry in fs::read_dir(&directory)? {
            let name = entry?.file_name();
            let name = name.to_str().ok_or_else(||bad("Unexpected session directory entry"))?;
            if name!="session.lock" && !SLOTS.contains(&name) && !name.starts_with(".snapshot-") {
                return Err(bad("Session directory contains unrelated files"));
            }
        }
        let lock_path = directory.join("session.lock");
        match regular(&lock_path,false) {
            Ok(())=>{}, Err(e) if e.kind()==io::ErrorKind::NotFound=>{}, Err(e)=>return Err(e),
        }
        let lock = fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(lock_path)?;
        lock.try_lock().map_err(|e|bad(format!("Session is already open or cannot be locked: {e:?}")))?;
        let mut snapshots = Vec::new();
        let mut present = false;
        for slot in SLOTS {
            let path=directory.join(slot);
            match regular(&path,false) {
                Err(e) if e.kind()==io::ErrorKind::NotFound=>continue,
                Err(e)=>return Err(e),
                Ok(())=>present=true,
            }
            match decode(&path) {
                Ok(snapshot)=>{
                    if snapshot.schema!=SCHEMA || snapshot.source!=source || snapshot.sequence==0 {
                        return Err(bad("Session schema or source projection changed"));
                    }
                    snapshots.push(snapshot);
                },
                Err(e)=>eprintln!("Ignoring damaged session slot {slot}: {e}"),
            }
        }
        let mut sequence=0;
        let mut saved_generation=None;
        if let Some(snapshot)=snapshots.into_iter().max_by_key(|s|s.sequence) {
            sequence=snapshot.sequence;
            snapshot.restore(browser)?;
            saved_generation=Some(browser.edit_generation);
        } else if present { return Err(bad("No valid session recovery snapshot")); }
        Ok(Self {directory,_lock:lock,source,sequence,saved_generation})
    }

    pub(super) fn save(&mut self,browser:&Browser)->io::Result<()> {
        if self.saved_generation==Some(browser.edit_generation) {return Ok(());}
        let sequence=self.sequence.checked_add(1).ok_or_else(||bad("Session sequence exhausted"))?;
        let snapshot=Snapshot::capture(browser,self.source.clone(),sequence);
        let payload=serde_json::to_string(&snapshot).map_err(json_error)?;
        let envelope=Envelope {checksum:blake3::hash(payload.as_bytes()).to_hex().to_string(),payload};
        let bytes=serde_json::to_vec(&envelope).map_err(json_error)?;
        if bytes.len() as u64>MAX_BYTES {return Err(bad("Session snapshot exceeds size limit"));}
        let slot=self.directory.join(SLOTS[(sequence%2) as usize]);
        match regular(&slot,false) {
            Ok(())=>{},Err(e) if e.kind()==io::ErrorKind::NotFound=>{},Err(e)=>return Err(e),
        }
        // No truncation of existing files, even if a previous crash left a
        // temporary file. Alternate slots preserve the previous checkpoint.
        let mut temporary=None;
        for attempt in 0..64 {
            let path=self.directory.join(format!(".snapshot-{}-{sequence}-{attempt}",std::process::id()));
            match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file)=>{temporary=Some((path,file));break;},
                Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>{},
                Err(e)=>return Err(e),
            }
        }
        let (path,mut file)=temporary.ok_or_else(||bad("No available session temporary file"))?;
        let result=(|| {file.write_all(&bytes)?;file.sync_all()?;drop(file);fs::rename(&path,&slot)?;
            #[cfg(unix)] {fs::File::open(&self.directory)?.sync_all()?;}
            Ok::<(),io::Error>(())})();
        if let Err(error)=result {let _=fs::remove_file(&path);return Err(error);}
        self.sequence=sequence;
        self.saved_generation=Some(browser.edit_generation);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fresh()->Browser {
        let mut t=Timeline::new("Session".into(),"Seconds".into(),10.).unwrap();
        t.typed_lane("Video",vec![event(1.,7.,"Clip","Source",Kind::Block)],TrackRole::Video).unwrap();
        t.typed_lane("Video B",vec![],TrackRole::Video).unwrap();
        t.typed_lane("MIDI",vec![event(1.,2.,"Note","Source",Kind::Note(60))],TrackRole::Midi).unwrap();
        Browser::new(t)
    }
    #[test]
    fn restores_committed_fragments_values_cues_and_previous_slot() {
        let root=std::env::temp_dir().join(format!("wyndlet-session-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let mut b=fresh();
        let mut s=Session::open(&root,"test",&mut b).unwrap();
        s.save(&b).unwrap(); // empty baseline
        assert!(Session::open(&root,"test",&mut fresh()).is_err());
        b.selected=Some(Select::Event(0,0));b.range=Some((3.,5.));b.split_selected();
        b.local_lanes.insert((0,1),1);b.local_values.insert((2,0),Kind::Note(64));
        b.activate(9);
        s.save(&b).unwrap();
        let saved=s.sequence;
        b.undo_edit();s.save(&b).unwrap();
        let latest=root.join(SLOTS[(s.sequence%2) as usize]);
        drop(s);
        fs::write(latest,b"damaged").unwrap();
        let mut reopened=fresh();
        let recovered=Session::open(&root,"test",&mut reopened).unwrap();
        assert_eq!(recovered.sequence,saved);
        assert_eq!(reopened.event_times((0,0)),(1.,3.));
        assert_eq!(reopened.event_times((0,1)),(3.,7.));
        assert_eq!(reopened.event_lane((0,1)),1);
        assert_eq!(reopened.event_kind((2,0)),Kind::Note(64));
        assert_eq!(reopened.timeline.lanes[reopened.cues.unwrap()].events.len(),1);
        assert!(reopened.undo.is_empty());reopened.scene(1).validate().unwrap();
        drop(recovered);
        assert!(Session::open(&root,"different adapter",&mut fresh()).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
