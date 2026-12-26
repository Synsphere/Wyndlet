//! Shared spatial TimelineSequence projection with local scratch cues. Input is an explicitly
//! selected local evidence document, never an executable project or media URL.
use serde_json::Value as J;
use std::{collections::{BTreeMap, BTreeSet}, fs, io::{self, Read}, path::{Path, PathBuf}};
use wyndlet_native_apps::timeline_transport::{Pcm, Transport};
use wyndlet_surface::{spatial_ui::{self as wire, Command, Node, Preview, Scene},
    spatial_pointer::{Kind as PointerKind, PointerType, Target},
    spatial_pointer_wire::{self as pointer, DeltaMode, NavigationKey, PointerFrame, Request, RootInput, ScrollRegion}};

const SCRUB: u32 = pointer::DRAG_CONTROL_BASE + 16;
const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_EVENTS: usize = 100_000;
const MAX_LANES: usize = 512;
const MAX_TIME: f64 = 604_800.;
const SLOTS: usize = 2;
const BINS: usize = 8;
const X: u16 = 200;
const W: u16 = 780;
const DARK: [u8; 3] = [32, 49, 67];
const CONTROL: [u8; 3] = [49, 82, 109];
const GOLD: [u8; 3] = [204, 153, 63];
const COLORS: [[u8;3];5] = [[53,124,154],[74,144,112],[151,94,164],[174,109,65],[103,120,182]];

fn bad(message: impl Into<String>) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, message.into()) }
fn arr<'a>(j: &'a J, name: &str) -> io::Result<&'a [J]> { j.as_array().map(Vec::as_slice).ok_or_else(|| bad(format!("Missing array: {name}"))) }
fn num(j: &J, name: &str) -> io::Result<f64> { j.as_f64().filter(|v| v.is_finite()).ok_or_else(|| bad(format!("Invalid number: {name}"))) }
fn integer(j: &J, name: &str, max: u64) -> io::Result<u64> { j.as_u64().filter(|n| *n <= max).ok_or_else(|| bad(format!("Invalid integer: {name}"))) }
fn text<'a>(j: &'a J, name: &str) -> io::Result<&'a str> { j.as_str().filter(|v| v.len() <= 4096).ok_or_else(|| bad(format!("Invalid text: {name}"))) }
fn name(j: &J, fallback: &str) -> String { j.as_str().filter(|s| !s.is_empty()).unwrap_or(fallback).chars().take(256).collect() }
fn label(s: &str) -> String { s.chars().take(wire::MAX_LABEL).map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { '?' }).collect() }
fn hash(j: &J) -> bool { j.as_str().is_some_and(|s| s.len()==64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))) }
fn load(path: &Path) -> io::Result<J> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > MAX_BYTES { return Err(bad("Timeline must be a bounded regular JSON file")); }
    #[cfg(windows)] { use std::os::windows::fs::MetadataExt; if meta.file_attributes() & 0x400 != 0 { return Err(bad("Reparse point refused")); } }
    let mut data = Vec::new(); fs::File::open(path)?.take(MAX_BYTES+1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_BYTES { return Err(bad("Timeline size limit")); }
    serde_json::from_slice(&data).map_err(|e| bad(format!("Invalid timeline JSON: {e}")))
}
fn artifact(root: &Path, relative: &str) -> io::Result<Option<J>> {
    // The only relatives are fixed adapter constants. Never follow paths in JSON.
    let mut path = root.to_path_buf();
    for component in relative.split('/') {
        path.push(component);
        match fs::symlink_metadata(&path) {
            Ok(meta) => { if meta.file_type().is_symlink() { return Err(bad("Linked timeline artifact refused")); }
                #[cfg(windows)] { use std::os::windows::fs::MetadataExt; if meta.file_attributes() & 0x400 != 0 { return Err(bad("Reparse artifact refused")); } }
            },
            Err(e) if e.kind()==io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    if !path.canonicalize()?.starts_with(root) { return Err(bad("Timeline artifact escaped root")); }
    load(&path).map(Some)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind { Block, Point, Note(u8), Value(f64), Wave(f64) }
#[derive(Clone, Debug)]
struct Event { start: f64, end: f64, title: String, detail: String, kind: Kind }
#[derive(Debug)]
struct Lane { title: String, events: Vec<Event> }
#[derive(Debug)]
struct Timeline { title: String, clock: String, duration: f64, lanes: Vec<Lane>, edit_step: f64 }
impl Timeline {
    fn new(title: String, clock: String, duration: f64) -> io::Result<Self> {
        if !duration.is_finite() || duration <= 0. || duration > MAX_TIME { return Err(bad("Invalid or unsupported timeline duration")); }
        Ok(Self { title, clock, duration, lanes: vec![], edit_step: 0.001 })
    }
    fn lane(&mut self, title: impl Into<String>, mut events: Vec<Event>) -> io::Result<()> {
        if self.lanes.len() >= MAX_LANES || events.len() + self.lanes.iter().map(|l| l.events.len()).sum::<usize>() > MAX_EVENTS { return Err(bad("Timeline event/lane budget exceeded")); }
        for e in &events {
            if !e.start.is_finite() || !e.end.is_finite() || e.start < 0. || e.end < e.start || e.end > self.duration + 1e-7 { return Err(bad("Event outside its declared clock")); }
        }
        events.sort_by(|a,b| a.start.total_cmp(&b.start));
        self.lanes.push(Lane { title:title.into(), events }); Ok(())
    }
}
fn event(start:f64,end:f64,title:impl Into<String>,detail:impl Into<String>,kind:Kind) -> Event { Event{start,end,title:title.into(),detail:detail.into(),kind} }
fn timed(j:&J, title:&str, kind:Kind) -> io::Result<Event> {
    let start=num(&j["start"],"start")?;
    let end=if j.get("end").is_some() { num(&j["end"],"end")? } else { start };
    Ok(event(start,end,name(&j["label"],title),format!("{start:.6} - {end:.6} s"),kind))
}

fn stem_map(j:&J) -> io::Result<Timeline> {
    if j["schema"] != "stemlab.beat-timeline.v1" || j["pips_per_beat"] != 64 || !hash(&j["source_audio"]["sha256"]) || !hash(&j["consensus_sha256"]) { return Err(bad("Expected source-bound StemLab beat map")); }
    let rate=integer(&j["source_audio"]["sample_rate"],"sample rate",768000)?;
    let frames=integer(&j["source_audio"]["num_frames"],"source frames",10_000_000_000_000)?;
    if rate==0 || frames<2 { return Err(bad("Empty master clock")); }
    let origin=integer(&j["origin_beat"],"Beat 1",1_000_000_000)?;
    let review=text(&j["review_status"],"review status")?;
    let mut t=Timeline::new("StemLab corrected beat timeline".into(),format!("{rate} Hz / {review}"),frames as f64/rate as f64)?;
    t.edit_step=1./rate as f64;
    let rows=arr(&j["beats"],"beats")?;
    if !(2..=25000).contains(&rows.len()) { return Err(bad("Invalid beat count")); }
    let mut beats=vec![]; let mut bpm=vec![]; let mut previous: Option<(u64,u64)>=None; let mut has_origin=false;
    for row in rows {
        let frame=integer(&row["frame"],"beat frame",frames-1)?;
        let beat=integer(&row["beat"],"beat index",1_000_000_000)?;
        if let Some((pf,pb))=previous {
            if frame<=pf || beat<=pb { return Err(bad("Beat anchors must increase")); }
            let tempo=(beat-pb) as f64*60.*rate as f64/(frame-pf) as f64;
            bpm.push(event(pf as f64/rate as f64,frame as f64/rate as f64,format!("{tempo:.2} BPM"),format!("samples {pf}..{frame}"),Kind::Value((tempo/240.).clamp(0.,1.))));
        }
        let seconds=frame as f64/rate as f64;
        let title=if beat==origin { has_origin=true; "BEAT 1".into() } else { format!("Beat {beat}") };
        let pip=(beat as i64-origin as i64)*64;
        beats.push(event(seconds,seconds,title,format!("sample {frame} / pip {pip}"),Kind::Point));
        previous=Some((frame,beat));
    }
    if !has_origin { return Err(bad("Beat 1 not present")); }
    t.lane("Corrected beats",beats)?; t.lane("Local BPM",bpm)?; Ok(t)
}
fn stem_export(root:&Path) -> io::Result<Timeline> {
    let root=root.canonicalize()?;
    let j=artifact(&root,"data/timeline.json")?.ok_or_else(||bad("Expected StemLab export data/timeline.json"))?;
    if !hash(&j["hash"]) { return Err(bad("Missing saved master identity")); }
    let mut t=Timeline::new(name(&j["canonical"]["title"],"StemLab saved analysis"),"Source seconds / saved evidence".into(),num(&j["duration_seconds"],"duration")?)?;
    // StemLab's static export uses SHA256('__source__')[:24] for the master envelope.
    if let Some(w)=artifact(&root,"waveforms/a25432e2fa3d9592565f4995.json")? {
        let lo=arr(&w["min"],"waveform min")?; let hi=arr(&w["max"],"waveform max")?;
        let frames=integer(&w["frames"],"frames",10_000_000_000_000)?;
        let rate=integer(&w["sample_rate"],"sample rate",768000)?;
        if lo.is_empty() || lo.len()!=hi.len() || lo.len()>20000 || rate==0 || frames==0 || (frames as f64/rate as f64-t.duration).abs()>1e-6 { return Err(bad("Waveform clock mismatch")); }
        // Upstream computes buckets with ceil(frames / requested_points), then
        // emits only bucket count; the final bucket may be shorter. Its exact
        // original bucket width is not exported. Use its stated duration as a
        // presentation-only envelope, not as sample-exact timing evidence.
        let mut wave=vec![];
        for (i,(a,b)) in lo.iter().zip(hi).enumerate() {
            let low=num(a,"min")?; let high=num(b,"max")?; if low>high { return Err(bad("Reversed envelope")); }
            let start=t.duration*i as f64/lo.len() as f64; let end=t.duration*(i+1) as f64/lo.len() as f64;
            wave.push(event(start,end,"Envelope",format!("min {low:.3} / max {high:.3}"),Kind::Wave(low.abs().max(high.abs()).min(1.))));
        }
        t.lane("Master envelope (display)",wave)?;
    }
    for (file,title) in [("data/beats/consensus.json","Consensus"),("data/beats/beatnet.json","BeatNet"),("data/beats/beat_this.json","BeatThis"),("data/beats/beat_transformer.json","BeatTransformer")] {
        if let Some(d)=artifact(&root,file)? {
            let mut events=vec![];
            for (i,b) in arr(&d["beats"],"detector beats")?.iter().enumerate() { let s=num(b,"beat seconds")?; events.push(event(s,s,format!("Beat {}",i+1),format!("observed {s:.6} s"),Kind::Point)); }
            t.lane(title,events)?;
            if let Some(rows)=d.get("downbeats") { let mut events=vec![]; for b in arr(rows,"downbeats")? { let s=num(b,"downbeat")?; events.push(event(s,s,"Downbeat",format!("{s:.6} s"),Kind::Point)); } t.lane(format!("{title} downbeats"),events)?; }
        }
    }
    if let Some(l)=artifact(&root,"data/lyric-audition.json")? {
        if l["source_sha256"]!=j["hash"] { return Err(bad("Lyrics source identity mismatch")); }
        let mut lines=vec![]; for row in arr(&l["items"],"lyric lines")? { lines.push(timed(row,"Line",Kind::Block)?); } t.lane("Lyric lines",lines)?;
        if let Some(words)=l.get("words") { let mut events=vec![]; for row in arr(words,"words")? { events.push(timed(row,"Word",Kind::Block)?); } t.lane("Lyric words",events)?; }
    }
    if t.lanes.is_empty() { return Err(bad("No supported saved timeline evidence")); }
    Ok(t)
}

fn frame_manifest(j:&J) -> io::Result<Timeline> {
    if j["schema"]!="framerudiments.timeline-interchange.v1" { return Err(bad("Expected FrameRudiments interchange v1")); }
    let fps=arr(&j["fps"],"fps rational")?; if fps.len()!=2 { return Err(bad("Expected rational fps")); }
    let n=integer(&fps[0],"fps numerator",1_000_000)?; let d=integer(&fps[1],"fps denominator",1_000_000)?;
    if n==0 || d==0 || n as f64/d as f64>120. { return Err(bad("Unsupported output rate")); }
    let seconds=|f:u64| f as f64*d as f64/n as f64;
    let tracks=arr(&j["tracks"],"tracks")?; if tracks.is_empty() || tracks.len()>32 { return Err(bad("Invalid track count")); }
    let mut lanes=vec![]; let mut total=0u64;
    for track in tracks {
        let id=text(&track["id"],"track id")?; let kind=text(&track["kind"],"track kind")?;
        if !matches!(kind,"audio"|"video") { return Err(bad("Unsupported track kind")); }
        let items=arr(&track["items"],"items")?; if items.len()>16384 { return Err(bad("Too many track items")); }
        let mut at=0u64; let mut events=vec![]; let mut transitions=vec![];
        for (i,row) in items.iter().enumerate() {
            match text(&row["type"],"item type")? {
                "clip"|"gap" => {
                    let len=integer(&row["duration_frames"],"duration frames",5_184_000)?;
                    if len==0 { return Err(bad("Zero-length item")); }
                    let end=at.checked_add(len).ok_or_else(||bad("Frame overflow"))?;
                    let gap=row["type"]=="gap";
                    let title=if gap {"GAP (no media)".into()} else {name(&row["name"],"Clip")};
                    // Display the edit range; never open a clip URI or execute effects.
                    events.push(event(seconds(at),seconds(end),title,format!("output frames {at}..{end}"),Kind::Block)); at=end;
                }
                "transition" => {
                    if i==0 || i+1>=items.len() || items[i-1]["type"]!="clip" || items[i+1]["type"]!="clip" { return Err(bad("Transition must be between clips")); }
                    let a=integer(&row["in_frames"],"transition in",5_184_000)?; let b=integer(&row["out_frames"],"transition out",5_184_000)?;
                    let prev=integer(&items[i-1]["duration_frames"],"previous clip",5_184_000)?; let next=integer(&items[i+1]["duration_frames"],"next clip",5_184_000)?;
                    if a>prev || b>next || a+b==0 { return Err(bad("Invalid transition overlap")); }
                    transitions.push(event(seconds(at-a),seconds(at+b),name(&row["style"],"Transition"),format!("cut {at} / {a}+{b} frames"),Kind::Block));
                }
                _=>return Err(bad("Unsupported interchange item")),
            }
        }
        total=total.max(at); lanes.push((format!("{id} {kind}"),events));
        if !transitions.is_empty() { lanes.push((format!("{id} transitions"),transitions)); }
    }
    if seconds(total)>43_200. { return Err(bad("Interchange duration exceeds 12 hours")); }
    let mut t=Timeline::new(name(&j["name"],"FrameRudiments timeline"),format!("Output {n}/{d} fps"),seconds(total))?;
    t.edit_step=d as f64/n as f64;
    for (title,events) in lanes { t.lane(title,events)?; }
    let mut markers=vec![];
    if let Some(rows)=j.get("markers") { for row in arr(rows,"markers")? {
        let f=integer(&row["frame"],"marker frame",total)?;
        let len=integer(&row["duration_frames"],"marker duration",total-f)?;
        markers.push(event(seconds(f),seconds(f+len),name(&row["name"],"Marker"),format!("output frame {f}"),if len==0 {Kind::Point}else{Kind::Block}));
    } }
    if !markers.is_empty() { t.lane("Markers / cues",markers)?; } Ok(t)
}
fn frame_camera(j:&J) -> io::Result<Timeline> {
    let keys=&j["field_camera_timeline"];
    if keys["clock"]!="output_seconds" { return Err(bad("Expected output-seconds field camera report")); }
    let fps=num(&j["fps"],"fps")?; let frames=integer(&j["frame_count"],"frame count",5_184_000)?;
    if fps<=0. || fps>120. { return Err(bad("Invalid frame rate")); }
    let mut t=Timeline::new("FrameRudiments field camera".into(),format!("Output seconds / {fps} fps"),frames as f64/fps)?;
    t.edit_step=1./fps;
    let mut zoom=vec![]; let mut center=vec![];
    for row in arr(&keys["keyframes"],"camera keyframes")? {
        let at=num(&row["at"],"at")?; let z=num(&row["zoom"],"zoom")?;
        let c=arr(&row["center"],"center")?; if c.len()!=2 || z<=0. { return Err(bad("Invalid camera key")); }
        let x=num(&c[0],"center x")?; let y=num(&c[1],"center y")?;
        zoom.push(event(at,at,format!("{z:.2}x"),format!("{at:.6}s / zoom {z:.5}"),Kind::Value((z.log2()/8.).clamp(0.,1.))));
        center.push(event(at,at,format!("X {x:.2} Y {y:.2}"),format!("{at:.6}s / center {x:.5},{y:.5}"),Kind::Point));
    }
    t.lane("Camera zoom keys",zoom)?; t.lane("Camera centre keys",center)?; Ok(t)
}
fn tune(j:&J)->io::Result<Timeline> {
    if j["schema_version"]!=1 { return Err(bad("Expected TuneMoves timeline snapshot 1")); }
    let _=text(&j["project_id"],"project ID")?; let revision=integer(&j["revision"],"revision",9_007_199_254_740_991)?;
    let duration=num(&j["duration_seconds"],"duration")?;
    if duration<0. { return Err(bad("Negative project duration")); }
    let mut t=Timeline::new(name(&j["title"],"TuneMoves"),format!("Project seconds / revision {revision}"),duration.max(1.))?;
    let mut ids=BTreeSet::new();
    for lane in arr(&j["lanes"],"lanes")? {
        let id=text(&lane["id"],"lane ID")?; if id.is_empty() || !ids.insert(id) || lane["kind"]!="midi" || lane["content"]["type"]!="notes" { return Err(bad("Invalid or duplicate TuneMoves lane")); }
        let title=name(&lane["title"],"MIDI"); let mut notes=vec![];
        for row in arr(&lane["content"]["items"],"notes")? {
            let pitch=integer(&row["value"],"pitch",127)? as u8; let mut e=timed(row,&format!("Note {pitch}"),Kind::Note(pitch))?;
            if let (Some(a),Some(b))=(row.get("start_tick"),row.get("end_tick")) { let a=integer(a,"start tick",9_007_199_254_740_991)?; let b=integer(b,"end tick",9_007_199_254_740_991)?; if b<a { return Err(bad("Reversed ticks")); } e.detail=format!("MIDI {pitch} / ticks {a}..{b}"); }
            notes.push(e);
        }
        if !notes.is_empty() || lane.get("audio_clips").is_none() { t.lane(title.clone(),notes)?; }
        if let Some(rows)=lane.get("audio_clips") { let mut clips=vec![]; for row in arr(rows,"audio clips")? { clips.push(timed(row,"Audio clip",Kind::Block)?); } t.lane(format!("{title} audio"),clips)?; }
    }
    let mut grid=vec![]; for row in arr(&j["grid"],"grid")? { let s=num(&row["time"],"grid time")?; grid.push(event(s,s,name(&row["label"],"Quarter"),format!("{s:.6} s"),Kind::Point)); } t.lane("Quarter-note grid",grid)?;
    if let Some(rows)=j.get("sections") { let mut sections=vec![]; for row in arr(rows,"sections")? { sections.push(timed(row,&name(&row["name"],"Section"),Kind::Block)?); } t.lane("Sections",sections)?; }
    if let Some(a)=j.get("automation") {
        if let Some(omitted)=a.get("omitted") { let count=integer(omitted,"omitted automation",1_000_000)?; if count>0 { t.clock.push_str(&format!(" / {count} curves omitted upstream")); } }
        let rate=integer(&j["sample_rate"],"sample rate",384000)?; if rate<8000 { return Err(bad("Invalid automation clock")); }
        for curve in arr(&a["curves"],"curves")? {
            let parameter=text(&curve["parameter"],"parameter")?;
            let mut events=vec![];
            for p in arr(&curve["points"],"points")? {
                let sample=integer(&p["sample"],"automation sample",232_243_200_000)?;
                let v=num(&p["value"],"automation value")?; let fraction=match parameter { "gain" if (-96.0..=12.0).contains(&v)=>(v+96.)/108., "balance" if (-1.0..=1.0).contains(&v)=>(v+1.)/2., _=>return Err(bad("Unknown/out-of-range automation")) };
                let s=sample as f64/rate as f64; events.push(event(s,s,format!("{v:.2}"),format!("sample {sample} / {parameter} {v:.3}"),Kind::Value(fraction)));
            }
            t.lane(format!("{} {}{}",name(&curve["title"],"Automation"),parameter,if curve["disabled"].as_bool()==Some(true){" (disabled)"}else{""}),events)?;
        }
    }
    Ok(t)
}

#[derive(Clone,Debug)]
enum Select { Seek(f64), Event(usize,usize), Bin(usize,f64,f64,usize) }
#[derive(Clone,Debug)]
struct Scrub { pointer:u32, before:f64, resume:bool, selection:Option<Select> }
struct Browser { timeline: Timeline, first: f64, span: f64, cursor:f64, page:usize, selected:Option<Select>, actions:BTreeMap<u32,Select>, transport:Transport, cues:Option<usize>, undo:Vec<Vec<Event>>, scrub:Option<Scrub> }
fn solid(id:u32,rect:[u16;4],title:&str,colour:[u8;3],actionable:bool,depth:u16,elevation:u16)->Node { Node {id,parent:0,rect,actionable,depth,elevation,yaw:0,colour,label:label(title),preview:None} }
// The ruler uses the same bounded preview texture as other native controls.
// Its visible playhead does not own a separate collider or block dragging.
fn ruler_preview(fraction:Option<f64>)->Preview {
    const WIDTH:usize=256; const HEIGHT:usize=6;
    let marker=fraction.map(|f|(f.clamp(0.,1.)*(WIDTH-1) as f64).round() as usize);
    let mut rgba=Vec::with_capacity(WIDTH*HEIGHT*4);
    for y in 0..HEIGHT {for x in 0..WIDTH {
        let rgb=if marker.is_some_and(|m|m.abs_diff(x)<=1) {GOLD}
            else if y>=HEIGHT/2 && (x%32==0 || x==WIDTH-1) {[155,180,195]}
            else {[27,43,59]};
        rgba.extend_from_slice(&[rgb[0],rgb[1],rgb[2],255]);
    }}
    Preview {width:WIDTH as u16,height:HEIGHT as u16,rgba}
}
impl Browser {
    fn new(timeline:Timeline)->Self { let span=timeline.duration; Self {timeline,first:0.,span,cursor:0.,page:0,selected:None,actions:BTreeMap::new(),transport:Transport::new(span),cues:None,undo:vec![],scrub:None} }
    fn clamp(&mut self) { self.span=self.span.clamp(self.timeline.duration.min(0.05),self.timeline.duration); self.first=self.first.clamp(0.,(self.timeline.duration-self.span).max(0.)); }
    fn remember(&mut self, lane:usize) { if self.undo.len()==32 {self.undo.remove(0);} self.undo.push(self.timeline.lanes[lane].events.clone()); }
    fn quantize(&self, value:f64)->f64 {let step=self.timeline.edit_step; (value/step).round().max(0.).min((self.timeline.duration/step).floor())*step}
    fn seek_cursor(&mut self, time:f64) {
        let at=self.quantize(time); self.transport.seek(at); self.cursor=at;
        self.selected=Some(Select::Seek(at));
    }
    fn seek_visible(&mut self, time:f64) {
        self.seek_cursor(time);
        if self.cursor<self.first {self.first=self.cursor;}
        if self.cursor>self.first+self.span {self.first=self.cursor-self.span;}
        self.clamp();
    }
    fn zoom(&mut self,factor:f64) {
        let center=self.cursor.clamp(self.first,self.first+self.span);
        let fraction=(center-self.first)/self.span;
        self.span=(self.span*factor).clamp(self.timeline.duration.min(0.05),self.timeline.duration);
        self.first=center-fraction*self.span;self.clamp();
    }
    fn finish_scrub(&mut self,cancel:bool,resume:bool) {
        if let Some(held)=self.scrub.take() {
            if cancel {self.transport.seek(held.before);self.cursor=held.before;self.selected=held.selection;}
            if resume && held.resume && self.cursor<self.timeline.duration {self.transport.play();}
        }
    }
    fn pointer(&mut self,frame:PointerFrame) {
        let e=frame.event;let s=e.sample;
        if e.target!=Target(SCRUB) || s.pointer_id!=1 || s.pointer_type!=PointerType::Mouse || !s.is_primary {return;}
        let matching=self.scrub.as_ref().is_some_and(|h|h.pointer==s.pointer_id);
        match e.kind {
            PointerKind::Down if self.scrub.is_none() && s.button==0 && s.buttons==1 && frame.geometry.is_some()=>{
                let resume=self.transport.playing();self.transport.pause();
                self.scrub=Some(Scrub {pointer:s.pointer_id,before:self.transport.pos(),resume,selection:self.selected.clone()});
            }
            PointerKind::Move if matching && s.buttons==1=>{},
            PointerKind::Up if matching && s.button==0 && s.buttons==0=>{},
            PointerKind::Cancel | PointerKind::LostCapture if matching=>{self.finish_scrub(true,true);return;}
            _=>return,
        }
        if let Some(g)=frame.geometry {
            // The ruler face fills the same horizontal extent as its solid
            // and the timeline lanes, so visual time and hit time agree.
            let fraction=(f64::from(g.offset[0])/f64::from(W)).clamp(0.,1.);
            self.seek_cursor(self.first+fraction*self.span);
        }
        if e.kind==PointerKind::Up {self.finish_scrub(false,true);}
    }
    fn root_input(&mut self,event:RootInput) {
        self.cursor=self.transport.tick();
        match event {
            RootInput::Wheel {region,mode,delta,modifiers,..} if modifiers&14==0=>{
                let scale=match mode {DeltaMode::Pixel=>1./120.,DeltaMode::Line=>1.,DeltaMode::Page=>6.};
                let x=(f64::from(delta[0])*scale).clamp(-32.,32.);
                let y=(f64::from(delta[1])*scale).clamp(-32.,32.);
                if modifiers&1!=0 {self.zoom(2f64.powf((if y!=0. {y}else{x})/4.));}
                else if region==ScrollRegion::Tree && y!=0. {
                    let step=y.abs().ceil().min(32.) as usize;
                    let max=self.timeline.lanes.len().div_ceil(SLOTS).saturating_sub(1);
                    self.page=if y>0. {self.page.saturating_add(step).min(max)}else{self.page.saturating_sub(step)};
                } else {self.first+=(if x!=0. {x}else{y})*self.span/12.;}
            }
            RootInput::Key {key,down:true,repeat,modifiers} if modifiers&14==0=>match key {
                NavigationKey::ArrowLeft | NavigationKey::ArrowRight=>{
                    let direction=if key==NavigationKey::ArrowLeft {-1.}else{1.};
                    let step=if modifiers&1!=0 {self.timeline.edit_step}else{(self.span/100.).max(self.timeline.edit_step)};
                    self.seek_visible(self.cursor+direction*step);
                }
                NavigationKey::ArrowUp=>self.activate(6),NavigationKey::ArrowDown=>self.activate(7),
                NavigationKey::PageUp=>self.activate(4),NavigationKey::PageDown=>self.activate(5),
                NavigationKey::Home=>self.seek_visible(0.),NavigationKey::End=>self.seek_visible(self.timeline.duration),
                NavigationKey::Space if !repeat=>self.activate(8),
                _=>{},
            },
            _=>{},
        }
        self.clamp();
    }
    fn activate(&mut self,id:u32) {
        self.cursor=self.transport.tick();
        match id {
            1=>{self.first=0.;self.span=self.timeline.duration;},
            2|3=>{let center=self.cursor.clamp(self.first,self.first+self.span); self.span*=if id==2{0.5}else{2.}; self.first=center-self.span/2.;},
            4=>self.first-=self.span/2., 5=>self.first+=self.span/2.,
            6=>self.page=self.page.saturating_sub(1),7=>self.page=(self.page+1).min(self.timeline.lanes.len().div_ceil(SLOTS).saturating_sub(1)),
            8=>self.transport.toggle(),
            9=>{
                if self.cues.is_none() && self.timeline.lanes.len()<MAX_LANES {self.cues=Some(self.timeline.lanes.len());self.timeline.lanes.push(Lane{title:"Scratch cues".into(),events:vec![]});}
                if let Some(l)=self.cues { if self.timeline.lanes[l].events.len()<256 && self.timeline.lanes.iter().map(|lane|lane.events.len()).sum::<usize>()<MAX_EVENTS {self.remember(l);let at=self.quantize(self.cursor);let i=self.timeline.lanes[l].events.len();self.timeline.lanes[l].events.push(event(at,at,"Cue",format!("Local cue {at:.6}s"),Kind::Point));self.selected=Some(Select::Event(l,i));self.page=l/SLOTS;} }
            }
            10|11=>if let (Some(l),Some(Select::Event(sl,i)))=(self.cues,self.selected.clone()) { if l==sl && i<self.timeline.lanes[l].events.len(){self.remember(l);let delta=if id==10{-self.timeline.edit_step}else{self.timeline.edit_step};let at=self.quantize(self.timeline.lanes[l].events[i].start+delta);let e=&mut self.timeline.lanes[l].events[i];e.start=at;e.end=at;e.detail=format!("Local cue {at:.6}s");self.transport.seek(at);self.cursor=at;} },
            12=>if let (Some(l),Some(old))=(self.cues,self.undo.pop()){self.timeline.lanes[l].events=old;self.selected=None;},
            wire::POLL_NODE=>{},
            _=>if let Some(s)=self.actions.get(&id).cloned() { self.cursor=match &s {Select::Seek(t)=>*t,Select::Event(l,i)=>self.timeline.lanes[*l].events[*i].start,Select::Bin(_,a,b,_)=> (a+b)/2.};self.transport.seek(self.cursor);self.selected=Some(s); },
        }
        self.cursor=self.transport.tick();self.clamp();
    }
    fn scene(&mut self,revision:u64)->Scene {
        self.cursor=self.transport.tick();self.actions.clear(); let mut nodes=vec![];
        let last=(self.first+self.span).min(self.timeline.duration);
        nodes.push(solid(if self.transport.playing(){wire::POLL_NODE}else{20},[10,10,780,42],&format!("{} | SOURCE READ ONLY",self.timeline.title),DARK,false,12,0));
        nodes.push(solid(pointer::ROOT_INPUT_NODE,[800,10,190,42],"TIMELINE INPUT1",DARK,false,8,0));
        for (i,title) in ["FIT","ZOOM +","ZOOM -","PAN <","PAN >","LANES <","LANES >"].iter().enumerate() {
            let enabled=match i {5=>self.page>0,6=> (self.page+1)*SLOTS<self.timeline.lanes.len(),_=>true};
            nodes.push(solid(i as u32+1,[10+i as u16*140,60,130,42],title,if enabled {CONTROL}else{DARK},enabled,22,0));
        }
        // Four discrete seek ticks retain the legacy activation path; the
        // continuous ruler and input badge use the two freed node slots.
        for k in 0..4u16 {
            let a=self.first+self.span*f64::from(k)/4.; let b=self.first+self.span*f64::from(k+1)/4.;
            let id=30+u32::from(k); self.actions.insert(id,Select::Seek(a));
            nodes.push(solid(id,[X+k*(W/4),112,W/4-4,18],&format!("{a:.2}s"),if self.cursor>=a && self.cursor<b {GOLD}else{CONTROL},true,14,0));
        }
        let mut ruler=solid(SCRUB,[X,132,W,24],"",CONTROL,true,14,0);
        let fraction=(self.cursor-self.first)/self.span;
        ruler.preview=Some(ruler_preview((0. ..=1.).contains(&fraction).then_some(fraction)));
        self.actions.insert(SCRUB,Select::Seek(self.first+self.span/2.));
        nodes.push(ruler);
        nodes.push(solid(21,[10,112,180,35],&format!("{:.3}s",self.cursor),GOLD,false,20,0));
        for slot in 0..SLOTS {
            let li=self.page*SLOTS+slot; let Some(lane)=self.timeline.lanes.get(li) else {break};
            let y=160+slot as u16*154;
            let color=COLORS[li%COLORS.len()];
            let vis:Vec<_>=lane.events.iter().enumerate().filter(|(_,e)| e.start<=last && e.end>=self.first).collect();
            let dense=vis.len()>BINS || vis.iter().any(|(_,e)| matches!(e.kind,Kind::Wave(_)));
            nodes.push(solid(40+slot as u32,[10,y,180,132],&format!("{} {}",lane.title,if dense {"BINS"}else{""}),color,false,14,0));
            if dense {
                for bin in 0..BINS {
                    let a=self.first+self.span*bin as f64/BINS as f64; let b=self.first+self.span*(bin+1) as f64/BINS as f64;
                    let selected:Vec<_>=vis.iter().filter(|(_,e)| e.start<b && (e.end>a || e.start==a) || bin+1==BINS && e.start==b).collect();
                    if selected.is_empty(){continue;}
                    let count=selected.len(); let id=100_000_000+slot as u32*10+bin as u32;
                    let amp=selected.iter().filter_map(|(_,e)| if let Kind::Wave(v)=e.kind{Some(v)}else{None}).reduce(f64::max);
                    let h=amp.map_or(35+(count.min(12) as u16)*6,|v|10+(v*110.) as u16);
                    let x=X+bin as u16*(W/BINS as u16);
                    let title=if let Some(v)=amp{format!("{v:.2}")}else{format!("{count} items")};
                    self.actions.insert(id,Select::Bin(li,a,b,count));
                    nodes.push(solid(id,[x,y+132-h,W/BINS as u16-4,h],&title,color,true,20+(count.min(12) as u16)*2,0));
                }
            } else {
                for (i,e) in vis {
                    let id=1000+li as u32*MAX_EVENTS as u32+i as u32;
                    let chosen=matches!(&self.selected,Some(Select::Event(l,k)) if *l==li&&*k==i);
                    let x1=((e.start-self.first)/self.span*f64::from(W)).clamp(0.,f64::from(W-10)) as u16;
                    let x2=((e.end-self.first)/self.span*f64::from(W)).clamp(0.,f64::from(W)) as u16;
                    let width=x2.saturating_sub(x1).max(10).min(W-x1);
                    let (offset,height,depth)=match e.kind {
                        Kind::Note(p)=>(110-(u16::from(p)*100/127),18,26+u16::from(p)/5),
                        Kind::Value(v)=>{let h=10+(v.clamp(0.,1.)*115.) as u16;(132-h,h,24)},
                        Kind::Point=>(10,112,34), _=>(32,72,32),
                    };
                    self.actions.insert(id,Select::Event(li,i));
                    nodes.push(solid(id,[X+x1,y+offset,width,height],&e.title,if chosen{GOLD}else{color},true,depth,if chosen{18}else{0}));
                }
            }
        }
        let detail=match &self.selected {
            Some(Select::Event(l,i))=>{let e=&self.timeline.lanes[*l].events[*i];format!("{} | {}",e.detail,e.title)},
            Some(Select::Bin(l,a,b,n))=>format!("{}: {n} items / {a:.3}-{b:.3}s - ZOOM IN",self.timeline.lanes[*l].title),
            Some(Select::Seek(s))=>format!("Cursor {s:.6} s | {}",self.transport.label()),
            None=>format!("{} | {}",self.transport.label(),self.timeline.clock),
        };
        nodes.push(solid(22,[10,458,980,42],&detail,DARK,false,10,0));
        nodes.push(solid(23,[10,510,335,40],&format!("{:.2}-{:.2}s / page {}",self.first,last,self.page+1),DARK,false,8,0));
        let cue_selected=matches!((&self.selected,self.cues),(Some(Select::Event(l,_)),Some(c)) if *l==c);
        for (i,title) in [if self.transport.playing(){"PAUSE"}else{"PLAY"},"ADD CUE","CUE -","CUE +","UNDO"].iter().enumerate(){
            let enabled=match i{2|3=>cue_selected,4=>!self.undo.is_empty(),_=>true};
            nodes.push(solid(8+i as u32,[350+i as u16*128,510,122,40],title,if enabled{CONTROL}else{DARK},enabled,18,0));
        }
        let capture=pointer::capture_marker(self.scrub.as_ref().map(|_|Target(SCRUB))).expect("stable scrub control");
        Scene {revision,groups:vec![capture],nodes}
    }
}
fn serve(browser:&mut Browser,mut input:impl Read,mut output:impl io::Write)->io::Result<()> {
    browser.finish_scrub(true,false);
    let result=(|| {
        let mut current:Option<Scene>=None;
        while let Some(request)=pointer::read_request(&mut input)? {
            let revision=if let Some(scene)=&current {
                match request {
                    Request::Activation(command)=>{
                        let poll=scene.revision==command.revision && command.node==wire::POLL_NODE && scene.nodes.iter().any(|n|n.id==wire::POLL_NODE&&!n.actionable);
                        if browser.scrub.is_some() || (!scene.actionable(command) && !poll) {return Err(bad("Stale or disabled timeline action"));}
                        browser.activate(command.node);
                    }
                    Request::Pointer(frame)=>{
                        if !frame.admitted(scene) || frame.event.target!=Target(SCRUB) {return Err(bad("Invalid timeline pointer"));}
                        browser.pointer(frame);
                    }
                    Request::Input(frame)=>{
                        if !frame.valid() || frame.revision!=scene.revision || browser.scrub.is_some()
                            || !matches!(frame.event,RootInput::Wheel{..}|RootInput::Key{..}) {return Err(bad("Invalid timeline root input"));}
                        browser.root_input(frame.event);
                    }
                }
                scene.revision.checked_add(1).ok_or_else(||bad("Revision exhausted"))?
            } else {if request!=Request::Activation(Command::INITIAL){return Err(bad("Initial command required"));}1};
            let scene=browser.scene(revision);wire::write_scene(&mut output,&scene)?;current=Some(scene);
        } Ok(())
    })();
    browser.finish_scrub(true,false);
    result
}
fn main()->io::Result<()> {
    let mut args=std::env::args_os().skip(1);
    let adapter=args.next().ok_or_else(||bad("Explicit adapter required"))?;
    let path=PathBuf::from(args.next().ok_or_else(||bad("Explicit local evidence path required"))?);
    let audio=match args.next(){None=>None,Some(flag) if flag=="--audio"=>Some(PathBuf::from(args.next().ok_or_else(||bad("Expected explicit WAV"))?)),_=>return Err(bad("Unexpected timeline argument"))};
    if args.next().is_some(){return Err(bad("Unexpected timeline argument"));}
    let meta=fs::symlink_metadata(&path)?; if meta.file_type().is_symlink(){return Err(bad("Linked source refused"));}
    #[cfg(windows)] { use std::os::windows::fs::MetadataExt; if meta.file_attributes() & 0x400 != 0 { return Err(bad("Reparse source refused")); } }
    let timeline=match adapter.to_str() {
        Some("--stemlab-timeline") if meta.is_dir()=>stem_export(&path)?,
        Some("--stemlab-timeline")=>stem_map(&load(&path)?)?,
        Some("--framerudiments-timeline")=>{let j=load(&path)?;if j["schema"]=="framerudiments.timeline-interchange.v1" {frame_manifest(&j)?}else{frame_camera(&j)?}},
        Some("--tunemoves-timeline")=>tune(&load(&path)?)?,
        _=>return Err(bad("Unknown timeline adapter")),
    };
    let mut browser=Browser::new(timeline);
    if let Some(path)=audio {browser.transport.set_audio(Pcm::read(&path)?)?;}
    if let Some(host)=wyndlet_surface::attachment::Host::from_env()? {host.serve(|stream|{let result=serve(&mut browser,stream.try_clone()?,&stream);browser.transport.pause();result})}
    else {serve(&mut browser,io::stdin().lock(),io::stdout().lock())}
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn continuous_timeline_inputs_are_bounded_and_revision_checked() {
        let mut t=Timeline::new("Test".into(),"Seconds".into(),100.).unwrap();
        t.edit_step=0.01;
        for i in 0..8 {t.lane(format!("Lane {i}"),vec![]).unwrap();}
        let mut b=Browser::new(t);
        let key=|key|RootInput::Key{key,down:true,repeat:false,modifiers:0};
        b.root_input(key(NavigationKey::End));assert_eq!(b.cursor,100.);
        b.root_input(key(NavigationKey::Home));assert_eq!(b.cursor,0.);
        b.root_input(RootInput::Wheel{region:ScrollRegion::Gallery,mode:DeltaMode::Line,delta:[0.,-4.],client:[0.;2],modifiers:1});
        assert_eq!(b.span,50.);
        b.root_input(RootInput::Wheel{region:ScrollRegion::Gallery,mode:DeltaMode::Line,delta:[12.,0.],client:[0.;2],modifiers:0});
        assert_eq!(b.first,50.);
        b.root_input(RootInput::Wheel{region:ScrollRegion::Tree,mode:DeltaMode::Line,delta:[0.,32.],client:[0.;2],modifiers:0});
        assert_eq!(b.page,3);
        let scene=b.scene(1);scene.validate().unwrap();
        let frame=|kind,button,buttons,offset|PointerFrame {revision:1,event:wyndlet_surface::spatial_pointer::Event {
            kind,target:Target(SCRUB),related_target:None,sample:wyndlet_surface::spatial_pointer::Sample {pointer_id:1,pointer_type:PointerType::Mouse,is_primary:true,
            client:[0.;2],canvas:[0.;2],button,buttons,pressure:if buttons==0 {0.}else{0.5},width:1.,height:1.,tilt_x:0,tilt_y:0,twist:0,modifiers:0,timestamp_ms:0.}},
            geometry:Some(pointer::HitGeometry {offset:[offset,0.],position:[0.;3],normal:[0.,0.,1.]})};
        let down=frame(PointerKind::Down,0,1,390.);assert!(down.admitted(&scene));b.pointer(down);
        assert_eq!(b.cursor,75.);assert_eq!(pointer::capture_intent(&b.scene(2)).unwrap(),pointer::CaptureIntent::Requested(Target(SCRUB)));
        b.pointer(frame(PointerKind::Move,-1,1,2000.));assert_eq!(b.cursor,100.);
        b.pointer(frame(PointerKind::Cancel,-1,0,0.));assert_eq!(b.cursor,0.);assert!(b.scrub.is_none());
        b.pointer(down);b.pointer(frame(PointerKind::Up,0,0,0.));assert_eq!(b.cursor,50.);
        assert_eq!(pointer::capture_intent(&b.scene(3)).unwrap(),pointer::CaptureIntent::Released);
        let mut input=Vec::new();pointer::write_request(&mut input,Request::Activation(Command::INITIAL)).unwrap();
        pointer::write_request(&mut input,Request::Input(pointer::InputFrame{revision:9,event:key(NavigationKey::Home)})).unwrap();
        assert!(serve(&mut b,input.as_slice(),Vec::new()).is_err());
    }

    #[test]
    fn corrected_frames_are_authoritative_and_beat_one_is_not_first_anchor() {
        let hash = "a".repeat(64);
        let doc = json!({"schema":"stemlab.beat-timeline.v1","pips_per_beat":64,
            "source_audio":{"sha256":hash,"sample_rate":48000,"num_frames":480000,"num_channels":2},
            "consensus_sha256":"b".repeat(64),"origin_beat":1,"review_status":"estimated",
            "beats":[{"frame":2400,"beat":0},{"frame":26400,"beat":1},{"frame":55200,"beat":2}]});
        let t = stem_map(&doc).unwrap();
        assert_eq!(t.lanes[0].events[0].detail,"sample 2400 / pip -64");
        assert_eq!(t.lanes[0].events[1].title,"BEAT 1");
        assert_eq!(t.lanes[1].events[0].title,"120.00 BPM");
        assert_eq!(t.lanes[1].events[1].title,"100.00 BPM");
        let mut browser=Browser::new(t);
        browser.scene(1).validate().unwrap();
        browser.activate(1001);
        let selected=browser.scene(2);
        selected.validate().unwrap();
        assert!(selected.nodes.iter().any(|n| n.id==1001 && n.elevation==18));
        assert!(selected.nodes.iter().any(|n| n.id==22 && n.label.contains("sample 26400")));
    }

    #[test]
    fn rational_interchange_transition_does_not_extend_programme() {
        let doc=json!({"schema":"framerudiments.timeline-interchange.v1","name":"Edit","fps":[30000,1001],"tracks":[{"id":"V1","kind":"video","items":[{"type":"clip","duration_frames":150},{"type":"transition","in_frames":15,"out_frames":15,"style":"dissolve"},{"type":"clip","duration_frames":150}]}]});
        let t=frame_manifest(&doc).unwrap();
        assert!((t.duration-10.01).abs()<1e-10);
        assert_eq!(t.lanes[1].events[0].detail,"cut 150 / 15+15 frames");
        assert!((t.lanes[1].events[0].start-4.5045).abs()<1e-10);
        let mut browser=Browser::new(t);
        browser.scene(1).validate().unwrap();
        browser.activate(2); browser.scene(2).validate().unwrap();
    }

    #[test]
    fn midi_pitches_have_distinct_solid_heights_and_read_only_detail() {
        let doc=json!({"schema_version":1,"project_id":"fixture","revision":2,"title":"Score","duration_seconds":2,"lanes":[{"id":"notes","title":"Notes","kind":"midi","content":{"type":"notes","items":[{"start":0,"end":0.5,"value":24,"start_tick":0,"end_tick":480},{"start":0.7,"end":1.2,"value":84,"start_tick":672,"end_tick":1152}]}}],"grid":[{"time":0},{"time":1}]});
        let mut browser=Browser::new(tune(&doc).unwrap());
        let scene=browser.scene(1); scene.validate().unwrap();
        let a=scene.nodes.iter().find(|n|n.id==1000).unwrap();
        let b=scene.nodes.iter().find(|n|n.id==1001).unwrap();
        assert!(a.rect[1]>b.rect[1] && a.depth<b.depth);
        browser.activate(1001);
        let selected=browser.scene(2); selected.validate().unwrap();
        assert!(selected.nodes.iter().any(|n|n.id==22 && n.label.contains("ticks 672..1152")));
    }

    #[test]
    fn dense_lanes_fit_the_wire_budget_at_all_zoom_levels() {
        let mut timeline=Timeline::new("Dense".into(),"Seconds".into(),100.).unwrap();
        for lane in 0..4 {
            timeline.lane(format!("Lane {lane}"),(0..1000).map(|i|event(i as f64/10.,i as f64/10.,"Point","Observed",Kind::Point)).collect()).unwrap();
        }
        let mut browser=Browser::new(timeline);
        for revision in 1..40 {
            browser.scene(revision).validate().unwrap();
            browser.activate([2,2,5,3,7,6,4,1][revision as usize%8]);
        }
    }
}
