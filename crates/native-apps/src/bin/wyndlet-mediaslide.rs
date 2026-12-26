//! Native, read-only directory interface Cog. Owns navigation, selection,
//! pagination and preview decoding in this independent process. Wyndlet gets
//! declarative solid nodes, not paths, file handles or application code.
use std::{collections::BTreeMap, ffi::OsString, fs, io::{self, Cursor, Read}, path::{Path, PathBuf}, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
use wyndlet_surface::{
    spatial_ui::{self as wire, Command, Group, Node, Preview, Scene},
    spatial_controls::{Axis, ScrollBar3D, ScrollView3D, SplitPane3D},
    spatial_pointer::{Kind, PointerType},
    spatial_pointer_wire::{self as pointer, PointerFrame, Request, RootInput, ScrollRegion, DeltaMode, NavigationKey},
};

const MAX_ENTRIES: usize = 4096;
const MAX_SCAN: usize = 16384;
const MAX_FILE_BYTES: u64 = 12 * 1024 * 1024;
const PAGE: usize = 6;
const TREE_ROWS: usize = 7;
const MAX_TREE_BRANCHES: usize = 64;
const MAX_TREE_DEPTH: usize = 32;
const MAX_TREE_ROWS: usize = 8192;
const MAX_HISTORY: usize = 128;
const SLIDE_INTERVAL: Duration = Duration::from_secs(3);
const CARD: [u8; 3] = [41, 68, 89];
const ACTIVE: [u8; 3] = [35, 113, 121];
const FOLDER: [u8; 3] = [134, 93, 44];
const DARK: [u8; 3] = [23, 36, 52];
const SIZE_SLIDER: u32 = pointer::DRAG_CONTROL_BASE;
const GAP_SLIDER: u32 = pointer::DRAG_CONTROL_BASE + 1;
const TREE_SCROLL: u32 = pointer::DRAG_CONTROL_BASE + 2;
const GALLERY_SCROLL: u32 = pointer::DRAG_CONTROL_BASE + 3;
const TREE_SPLIT: u32 = pointer::DRAG_CONTROL_BASE + 4;
const INFO_SPLIT: u32 = pointer::DRAG_CONTROL_BASE + 5;
const TREE_MIN: u16 = 220;
const TREE_MAX: u16 = 300;
const INFO_MIN: u16 = 140;
const INFO_MAX: u16 = 200;

fn drag_control(id: u32) -> bool {
    matches!(id, SIZE_SLIDER | GAP_SLIDER | TREE_SCROLL | GALLERY_SCROLL | TREE_SPLIT | INFO_SPLIT)
}
#[derive(Clone, Copy)]
enum DragAnchor {
    Slider,
    Scroll { bar: ScrollBar3D, grab: f32, axis: Axis },
    Split { pane: SplitPane3D, press: f32 },
}
#[derive(Clone, Copy)]
struct HeldControl { key: (u32,u32), anchor: DragAnchor }


fn slider_max(id: u32) -> Option<u8> {
    match id { SIZE_SLIDER => Some(2), GAP_SLIDER => Some(4), _ => None }
}
// The existing preview renderer centres an image in 90% of the solid width.
// The track starts 12/200 of the way in and ends at 188/200. These same
// fractions define the clamped value so the handle follows the pointer.
const TRACK_START: f32 = 0.05 + 0.9 * (12. / 200.);
const TRACK_END: f32 = 0.05 + 0.9 * (188. / 200.);
fn slider_value(offset: f32, width: u16, max: u8) -> u8 {
    let t = ((offset / f32::from(width) - TRACK_START) / (TRACK_END-TRACK_START)).clamp(0.,1.);
    (t * f32::from(max)).round() as u8
}
fn slider_preview(value: u8, max: u8) -> Preview {
    const W: usize = 200;
    const H: usize = 40;
    let mut rgba = vec![0; W*H*4];
    let knob = 12 + 176 * usize::from(value.min(max)) / usize::from(max.max(1));
    for y in 0..H {
        for x in 0..W {
            let dx = x as i32 - knob as i32;
            let dy = y as i32 - 20;
            let rgb = if dx*dx+dy*dy <= 10*10 { [205,248,242] }
                else if (12..=188).contains(&x) && (16..=24).contains(&y) {
                    if x <= knob {[62,194,178]} else {[99,119,136]}
                } else { DARK };
            let i=(y*W+x)*4;
            rgba[i..i+4].copy_from_slice(&[rgb[0],rgb[1],rgb[2],255]);
        }
    }
    Preview {width: W as u16,height: H as u16,rgba}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode { List, Details, Thumbnails, Slide }
const MODES: [Mode; 4] = [Mode::List, Mode::Details, Mode::Thumbnails, Mode::Slide];
#[derive(Debug)]
struct Entry { path: PathBuf, name: OsString, directory: bool, bytes: u64, modified: Option<SystemTime> }

// Separate tree expansion from gallery navigation. Store real paths, not
// display names, and bind row actions to the last emitted scene.
#[derive(Default)]
struct FolderTree {
    branches: BTreeMap<PathBuf, FolderBranch>,
    offset: usize,
    visible: Vec<PathBuf>,
    rows: usize,
    reveal_pending: bool,
}
struct FolderBranch { children: Vec<PathBuf>, capped: bool }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Sort { #[default] NameAsc, NameDesc, SizeAsc, SizeDesc, TypeAsc, TypeDesc, ModifiedAsc, ModifiedDesc }
impl Sort {
    fn next(self) -> Self {
        match self { Self::NameAsc => Self::NameDesc, Self::NameDesc => Self::SizeAsc,
            Self::SizeAsc => Self::SizeDesc, Self::SizeDesc => Self::TypeAsc,
            Self::TypeAsc => Self::TypeDesc, Self::TypeDesc => Self::ModifiedAsc,
            Self::ModifiedAsc => Self::ModifiedDesc, Self::ModifiedDesc => Self::NameAsc }
    }
    fn label(self) -> &'static str {
        match self { Self::NameAsc => "NAME A-Z", Self::NameDesc => "NAME Z-A",
            Self::SizeAsc => "SIZE ASC", Self::SizeDesc => "SIZE DESC",
            Self::TypeAsc => "TYPE A-Z", Self::TypeDesc => "TYPE Z-A",
            Self::ModifiedAsc => "DATE ASC", Self::ModifiedDesc => "DATE DESC" }
    }
}
struct View {
    tree: bool,
    options: bool,
    info: bool,
    nav_hidden: bool,
    stage_hidden: bool,
    stage_full: bool,
    size: u8,
    spacing: u8,
    sort: Sort,
    tree_edge: u16,
    info_width: u16,
    gallery_offset: Option<usize>,
}
impl Default for View {
    fn default() -> Self {
        Self { tree: true, options: false, info: false, nav_hidden: false,
            stage_hidden: false, stage_full: false, size: 1, spacing: 1, sort: Sort::default(),
            tree_edge: 252, info_width: 180, gallery_offset: None }
    }
}
#[derive(Default)]
struct History { back: Vec<PathBuf>, forward: Vec<PathBuf> }
fn push_history(stack: &mut Vec<PathBuf>, path: PathBuf) {
    if stack.len() >= MAX_HISTORY { stack.remove(0); }
    stack.push(path);
}
struct Browser {
    root: PathBuf,
    directory: PathBuf,
    entries: Vec<Entry>,
    selected: Option<usize>,
    page: usize,
    mode: Mode,
    tilted: bool,
    status: String,
    preview_cache: BTreeMap<PathBuf, Option<Preview>>,
    tree: FolderTree,
    view: View,
    history: History,
    slideshow: Option<Instant>,
}

// Current extruded font is ASCII. Preserve the actual OsString/PathBuf for
// identity and navigation, never use the display label to open a file.
fn label(s: &str, max: usize) -> String {
    let mut text: String = s.chars().take(max).map(|ch| if ch.is_ascii_graphic() || ch == ' ' { ch } else { '?' }).collect();
    if s.chars().count() > max && max >= 3 { text.truncate(max - 3); text.push_str("..."); }
    text
}
fn invalid(message: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, message) }
fn inside(root: &Path, path: &Path) -> io::Result<PathBuf> {
    // Do not follow symlink/reparse entries during ordinary browsing. This
    // check is defence in depth, not an OS sandbox against concurrent renames.
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() { return Err(invalid("symbolic link not browsable")); }
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return Err(invalid("reparse point not browsable")); }
    }
    let canonical = path.canonicalize()?;
    if !canonical.starts_with(root) { return Err(invalid("outside selected root")); }
    Ok(canonical)
}
fn scan(root: &Path, dir: &Path) -> io::Result<(Vec<Entry>, bool)> {
    let path = inside(root, dir)?;
    let mut result = Vec::new();
    let mut capped = false;
    for (count, item) in fs::read_dir(path)?.enumerate() {
        if count >= MAX_SCAN || result.len() >= MAX_ENTRIES { capped = true; break; }
        let Ok(item) = item else { continue; };
        let Ok(kind) = item.file_type() else { continue; };
        if !kind.is_file() && !kind.is_dir() { continue; }
        let path = item.path();
        let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
        #[cfg(windows)] {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 { continue; }
        }
        if meta.file_type().is_symlink() || (!meta.is_file() && !meta.is_dir()) { continue; }
        result.push(Entry { path, name: item.file_name(), directory: meta.is_dir(), bytes: meta.len(), modified: meta.modified().ok() });
    }
    result.sort_by(|a,b| b.directory.cmp(&a.directory).then_with(|| a.name.to_string_lossy().to_lowercase().cmp(&b.name.to_string_lossy().to_lowercase())).then_with(|| a.name.cmp(&b.name)));
    Ok((result, capped))
}
fn scan_folders(root: &Path, dir: &Path) -> io::Result<FolderBranch> {
    let dir = inside(root, dir)?;
    let mut children = Vec::new();
    let mut capped = false;
    for (count, item) in fs::read_dir(dir)?.enumerate() {
        if count >= MAX_SCAN || children.len() >= MAX_ENTRIES { capped = true; break; }
        let Ok(item) = item else { continue; };
        let Ok(meta) = fs::symlink_metadata(item.path()) else { continue; };
        if !meta.is_dir() || meta.file_type().is_symlink() { continue; }
        #[cfg(windows)] {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 { continue; }
        }
        children.push(item.path());
    }
    children.sort_by(|a,b| a.file_name().unwrap_or_default().to_string_lossy().to_lowercase()
        .cmp(&b.file_name().unwrap_or_default().to_string_lossy().to_lowercase()).then_with(|| a.cmp(b)));
    Ok(FolderBranch { children, capped })
}
impl FolderTree {
    fn expand(&mut self, root: &Path, path: &Path) -> io::Result<()> {
        if self.branches.contains_key(path) { return Ok(()); }
        if self.branches.len() >= MAX_TREE_BRANCHES { return Err(invalid("tree branch limit; collapse a folder")); }
        let relative = path.strip_prefix(root).map_err(|_| invalid("outside selected root"))?;
        if relative.components().count() >= MAX_TREE_DEPTH { return Err(invalid("tree depth limit")); }
        let branch = scan_folders(root, path)?;
        self.branches.insert(path.to_path_buf(), branch);
        Ok(())
    }
    fn toggle(&mut self, root: &Path, path: &Path) -> io::Result<()> {
        if self.branches.contains_key(path) {
            // Reclaim the entire collapsed subtree and its cached children.
            self.branches.retain(|key,_| !key.starts_with(path));
            Ok(())
        } else { self.expand(root, path) }
    }
    fn reveal(&mut self, root: &Path, path: &Path) -> io::Result<()> {
        self.reveal_pending = true;
        let mut ancestors: Vec<_> = path.ancestors().take_while(|p| p.starts_with(root)).collect();
        ancestors.reverse();
        for ancestor in ancestors { self.expand(root, ancestor)?; }
        Ok(())
    }
    fn flatten(&self, root: &Path) -> (Vec<(PathBuf,usize)>, bool) {
        fn visit(tree: &FolderTree, path: &Path, depth: usize, out: &mut Vec<(PathBuf,usize)>, capped: &mut bool) {
            if out.len() >= MAX_TREE_ROWS { *capped = true; return; }
            out.push((path.to_path_buf(), depth));
            if depth >= MAX_TREE_DEPTH { return; }
            if let Some(branch) = tree.branches.get(path) {
                *capped |= branch.capped;
                for child in &branch.children {
                    if out.len() >= MAX_TREE_ROWS { *capped = true; break; }
                    visit(tree, child, depth+1, out, capped);
                }
            }
        }
        let mut out = Vec::new();
        let mut capped = false;
        visit(self, root, 0, &mut out, &mut capped);
        (out,capped)
    }
}
fn sort_entries(entries: &mut [Entry], sort: Sort) {
    use std::cmp::Ordering;
    fn name(a: &Entry, b: &Entry) -> Ordering {
        a.name.to_string_lossy().to_lowercase().cmp(&b.name.to_string_lossy().to_lowercase()).then_with(|| a.name.cmp(&b.name))
    }
    entries.sort_by(|a,b| b.directory.cmp(&a.directory).then_with(|| {
        match sort {
            Sort::NameAsc => name(a,b), Sort::NameDesc => name(b,a),
            Sort::SizeAsc => a.bytes.cmp(&b.bytes), Sort::SizeDesc => b.bytes.cmp(&a.bytes),
            Sort::TypeAsc => a.path.extension().cmp(&b.path.extension()), Sort::TypeDesc => b.path.extension().cmp(&a.path.extension()),
            Sort::ModifiedAsc => a.modified.cmp(&b.modified), Sort::ModifiedDesc => b.modified.cmp(&a.modified),
        }.then_with(|| name(a,b))
    }));
}
fn is_png(path: &Path) -> bool {
    path.extension().and_then(|ext|ext.to_str()).is_some_and(|ext|ext.eq_ignore_ascii_case("png"))
}
fn modified_date(time: Option<SystemTime>) -> String {
    // UTC date without a platform-specific time library. Civil date conversion
    // uses Gregorian 400-year eras and supports pre-1970 timestamps too.
    let Some(time)=time else {return "-".into();};
    let days=match time.duration_since(UNIX_EPOCH) {
        Ok(d)=>(d.as_secs()/86400) as i64,
        Err(e)=>-((e.duration().as_secs()/86400) as i64)-i64::from(e.duration().as_secs()%86400!=0 || e.duration().subsec_nanos()!=0),
    };
    let z=days+719468;
    let era=z.div_euclid(146097);
    let doe=z-era*146097;
    let yoe=(doe-doe/1460+doe/36524-doe/146096)/365;
    let mut y=yoe+era*400;
    let doy=doe-(365*yoe+yoe/4-yoe/100);
    let mp=(5*doy+2)/153;
    let d=doy-(153*mp+2)/5+1;
    let m=mp+if mp<10 {3} else {-9};
    y+=i64::from(m<=2);
    format!("{y:04}-{m:02}-{d:02}")
}
fn png_preview(root: &Path, path: &Path) -> Option<Preview> {
    if !is_png(path) { return None; }
    let path = inside(root, path).ok()?;
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES { return None; }
    let mut bytes = Vec::new();
    fs::File::open(path).ok()?.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_FILE_BYTES { return None; }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?.thumbnail(256, 256).to_rgba8();
    Some(Preview { width: img.width() as u16, height: img.height() as u16, rgba: img.into_raw() })
}
impl Browser {
    fn new(root: PathBuf) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !root.is_dir() { return Err(invalid("root must be a directory")); }
        let mut browser = Self { directory: root.clone(), root, entries: Vec::new(), selected: None, page: 0, mode: Mode::Thumbnails, tilted: false, status: String::new(), preview_cache: Default::default(), tree: Default::default(), view: Default::default(), history: Default::default(), slideshow: None };
        browser.reload(browser.root.clone())?;
        browser.reveal_directory();
        Ok(browser)
    }
    fn reload(&mut self, dir: PathBuf) -> io::Result<()> {
        let (entries, capped) = scan(&self.root, &dir)?;
        self.directory = inside(&self.root, &dir)?;
        self.entries = entries;
        sort_entries(&mut self.entries, self.view.sort);
        self.selected = (!self.entries.is_empty()).then_some(0);
        self.page = 0;
        self.view.gallery_offset = None;
        self.preview_cache.clear();
        self.status = if capped { "SCAN LIMIT REACHED".into() } else { format!("{} ITEMS", self.entries.len()) };
        Ok(())
    }
    fn page_len(&self) -> usize {
        match self.mode {
            Mode::List | Mode::Details => PAGE,
            Mode::Thumbnails | Mode::Slide => [8, PAGE, 4][self.view.size as usize],
        }
    }
    fn pages(&self) -> usize { self.entries.len().div_ceil(self.page_len()).max(1) }
    fn gallery_start(&self) -> usize {
        self.view.gallery_offset.unwrap_or(self.page.saturating_mul(self.page_len())).min(self.entries.len())
    }
    fn gallery_view(&self) -> ScrollView3D {
        ScrollView3D::new(self.entries.len(),self.page_len(),self.gallery_start())
    }
    fn set_gallery_offset(&mut self, offset: usize) {
        let view=self.gallery_view();
        let offset=view.at(offset).offset;
        // An unchanged thumb press must not reposition a legacy partial page.
        if offset==view.offset { return; }
        self.slideshow=None;
        self.view.gallery_offset=Some(offset);
        self.page=offset/self.page_len();
    }
    fn tree_view(&self) -> ScrollView3D {
        let (flat,_) = self.tree.flatten(&self.root);
        ScrollView3D::new(flat.len(),self.tree.rows,self.tree.offset)
    }
    fn set_tree_offset(&mut self, offset: usize) {
        self.tree.reveal_pending=false;
        self.tree.offset=self.tree_view().at(offset).offset;
    }
    fn select(&mut self, index: usize) {
        if index < self.entries.len() {
            self.selected=Some(index); self.page=index/self.page_len(); self.view.gallery_offset=None;
        }
    }
    fn repage(&mut self) {
        self.page=self.selected.map_or(0,|i|i/self.page_len()); self.view.gallery_offset=None;
    }
    fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        if mode != Mode::Slide { self.view.stage_full = false; }
        self.repage();
    }
    fn reveal_directory(&mut self) {
        if let Err(e) = self.tree.reveal(&self.root, &self.directory) {
            self.status = format!("TREE: {}", e);
        }
    }
    fn navigate(&mut self, path: PathBuf) {
        if path == self.directory { self.reveal_directory(); return; }
        let previous = self.directory.clone();
        match self.reload(path) {
            Ok(()) => { push_history(&mut self.history.back, previous); self.history.forward.clear(); self.reveal_directory(); }
            Err(e) => self.status = format!("ERROR {:?}", e.kind()),
        }
    }
    fn history_step(&mut self, back: bool) {
        let path = if back { self.history.back.last() } else { self.history.forward.last() }.cloned();
        let Some(path) = path else { return; };
        let previous = self.directory.clone();
        match self.reload(path) {
            Ok(()) => {
                if back { self.history.back.pop(); push_history(&mut self.history.forward, previous); }
                else { self.history.forward.pop(); push_history(&mut self.history.back, previous); }
                self.reveal_directory();
            }
            Err(e) => self.status = format!("ERROR {:?}", e.kind()),
        }
    }
    fn selected_path(&self) -> Option<PathBuf> {
        self.selected.and_then(|i| self.entries.get(i)).map(|entry| entry.path.clone())
    }
    fn restore_selection(&mut self, path: Option<PathBuf>) {
        if let Some(path) = path {
            if let Some(i) = self.entries.iter().position(|entry| entry.path == path) { self.select(i); }
        }
    }
    fn refresh(&mut self) {
        let path = self.selected_path();
        match self.reload(self.directory.clone()) {
            Ok(()) => {
                self.restore_selection(path);
                // Refresh the current branch without discarding unrelated expansion state.
                self.tree.branches.remove(&self.directory);
                self.reveal_directory();
            }
            Err(e) => self.status = format!("ERROR {:?}", e.kind()),
        }
    }
    fn sort_by(&mut self, sort: Sort) {
        let path = self.selected_path();
        self.view.sort = sort;
        sort_entries(&mut self.entries, sort);
        self.restore_selection(path);
    }
    fn next_image(&self, from: usize) -> Option<usize> {
        self.entries.iter().enumerate().skip(from).find(|(_,entry)| !entry.directory && is_png(&entry.path)).map(|(i,_)|i)
    }
    fn toggle_slideshow(&mut self, now: Instant) {
        if self.slideshow.take().is_some() { return; }
        if self.mode!=Mode::Slide || self.view.stage_hidden { return; }
        if let Some(i)=self.next_image(self.selected.unwrap_or(0)).or_else(||self.next_image(0)) {
            self.select(i);
            self.slideshow=Some(now);
        }
    }
    fn tick_slideshow(&mut self, now: Instant) {
        if !self.slideshow.is_some_and(|start|now.saturating_duration_since(start)>=SLIDE_INTERVAL) { return; }
        if let Some(i)=self.selected.and_then(|i|self.next_image(i+1)) {
            self.select(i);
            self.slideshow=Some(now);
        } else { self.slideshow=None; }
    }
    fn set_slider(&mut self, id: u32, value: u8) {
        match id {
            SIZE_SLIDER => { self.view.size=value.min(2); self.repage(); }
            GAP_SLIDER => self.view.spacing=value.min(4),
            _ => {}
        }
    }
    fn move_selection(&mut self, steps: i32) {
        if self.entries.is_empty() || steps == 0 { return; }
        let selected = self.selected.unwrap_or(0);
        let next = selected.saturating_add_signed(steps as isize).min(self.entries.len() - 1);
        self.slideshow = None;
        self.select(next);
    }
    fn root_input(&mut self, event: RootInput, wheel: &mut WheelRemainder, scene: &Scene) {
        match event {
            RootInput::Wheel { region, mode, delta, modifiers, .. } => {
                if modifiers & 14 != 0 { return; }
                // The viewer may have queued this region before the next scene
                // arrived. Never scroll a hidden tree or a full-stage gallery.
                if region == ScrollRegion::Tree && !scene.nodes.iter().any(|n| n.id == 242) { return; }
                if region == ScrollRegion::Gallery && !scene.nodes.iter().any(|n| matches!(n.id, GALLERY_SCROLL | 100..=107)) { return; }
                let steps = wheel.steps(region, mode, delta);
                if region == ScrollRegion::Tree {
                    if steps != 0 { self.set_tree_offset(self.tree_view().scroll(steps as isize).offset); }
                } else if steps != 0 {
                    self.set_gallery_offset(self.gallery_view().scroll(steps as isize).offset);
                }
            }
            RootInput::Key { key, down: true, repeat, modifiers } if modifiers & 14 == 0 => {
                let columns = if self.mode == Mode::Thumbnails || (self.mode == Mode::Slide && self.view.stage_hidden) {
                    (self.page_len() / 2) as i32
                } else { 1 };
                match key {
                    NavigationKey::ArrowLeft => self.move_selection(-1),
                    NavigationKey::ArrowRight => self.move_selection(1),
                    NavigationKey::ArrowUp => self.move_selection(-columns),
                    NavigationKey::ArrowDown => self.move_selection(columns),
                    NavigationKey::PageUp => self.move_selection(-(self.page_len() as i32)),
                    NavigationKey::PageDown => self.move_selection(self.page_len() as i32),
                    NavigationKey::Home => self.activate(29),
                    NavigationKey::End => self.activate(30),
                    NavigationKey::Enter if !repeat => self.activate(8),
                    NavigationKey::Backspace if !repeat => self.activate(5),
                    NavigationKey::Space if !repeat && self.mode == Mode::Slide && !self.view.stage_hidden => self.activate(31),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    fn drag_anchor(&self, id: u32, node: &Node, offset: [f32;2]) -> Option<DragAnchor> {
        let [w,h]=[node.rect[2],node.rect[3]];
        match id {
            SIZE_SLIDER | GAP_SLIDER => Some(DragAnchor::Slider),
            TREE_SCROLL | GALLERY_SCROLL => {
                let axis=if id==TREE_SCROLL { Axis::Vertical } else { Axis::Horizontal };
                let view=if id==TREE_SCROLL { self.tree_view() } else { self.gallery_view() };
                let bar=ScrollBar3D::new(view,axis,w,h);
                let coordinate=if axis==Axis::Vertical {offset[1]} else {offset[0]};
                Some(DragAnchor::Scroll {bar,grab:bar.grab(coordinate),axis})
            }
            TREE_SPLIT => Some(DragAnchor::Split {pane:SplitPane3D::new(self.view.tree_edge,TREE_MIN,TREE_MAX,false),press:offset[0]}),
            INFO_SPLIT => Some(DragAnchor::Split {pane:SplitPane3D::new(self.view.info_width,INFO_MIN,INFO_MAX,true),press:offset[0]}),
            _ => None,
        }
    }
    fn pointer_event(&mut self, frame: PointerFrame, scene: &Scene, held: &mut Option<HeldControl>) {
        let e=frame.event; let s=e.sample; let id=e.target.0; let key=(s.pointer_id,id);
        let Some(node)=scene.nodes.iter().find(|n|n.id==id && n.actionable) else { return; };
        if s.pointer_type!=PointerType::Mouse || !s.is_primary { return; }
        let matching=(*held).filter(|h|h.key==key);
        let anchor=match e.kind {
            Kind::Down if held.is_none() && s.button==0 && s.buttons&1!=0 => {
                let Some(g)=frame.geometry else { return; };
                let Some(anchor)=self.drag_anchor(id,node,g.offset) else { return; };
                *held=Some(HeldControl {key,anchor}); Some(anchor)
            }
            Kind::Move if s.buttons&1!=0 => matching.map(|h|h.anchor),
            Kind::Up if s.button==0 && s.buttons==0 && matching.is_some() => {
                *held=None; matching.map(|h|h.anchor)
            }
            Kind::Cancel | Kind::LostCapture if matching.is_some() => { *held=None; None }
            _ => None,
        };
        if let (Some(anchor),Some(g))=(anchor,frame.geometry) {
            match anchor {
                DragAnchor::Slider => {
                    if let Some(max)=slider_max(id) { self.set_slider(id,slider_value(g.offset[0],node.rect[2],max)); }
                }
                DragAnchor::Scroll {bar,grab,axis} => {
                    let coordinate=if axis==Axis::Vertical {g.offset[1]} else {g.offset[0]};
                    let offset=bar.offset_at(coordinate,grab);
                    if id==TREE_SCROLL { self.set_tree_offset(offset); } else { self.set_gallery_offset(offset); }
                }
                DragAnchor::Split {pane,press} => {
                    let value=pane.resized(g.offset[0]-press);
                    if id==TREE_SPLIT { self.view.tree_edge=value; } else { self.view.info_width=value; }
                }
            }
        }
    }
    fn activate(&mut self, id: u32) {
        // Manual navigation, sorting and mode changes stop auto-advance. Pure
        // presentation changes may be made while the slideshow is running.
        if !matches!(id,12..=14 | 16 | 19 | 24..=28 | 31 | SIZE_SLIDER | GAP_SLIDER | TREE_SCROLL | GALLERY_SCROLL | TREE_SPLIT | INFO_SPLIT | 220..=226 | 240..=241 | wire::POLL_NODE) {
            self.slideshow=None;
        }
        match id {
            TREE_SCROLL => self.set_tree_offset(self.tree_view().scroll(1).offset),
            GALLERY_SCROLL => self.set_gallery_offset(self.gallery_view().scroll(1).offset),
            TREE_SPLIT => self.view.tree_edge=252,
            INFO_SPLIT => self.view.info_width=180,
            1..=4 => self.set_mode(MODES[id as usize - 1]),
            5 if self.directory != self.root => {
                if let Some(parent) = self.directory.parent().map(Path::to_path_buf) { self.navigate(parent); }
            }
            6 | 7 => {
                let page = if id == 6 { self.page.saturating_sub(1) } else { (self.page + 1).min(self.pages() - 1) };
                if page != self.page { self.select(page * self.page_len()); }
            }
            8 => {
                if let Some(entry) = self.selected.and_then(|i| self.entries.get(i)) {
                    if entry.directory { self.navigate(entry.path.clone()); }
                    else { self.set_mode(Mode::Slide); self.view.stage_hidden = false; }
                }
            }
            9 => self.refresh(),
            10 | 11 => {
                if let Some(i) = self.selected { self.select(if id == 10 { i.saturating_sub(1) } else { i.saturating_add(1).min(self.entries.len() - 1) }); }
            }
            12 if self.mode == Mode::Slide => self.tilted = !self.tilted,
            13 => self.view.tree = !self.view.tree,
            14 => self.view.options = !self.view.options,
            15 => { self.view.stage_hidden = !self.view.stage_hidden; self.view.stage_full = false; }
            16 => self.view.info = !self.view.info,
            17 => self.history_step(true),
            18 => self.history_step(false),
            19 if self.mode == Mode::Slide => { self.view.stage_full = !self.view.stage_full; self.view.stage_hidden = false; }
            23 => self.sort_by(self.view.sort.next()),
            24 => { self.view.size = self.view.size.saturating_sub(1); self.repage(); }
            25 => { self.view.size = (self.view.size + 1).min(2); self.repage(); }
            26 => self.view.spacing = self.view.spacing.saturating_sub(1),
            27 => self.view.spacing = (self.view.spacing + 1).min(4),
            // An old WYC1-only viewer can still adjust the new controls by
            // activating repeatedly. New viewers use WYP1 drag coordinates.
            SIZE_SLIDER => self.set_slider(id,(self.view.size+1)%3),
            GAP_SLIDER => self.set_slider(id,(self.view.spacing+1)%5),
            28 => self.view.nav_hidden = !self.view.nav_hidden,
            29 => self.select(0),
            30 if !self.entries.is_empty() => self.select(self.entries.len()-1),
            31 => self.toggle_slideshow(Instant::now()),
            wire::POLL_NODE => self.tick_slideshow(Instant::now()),
            100..=107 => {
                let index=self.gallery_start()+(id-100) as usize;
                if self.view.gallery_offset.is_some() {
                    if index<self.entries.len() { self.selected=Some(index); }
                } else { self.select(index); }
            }
            200..=206 => {
                if let Some(path) = self.tree.visible.get((id-200) as usize).cloned() { self.navigate(path); }
            }
            220..=226 => {
                if let Some(path) = self.tree.visible.get((id-220) as usize).cloned() {
                    if let Err(e) = self.tree.toggle(&self.root, &path) { self.status = format!("TREE: {}",e); }
                }
            }
            240 => { self.tree.reveal_pending = false; self.tree.offset = self.tree.offset.saturating_sub(self.tree.rows.max(1)); }
            241 => { self.tree.reveal_pending = false; self.tree.offset = self.tree.offset.saturating_add(self.tree.rows.max(1)); }
            _ => {}
        }
    }
    fn preview(&mut self, index: usize) -> Option<Preview> {
        let item = self.entries.get(index)?;
        if item.directory { return None; }
        let path = item.path.clone();
        if !self.preview_cache.contains_key(&path) {
            if self.preview_cache.len() >= 16 { self.preview_cache.clear(); }
            self.preview_cache.insert(path.clone(), png_preview(&self.root, &path));
        }
        self.preview_cache.get(&path).cloned().flatten()
    }
    fn scene(&mut self, revision: u64) -> Scene {
        fn node(id: u32, rect: [u16;4], title: &str, color: [u8;3], action: bool, depth: u16) -> Node {
            Node { id, parent: 0, rect, label: label(title, wire::MAX_LABEL), actionable: action, colour: color, depth, elevation: 3, yaw: 0, preview: None }
        }
        let mut nodes = Vec::new();
        let mut groups = Vec::new();
        let stage = self.mode == Mode::Slide && !self.view.stage_hidden;
        if !stage { self.slideshow=None; }
        let full = stage && self.view.stage_full;
        let tree_visible = self.view.tree && !full;
        let info_visible = self.view.info && !full;
        let gallery = matches!(self.mode, Mode::Thumbnails | Mode::Slide);
        // Navigation and view controls share the toolbar to stay within the
        // bounded scene budget. They are native solid activation targets.
        let nav_height = if self.view.nav_hidden { 32 } else { 48 };
        let toolbar = if self.view.nav_hidden {
            vec![(28, "SHOW NAV".into(), true, false), (13, "TREE".into(), !full, tree_visible), (19, "EXPAND / EXIT".into(), stage, full)]
        } else if self.view.options {
            vec![(14, "BROWSE".into(), true, false),
                (23, self.view.sort.label().into(), true, false),
                (SIZE_SLIDER, format!("SIZE {}/3",self.view.size+1), true, false),
                (GAP_SLIDER, format!("GAP {}/4",self.view.spacing), true, false),
                (16, "INFO".into(), !full, info_visible),
                (15, if self.view.stage_hidden {"SHOW STAGE"} else {"HIDE STAGE"}.into(), self.mode==Mode::Slide, self.view.stage_hidden),
                (19, if full {"EXIT FULL"} else {"EXPAND"}.into(), stage, full),
                (28, "HIDE NAV".into(), true, false)]
        } else {
            let mut t: Vec<(u32,String,bool,bool)> = MODES.into_iter().enumerate().map(|(i,mode)|
                (i as u32+1,["LIST","DETAILS","THUMBNAILS","SLIDE"][i].into(),true,self.mode==mode)).collect();
            t.extend([(17,"BACK".into(),!self.history.back.is_empty(),false),
                (18,"FORWARD".into(),!self.history.forward.is_empty(),false),
                (5,"UP".into(),self.directory!=self.root,false), (9,"SCAN".into(),true,false),
                (13,"TREE".into(),!full,tree_visible), (14,"VIEW OPTIONS".into(),true,false)]);
            t
        };
        let step = 980 / toolbar.len() as u16;
        for (i,(id,title,enabled,active)) in toolbar.into_iter().enumerate() {
            let mut control=node(id,[10+i as u16*step,8,step-4,nav_height], &title,if active {ACTIVE} else {CARD},enabled,16);
            if let Some(max)=slider_max(id) {
                let value=if id==SIZE_SLIDER {self.view.size} else {self.view.spacing};
                control.preview=Some(slider_preview(value,max));
            }
            nodes.push(control);
        }
        let path_y = 14+nav_height;
        let rel = self.directory.strip_prefix(&self.root).unwrap_or(Path::new(""));
        let location = if rel.as_os_str().is_empty() { "ROOT".to_string() } else { format!("ROOT / {}", rel.display()) };
        nodes.push(node(20,[10,path_y,848,32],&location,DARK,false,8));
        nodes.push(node(pointer::ROOT_INPUT_NODE,[866,path_y,124,32],"WHEEL / KEYS",DARK,false,8));
        let top = path_y+40;
        let bottom = 486u16;
        let left = if tree_visible {self.view.tree_edge} else {10};
        let right = if info_visible {990-self.view.info_width} else {990};
        let width = right-left;
        let height = bottom-top;
        let mut gallery_top = top;
        let mut gallery_height = height;
        // Stage and strip occupy separate volumes. Full stage retains item
        // navigation and a way out, but removes the strip and side panels.
        if stage {
            let strip = if full { 0 } else { 110 };
            let stage_height = height-strip-if full {0} else {8};
            if let Some(i) = self.selected {
                let entry = &self.entries[i];
                let title = format!("{} - {}",label(&entry.name.to_string_lossy(),35),if entry.directory {"DIR".into()} else {format!("{} B",entry.bytes)});
                let mut large = node(21,[left+70,top,width-140,stage_height],&title,if entry.directory {FOLDER} else {DARK},false,50);
                large.preview = self.preview(i);
                nodes.push(large);
                nodes.push(node(10,[left,top+48,64,64],"PREV",CARD,i>0,20));
                nodes.push(node(11,[right-64,top+48,64,64],"NEXT",CARD,i+1<self.entries.len(),20));
            } else { nodes.push(node(21,[left+70,top,width-140,stage_height],"EMPTY FOLDER",DARK,false,8)); }
            if !full { nodes.push(node(12,[left,top+120,64,46],if self.tilted {"FLAT"} else {"TILT"},if self.tilted {ACTIVE} else {CARD},true,16)); }
            let playing=self.slideshow.is_some();
            nodes.push(node(31,[right-64,top+120,64,46],if playing {"STOP"} else {"PLAY SLIDES"},if playing {ACTIVE} else {CARD},playing || self.next_image(0).is_some(),16));
            gallery_top = top+stage_height+if full {0} else {8};
            gallery_height = strip;
        }
        if !full {
            // Keep the scrollbar outside the card viewport, never overlay hits.
            let scroll_height=18;
            let scroll_y=gallery_top+gallery_height-scroll_height;
            gallery_height-=scroll_height+6;
            let view=self.gallery_view();
            let mut bar=node(GALLERY_SCROLL,[left,scroll_y,width,scroll_height],"",CARD,true,12);
            bar.preview=Some(ScrollBar3D::new(view,Axis::Horizontal,width,scroll_height).preview());
            nodes.push(bar);
            let len = self.page_len();
            let start = self.gallery_start();
            let end = if self.view.gallery_offset.is_some() { view.window().range.end } else { (start+len).min(self.entries.len()) };
            let filmstrip = stage;
            let tilted = filmstrip && self.tilted;
            if gallery {
                groups.push(Group { id:1000,parent:0,pivot:[left+width/2,gallery_top+gallery_height/2,35],
                    translation:[0,0,if tilted {12} else {0}],angles:[0,if tilted {12} else {0},0] });
            }
            let columns = if filmstrip {len as u16} else if gallery { (len/2) as u16 } else {1};
            let rows = if filmstrip {1} else if gallery {2} else {len as u16};
            let gap = if gallery {4+u16::from(self.view.spacing)*4} else {4};
            let cell_w = width/columns;
            let cell_h = gallery_height/rows;
            let card_w = cell_w-gap;
            let card_h = cell_h-gap;
            for index in start..end {
                let i = (index-start) as u16;
                let entry = &self.entries[index];
                let name = entry.name.to_string_lossy();
                let selected = self.selected==Some(index);
                let colour = if selected {ACTIVE} else if entry.directory {FOLDER} else {CARD};
                let rect = [left+(i%columns)*cell_w+gap/2,gallery_top+(i/columns)*cell_h+gap/2,card_w,card_h];
                let title = match self.mode {
                    Mode::List => format!("{} {}",if entry.directory {"DIR"} else {"FILE"},label(&name,45)),
                    Mode::Details => format!("{} | {} | {} | {}",label(&name,18),if entry.directory {"DIR".into()} else {label(&entry.path.extension().unwrap_or_default().to_string_lossy(),6)},if entry.directory {"-".into()} else {format!("{} B",entry.bytes)},modified_date(entry.modified)),
                    _ => if entry.directory {format!("DIR - {}",label(&name,19))} else {label(&name,25)},
                };
                let depth = if gallery {if selected {if filmstrip {38} else {45}} else {if filmstrip {18} else {25}}} else {14};
                let mut card = node(100+u32::from(i),rect,&title,colour,true,depth);
                if gallery {
                    card.preview = self.preview(index);
                    if filmstrip && !selected {
                        // Narrow cards can turn further; keep rear corners
                        // above the canvas even at maximum strip width.
                        card.yaw = if self.selected.is_some_and(|s| s>index) {8} else {-8};
                        card.elevation = 30;
                    }
                    let id = 1100+u32::from(i);
                    groups.push(Group {id,parent:1000,pivot:[rect[0]+rect[2]/2,rect[1]+rect[3]/2,25],
                        translation:[0,0,if selected {24} else {0}],angles:[0,if selected {-6} else {0},0]});
                    card.parent=id;
                }
                nodes.push(card);
            }
            if start==end && !stage { nodes.push(node(21,[left,top,width,gallery_height],"EMPTY FOLDER",DARK,false,8)); }
        }
        if info_visible {
            nodes.push(node(INFO_SPLIT,[right,top,10,height],"",ACTIVE,true,16));
            let info_x=right+14;
            let info_w=990-info_x;
            if let Some(entry) = self.selected.and_then(|i| self.entries.get(i)) {
                nodes.push(node(301,[info_x,top,info_w,92],&entry.name.to_string_lossy(),DARK,false,8));
                let kind = if entry.directory {"DIRECTORY".into()} else {format!("{} FILE",entry.path.extension().unwrap_or_default().to_string_lossy())};
                let size = if entry.directory {"SIZE: -".into()} else {format!("{} BYTES",entry.bytes)};
                let details=format!("{} | {} | UTC {}",label(&kind,12),size,modified_date(entry.modified));
                nodes.push(node(303,[info_x,top+98,info_w,110],&details,DARK,false,8));
            } else { nodes.push(node(301,[info_x,top+40,info_w,62],"NO SELECTION",DARK,false,8)); }
        }
        // Transport is selection navigation, not a claim of audio/video decoding.
        let footer = [(29,"FIRST"),(6,"PREV PAGE"),(7,"NEXT PAGE"),(30,"LAST"),(8,"OPEN")];
        let enabled = [self.selected.is_some_and(|i| i>0),self.page>0,self.page+1<self.pages(),self.selected.is_some_and(|i| i+1<self.entries.len()),self.selected.is_some()];
        for (i,(id,title)) in footer.into_iter().enumerate() {
            nodes.push(node(id,[10+i as u16*105,498,100,52],title,if id==8 {ACTIVE} else {CARD},enabled[i],20));
        }
        // The existing polling sentinel is opt-in and occupies the status
        // card; it is never an actionable pointer target.
        let playing=self.slideshow.is_some();
        let position=if self.view.gallery_offset.is_some() && !self.entries.is_empty() {
            let window=self.gallery_view().window().range;
            format!("ITEMS {}-{}/{}",window.start+1,window.end,self.entries.len())
        } else { format!("PAGE {}/{}",self.page+1,self.pages()) };
        nodes.push(node(if playing {wire::POLL_NODE} else {22},[535,498,455,52],&format!("{}{} - {}",if playing {"PLAYING - "} else {""},position,self.status),DARK,false,8));
        // Always compute the number of tree slots after laying out the gallery.
        // The wire budget is shared by every cog; don't weaken it for one app.
        self.tree.visible.clear();
        if tree_visible {
            let (flat,capped) = self.tree.flatten(&self.root);
            let slots = TREE_ROWS.min(wire::MAX_NODES.saturating_sub(nodes.len()+3)/2);
            let tree_nav=nodes.len()+3+slots*2+2<=wire::MAX_NODES;
            self.tree.rows = slots;
            if self.tree.reveal_pending && slots>0 {
                if let Some(index) = flat.iter().position(|(path,_)| path==&self.directory) {
                    if index<self.tree.offset || index>=self.tree.offset+slots { self.tree.offset=index.saturating_sub(slots-1); }
                }
                self.tree.reveal_pending=false;
            }
            self.tree.offset=self.tree.offset.min(flat.len().saturating_sub(slots.max(1)));
            let caption=if capped {"FILESYSTEM (LIMIT)"} else {"FILESYSTEM"};
            nodes.push(node(242,[10,top,left-20,30],caption,DARK,false,8));
            nodes.push(node(TREE_SPLIT,[left-10,top,10,height],"",ACTIVE,true,16));
            let bar_height=height-if tree_nav {76} else {40};
            let view=ScrollView3D::new(flat.len(),slots,self.tree.offset);
            let mut bar=node(TREE_SCROLL,[left-28,top+36,14,bar_height],"",CARD,true,12);
            bar.preview=Some(ScrollBar3D::new(view,Axis::Vertical,14,bar_height).preview());
            nodes.push(bar);
            let row_step=bar_height/(slots.max(1) as u16);
            for (i,(path,depth)) in flat.iter().skip(self.tree.offset).take(slots).enumerate() {
                let expanded=self.tree.branches.contains_key(path);
                let indent=(*depth).min(5) as u16*12;
                let x=10+indent;
                let y=top+36+i as u16*row_step;
                let name=path.file_name().unwrap_or_else(||path.as_os_str()).to_string_lossy();
                let can_expand=expanded || (*depth<MAX_TREE_DEPTH && self.tree.branches.len()<MAX_TREE_BRANCHES);
                nodes.push(node(220+i as u32,[x,y,28,row_step-4],if expanded {"-"} else {"+"},CARD,can_expand,12));
                nodes.push(node(200+i as u32,[x+32,y,left-76-indent,row_step-4],&label(&name,25),if path==&self.directory {ACTIVE} else {FOLDER},true,14));
                self.tree.visible.push(path.clone());
            }
            if tree_nav {
                let button_w=(left-24)/2;
                nodes.push(node(240,[10,bottom-34,button_w,32],"TREE UP",CARD,self.tree.offset>0,12));
                nodes.push(node(241,[14+button_w,bottom-34,button_w,32],"TREE DOWN",CARD,self.tree.offset+slots<flat.len(),12));
            }
        }
        Scene { revision, groups, nodes }
    }

}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--root")) { return Err(invalid("explicit --root required")); }
    let root = args.next().ok_or_else(|| invalid("missing root"))?;
    if args.next().is_some() { return Err(invalid("unexpected argument")); }
    let mut browser = Browser::new(PathBuf::from(root))?;
    if let Some(host) = wyndlet_surface::attachment::Host::from_env()? {
        host.serve(|stream| serve_connection(&mut browser, stream.try_clone()?, &stream))
    } else {
        serve_connection(&mut browser, io::stdin().lock(), io::stdout().lock())
    }
}

/// Fractional wheel deltas are retained per region and reset on a new
/// connection or explicit activation. Pixels map to a 40-unit logical row.
/// This scrolls the existing bounded row/card window; it is not pixel animation.
#[derive(Default)]
struct WheelRemainder { tree: f32, gallery: f32 }
impl WheelRemainder {
    fn steps(&mut self, region: ScrollRegion, mode: DeltaMode, delta: [f32; 2]) -> i32 {
        let raw = if region == ScrollRegion::Tree || delta[1].abs() >= delta[0].abs() { delta[1] } else { delta[0] };
        let amount = match mode { DeltaMode::Pixel => raw / 40., DeltaMode::Line => raw, DeltaMode::Page => raw * 6. };
        let slot = if region == ScrollRegion::Tree { &mut self.tree } else { &mut self.gallery };
        *slot = (*slot + amount).clamp(-32., 32.);
        let steps = slot.trunc() as i32;
        *slot -= steps as f32;
        steps
    }
}

fn serve_connection(browser: &mut Browser, mut input: impl io::Read, mut output: impl io::Write) -> io::Result<()> {
    // Scene revisions are scoped to the connection; directory, selection and
    // presentation mode remain owned by the persistent application process.
    let mut current: Option<Scene> = None;
    let mut held=None;
    let mut wheel = WheelRemainder::default();
    while let Some(request) = pointer::read_request(&mut input)? {
        let revision = if let Some(scene) = &current {
            match request {
                Request::Activation(command) => {
                    let poll=scene.revision==command.revision && command.node==wire::POLL_NODE &&
                        scene.nodes.iter().any(|n|n.id==wire::POLL_NODE && !n.actionable);
                    if !scene.actionable(command) && !poll { return Err(invalid("stale or disabled spatial action")); }
                    held=None;
                    if !poll { wheel = WheelRemainder::default(); }
                    browser.activate(command.node);
                }
                Request::Pointer(frame) => {
                    if !frame.admitted(scene) || !drag_control(frame.event.target.0) {
                        return Err(invalid("stale or unsupported pointer target"));
                    }
                    browser.pointer_event(frame,scene,&mut held);
                }
                Request::Input(frame) => {
                    if !frame.valid() || frame.revision != scene.revision || held.is_some()
                        || !scene.nodes.iter().any(|n| n.id == pointer::ROOT_INPUT_NODE && !n.actionable) {
                        return Err(invalid("stale or conflicting root input"));
                    }
                    browser.root_input(frame.event, &mut wheel, scene);
                }
            }
            scene.revision.checked_add(1).ok_or_else(|| invalid("scene revision exhausted"))?
        } else {
            if request != Request::Activation(Command::INITIAL) { return Err(invalid("initial spatial command required")); }
            1
        };
        let scene = browser.scene(revision);
        wire::write_scene(&mut output, &scene)?;
        current = Some(scene);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modes_share_selection_and_all_scenes_are_bounded() {
        let mut browser = Browser { root: PathBuf::from("root"), directory: PathBuf::from("root"), entries: (0..13).map(|i| Entry {path: PathBuf::from(format!("root/file-{i}.txt")), name: format!("file-{i}.txt").into(), directory: false, bytes: i, modified: None }).collect(), selected: Some(0), page: 0, mode: Mode::Thumbnails, tilted: false, status: "13 ITEMS".into(), preview_cache: Default::default(), tree: Default::default(), view: Default::default(), history: Default::default(), slideshow: None };
        browser.activate(7); browser.activate(102);
        assert_eq!(browser.selected, Some(8));
        for mode in 1..=4 { browser.activate(mode); browser.scene(u64::from(mode)).validate().unwrap(); assert_eq!(browser.selected, Some(8)); }
        assert_eq!(browser.page, 1);
    }
    #[test]
    fn all_selection_positions_and_tilt_modes_stay_inside_volume() {
        let mut browser = Browser { root: PathBuf::from("root"), directory: PathBuf::from("root"), entries: (0..13).map(|i| Entry {path: PathBuf::from(format!("root/file-{i}.txt")), name: format!("file-{i}.txt").into(), directory: false, bytes: i, modified: None }).collect(), selected: Some(0), page: 0, mode: Mode::Thumbnails, tilted: false, status: "13 ITEMS".into(), preview_cache: Default::default(), tree: Default::default(), view: Default::default(), history: Default::default(), slideshow: None };
        for mode in MODES {
            browser.mode = mode;
            for selected in 0..browser.entries.len() {
                browser.select(selected);
                for tilted in [false,true] {
                    browser.tilted = tilted;
                    let scene = browser.scene(1);
                    scene.validate().unwrap();
                    if matches!(mode, Mode::Thumbnails | Mode::Slide) {
                        let card = scene.nodes.iter().find(|node| node.id == 100 + (selected % PAGE) as u32).unwrap();
                        assert!(scene.groups.iter().any(|group| group.id == card.parent && group.parent == 1000 && group.translation[2] == 24));
                    }
                }
            }
        }
    }

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU64,Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let stamp=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let path=std::env::temp_dir().join(format!("wyndlet-mediaslide-{}-{}-{}",std::process::id(),stamp,NEXT.fetch_add(1,Ordering::Relaxed)));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture { fn drop(&mut self) { let _=fs::remove_dir_all(&self.0); } }
    #[test]
    fn root_input_wire_roundtrip_updates_scene() {
        let fixture = Fixture::new();
        for i in 0..20 { fs::write(fixture.0.join(format!("file-{i:02}.txt")), b"x").unwrap(); }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        let mut requests = Vec::new();
        pointer::write_request(&mut requests, Request::Activation(Command::INITIAL)).unwrap();
        for (revision, event) in [
            (1, RootInput::Wheel { region: ScrollRegion::Gallery, mode: DeltaMode::Line,
                delta: [0., 7.], client: [50., 50.], modifiers: 0 }),
            (2, RootInput::Key { key: NavigationKey::ArrowRight, down: true, repeat: false, modifiers: 0 }),
            (3, RootInput::Key { key: NavigationKey::ArrowRight, down: false, repeat: false, modifiers: 0 }),
        ] {
            pointer::write_request(&mut requests, Request::Input(pointer::InputFrame {revision, event})).unwrap();
        }
        let mut replies = Vec::new();
        serve_connection(&mut browser, requests.as_slice(), &mut replies).unwrap();
        let mut replies = Cursor::new(replies);
        for revision in 1..=4 {
            let scene = wire::read_scene(&mut replies).unwrap();
            assert_eq!(scene.revision, revision);
            assert!(scene.nodes.iter().any(|n| n.id == pointer::ROOT_INPUT_NODE && !n.actionable));
            scene.validate().unwrap();
        }
        assert_eq!(browser.selected, Some(1));
        assert_eq!(browser.page, 0);
    }
    #[test]
    fn wheel_and_keyboard_navigation_preserve_bounds() {
        let fixture = Fixture::new();
        for i in 0..20 { fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap(); }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        let scene = browser.scene(1);
        let mut wheel = WheelRemainder::default();
        let scroll = |region, delta| RootInput::Wheel { region, mode: DeltaMode::Pixel,
            delta: [0., delta], client: [0., 0.], modifiers: 0 };
        browser.root_input(scroll(ScrollRegion::Tree, 20.), &mut wheel, &scene);
        assert_eq!(browser.tree.offset, 0);
        browser.root_input(scroll(ScrollRegion::Tree, 60.), &mut wheel, &scene);
        assert_eq!(browser.tree.offset, 2);
        assert_eq!(browser.selected, Some(0));
        browser.root_input(scroll(ScrollRegion::Gallery, 80.), &mut wheel, &scene);
        assert_eq!(browser.selected, Some(0));
        assert_eq!(browser.gallery_start(), 2);
        let key = |key, down| RootInput::Key { key, down, repeat: false, modifiers: 0 };
        browser.root_input(key(NavigationKey::End, true), &mut wheel, &scene);
        assert_eq!(browser.selected, Some(19));
        browser.root_input(key(NavigationKey::Home, false), &mut wheel, &scene);
        assert_eq!(browser.selected, Some(19));
        browser.root_input(key(NavigationKey::Home, true), &mut wheel, &scene);
        assert_eq!(browser.selected, Some(0));
        browser.scene(2).validate().unwrap();
    }
    #[test]
    fn tree_expansion_is_independent_and_navigation_is_root_scoped() {
        let fixture=Fixture::new();
        fs::create_dir_all(fixture.0.join("alpha/child")).unwrap();
        fs::create_dir_all(fixture.0.join("beta/deep")).unwrap();
        fs::write(fixture.0.join("alpha/file.txt"),b"a").unwrap();
        let mut browser=Browser::new(fixture.0.clone()).unwrap();
        browser.scene(1).validate().unwrap();
        assert_eq!(browser.tree.branches.len(),1);
        let slot=browser.tree.visible.iter().position(|p| p.ends_with("alpha")).unwrap() as u32;
        browser.activate(220+slot);
        assert_eq!(browser.directory,browser.root);
        assert!(browser.tree.branches.contains_key(&browser.root.join("alpha")));
        assert!(!browser.tree.branches.contains_key(&browser.root.join("beta")));
        browser.scene(2).validate().unwrap();
        let slot=browser.tree.visible.iter().position(|p| p.ends_with("child")).unwrap() as u32;
        browser.activate(200+slot);
        assert!(browser.directory.ends_with("alpha/child"));
        browser.activate(17); assert_eq!(browser.directory,browser.root);
        browser.activate(18); assert!(browser.directory.ends_with("alpha/child"));
        let before=browser.directory.clone();
        browser.navigate(browser.root.parent().unwrap().to_path_buf());
        assert_eq!(browser.directory,before);
        browser.tree.toggle(&browser.root,&browser.root.join("alpha")).unwrap();
        assert!(!browser.tree.branches.keys().any(|p|p.starts_with(browser.root.join("alpha"))));
    }
    #[cfg(unix)]
    #[test]
    fn tree_does_not_follow_symlinks() {
        let fixture=Fixture::new();
        let outside=Fixture::new();
        std::os::unix::fs::symlink(&outside.0,fixture.0.join("escape")).unwrap();
        let mut browser=Browser::new(fixture.0.clone()).unwrap();
        assert!(!browser.tree.flatten(&browser.root).0.iter().any(|(p,_)|p.ends_with("escape")));
        assert!(browser.tree.expand(&browser.root,&browser.root.join("escape")).is_err());
    }
    #[test]
    fn controls_preserve_identity_and_scene_budget_across_layouts() {
        let fixture=Fixture::new();
        for i in 0..14 { fs::write(fixture.0.join(format!("file-{i:02}.txt")),vec![0u8;i+1]).unwrap(); }
        for i in 0..12 { fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap(); }
        let mut browser=Browser::new(fixture.0.clone()).unwrap();
        browser.select(15);
        let selected=browser.selected_path();
        browser.activate(23); browser.activate(24); browser.activate(27);
        assert_eq!(browser.selected_path(),selected);
        assert_eq!(browser.page,browser.selected.unwrap()/browser.page_len());
        for mode in MODES {
            browser.set_mode(mode);
            for size in 0..=2 {
                browser.view.size=size; browser.repage();
                for flags in 0..128u8 {
                    browser.view.tree=flags&1!=0; browser.view.info=flags&2!=0;
                    browser.view.options=flags&4!=0; browser.view.nav_hidden=flags&8!=0;
                    browser.view.stage_hidden=flags&16!=0; browser.view.stage_full=flags&32!=0;
                    browser.tilted=flags&64!=0;
                    for spacing in [0,4] {
                        browser.view.spacing=spacing;
                        let scene=browser.scene(1);
                        scene.validate().unwrap_or_else(|e|panic!("{mode:?}, size {size}, flags {flags}, spacing {spacing}: {e}"));
                        assert_eq!(browser.selected_path(),selected);
                        assert!(scene.nodes.len()<=wire::MAX_NODES);
                    }
                }
            }
        }
    }

    #[test]
    fn scrollbars_and_splitters_keep_selection_and_bounds() {
        let fixture=Fixture::new();
        for i in 0..40 { fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap(); }
        let mut browser=Browser::new(fixture.0.clone()).unwrap();
        browser.view.info=true;
        let mut held=None;
        let scene=browser.scene(1);
        for id in [TREE_SCROLL,GALLERY_SCROLL,TREE_SPLIT,INFO_SPLIT] {
            assert!(scene.nodes.iter().any(|n|n.id==id && n.actionable));
        }
        browser.pointer_event(pointer_frame(1,TREE_SPLIT,Kind::Down,0,1,5.),&scene,&mut held);
        let scene=browser.scene(2);
        browser.pointer_event(pointer_frame(2,TREE_SPLIT,Kind::Move,-1,1,1000.),&scene,&mut held);
        assert_eq!(browser.view.tree_edge,TREE_MAX);
        let scene=browser.scene(3);
        browser.pointer_event(pointer_frame(3,TREE_SPLIT,Kind::Up,0,0,-1000.),&scene,&mut held);
        assert_eq!(browser.view.tree_edge,TREE_MIN);
        assert!(held.is_none());
        let scene=browser.scene(4);
        browser.pointer_event(pointer_frame(4,GALLERY_SCROLL,Kind::Down,0,1,10000.),&scene,&mut held);
        assert_eq!(browser.gallery_start(),40-browser.page_len());
        assert_eq!(browser.selected,Some(0));
        let scene=browser.scene(5);
        browser.pointer_event(pointer_frame(5,GALLERY_SCROLL,Kind::Cancel,-1,0,0.),&scene,&mut held);
        assert!(held.is_none());
        browser.activate(100);
        assert_eq!(browser.selected,Some(40-browser.page_len()));
        assert_eq!(browser.gallery_start(),40-browser.page_len());
        for tree in [TREE_MIN,TREE_MAX] { for info in [INFO_MIN,INFO_MAX] {
            browser.view.tree_edge=tree; browser.view.info_width=info;
            for mode in MODES { browser.set_mode(mode); for size in 0..=2 {
                browser.view.size=size; browser.repage();
                browser.view.spacing=4; browser.tilted=true;
                browser.scene(6).validate().unwrap();
            }}
        }}
    }

    fn pointer_frame(revision:u64,id:u32,kind:Kind,button:i8,buttons:u16,x:f32) -> PointerFrame {
        use wyndlet_surface::{spatial_pointer::{Event,Sample,Target},spatial_pointer_wire::HitGeometry};
        PointerFrame {revision,event:Event {kind,target:Target(id),related_target:None,sample:Sample {
            pointer_id:1,pointer_type:PointerType::Mouse,is_primary:true,client:[x,0.],canvas:[x,0.],
            button,buttons,pressure:if buttons==0 {0.} else {0.5},width:1.,height:1.,tilt_x:0,tilt_y:0,
            twist:0,modifiers:0,timestamp_ms:revision as f64,
        }},geometry:Some(HitGeometry {offset:[x,24.],position:[x,0.,0.],normal:[0.,0.,1.]})}
    }
    #[test]
    fn mixed_scrollbar_and_splitter_wire_stream_preserves_selection() {
        let fixture=Fixture::new();
        for i in 0..40 { fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap(); }
        let mut browser=Browser::new(fixture.0.clone()).unwrap();
        let mut input=Vec::new();
        let tree_frame=|revision,kind,button,buttons,y| {
            let mut frame=pointer_frame(revision,TREE_SCROLL,kind,button,buttons,7.);
            frame.geometry.as_mut().unwrap().offset[1]=y;
            Request::Pointer(frame)
        };
        let requests=[
            Request::Activation(Command::INITIAL),
            Request::Activation(Command {revision:1,node:14}),
            Request::Activation(Command {revision:2,node:16}),
            tree_frame(3,Kind::Down,0,1,20.),
            tree_frame(4,Kind::Move,-1,1,10000.),
            tree_frame(5,Kind::Up,0,0,10000.),
            Request::Pointer(pointer_frame(6,INFO_SPLIT,Kind::Down,0,1,5.)),
            Request::Pointer(pointer_frame(7,INFO_SPLIT,Kind::Move,-1,1,10000.)),
            Request::Pointer(pointer_frame(8,INFO_SPLIT,Kind::Up,0,0,-10000.)),
        ];
        for request in requests { pointer::write_request(&mut input,request).unwrap(); }
        let mut output=Vec::new();
        serve_connection(&mut browser,input.as_slice(),&mut output).unwrap();
        let mut r=output.as_slice();
        for revision in 1..=9 {
            let scene=wire::read_scene(&mut r).unwrap();
            assert_eq!(scene.revision,revision);
            scene.validate().unwrap();
        }
        assert!(r.is_empty());
        assert_eq!(browser.tree.offset,browser.tree_view().max_offset());
        assert_eq!(browser.view.info_width,INFO_MAX);
        assert_eq!(browser.selected,Some(0));
        assert_eq!(browser.gallery_start(),0);
    }
    #[test]
    fn unchanged_scrollbar_press_keeps_partial_legacy_page() {
        let fixture=Fixture::new();
        for i in 0..13 { fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap(); }
        let mut browser=Browser::new(fixture.0.clone()).unwrap();
        browser.select(12);
        assert_eq!(browser.gallery_start(),12);
        browser.set_gallery_offset(browser.gallery_view().max_offset());
        assert_eq!(browser.gallery_start(),12);
        assert_eq!(browser.selected,Some(12));
        assert!(browser.view.gallery_offset.is_none());
        browser.set_gallery_offset(3);
        assert_eq!(browser.gallery_start(),3);
        assert_eq!(browser.selected,Some(12));
    }

    #[test]
    fn mixed_activation_and_captured_slider_stream_preserves_selection() {
        let fixture=Fixture::new();
        for i in 0..15 { fs::write(fixture.0.join(format!("file-{i:02}.txt")),b"x").unwrap(); }
        let mut browser=Browser::new(fixture.0.clone()).unwrap();
        browser.select(11);
        let selected=browser.selected_path();
        let mut input=Vec::new();
        let sequence=[
            Request::Activation(Command::INITIAL),
            Request::Activation(Command {revision:1,node:14}),
            // A move without a press cannot change the slider.
            Request::Pointer(pointer_frame(2,SIZE_SLIDER,Kind::Move,-1,1,1000.)),
            Request::Pointer(pointer_frame(3,SIZE_SLIDER,Kind::Down,0,1,-100.)),
            Request::Pointer(pointer_frame(4,SIZE_SLIDER,Kind::Move,-1,1,1000.)),
            // Release outside the other end; no second click is required.
            Request::Pointer(pointer_frame(5,SIZE_SLIDER,Kind::Up,0,0,-100.)),
            Request::Pointer(pointer_frame(6,GAP_SLIDER,Kind::Down,0,1,1000.)),
            Request::Pointer(pointer_frame(7,GAP_SLIDER,Kind::Cancel,-1,0,-100.)),
            Request::Pointer(pointer_frame(8,GAP_SLIDER,Kind::Move,-1,1,-100.)),
        ];
        for request in sequence { pointer::write_request(&mut input,request).unwrap(); }
        let mut output=Vec::new();
        serve_connection(&mut browser,input.as_slice(),&mut output).unwrap();
        let mut r=output.as_slice();
        let sizes=[None,Some("SIZE 2/3"),Some("SIZE 2/3"),Some("SIZE 1/3"),Some("SIZE 3/3"),Some("SIZE 1/3"),Some("SIZE 1/3"),Some("SIZE 1/3"),Some("SIZE 1/3")];
        for (i,size) in sizes.into_iter().enumerate() {
            let scene=wire::read_scene(&mut r).unwrap();
            assert_eq!(scene.revision,i as u64+1);
            scene.validate().unwrap();
            let found=scene.nodes.iter().find(|n|n.id==SIZE_SLIDER).map(|n|n.label.as_str());
            assert_eq!(found,size);
        }
        assert!(r.is_empty());
        assert_eq!(browser.selected_path(),selected);
        assert_eq!(browser.view.size,0);
        assert_eq!(browser.view.spacing,4);
        assert_eq!(browser.page,11/8);
    }
    #[test]
    fn slider_projection_clamps_and_rounds_to_steps() {
        for max in [2,4] {
            assert_eq!(slider_value(-100.,118,max),0);
            assert_eq!(slider_value(1000.,118,max),max);
            for value in 0..=max {
                let x=118.*(TRACK_START+(TRACK_END-TRACK_START)*f32::from(value)/f32::from(max));
                assert_eq!(slider_value(x,118,max),value);
                let preview=slider_preview(value,max);
                assert_eq!(preview.rgba.len(),usize::from(preview.width)*usize::from(preview.height)*4);
            }
        }
    }
    #[test]
    fn stale_or_non_slider_pointer_fails_closed() {
        let fixture=Fixture::new();
        let mut browser=Browser::new(fixture.0.clone()).unwrap();
        for (revision,id) in [(1,SIZE_SLIDER),(2,14)] {
            let mut input=Vec::new();
            for request in [Request::Activation(Command::INITIAL),Request::Activation(Command {revision:1,node:14}),
                Request::Pointer(pointer_frame(revision,id,Kind::Down,0,1,100.))] {
                pointer::write_request(&mut input,request).unwrap();
            }
            assert!(serve_connection(&mut browser,input.as_slice(),Vec::new()).is_err());
            browser.view.options=false;
        }
    }
    #[test]
    fn slideshow_skips_directories_and_non_images_and_stops_at_end() {
        let fixture=Fixture::new();
        fs::create_dir(fixture.0.join("dir.png")).unwrap();
        for name in ["a.png","b.txt","c.PNG"] { fs::write(fixture.0.join(name),b"fixture").unwrap(); }
        let mut browser=Browser::new(fixture.0.clone()).unwrap();
        browser.set_mode(Mode::Slide);
        let start=Instant::now();
        browser.toggle_slideshow(start);
        assert!(browser.selected_path().unwrap().ends_with("a.png"));
        let scene=browser.scene(1); scene.validate().unwrap();
        assert!(scene.nodes.iter().any(|n|n.id==wire::POLL_NODE && !n.actionable));
        browser.tick_slideshow(start+Duration::from_secs(1));
        assert!(browser.selected_path().unwrap().ends_with("a.png"));
        browser.tick_slideshow(start+SLIDE_INTERVAL);
        assert!(browser.selected_path().unwrap().ends_with("c.PNG"));
        browser.tick_slideshow(start+SLIDE_INTERVAL*2);
        assert!(browser.slideshow.is_none());
        assert!(!browser.scene(2).nodes.iter().any(|n|n.id==wire::POLL_NODE));
    }
    #[test]
    fn date_labels_are_utc() {
        assert_eq!(modified_date(Some(UNIX_EPOCH)),"1970-01-01");
        assert_eq!(modified_date(Some(UNIX_EPOCH-Duration::from_millis(1))),"1969-12-31");
        assert_eq!(modified_date(Some(UNIX_EPOCH+Duration::from_secs(951782400))),"2000-02-29");
    }

}
