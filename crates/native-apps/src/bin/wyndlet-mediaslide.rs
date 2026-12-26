//! Native, read-only directory interface Cog. Owns navigation, selection,
//! pagination and preview decoding in this independent process. Wyndlet gets
//! declarative solid nodes, not paths, file handles or application code.
use std::{ffi::OsString, fs, io::{self, Cursor, Read}, path::{Path, PathBuf}};
use wyndlet_surface::spatial_ui::{self as wire, Command, Group, Node, Preview, Scene};

const MAX_ENTRIES: usize = 4096;
const MAX_SCAN: usize = 16384;
const MAX_FILE_BYTES: u64 = 12 * 1024 * 1024;
const PAGE: usize = 6;
const CARD: [u8; 3] = [41, 68, 89];
const ACTIVE: [u8; 3] = [35, 113, 121];
const FOLDER: [u8; 3] = [134, 93, 44];
const DARK: [u8; 3] = [23, 36, 52];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode { List, Details, Thumbnails, Slide }
const MODES: [Mode; 4] = [Mode::List, Mode::Details, Mode::Thumbnails, Mode::Slide];
#[derive(Debug)]
struct Entry { path: PathBuf, name: OsString, directory: bool, bytes: u64 }
struct Browser {
    root: PathBuf,
    directory: PathBuf,
    entries: Vec<Entry>,
    selected: Option<usize>,
    page: usize,
    mode: Mode,
    tilted: bool,
    status: String,
    preview_cache: std::collections::BTreeMap<PathBuf, Option<Preview>>,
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
        result.push(Entry { path, name: item.file_name(), directory: meta.is_dir(), bytes: meta.len() });
    }
    result.sort_by(|a,b| b.directory.cmp(&a.directory).then_with(|| a.name.to_string_lossy().to_lowercase().cmp(&b.name.to_string_lossy().to_lowercase())).then_with(|| a.name.cmp(&b.name)));
    Ok((result, capped))
}
fn png_preview(root: &Path, path: &Path) -> Option<Preview> {
    if !path.extension()?.to_str()?.eq_ignore_ascii_case("png") { return None; }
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
        let mut browser = Self { directory: root.clone(), root, entries: Vec::new(), selected: None, page: 0, mode: Mode::Thumbnails, tilted: false, status: String::new(), preview_cache: Default::default() };
        browser.reload(browser.root.clone())?;
        Ok(browser)
    }
    fn reload(&mut self, dir: PathBuf) -> io::Result<()> {
        let (entries, capped) = scan(&self.root, &dir)?;
        self.directory = inside(&self.root, &dir)?;
        self.entries = entries;
        self.selected = (!self.entries.is_empty()).then_some(0);
        self.page = 0;
        self.preview_cache.clear();
        self.status = if capped { "SCAN LIMIT REACHED".into() } else { format!("{} ITEMS", self.entries.len()) };
        Ok(())
    }
    fn pages(&self) -> usize { self.entries.len().div_ceil(PAGE).max(1) }
    fn select(&mut self, index: usize) {
        if index < self.entries.len() { self.selected = Some(index); self.page = index / PAGE; }
    }
    fn activate(&mut self, id: u32) {
        match id {
            1..=4 => { self.mode = MODES[id as usize - 1]; if let Some(i) = self.selected { self.page = i / PAGE; } }
            5 if self.directory != self.root => {
                if let Some(parent) = self.directory.parent().map(Path::to_path_buf) {
                    if let Err(e) = self.reload(parent) { self.status = format!("ERROR {:?}", e.kind()); }
                }
            }
            6 | 7 => {
                let page = if id == 6 { self.page.saturating_sub(1) } else { (self.page + 1).min(self.pages() - 1) };
                if page != self.page { self.select(page * PAGE); }
            }
            8 => {
                if let Some(entry) = self.selected.and_then(|i| self.entries.get(i)) {
                    if entry.directory {
                        let path = entry.path.clone();
                        if let Err(e) = self.reload(path) { self.status = format!("ERROR {:?}", e.kind()); }
                    } else { self.mode = Mode::Slide; }
                }
            }
            9 => { if let Err(e) = self.reload(self.directory.clone()) { self.status = format!("ERROR {:?}", e.kind()); } }
            10 | 11 => {
                if let Some(i) = self.selected { self.select(if id == 10 { i.saturating_sub(1) } else { i.saturating_add(1).min(self.entries.len() - 1) }); }
            }
            12 if self.mode == Mode::Slide => self.tilted = !self.tilted,
            100..=105 => self.select(self.page * PAGE + (id - 100) as usize),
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
        let gallery = matches!(self.mode, Mode::Thumbnails | Mode::Slide);
        if gallery {
            let tilted = self.mode == Mode::Slide && self.tilted;
            groups.push(Group { id: 1000, parent: 0,
                pivot: if self.mode == Mode::Slide {[500,418,35]} else {[500,295,35]},
                translation: [0,0,if tilted {12} else {0}],
                angles: [0,if tilted {12} else {0},0] });
        }
        for (i, mode) in MODES.into_iter().enumerate() {
            nodes.push(node(i as u32 + 1, [10 + i as u16 * 200, 10, 190, 58], ["LIST", "DETAILS", "THUMBNAILS", "SLIDE"][i], if self.mode == mode { ACTIVE } else { CARD }, true, 18));
        }
        nodes.push(node(5, [810,10,84,58], "UP", CARD, self.directory != self.root, 18));
        nodes.push(node(9, [904,10,86,58], "SCAN", CARD, true, 18));
        let rel = self.directory.strip_prefix(&self.root).unwrap_or(Path::new(""));
        let location = if rel.as_os_str().is_empty() { "ROOT".to_string() } else { format!("ROOT / {}", rel.display()) };
        nodes.push(node(20, [10,78,980,42], &location, DARK, false, 8));
        let start = self.page * PAGE;
        let end = (start + PAGE).min(self.entries.len());
        for index in start..end {
            let i = (index - start) as u16;
            let entry = &self.entries[index];
            let name = entry.name.to_string_lossy();
            let selected = self.selected == Some(index);
            let colour = if selected { ACTIVE } else if entry.directory { FOLDER } else { CARD };
            let (rect, title, depth) = match self.mode {
                Mode::List => ([10, 130+i*56, 980, 49], format!("{} {}", if entry.directory { "DIR" } else { "FILE" }, label(&name, 45)), 14),
                Mode::Details => ([10,130+i*56,980,49], format!("{}   {}", label(&name, 29), if entry.directory { "DIRECTORY".into() } else { format!("{} B",entry.bytes) }), 14),
                Mode::Thumbnails => ([10+(i%3)*330,130+(i/3)*170,320,160], if entry.directory { format!("DIR - {}", label(&name, 19)) } else { label(&name, 25) }, if selected { 45 } else { 25 }),
                Mode::Slide => ([10+i*165, 370, 155, 96], if entry.directory { format!("DIR - {}", label(&name, 12)) } else { label(&name, 18) }, if selected { 38 } else { 18 }),
            };
            let mut card = node(100+u32::from(i), rect, &title, colour, true, depth);
            if matches!(self.mode, Mode::Thumbnails | Mode::Slide) {
                card.preview = self.preview(index);
                if self.mode == Mode::Slide && !selected {
                    // Real turned cards: rotate only where the enclosing depth
                    // remains inside the declared local content volume.
                    card.yaw = if self.selected.is_some_and(|s| s > index) { 15 } else { -15 };
                    card.elevation = 25;
                }
            }
            if gallery {
                // An independently lifted selection is nested under the shared
                // gallery/filmstrip pose. Group IDs are never action IDs.
                let id = 1100 + u32::from(i);
                let [x,y,w,h] = card.rect;
                groups.push(Group { id, parent: 1000, pivot: [x+w/2,y+h/2,25],
                    translation: [0,0,if selected {24} else {0}],
                    // Keep the original node-local yaw; the group adds pitch.
                    // For selected cards the lift keeps all rear corners clear.
                    angles: [0,if selected {-6} else {0},0] });
                card.parent = id;
            }
            nodes.push(card);
        }
        if self.mode == Mode::Slide {
            nodes.push(node(12,[10,288,150,62], if self.tilted {"FLAT"} else {"TILT"}, if self.tilted {ACTIVE} else {CARD}, true, 20));
            if let Some(i) = self.selected {
                let entry = &self.entries[i];
                let title = format!("{} - {}", label(&entry.name.to_string_lossy(), 35), if entry.directory { "DIR".into() } else { format!("{} B", entry.bytes) });
                let mut stage = node(21, [170,130,660,228], &title, if entry.directory { FOLDER } else { DARK }, false, 50);
                stage.preview = self.preview(i);
                nodes.push(stage);
                nodes.push(node(10,[10,165,150,112], "PREV ITEM", CARD, i > 0, 20));
                nodes.push(node(11,[840,165,150,112], "NEXT ITEM", CARD, i+1 < self.entries.len(), 20));
            }
        }
        nodes.push(node(6,[10,480,145,70], "PREV PAGE", CARD, self.page > 0, 20));
        nodes.push(node(7,[165,480,145,70], "NEXT PAGE", CARD, self.page+1 < self.pages(), 20));
        nodes.push(node(22,[320,480,490,70], &format!("PAGE {}/{} - {}", self.page+1, self.pages(), self.status), DARK, false, 8));
        nodes.push(node(8,[820,480,170,70], "OPEN", ACTIVE, self.selected.is_some(), 30));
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

fn serve_connection(browser: &mut Browser, mut input: impl io::Read, mut output: impl io::Write) -> io::Result<()> {
    // Scene revisions are scoped to the connection; directory, selection and
    // presentation mode remain owned by the persistent application process.
    let mut current: Option<Scene> = None;
    while let Some(command) = wire::read_command(&mut input)? {
        let revision = if let Some(scene) = &current {
            if !scene.actionable(command) { return Err(invalid("stale or disabled spatial action")); }
            browser.activate(command.node);
            scene.revision.checked_add(1).ok_or_else(|| invalid("scene revision exhausted"))?
        } else {
            if command != Command::INITIAL { return Err(invalid("initial spatial command required")); }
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
        let mut browser = Browser { root: PathBuf::from("root"), directory: PathBuf::from("root"), entries: (0..13).map(|i| Entry {path: PathBuf::from(format!("root/file-{i}.txt")), name: format!("file-{i}.txt").into(), directory: false, bytes: i }).collect(), selected: Some(0), page: 0, mode: Mode::Thumbnails, tilted: false, status: "13 ITEMS".into(), preview_cache: Default::default() };
        browser.activate(7); browser.activate(102);
        assert_eq!(browser.selected, Some(8));
        for mode in 1..=4 { browser.activate(mode); browser.scene(u64::from(mode)).validate().unwrap(); assert_eq!(browser.selected, Some(8)); }
        assert_eq!(browser.page, 1);
    }
    #[test]
    fn all_selection_positions_and_tilt_modes_stay_inside_volume() {
        let mut browser = Browser { root: PathBuf::from("root"), directory: PathBuf::from("root"), entries: (0..13).map(|i| Entry {path: PathBuf::from(format!("root/file-{i}.txt")), name: format!("file-{i}.txt").into(), directory: false, bytes: i }).collect(), selected: Some(0), page: 0, mode: Mode::Thumbnails, tilted: false, status: "13 ITEMS".into(), preview_cache: Default::default() };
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

}
