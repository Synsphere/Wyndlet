//! Native, read-only directory interface Cog. Owns navigation, selection,
//! pagination and preview decoding in this independent process. Wyndlet gets
//! declarative solid nodes, not paths, file handles or application code.
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wyndlet_surface::{
    spatial_clip::{self as viewport_clip, ClipRect},
    spatial_controls::{
        Axis, ClippedRect3D, MenuFocus3D, ScrollBar3D, ScrollView3D, SmoothScroll3D, SplitPane3D,
        VirtualStrip3D,
    },
    spatial_events::{EventKind, EventPhase, EventTree, UiEvent},
    spatial_graph::{self as graph, Rigid},
    spatial_pointer::{Kind, PointerType, Router, Sample, Target},
    spatial_pointer_wire::{
        self as pointer, DeltaMode, NavigationKey, PointerFrame, Request, RootInput, ScrollRegion,
    },
    spatial_ui::{self as wire, Command, Group, Node, Preview, Scene},
};

mod mediaslide_preview;
use mediaslide_preview::PreviewCache;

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
    matches!(
        id,
        SIZE_SLIDER | GAP_SLIDER | TREE_SCROLL | GALLERY_SCROLL | TREE_SPLIT | INFO_SPLIT
    )
}
#[derive(Clone, Copy)]
enum DragAnchor {
    Slider,
    Scroll {
        bar: ScrollBar3D,
        grab: f32,
        axis: Axis,
        continuous: bool,
    },
    Split {
        pane: SplitPane3D,
        press: f32,
    },
}
#[derive(Clone, Copy)]
struct HeldControl {
    key: (u32, u32),
    anchor: DragAnchor,
}

fn slider_max(id: u32) -> Option<u8> {
    match id {
        SIZE_SLIDER => Some(2),
        GAP_SLIDER => Some(4),
        _ => None,
    }
}
// The existing preview renderer centres an image in 90% of the solid width.
// The track starts 12/200 of the way in and ends at 188/200. These same
// fractions define the clamped value so the handle follows the pointer.
const TRACK_START: f32 = 0.05 + 0.9 * (12. / 200.);
const TRACK_END: f32 = 0.05 + 0.9 * (188. / 200.);
fn slider_value(offset: f32, width: u16, max: u8) -> u8 {
    let t = ((offset / f32::from(width) - TRACK_START) / (TRACK_END - TRACK_START)).clamp(0., 1.);
    (t * f32::from(max)).round() as u8
}
fn slider_preview(value: u8, max: u8) -> Preview {
    const W: usize = 200;
    const H: usize = 40;
    let mut rgba = vec![0; W * H * 4];
    let knob = 12 + 176 * usize::from(value.min(max)) / usize::from(max.max(1));
    for y in 0..H {
        for x in 0..W {
            let dx = x as i32 - knob as i32;
            let dy = y as i32 - 20;
            let rgb = if dx * dx + dy * dy <= 10 * 10 {
                [205, 248, 242]
            } else if (12..=188).contains(&x) && (16..=24).contains(&y) {
                if x <= knob {
                    [62, 194, 178]
                } else {
                    [99, 119, 136]
                }
            } else {
                DARK
            };
            let i = (y * W + x) * 4;
            rgba[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    Preview {
        width: W as u16,
        height: H as u16,
        rgba,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    List,
    Details,
    Thumbnails,
    Slide,
}
const MODES: [Mode; 4] = [Mode::List, Mode::Details, Mode::Thumbnails, Mode::Slide];
#[derive(Debug)]
struct Entry {
    path: PathBuf,
    name: OsString,
    directory: bool,
    bytes: u64,
    modified: Option<SystemTime>,
}

// Separate tree expansion from gallery navigation. Store real paths, not
// display names, and bind row actions to the last emitted scene.
#[derive(Default)]
struct FolderTree {
    branches: BTreeMap<PathBuf, FolderBranch>,
    offset: usize,
    visible: Vec<PathBuf>,
    rows: usize,
    reveal_pending: bool,
    smooth: Option<SmoothScroll3D>,
}
struct FolderBranch {
    children: Vec<PathBuf>,
    capped: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Sort {
    #[default]
    NameAsc,
    NameDesc,
    SizeAsc,
    SizeDesc,
    TypeAsc,
    TypeDesc,
    ModifiedAsc,
    ModifiedDesc,
}
impl Sort {
    const ALL: [Self; 8] = [
        Self::NameAsc,
        Self::NameDesc,
        Self::SizeAsc,
        Self::SizeDesc,
        Self::TypeAsc,
        Self::TypeDesc,
        Self::ModifiedAsc,
        Self::ModifiedDesc,
    ];
    fn next(self) -> Self {
        match self {
            Self::NameAsc => Self::NameDesc,
            Self::NameDesc => Self::SizeAsc,
            Self::SizeAsc => Self::SizeDesc,
            Self::SizeDesc => Self::TypeAsc,
            Self::TypeAsc => Self::TypeDesc,
            Self::TypeDesc => Self::ModifiedAsc,
            Self::ModifiedAsc => Self::ModifiedDesc,
            Self::ModifiedDesc => Self::NameAsc,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::NameAsc => "NAME A-Z",
            Self::NameDesc => "NAME Z-A",
            Self::SizeAsc => "SIZE ASC",
            Self::SizeDesc => "SIZE DESC",
            Self::TypeAsc => "TYPE A-Z",
            Self::TypeDesc => "TYPE Z-A",
            Self::ModifiedAsc => "DATE ASC",
            Self::ModifiedDesc => "DATE DESC",
        }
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
    gallery_smooth: Option<SmoothScroll3D>,
    visible_gallery: Vec<usize>,
    scroll_tick: Option<Instant>,
    renderer_clip: bool,
    context_menu: bool,
    sort_menu: bool,
    sort_nested: bool,
    context_anchor: [f32; 2],
    context_focus: MenuFocus3D,
}
impl Default for View {
    fn default() -> Self {
        Self {
            tree: true,
            options: false,
            info: false,
            nav_hidden: false,
            stage_hidden: false,
            stage_full: false,
            size: 1,
            spacing: 1,
            sort: Sort::default(),
            tree_edge: 252,
            info_width: 180,
            gallery_offset: None,
            gallery_smooth: None,
            visible_gallery: Vec::new(),
            scroll_tick: None,
            renderer_clip: false,
            context_menu: false,
            sort_menu: false,
            sort_nested: false,
            context_anchor: [0.; 2],
            context_focus: MenuFocus3D::default(),
        }
    }
}
#[derive(Default)]
struct History {
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
}
fn push_history(stack: &mut Vec<PathBuf>, path: PathBuf) {
    if stack.len() >= MAX_HISTORY {
        stack.remove(0);
    }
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
    preview_cache: PreviewCache,
    tree: FolderTree,
    view: View,
    history: History,
    slideshow: Option<Instant>,
}

// Current extruded font is ASCII. Preserve the actual OsString/PathBuf for
// identity and navigation, never use the display label to open a file.
fn label(s: &str, max: usize) -> String {
    let mut text: String = s
        .chars()
        .take(max)
        .map(|ch| {
            if ch.is_ascii_graphic() || ch == ' ' {
                ch
            } else {
                '?'
            }
        })
        .collect();
    if s.chars().count() > max && max >= 3 {
        text.truncate(max - 3);
        text.push_str("...");
    }
    text
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn inside(root: &Path, path: &Path) -> io::Result<PathBuf> {
    // Do not follow symlink/reparse entries during ordinary browsing. This
    // check is defence in depth, not an OS sandbox against concurrent renames.
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(invalid("symbolic link not browsable"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid("reparse point not browsable"));
        }
    }
    let canonical = path.canonicalize()?;
    if !canonical.starts_with(root) {
        return Err(invalid("outside selected root"));
    }
    Ok(canonical)
}
fn scan(root: &Path, dir: &Path) -> io::Result<(Vec<Entry>, bool)> {
    let path = inside(root, dir)?;
    let mut result = Vec::new();
    let mut capped = false;
    for (count, item) in fs::read_dir(path)?.enumerate() {
        if count >= MAX_SCAN || result.len() >= MAX_ENTRIES {
            capped = true;
            break;
        }
        let Ok(item) = item else {
            continue;
        };
        let Ok(kind) = item.file_type() else {
            continue;
        };
        if !kind.is_file() && !kind.is_dir() {
            continue;
        }
        let path = item.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                continue;
            }
        }
        if meta.file_type().is_symlink() || (!meta.is_file() && !meta.is_dir()) {
            continue;
        }
        result.push(Entry {
            path,
            name: item.file_name(),
            directory: meta.is_dir(),
            bytes: meta.len(),
            modified: meta.modified().ok(),
        });
    }
    result.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| {
                a.name
                    .to_string_lossy()
                    .to_lowercase()
                    .cmp(&b.name.to_string_lossy().to_lowercase())
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok((result, capped))
}
fn scan_folders(root: &Path, dir: &Path) -> io::Result<FolderBranch> {
    let dir = inside(root, dir)?;
    let mut children = Vec::new();
    let mut capped = false;
    for (count, item) in fs::read_dir(dir)?.enumerate() {
        if count >= MAX_SCAN || children.len() >= MAX_ENTRIES {
            capped = true;
            break;
        }
        let Ok(item) = item else {
            continue;
        };
        let Ok(meta) = fs::symlink_metadata(item.path()) else {
            continue;
        };
        if !meta.is_dir() || meta.file_type().is_symlink() {
            continue;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                continue;
            }
        }
        children.push(item.path());
    }
    children.sort_by(|a, b| {
        a.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
            .cmp(
                &b.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase(),
            )
            .then_with(|| a.cmp(b))
    });
    Ok(FolderBranch { children, capped })
}
impl FolderTree {
    fn expand(&mut self, root: &Path, path: &Path) -> io::Result<()> {
        if self.branches.contains_key(path) {
            return Ok(());
        }
        if self.branches.len() >= MAX_TREE_BRANCHES {
            return Err(invalid("tree branch limit; collapse a folder"));
        }
        let relative = path
            .strip_prefix(root)
            .map_err(|_| invalid("outside selected root"))?;
        if relative.components().count() >= MAX_TREE_DEPTH {
            return Err(invalid("tree depth limit"));
        }
        let branch = scan_folders(root, path)?;
        self.branches.insert(path.to_path_buf(), branch);
        Ok(())
    }
    fn toggle(&mut self, root: &Path, path: &Path) -> io::Result<()> {
        if self.branches.contains_key(path) {
            // Reclaim the entire collapsed subtree and its cached children.
            self.branches.retain(|key, _| !key.starts_with(path));
            Ok(())
        } else {
            self.expand(root, path)
        }
    }
    fn reveal(&mut self, root: &Path, path: &Path) -> io::Result<()> {
        self.reveal_pending = true;
        let mut ancestors: Vec<_> = path
            .ancestors()
            .take_while(|p| p.starts_with(root))
            .collect();
        ancestors.reverse();
        for ancestor in ancestors {
            self.expand(root, ancestor)?;
        }
        Ok(())
    }
    fn flatten(&self, root: &Path) -> (Vec<(PathBuf, usize)>, bool) {
        fn visit(
            tree: &FolderTree,
            path: &Path,
            depth: usize,
            out: &mut Vec<(PathBuf, usize)>,
            capped: &mut bool,
        ) {
            if out.len() >= MAX_TREE_ROWS {
                *capped = true;
                return;
            }
            out.push((path.to_path_buf(), depth));
            if depth >= MAX_TREE_DEPTH {
                return;
            }
            if let Some(branch) = tree.branches.get(path) {
                *capped |= branch.capped;
                for child in &branch.children {
                    if out.len() >= MAX_TREE_ROWS {
                        *capped = true;
                        break;
                    }
                    visit(tree, child, depth + 1, out, capped);
                }
            }
        }
        let mut out = Vec::new();
        let mut capped = false;
        visit(self, root, 0, &mut out, &mut capped);
        (out, capped)
    }
}
fn sort_entries(entries: &mut [Entry], sort: Sort) {
    use std::cmp::Ordering;
    fn name(a: &Entry, b: &Entry) -> Ordering {
        a.name
            .to_string_lossy()
            .to_lowercase()
            .cmp(&b.name.to_string_lossy().to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    }
    entries.sort_by(|a, b| {
        b.directory.cmp(&a.directory).then_with(|| {
            match sort {
                Sort::NameAsc => name(a, b),
                Sort::NameDesc => name(b, a),
                Sort::SizeAsc => a.bytes.cmp(&b.bytes),
                Sort::SizeDesc => b.bytes.cmp(&a.bytes),
                Sort::TypeAsc => a.path.extension().cmp(&b.path.extension()),
                Sort::TypeDesc => b.path.extension().cmp(&a.path.extension()),
                Sort::ModifiedAsc => a.modified.cmp(&b.modified),
                Sort::ModifiedDesc => b.modified.cmp(&a.modified),
            }
            .then_with(|| name(a, b))
        })
    });
}
fn is_png(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
}
fn modified_date(time: Option<SystemTime>) -> String {
    // UTC date without a platform-specific time library. Civil date conversion
    // uses Gregorian 400-year eras and supports pre-1970 timestamps too.
    let Some(time) = time else {
        return "-".into();
    };
    let days = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => (d.as_secs() / 86400) as i64,
        Err(e) => {
            -((e.duration().as_secs() / 86400) as i64)
                - i64::from(e.duration().as_secs() % 86400 != 0 || e.duration().subsec_nanos() != 0)
        }
    };
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    y += i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}
fn png_preview(root: &Path, path: &Path, edge: u16) -> Option<Preview> {
    if !is_png(path) {
        return None;
    }
    let path = inside(root, path).ok()?;
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let img = reader
        .decode()
        .ok()?
        .thumbnail(u32::from(edge), u32::from(edge))
        .to_rgba8();
    Some(Preview {
        width: img.width() as u16,
        height: img.height() as u16,
        rgba: img.into_raw(),
    })
}
impl Browser {
    fn new(root: PathBuf) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(invalid("root must be a directory"));
        }
        let mut browser = Self {
            directory: root.clone(),
            root,
            entries: Vec::new(),
            selected: None,
            page: 0,
            mode: Mode::Thumbnails,
            tilted: false,
            status: String::new(),
            preview_cache: Default::default(),
            tree: Default::default(),
            view: Default::default(),
            history: Default::default(),
            slideshow: None,
        };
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
        self.view.gallery_smooth = None;
        self.view.visible_gallery.clear();
        self.tree.smooth = None;
        self.preview_cache.clear();
        self.status = if capped {
            "SCAN LIMIT REACHED".into()
        } else {
            format!("{} ITEMS", self.entries.len())
        };
        Ok(())
    }
    fn page_len(&self) -> usize {
        match self.mode {
            Mode::List | Mode::Details => PAGE,
            Mode::Thumbnails | Mode::Slide => [8, PAGE, 4][self.view.size as usize],
        }
    }
    fn pages(&self) -> usize {
        self.entries.len().div_ceil(self.page_len()).max(1)
    }
    /// Scroll by rows in list/grid mode and by columns in the filmstrip.
    /// Reserve at least one tree row, even in the densest scene. A filmstrip
    /// with both sidebars may use one fewer whole card to allow an edge card.
    fn smooth_shape(&self) -> (usize, usize, Axis) {
        let len = self.page_len();
        let stage = self.mode == Mode::Slide && !self.view.stage_hidden;
        let gallery = matches!(self.mode, Mode::Thumbnails | Mode::Slide);
        if stage {
            let toolbar = if self.view.nav_hidden {
                3
            } else if self.view.options {
                8
            } else {
                10
            };
            let reserve = toolbar
                + 2
                + 5
                + 1
                + 6
                + (if self.view.info { 3 } else { 0 })
                + (if self.view.tree { 5 } else { 0 });
            let capacity = wire::MAX_NODES.saturating_sub(reserve);
            (
                len.min(capacity.saturating_sub(1).max(1)),
                1,
                Axis::Horizontal,
            )
        } else if gallery {
            (len / 2, 2, Axis::Vertical)
        } else {
            (1, len, Axis::Vertical)
        }
    }
    fn smooth_units(&self) -> (usize, usize, usize) {
        let (cols, rows, axis) = self.smooth_shape();
        if axis == Axis::Horizontal {
            (self.entries.len(), cols, 1)
        } else {
            (self.entries.len().div_ceil(cols), rows, cols)
        }
    }
    fn gallery_start(&self) -> usize {
        if let Some(scroll) = self.view.gallery_smooth {
            let (_, _, stride) = self.smooth_units();
            return (scroll.position().floor() as usize)
                .saturating_mul(stride)
                .min(self.entries.len());
        }
        self.view
            .gallery_offset
            .unwrap_or(self.page.saturating_mul(self.page_len()))
            .min(self.entries.len())
    }
    fn gallery_view(&self) -> ScrollView3D {
        ScrollView3D::new(self.entries.len(), self.page_len(), self.gallery_start())
    }
    fn set_gallery_offset(&mut self, offset: usize) {
        let view = self.gallery_view();
        let offset = view.at(offset).offset;
        // An unchanged thumb press must not reposition a legacy partial page.
        if offset == view.offset && self.view.gallery_smooth.is_none() {
            return;
        }
        self.view.gallery_smooth = None;
        self.slideshow = None;
        self.view.gallery_offset = Some(offset);
        self.page = offset / self.page_len();
    }
    fn tree_view(&self) -> ScrollView3D {
        let (flat, _) = self.tree.flatten(&self.root);
        ScrollView3D::new(flat.len(), self.tree.rows, self.tree.offset)
    }
    fn set_tree_offset(&mut self, offset: usize) {
        self.tree.reveal_pending = false;
        self.tree.smooth = None;
        self.tree.offset = self.tree_view().at(offset).offset;
    }
    fn select(&mut self, index: usize) {
        if index < self.entries.len() {
            self.selected = Some(index);
            self.page = index / self.page_len();
            self.view.gallery_offset = None;
            self.view.gallery_smooth = None;
        }
    }
    fn repage(&mut self) {
        self.page = self.selected.map_or(0, |i| i / self.page_len());
        self.view.gallery_offset = None;
        self.view.gallery_smooth = None;
    }
    fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        if mode != Mode::Slide {
            self.view.stage_full = false;
        }
        self.repage();
    }
    fn reveal_directory(&mut self) {
        self.tree.smooth = None;
        if let Err(e) = self.tree.reveal(&self.root, &self.directory) {
            self.status = format!("TREE: {}", e);
        }
    }
    fn navigate(&mut self, path: PathBuf) {
        if path == self.directory {
            self.reveal_directory();
            return;
        }
        let previous = self.directory.clone();
        match self.reload(path) {
            Ok(()) => {
                push_history(&mut self.history.back, previous);
                self.history.forward.clear();
                self.reveal_directory();
            }
            Err(e) => self.status = format!("ERROR {:?}", e.kind()),
        }
    }
    fn history_step(&mut self, back: bool) {
        let path = if back {
            self.history.back.last()
        } else {
            self.history.forward.last()
        }
        .cloned();
        let Some(path) = path else {
            return;
        };
        let previous = self.directory.clone();
        match self.reload(path) {
            Ok(()) => {
                if back {
                    self.history.back.pop();
                    push_history(&mut self.history.forward, previous);
                } else {
                    self.history.forward.pop();
                    push_history(&mut self.history.back, previous);
                }
                self.reveal_directory();
            }
            Err(e) => self.status = format!("ERROR {:?}", e.kind()),
        }
    }
    fn selected_path(&self) -> Option<PathBuf> {
        self.selected
            .and_then(|i| self.entries.get(i))
            .map(|entry| entry.path.clone())
    }
    fn restore_selection(&mut self, path: Option<PathBuf>) {
        if let Some(path) = path {
            if let Some(i) = self.entries.iter().position(|entry| entry.path == path) {
                self.select(i);
            }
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
        self.entries
            .iter()
            .enumerate()
            .skip(from)
            .find(|(_, entry)| !entry.directory && is_png(&entry.path))
            .map(|(i, _)| i)
    }
    fn toggle_slideshow(&mut self, now: Instant) {
        if self.slideshow.take().is_some() {
            return;
        }
        if self.mode != Mode::Slide || self.view.stage_hidden {
            return;
        }
        if let Some(i) = self
            .next_image(self.selected.unwrap_or(0))
            .or_else(|| self.next_image(0))
        {
            self.select(i);
            self.slideshow = Some(now);
        }
    }
    fn tick_slideshow(&mut self, now: Instant) {
        if !self
            .slideshow
            .is_some_and(|start| now.saturating_duration_since(start) >= SLIDE_INTERVAL)
        {
            return;
        }
        if let Some(i) = self.selected.and_then(|i| self.next_image(i + 1)) {
            self.select(i);
            self.slideshow = Some(now);
        } else {
            self.slideshow = None;
        }
    }
    fn set_slider(&mut self, id: u32, value: u8) {
        match id {
            SIZE_SLIDER => {
                self.view.size = value.min(2);
                self.repage();
            }
            GAP_SLIDER => self.view.spacing = value.min(4),
            _ => {}
        }
    }
    fn move_selection(&mut self, steps: i32) {
        if self.entries.is_empty() || steps == 0 {
            return;
        }
        let selected = self.selected.unwrap_or(0);
        let next = selected
            .saturating_add_signed(steps as isize)
            .min(self.entries.len() - 1);
        self.slideshow = None;
        self.select(next);
    }
    fn scrolling(&self) -> bool {
        self.tree.smooth.is_some_and(SmoothScroll3D::active)
            || self.view.gallery_smooth.is_some_and(SmoothScroll3D::active)
    }
    fn stop_scroll(&mut self) {
        if let Some(scroll) = &mut self.tree.smooth {
            scroll.stop();
        }
        if let Some(scroll) = &mut self.view.gallery_smooth {
            scroll.stop();
        }
        self.view.scroll_tick = None;
    }
    fn advance_scroll(&mut self, seconds: f64) {
        if self.tree.smooth.is_some() {
            let (flat, _) = self.tree.flatten(&self.root);
            let max = flat.len().saturating_sub(self.tree.rows.max(1)) as f64;
            let scroll = self.tree.smooth.as_mut().unwrap();
            scroll.advance(seconds, max);
            self.tree.offset = scroll.position().floor() as usize;
        }
        let (total, visible, stride) = self.smooth_units();
        let page_len = self.page_len();
        if let Some(scroll) = &mut self.view.gallery_smooth {
            scroll.advance(seconds, total.saturating_sub(visible) as f64);
            self.page = (scroll.position().floor() as usize * stride) / page_len;
        }
    }
    fn tick_scroll(&mut self, now: Instant) {
        if let Some(last) = self.view.scroll_tick {
            self.advance_scroll(now.saturating_duration_since(last).as_secs_f64().min(0.25));
        }
        self.view.scroll_tick = self.scrolling().then_some(now);
    }
    fn scroll_wheel(
        &mut self,
        region: ScrollRegion,
        mode: DeltaMode,
        delta: [f32; 2],
        scene: &Scene,
    ) {
        let now = Instant::now();
        self.tick_scroll(now);
        let was_active = self.scrolling();
        if region == ScrollRegion::Tree {
            let Some(bar) = scene.nodes.iter().find(|n| n.id == TREE_SCROLL) else {
                return;
            };
            let (flat, _) = self.tree.flatten(&self.root);
            let visible = self.tree.rows.max(1);
            let max = flat.len().saturating_sub(visible) as f64;
            let pitch = (usize::from(bar.rect[3]) / visible).max(1);
            let amount = wheel_cells(delta[1], mode, pitch, visible);
            if amount == 0. || max == 0. {
                return;
            }
            let initial = self.tree.offset as f64;
            let scroll = self
                .tree
                .smooth
                .get_or_insert_with(|| SmoothScroll3D::new(initial, max));
            scroll.nudge(amount, max);
            self.tree.reveal_pending = false;
        } else {
            let Some(bar) = scene.nodes.iter().find(|n| n.id == GALLERY_SCROLL) else {
                return;
            };
            let (cols, rows, axis) = self.smooth_shape();
            let (total, visible, stride) = self.smooth_units();
            let max = total.saturating_sub(visible) as f64;
            let top = 14 + (if self.view.nav_hidden { 32 } else { 48 }) + 40;
            let pitch = if axis == Axis::Horizontal {
                usize::from(bar.rect[2]) / cols
            } else {
                (usize::from(bar.rect[1]).saturating_sub(top + 6)) / rows
            };
            let raw = if axis == Axis::Horizontal && delta[0].abs() > delta[1].abs() {
                delta[0]
            } else {
                delta[1]
            };
            let amount = wheel_cells(raw, mode, pitch.max(1), visible);
            if amount == 0. || max == 0. {
                return;
            }
            let initial = self.gallery_start() as f64 / stride as f64;
            let scroll = self
                .view
                .gallery_smooth
                .get_or_insert_with(|| SmoothScroll3D::new(initial.floor(), max));
            scroll.nudge(amount, max);
            self.slideshow = None;
        }
        // Give the first sample immediate visual feedback. Subsequent updates
        // use elapsed monotonic time, including OS-provided trackpad momentum.
        if !was_active {
            self.advance_scroll(1. / 60.);
        }
        self.view.scroll_tick = self.scrolling().then_some(now);
    }
    fn context_parent_actions(&self) -> Vec<(u32, String, bool)> {
        vec![
            (320, "OPEN SELECTED".into(), self.selected.is_some()),
            (321, "SHOW INFO".into(), true),
            (
                322,
                (if self.view.sort_nested {
                    "SORT BY <"
                } else {
                    "SORT BY >"
                })
                .into(),
                true,
            ),
            (323, "CLOSE MENU".into(), true),
        ]
    }
    fn context_actions(&self) -> Vec<(u32, String, bool)> {
        if self.view.sort_menu {
            let mut actions: Vec<_> = Sort::ALL
                .into_iter()
                .enumerate()
                .map(|(i, sort)| {
                    (
                        330 + i as u32,
                        format!(
                            "{}{}",
                            if sort == self.view.sort { "* " } else { "" },
                            sort.label()
                        ),
                        true,
                    )
                })
                .collect();
            if self.view.sort_nested {
                actions.push((322, "BACK TO MENU".into(), true));
            }
            actions.push((323, "CLOSE MENU".into(), true));
            actions
        } else {
            self.context_parent_actions()
        }
    }
    fn open_sort_menu(&mut self) {
        self.open_sort_branch(false);
    }
    fn open_sort_branch(&mut self, nested: bool) {
        self.stop_scroll();
        self.slideshow = None;
        self.view.context_menu = true;
        self.view.sort_menu = true;
        self.view.sort_nested = nested;
        if !nested {
            // The options toolbar has eight slots, with sort in slot one.
            self.view.context_anchor = [(10 + 980 / 8) as f32, 56.];
        }
        let index = Sort::ALL
            .iter()
            .position(|s| *s == self.view.sort)
            .unwrap_or(0);
        self.view.context_focus.focus(index, &[true; 10]);
    }
    fn context_input(&mut self, event: RootInput) {
        let actions = self.context_actions();
        let enabled: Vec<_> = actions.iter().map(|a| a.2).collect();
        let focused = self
            .view
            .context_focus
            .selected(&enabled)
            .map(|i| actions[i].0);
        match event {
            RootInput::Wheel { .. } => self.activate(323),
            RootInput::Key {
                key,
                down: true,
                repeat,
                modifiers,
            } if modifiers & 14 == 0 => match key {
                NavigationKey::ArrowLeft if self.view.sort_nested => self.activate(322),
                NavigationKey::ArrowRight if !self.view.sort_menu && focused == Some(322) => {
                    self.activate(322)
                }
                NavigationKey::ArrowUp | NavigationKey::ArrowLeft => {
                    self.view.context_focus.step(&enabled, false)
                }
                NavigationKey::ArrowDown | NavigationKey::ArrowRight => {
                    self.view.context_focus.step(&enabled, true)
                }
                NavigationKey::Home | NavigationKey::PageUp => {
                    self.view.context_focus.first(&enabled)
                }
                NavigationKey::End | NavigationKey::PageDown => {
                    self.view.context_focus.last(&enabled)
                }
                NavigationKey::Enter | NavigationKey::Space if !repeat => {
                    if let Some(id) = focused {
                        self.activate(id);
                    }
                }
                NavigationKey::Backspace if !repeat => {
                    self.activate(if self.view.sort_nested { 322 } else { 323 })
                }
                _ => {}
            },
            _ => {}
        }
    }
    fn root_input(&mut self, event: RootInput, scene: &Scene) {
        if self.view.context_menu {
            self.context_input(event);
            return; // No navigation or scrolling leaks through a modal popup.
        }
        match event {
            RootInput::Wheel {
                region,
                mode,
                delta,
                modifiers,
                ..
            } => {
                if modifiers & 14 == 0 {
                    self.scroll_wheel(region, mode, delta, scene);
                }
            }
            RootInput::Key {
                key,
                down: true,
                repeat,
                modifiers,
            } if modifiers & 14 == 0 => {
                self.stop_scroll();
                let columns = if self.mode == Mode::Thumbnails
                    || (self.mode == Mode::Slide && self.view.stage_hidden)
                {
                    (self.page_len() / 2) as i32
                } else {
                    1
                };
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
                    NavigationKey::Space
                        if !repeat && self.mode == Mode::Slide && !self.view.stage_hidden =>
                    {
                        self.activate(31)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    fn drag_anchor(&self, id: u32, node: &Node, offset: [f32; 2]) -> Option<DragAnchor> {
        let [w, h] = [node.rect[2], node.rect[3]];
        match id {
            SIZE_SLIDER | GAP_SLIDER => Some(DragAnchor::Slider),
            TREE_SCROLL | GALLERY_SCROLL => {
                let axis = if id == TREE_SCROLL {
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                };
                let (view, scroll) = if id == TREE_SCROLL {
                    (self.tree_view(), self.tree.smooth)
                } else if let Some(scroll) = self.view.gallery_smooth {
                    let (total, visible, _) = self.smooth_units();
                    (
                        ScrollView3D::new(total, visible, scroll.position().floor() as usize),
                        Some(scroll),
                    )
                } else {
                    (self.gallery_view(), None)
                };
                let shown = scroll.map_or(view.offset as f64, SmoothScroll3D::position);
                let bar = ScrollBar3D::new(view, axis, w, h).with_offset(shown);
                let coordinate = if axis == Axis::Vertical {
                    offset[1]
                } else {
                    offset[0]
                };
                Some(DragAnchor::Scroll {
                    bar,
                    grab: bar.grab(coordinate),
                    axis,
                    continuous: scroll.is_some(),
                })
            }
            TREE_SPLIT => Some(DragAnchor::Split {
                pane: SplitPane3D::new(self.view.tree_edge, TREE_MIN, TREE_MAX, false),
                press: offset[0],
            }),
            INFO_SPLIT => Some(DragAnchor::Split {
                pane: SplitPane3D::new(self.view.info_width, INFO_MIN, INFO_MAX, true),
                press: offset[0],
            }),
            _ => None,
        }
    }
    fn pointer_event(
        &mut self,
        frame: PointerFrame,
        scene: &Scene,
        held: &mut Option<HeldControl>,
    ) {
        let e = frame.event;
        let s = e.sample;
        let id = e.target.0;
        let key = (s.pointer_id, id);
        let Some(node) = scene.nodes.iter().find(|n| n.id == id && n.actionable) else {
            return;
        };
        if s.pointer_type != PointerType::Mouse || !s.is_primary {
            return;
        }
        let matching = (*held).filter(|h| h.key == key);
        let anchor = match e.kind {
            Kind::Down if held.is_none() && s.button == 0 && s.buttons & 1 != 0 => {
                let Some(g) = frame.geometry else {
                    return;
                };
                self.stop_scroll();
                let Some(anchor) = self.drag_anchor(id, node, g.offset) else {
                    return;
                };
                *held = Some(HeldControl { key, anchor });
                Some(anchor)
            }
            Kind::Move if s.buttons & 1 != 0 => matching.map(|h| h.anchor),
            Kind::Up if s.button == 0 && s.buttons == 0 && matching.is_some() => {
                *held = None;
                matching.map(|h| h.anchor)
            }
            Kind::Cancel | Kind::LostCapture if matching.is_some() => {
                *held = None;
                None
            }
            _ => None,
        };
        if let (Some(anchor), Some(g)) = (anchor, frame.geometry) {
            match anchor {
                DragAnchor::Slider => {
                    if let Some(max) = slider_max(id) {
                        self.set_slider(id, slider_value(g.offset[0], node.rect[2], max));
                    }
                }
                DragAnchor::Scroll {
                    bar,
                    grab,
                    axis,
                    continuous,
                } => {
                    let coordinate = if axis == Axis::Vertical {
                        g.offset[1]
                    } else {
                        g.offset[0]
                    };
                    if continuous {
                        let offset = bar.offset_at_fractional(coordinate, grab);
                        if id == TREE_SCROLL {
                            let max = self.tree_view().max_offset() as f64;
                            self.tree.smooth = Some(SmoothScroll3D::new(offset, max));
                            self.tree.offset = offset.floor() as usize;
                            self.tree.reveal_pending = false;
                        } else {
                            let (total, visible, stride) = self.smooth_units();
                            self.view.gallery_smooth = Some(SmoothScroll3D::new(
                                offset,
                                total.saturating_sub(visible) as f64,
                            ));
                            self.page = (offset.floor() as usize * stride) / self.page_len();
                            self.slideshow = None;
                        }
                    } else {
                        let offset = bar.offset_at(coordinate, grab);
                        if id == TREE_SCROLL {
                            self.set_tree_offset(offset);
                        } else {
                            self.set_gallery_offset(offset);
                        }
                    }
                }
                DragAnchor::Split { pane, press } => {
                    let value = pane.resized(g.offset[0] - press);
                    if id == TREE_SPLIT {
                        self.view.tree_edge = value;
                    } else {
                        self.view.info_width = value;
                    }
                }
            }
        }
    }
    fn activate(&mut self, id: u32) {
        if id != wire::POLL_NODE {
            let menu = std::mem::take(&mut self.view.context_menu);
            let sorting = std::mem::take(&mut self.view.sort_menu);
            let nested = std::mem::take(&mut self.view.sort_nested);
            match id {
                330..=337 if menu && sorting => {
                    self.sort_by(Sort::ALL[(id - 330) as usize]);
                    return;
                }
                322 if menu && !sorting => {
                    self.open_sort_branch(true);
                    return;
                }
                322 if menu && sorting && nested => {
                    self.view.context_menu = true;
                    self.view
                        .context_focus
                        .focus(2, &[self.selected.is_some(), true, true, true]);
                    return;
                }
                320 if menu && (!sorting || nested) => {
                    self.activate(8);
                    return;
                }
                321 if menu && (!sorting || nested) => {
                    self.view.info = true;
                    self.view.stage_full = false;
                    self.view.gallery_smooth = None;
                    return;
                }
                323 if menu => return,
                320..=323 | 330..=337 => return,
                // An outside activation dismisses the menu without also
                // navigating or selecting a different item.
                _ if menu => return,
                _ => {}
            }
            self.stop_scroll();
        }
        // Manual navigation, sorting and mode changes stop auto-advance. Pure
        // presentation changes may be made while the slideshow is running.
        if !matches!(id,12..=14 | 16 | 19 | 24..=28 | 31 | SIZE_SLIDER | GAP_SLIDER | TREE_SCROLL | GALLERY_SCROLL | TREE_SPLIT | INFO_SPLIT | 220..=226 | 240..=241 | wire::POLL_NODE)
        {
            self.slideshow = None;
        }
        match id {
            TREE_SCROLL => self.set_tree_offset(self.tree_view().scroll(1).offset),
            GALLERY_SCROLL => self.set_gallery_offset(self.gallery_view().scroll(1).offset),
            TREE_SPLIT => self.view.tree_edge = 252,
            INFO_SPLIT => self.view.info_width = 180,
            1..=4 => self.set_mode(MODES[id as usize - 1]),
            5 if self.directory != self.root => {
                if let Some(parent) = self.directory.parent().map(Path::to_path_buf) {
                    self.navigate(parent);
                }
            }
            6 | 7 => {
                let page = if id == 6 {
                    self.page.saturating_sub(1)
                } else {
                    (self.page + 1).min(self.pages() - 1)
                };
                if page != self.page {
                    self.select(page * self.page_len());
                }
            }
            8 => {
                if let Some(entry) = self.selected.and_then(|i| self.entries.get(i)) {
                    if entry.directory {
                        self.navigate(entry.path.clone());
                    } else {
                        self.set_mode(Mode::Slide);
                        self.view.stage_hidden = false;
                    }
                }
            }
            9 => self.refresh(),
            10 | 11 => {
                if let Some(i) = self.selected {
                    self.select(if id == 10 {
                        i.saturating_sub(1)
                    } else {
                        i.saturating_add(1).min(self.entries.len() - 1)
                    });
                }
            }
            12 if self.mode == Mode::Slide => self.tilted = !self.tilted,
            13 => {
                self.view.tree = !self.view.tree;
                self.view.gallery_smooth = None;
                self.tree.smooth = None;
            }
            14 => {
                self.view.options = !self.view.options;
                self.view.gallery_smooth = None;
            }
            15 => {
                self.view.stage_hidden = !self.view.stage_hidden;
                self.view.stage_full = false;
                self.repage();
            }
            16 => {
                self.view.info = !self.view.info;
                self.view.gallery_smooth = None;
            }
            17 => self.history_step(true),
            18 => self.history_step(false),
            19 if self.mode == Mode::Slide => {
                self.view.stage_full = !self.view.stage_full;
                self.view.stage_hidden = false;
            }
            23 if self.view.options && !self.view.nav_hidden => self.open_sort_menu(),
            23 => self.sort_by(self.view.sort.next()),
            24 => {
                self.view.size = self.view.size.saturating_sub(1);
                self.repage();
            }
            25 => {
                self.view.size = (self.view.size + 1).min(2);
                self.repage();
            }
            26 => self.view.spacing = self.view.spacing.saturating_sub(1),
            27 => self.view.spacing = (self.view.spacing + 1).min(4),
            // An old WYC1-only viewer can still adjust the new controls by
            // activating repeatedly. New viewers use WYP1 drag coordinates.
            SIZE_SLIDER => self.set_slider(id, (self.view.size + 1) % 3),
            GAP_SLIDER => self.set_slider(id, (self.view.spacing + 1) % 5),
            28 => {
                self.view.nav_hidden = !self.view.nav_hidden;
                self.view.gallery_smooth = None;
            }
            29 => self.select(0),
            30 if !self.entries.is_empty() => self.select(self.entries.len() - 1),
            31 => self.toggle_slideshow(Instant::now()),
            wire::POLL_NODE => {
                let now = Instant::now();
                self.tick_scroll(now);
                self.tick_slideshow(now);
            }
            100..=111 => {
                let slot = (id - 100) as usize;
                let index = if self.view.gallery_smooth.is_some() {
                    let Some(&index) = self.view.visible_gallery.get(slot) else {
                        return;
                    };
                    index
                } else {
                    self.gallery_start() + slot
                };
                if self.view.gallery_offset.is_some() || self.view.gallery_smooth.is_some() {
                    if index < self.entries.len() {
                        self.selected = Some(index);
                    }
                } else {
                    self.select(index);
                }
            }
            200..=206 => {
                if let Some(path) = self.tree.visible.get((id - 200) as usize).cloned() {
                    self.navigate(path);
                }
            }
            220..=226 => {
                if let Some(path) = self.tree.visible.get((id - 220) as usize).cloned() {
                    self.tree.smooth = None;
                    if let Err(e) = self.tree.toggle(&self.root, &path) {
                        self.status = format!("TREE: {}", e);
                    }
                }
            }
            240 => self.set_tree_offset(self.tree.offset.saturating_sub(self.tree.rows.max(1))),
            241 => self.set_tree_offset(self.tree.offset.saturating_add(self.tree.rows.max(1))),
            _ => {}
        }
    }
    fn preview(&mut self, index: usize) -> Option<Preview> {
        let item = self.entries.get(index)?;
        if item.directory {
            return None;
        }
        self.preview_cache.get(&self.root, &item.path)
    }
    fn scene(&mut self, revision: u64) -> Scene {
        self.preview_cache.begin_frame();
        fn node(
            id: u32,
            rect: [u16; 4],
            title: &str,
            color: [u8; 3],
            action: bool,
            depth: u16,
        ) -> Node {
            Node {
                id,
                parent: 0,
                rect,
                label: label(title, wire::MAX_LABEL),
                actionable: action,
                colour: color,
                depth,
                elevation: 3,
                yaw: 0,
                preview: None,
            }
        }
        let mut nodes = Vec::new();
        let mut groups = Vec::new();
        let stage = self.mode == Mode::Slide && !self.view.stage_hidden;
        if !stage {
            self.slideshow = None;
        }
        let full = stage && self.view.stage_full;
        let tree_visible = self.view.tree && !full;
        let info_visible = self.view.info && !full;
        let gallery = matches!(self.mode, Mode::Thumbnails | Mode::Slide);
        // Navigation and view controls share the toolbar to stay within the
        // bounded scene budget. They are native solid activation targets.
        let nav_height = if self.view.nav_hidden { 32 } else { 48 };
        let toolbar = if self.view.nav_hidden {
            vec![
                (28, "SHOW NAV".into(), true, false),
                (13, "TREE".into(), !full, tree_visible),
                (19, "EXPAND / EXIT".into(), stage, full),
            ]
        } else if self.view.options {
            vec![
                (14, "BROWSE".into(), true, false),
                (
                    23,
                    format!("{} V", self.view.sort.label()),
                    true,
                    self.view.context_menu && self.view.sort_menu,
                ),
                (
                    SIZE_SLIDER,
                    format!("SIZE {}/3", self.view.size + 1),
                    true,
                    false,
                ),
                (
                    GAP_SLIDER,
                    format!("GAP {}/4", self.view.spacing),
                    true,
                    false,
                ),
                (16, "INFO".into(), !full, info_visible),
                (
                    15,
                    if self.view.stage_hidden {
                        "SHOW STAGE"
                    } else {
                        "HIDE STAGE"
                    }
                    .into(),
                    self.mode == Mode::Slide,
                    self.view.stage_hidden,
                ),
                (
                    19,
                    if full { "EXIT FULL" } else { "EXPAND" }.into(),
                    stage,
                    full,
                ),
                (28, "HIDE NAV".into(), true, false),
            ]
        } else {
            let mut t: Vec<(u32, String, bool, bool)> = MODES
                .into_iter()
                .enumerate()
                .map(|(i, mode)| {
                    (
                        i as u32 + 1,
                        ["LIST", "DETAILS", "THUMBNAILS", "SLIDE"][i].into(),
                        true,
                        self.mode == mode,
                    )
                })
                .collect();
            t.extend([
                (17, "BACK".into(), !self.history.back.is_empty(), false),
                (
                    18,
                    "FORWARD".into(),
                    !self.history.forward.is_empty(),
                    false,
                ),
                (5, "UP".into(), self.directory != self.root, false),
                (9, "SCAN".into(), true, false),
                (13, "TREE".into(), !full, tree_visible),
                (14, "VIEW OPTIONS".into(), true, false),
            ]);
            t
        };
        let step = 980 / toolbar.len() as u16;
        for (i, (id, title, enabled, active)) in toolbar.into_iter().enumerate() {
            let mut control = node(
                id,
                [10 + i as u16 * step, 8, step - 4, nav_height],
                &title,
                if active { ACTIVE } else { CARD },
                enabled,
                16,
            );
            if let Some(max) = slider_max(id) {
                let value = if id == SIZE_SLIDER {
                    self.view.size
                } else {
                    self.view.spacing
                };
                control.preview = Some(slider_preview(value, max));
            }
            nodes.push(control);
        }
        let path_y = 14 + nav_height;
        let rel = self
            .directory
            .strip_prefix(&self.root)
            .unwrap_or(Path::new(""));
        let location = if rel.as_os_str().is_empty() {
            "ROOT".to_string()
        } else {
            format!("ROOT / {}", rel.display())
        };
        nodes.push(node(20, [10, path_y, 848, 32], &location, DARK, false, 8));
        nodes.push(node(
            pointer::ROOT_INPUT_NODE,
            [866, path_y, 124, 32],
            viewport_clip::CAPABILITY_LABEL,
            DARK,
            false,
            8,
        ));
        let top = path_y + 40;
        let bottom = 486u16;
        let left = if tree_visible {
            self.view.tree_edge
        } else {
            10
        };
        let right = if info_visible {
            990 - self.view.info_width
        } else {
            990
        };
        let width = right - left;
        let height = bottom - top;
        let mut gallery_top = top;
        let mut gallery_height = height;
        // Stage and strip occupy separate volumes. Full stage retains item
        // navigation and a way out, but removes the strip and side panels.
        if stage {
            let strip = if full { 0 } else { 110 };
            let stage_height = height - strip - if full { 0 } else { 8 };
            if let Some(i) = self.selected {
                let entry = &self.entries[i];
                let title = format!(
                    "{} - {}",
                    label(&entry.name.to_string_lossy(), 35),
                    if entry.directory {
                        "DIR".into()
                    } else {
                        format!("{} B", entry.bytes)
                    }
                );
                let mut large = node(
                    21,
                    [left + 70, top, width - 140, stage_height],
                    &title,
                    if entry.directory { FOLDER } else { DARK },
                    false,
                    50,
                );
                large.preview = self.preview(i);
                nodes.push(large);
                nodes.push(node(10, [left, top + 48, 64, 64], "PREV", CARD, i > 0, 20));
                nodes.push(node(
                    11,
                    [right - 64, top + 48, 64, 64],
                    "NEXT",
                    CARD,
                    i + 1 < self.entries.len(),
                    20,
                ));
            } else {
                nodes.push(node(
                    21,
                    [left + 70, top, width - 140, stage_height],
                    "EMPTY FOLDER",
                    DARK,
                    false,
                    8,
                ));
            }
            if !full {
                nodes.push(node(
                    12,
                    [left, top + 120, 64, 46],
                    if self.tilted { "FLAT" } else { "TILT" },
                    if self.tilted { ACTIVE } else { CARD },
                    true,
                    16,
                ));
            }
            let playing = self.slideshow.is_some();
            nodes.push(node(
                31,
                [right - 64, top + 120, 64, 46],
                if playing { "STOP" } else { "PLAY SLIDES" },
                if playing { ACTIVE } else { CARD },
                playing || self.next_image(0).is_some(),
                16,
            ));
            gallery_top = top + stage_height + if full { 0 } else { 8 };
            gallery_height = strip;
        }
        self.view.visible_gallery.clear();
        let mut gallery_reserve = 0usize;
        if !full {
            // Keep the scrollbar outside the card viewport, never overlay hits.
            let scroll_height = 18;
            let scroll_y = gallery_top + gallery_height - scroll_height;
            gallery_height -= scroll_height + 6;
            let (total, visible, _) = self.smooth_units();
            if let Some(scroll) = &mut self.view.gallery_smooth {
                scroll.constrain(total.saturating_sub(visible) as f64);
            }
            let view = self.gallery_view();
            let mut bar = node(
                GALLERY_SCROLL,
                [left, scroll_y, width, scroll_height],
                "",
                CARD,
                true,
                12,
            );
            let scrollbar = ScrollBar3D::new(view, Axis::Horizontal, width, scroll_height);
            bar.preview = Some(if let Some(scroll) = self.view.gallery_smooth {
                let logical = ScrollView3D::new(total, visible, scroll.position().floor() as usize);
                ScrollBar3D::new(logical, Axis::Horizontal, width, scroll_height)
                    .with_offset(scroll.position())
                    .preview()
            } else {
                scrollbar.preview()
            });
            nodes.push(bar);
            let len = self.page_len();
            let start = self.gallery_start();
            let end = if self.view.gallery_offset.is_some() {
                view.window().range.end
            } else {
                (start + len).min(self.entries.len())
            };
            let filmstrip = stage;
            let tilted = filmstrip && self.tilted;
            if gallery {
                groups.push(Group {
                    id: 1000,
                    parent: 0,
                    pivot: [left + width / 2, gallery_top + gallery_height / 2, 35],
                    translation: [0, 0, if tilted { 12 } else { 0 }],
                    angles: [0, if tilted { 12 } else { 0 }, 0],
                });
            }
            let smooth = self.view.gallery_smooth;
            let (columns, rows, axis) = if smooth.is_some() {
                self.smooth_shape()
            } else if filmstrip {
                (len, 1, Axis::Horizontal)
            } else if gallery {
                (len / 2, 2, Axis::Vertical)
            } else {
                (1, len, Axis::Vertical)
            };
            let columns = columns as u16;
            let rows = rows as u16;
            let gap = if gallery {
                4 + u16::from(self.view.spacing) * 4
            } else {
                4
            };
            let cell_w = width / columns;
            let cell_h = gallery_height / rows;
            let card_w = cell_w - gap;
            let card_h = cell_h - gap;
            let viewport = [left, gallery_top, cell_w * columns, cell_h * rows];
            let mut cards = Vec::new();
            if let Some(scroll) = smooth {
                let (total, visible, _) = self.smooth_units();
                let pitch = if axis == Axis::Horizontal {
                    cell_w
                } else {
                    cell_h
                };
                for (unit, offset) in
                    VirtualStrip3D::new(total, visible, pitch, scroll.position()).cells()
                {
                    let lanes = if axis == Axis::Horizontal {
                        1
                    } else {
                        usize::from(columns)
                    };
                    for lane in 0..lanes {
                        let index = unit * lanes + lane;
                        if index >= self.entries.len() {
                            continue;
                        }
                        let (x, y) = if axis == Axis::Horizontal {
                            (offset, 0)
                        } else {
                            (lane as i32 * i32::from(cell_w), offset)
                        };
                        let rect = [
                            i32::from(left + gap / 2) + x,
                            i32::from(gallery_top + gap / 2) + y,
                            i32::from(card_w),
                            i32::from(card_h),
                        ];
                        if let Some(clip) = ClippedRect3D::clip(rect, viewport) {
                            cards.push((index, clip, rect));
                        }
                    }
                }
                // Reserve the worst-case partial row even when only one edge
                // happens to intersect. Tree geometry must not jump each tick.
                let maximum = if axis == Axis::Horizontal {
                    visible + 1
                } else {
                    (visible + 1) * usize::from(columns)
                };
                gallery_reserve = maximum.saturating_sub(cards.len());
            } else {
                for index in start..end {
                    let i = (index - start) as u16;
                    let rect = [
                        left + (i % columns) * cell_w + gap / 2,
                        gallery_top + (i / columns) * cell_h + gap / 2,
                        card_w,
                        card_h,
                    ];
                    cards.push((
                        index,
                        ClippedRect3D {
                            rect,
                            source: [0., 0., 1., 1.],
                        },
                        rect.map(i32::from),
                    ));
                }
            }
            let renderer_clip = gallery && smooth.is_some() && self.view.renderer_clip;
            if renderer_clip {
                groups.extend(
                    ClipRect::new(viewport)
                        .expect("valid gallery viewport")
                        .markers(1000)
                        .expect("gallery group ID"),
                );
            }
            for (i, (index, clip, original)) in cards.into_iter().enumerate() {
                let i = i as u16;
                self.view.visible_gallery.push(index);
                let entry = &self.entries[index];
                let name = entry.name.to_string_lossy();
                let selected = self.selected == Some(index);
                let colour = if selected {
                    ACTIVE
                } else if entry.directory {
                    FOLDER
                } else {
                    CARD
                };
                let rect = clip.rect;
                let title = match self.mode {
                    Mode::List => format!(
                        "{} {}",
                        if entry.directory { "DIR" } else { "FILE" },
                        label(&name, 45)
                    ),
                    Mode::Details => format!(
                        "{} | {} | {} | {}",
                        label(&name, 18),
                        if entry.directory {
                            "DIR".into()
                        } else {
                            label(
                                &entry.path.extension().unwrap_or_default().to_string_lossy(),
                                6,
                            )
                        },
                        if entry.directory {
                            "-".into()
                        } else {
                            format!("{} B", entry.bytes)
                        },
                        modified_date(entry.modified)
                    ),
                    _ => {
                        if entry.directory {
                            format!("DIR - {}", label(&name, 19))
                        } else {
                            label(&name, 25)
                        }
                    }
                };
                let depth = if gallery {
                    if selected {
                        if filmstrip { 38 } else { 45 }
                    } else {
                        if filmstrip { 18 } else { 25 }
                    }
                } else {
                    14
                };
                let mut card = node(100 + u32::from(i), rect, &title, colour, true, depth);
                if clip.partial() && (rect[2] < 35 || rect[3] < 24) {
                    card.label.clear();
                }
                if gallery {
                    let original_preview = self.preview(index);
                    card.preview = if renderer_clip {
                        None
                    } else {
                        original_preview
                            .clone()
                            .map(|image| clip.crop_preview(image))
                    };
                    if filmstrip && !selected {
                        // Narrow cards can turn further; keep rear corners
                        // above the canvas even at maximum strip width.
                        card.yaw = if self.selected.is_some_and(|s| s > index) {
                            8
                        } else {
                            -8
                        };
                        card.elevation = 30;
                    }
                    let id = 1100 + u32::from(i);
                    let group = Group {
                        id,
                        parent: 1000,
                        pivot: [rect[0] + rect[2] / 2, rect[1] + rect[3] / 2, 25],
                        translation: [0, 0, if selected { 24 } else { 0 }],
                        angles: [0, if selected { -6 } else { 0 }, 0],
                    };
                    // CLIP2 admits the original signed virtual rectangle and
                    // pivot, including cards extending outside the global
                    // canvas. The shared validator checks the actual clipped
                    // volume, including depth, before any geometry is emitted.
                    let mut native = None;
                    if renderer_clip {
                        if let Some(original_rect) = viewport_clip::encode_virtual_rect(original) {
                            let mut candidate = card.clone();
                            candidate.rect = original_rect;
                            candidate.parent = id;
                            candidate.label = label(&title, wire::MAX_LABEL);
                            candidate.preview = original_preview.clone();
                            let original_group = Group {
                                pivot: [
                                    (original[0] + original[2] / 2) as i16 as u16,
                                    (original[1] + original[3] / 2) as i16 as u16,
                                    25,
                                ],
                                ..group
                            };
                            let mut probe = Scene {
                                revision,
                                groups: vec![groups[0], original_group],
                                nodes: vec![candidate],
                            };
                            probe.groups.extend(
                                ClipRect::new(viewport)
                                    .expect("valid gallery viewport")
                                    .markers(1000)
                                    .expect("gallery group ID"),
                            );
                            if probe.validate().is_ok() {
                                native = probe
                                    .nodes
                                    .pop()
                                    .map(|candidate| (candidate, original_group));
                            }
                        }
                    }
                    if let Some((candidate, original_group)) = native {
                        card = candidate;
                        groups.push(original_group);
                        card.parent = id;
                    } else {
                        if renderer_clip {
                            card.preview = original_preview.map(|image| clip.crop_preview(image));
                        }
                        if smooth.is_none()
                            || (!clip.partial() && pose_inside(&card, &groups[0], &group, viewport))
                        {
                            groups.push(group);
                            card.parent = id;
                        } else {
                            card.yaw = 0;
                            card.elevation = if selected { 20 } else { 3 };
                        }
                    }
                }
                nodes.push(card);
            }
            if self.entries.is_empty() && !stage {
                nodes.push(node(
                    21,
                    [left, top, width, gallery_height],
                    "EMPTY FOLDER",
                    DARK,
                    false,
                    8,
                ));
            }
        }
        if info_visible {
            nodes.push(node(
                INFO_SPLIT,
                [right, top, 10, height],
                "",
                ACTIVE,
                true,
                16,
            ));
            let info_x = right + 14;
            let info_w = 990 - info_x;
            if let Some(entry) = self.selected.and_then(|i| self.entries.get(i)) {
                nodes.push(node(
                    301,
                    [info_x, top, info_w, 92],
                    &entry.name.to_string_lossy(),
                    DARK,
                    false,
                    8,
                ));
                let kind = if entry.directory {
                    "DIRECTORY".into()
                } else {
                    format!(
                        "{} FILE",
                        entry.path.extension().unwrap_or_default().to_string_lossy()
                    )
                };
                let size = if entry.directory {
                    "SIZE: -".into()
                } else {
                    format!("{} BYTES", entry.bytes)
                };
                let details = format!(
                    "{} | {} | UTC {}",
                    label(&kind, 12),
                    size,
                    modified_date(entry.modified)
                );
                nodes.push(node(
                    303,
                    [info_x, top + 98, info_w, 110],
                    &details,
                    DARK,
                    false,
                    8,
                ));
            } else {
                nodes.push(node(
                    301,
                    [info_x, top + 40, info_w, 62],
                    "NO SELECTION",
                    DARK,
                    false,
                    8,
                ));
            }
        }
        // Transport is selection navigation, not a claim of audio/video decoding.
        let footer = [
            (29, "FIRST"),
            (6, "PREV PAGE"),
            (7, "NEXT PAGE"),
            (30, "LAST"),
            (8, "OPEN"),
        ];
        let enabled = [
            self.selected.is_some_and(|i| i > 0),
            self.page > 0,
            self.page + 1 < self.pages(),
            self.selected.is_some_and(|i| i + 1 < self.entries.len()),
            self.selected.is_some(),
        ];
        for (i, (id, title)) in footer.into_iter().enumerate() {
            nodes.push(node(
                id,
                [10 + i as u16 * 105, 498, 100, 52],
                title,
                if id == 8 { ACTIVE } else { CARD },
                enabled[i],
                20,
            ));
        }
        // The existing polling sentinel is opt-in and occupies the status
        // card; it is never an actionable pointer target.
        let playing = self.slideshow.is_some();
        let scrolling = self.scrolling();
        let previews = self.preview_cache.waiting();
        let position =
            if self.view.gallery_smooth.is_some() && !self.view.visible_gallery.is_empty() {
                format!(
                    "ITEMS {}-{}/{}",
                    self.view.visible_gallery[0] + 1,
                    self.view.visible_gallery.last().unwrap() + 1,
                    self.entries.len()
                )
            } else if self.view.gallery_offset.is_some() && !self.entries.is_empty() {
                let window = self.gallery_view().window().range;
                format!(
                    "ITEMS {}-{}/{}",
                    window.start + 1,
                    window.end,
                    self.entries.len()
                )
            } else {
                format!("PAGE {}/{}", self.page + 1, self.pages())
            };
        nodes.push(node(
            if playing || scrolling || previews {
                wire::POLL_NODE
            } else {
                22
            },
            [535, 498, 455, 52],
            &format!(
                "{}{} - {}",
                if scrolling {
                    "SCROLLING - "
                } else if playing {
                    "PLAYING - "
                } else if previews {
                    "PREVIEWS - "
                } else {
                    ""
                },
                position,
                self.status
            ),
            DARK,
            false,
            8,
        ));
        // Always compute the number of tree slots after laying out the gallery.
        // The wire budget is shared by every cog; don't weaken it for one app.
        self.tree.visible.clear();
        if tree_visible {
            let (flat, capped) = self.tree.flatten(&self.root);
            let budget = nodes.len() + gallery_reserve;
            let slots = TREE_ROWS.min(wire::MAX_NODES.saturating_sub(budget + 3) / 2);
            let tree_nav = budget + 3 + slots * 2 + 2 <= wire::MAX_NODES;
            // Keep one overscan slot where possible. The one-row tight layout
            // remains item-granular rather than losing its only visible row.
            let visible = if slots > 1 { slots - 1 } else { slots };
            self.tree.rows = visible;
            if self.tree.reveal_pending && visible > 0 {
                if let Some(index) = flat.iter().position(|(path, _)| path == &self.directory) {
                    if index < self.tree.offset || index >= self.tree.offset + visible {
                        self.tree.offset = index.saturating_sub(visible - 1);
                    }
                }
                self.tree.reveal_pending = false;
                self.tree.smooth = None;
            }
            self.tree.offset = self
                .tree
                .offset
                .min(flat.len().saturating_sub(visible.max(1)));
            if let Some(scroll) = &mut self.tree.smooth {
                scroll.constrain(flat.len().saturating_sub(visible.max(1)) as f64);
                self.tree.offset = if slots <= 1 {
                    scroll.position().round() as usize
                } else {
                    scroll.position().floor() as usize
                };
            }
            let caption = if capped {
                "FILESYSTEM (LIMIT)"
            } else {
                "FILESYSTEM"
            };
            nodes.push(node(242, [10, top, left - 20, 30], caption, DARK, false, 8));
            nodes.push(node(
                TREE_SPLIT,
                [left - 10, top, 10, height],
                "",
                ACTIVE,
                true,
                16,
            ));
            let bar_height = height - if tree_nav { 76 } else { 40 };
            let view = ScrollView3D::new(flat.len(), visible, self.tree.offset);
            let mut bar = node(
                TREE_SCROLL,
                [left - 28, top + 36, 14, bar_height],
                "",
                CARD,
                true,
                12,
            );
            let thumb_offset = self
                .tree
                .smooth
                .map_or(self.tree.offset as f64, SmoothScroll3D::position);
            let offset = if slots <= 1 {
                self.tree.offset as f64
            } else {
                thumb_offset
            };
            bar.preview = Some(
                ScrollBar3D::new(view, Axis::Vertical, 14, bar_height)
                    .with_offset(thumb_offset)
                    .preview(),
            );
            nodes.push(bar);
            let row_step = bar_height / (visible.max(1) as u16);
            let viewport = [10, top + 36, left - 38, row_step * visible as u16];
            let cells = VirtualStrip3D::new(flat.len(), visible, row_step, offset);
            for (index, offset) in cells.cells().take(slots) {
                let (path, depth) = &flat[index];
                let i = self.tree.visible.len();
                let expanded = self.tree.branches.contains_key(path);
                let indent = (*depth).min(5) as u16 * 12;
                let x = 10 + indent;
                let y = i32::from(top + 36) + offset;
                let Some(toggle) =
                    ClippedRect3D::clip([i32::from(x), y, 28, i32::from(row_step) - 4], viewport)
                else {
                    continue;
                };
                let Some(row) = ClippedRect3D::clip(
                    [
                        i32::from(x + 32),
                        y,
                        i32::from(left - 76 - indent),
                        i32::from(row_step) - 4,
                    ],
                    viewport,
                ) else {
                    continue;
                };
                let name = path
                    .file_name()
                    .unwrap_or_else(|| path.as_os_str())
                    .to_string_lossy();
                let can_expand = expanded
                    || (*depth < MAX_TREE_DEPTH && self.tree.branches.len() < MAX_TREE_BRANCHES);
                nodes.push(node(
                    220 + i as u32,
                    toggle.rect,
                    if expanded { "-" } else { "+" },
                    CARD,
                    can_expand,
                    12,
                ));
                nodes.push(node(
                    200 + i as u32,
                    row.rect,
                    &label(&name, 25),
                    if path == &self.directory {
                        ACTIVE
                    } else {
                        FOLDER
                    },
                    true,
                    14,
                ));
                self.tree.visible.push(path.clone());
            }
            if tree_nav {
                let button_w = (left - 24) / 2;
                nodes.push(node(
                    240,
                    [10, bottom - 34, button_w, 32],
                    "TREE UP",
                    CARD,
                    self.tree.offset > 0,
                    12,
                ));
                nodes.push(node(
                    241,
                    [14 + button_w, bottom - 34, button_w, 32],
                    "TREE DOWN",
                    CARD,
                    self.tree.offset + visible < flat.len(),
                    12,
                ));
            }
        }
        if self.view.context_menu {
            use wyndlet_surface::spatial_controls::PopupMenu3D;
            let actions = self.context_actions();
            let enabled: Vec<_> = actions.iter().map(|a| a.2).collect();
            let focused = self
                .view
                .context_focus
                .selected(&enabled)
                .map(|i| actions[i].0);
            let viewport = [10, 8, 980, 542];
            let item = [214, 36];
            // Preserve gallery/tree slot identities. Only redundant background
            // controls can be reclaimed, and only as needed by the popup.
            let reclaim: &[u32] = if self.view.sort_menu {
                &[
                    8,
                    29,
                    30,
                    6,
                    7,
                    240,
                    241,
                    303,
                    301,
                    28,
                    15,
                    19,
                    16,
                    SIZE_SLIDER,
                    GAP_SLIDER,
                    13,
                    14,
                    23,
                    17,
                    18,
                    5,
                    9,
                    1,
                    2,
                    3,
                    4,
                    10,
                    11,
                    12,
                    31,
                ]
            } else {
                &[8, 29, 30, 6]
            };
            let available = wire::MAX_NODES.saturating_sub(nodes.len())
                + nodes.iter().filter(|n| reclaim.contains(&n.id)).count();
            let parent = PopupMenu3D::place(self.view.context_anchor, viewport, item, 4, 4)
                .expect("bounded finite context menu anchor");
            let child = parent.beside(2, viewport, item, 8, 4);
            let panels = if self.view.sort_nested && available >= 12 && child.is_some() {
                // Keep the parent visible and interactive. Back and Close
                // are already represented by parent rows 322 and 323.
                let choices = actions
                    .iter()
                    .filter(|a| (330..=337).contains(&a.0))
                    .cloned()
                    .collect::<Vec<_>>();
                vec![
                    (parent, self.context_parent_actions()),
                    (child.unwrap(), choices),
                ]
            } else {
                // Tight scene budget or narrow viewport: show the active pane
                // alone, retaining both Back and Close as explicit actions.
                let menu = PopupMenu3D::place(
                    self.view.context_anchor,
                    viewport,
                    item,
                    actions.len() as u16,
                    4,
                )
                .expect("bounded finite context menu anchor");
                vec![(menu, actions)]
            };
            let count: usize = panels.iter().map(|(_, items)| items.len()).sum();
            for &id in reclaim {
                if nodes.len() + count <= wire::MAX_NODES {
                    break;
                }
                nodes.retain(|n| n.id != id);
            }
            if nodes.len() + count > wire::MAX_NODES || groups.len() >= graph::MAX_GROUPS {
                self.view.context_menu = false;
                self.view.sort_menu = false;
                self.view.sort_nested = false;
                return self.scene(revision);
            }
            // Suppress background drag gestures while the menu owns input.
            for n in &mut nodes {
                if drag_control(n.id) {
                    n.actionable = false;
                }
            }
            // Both nonoverlapping panels share one foreground transform.
            const MENU_GROUP: u32 = 1300;
            groups.push(Group {
                id: MENU_GROUP,
                parent: 0,
                pivot: [0; 3],
                translation: [0, 0, 80],
                angles: [0; 3],
            });
            for (menu, actions) in panels {
                for (i, (id, title, enabled)) in actions.into_iter().enumerate() {
                    let mut action = node(
                        id,
                        menu.row(i as u16).unwrap(),
                        &title,
                        if focused == Some(id) { ACTIVE } else { CARD },
                        enabled,
                        12,
                    );
                    action.parent = MENU_GROUP;
                    action.elevation = 88;
                    nodes.push(action);
                }
            }
            debug_assert!(nodes.len() <= wire::MAX_NODES);
        }
        Scene {
            revision,
            groups,
            nodes,
        }
    }
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--root")) {
        return Err(invalid("explicit --root required"));
    }
    let root = args.next().ok_or_else(|| invalid("missing root"))?;
    if args.next().is_some() {
        return Err(invalid("unexpected argument"));
    }
    let mut browser = Browser::new(PathBuf::from(root))?;
    if let Some(host) = wyndlet_surface::attachment::Host::from_env()? {
        host.serve(|stream| serve_connection(&mut browser, stream.try_clone()?, &stream))
    } else {
        serve_connection(&mut browser, io::stdin().lock(), io::stdout().lock())
    }
}

fn wheel_cells(raw: f32, mode: DeltaMode, pitch: usize, visible: usize) -> f64 {
    if !raw.is_finite() {
        return 0.;
    }
    let raw = f64::from(raw);
    match mode {
        DeltaMode::Pixel => raw / pitch.max(1) as f64,
        DeltaMode::Line => raw,
        DeltaMode::Page => raw * visible.max(1) as f64,
    }
    .clamp(-32., 32.)
}

fn pose_inside(node: &Node, parent: &Group, child: &Group, viewport: [u16; 4]) -> bool {
    let rigid = |g: &Group| {
        Rigid::rotation(g.angles).at(
            graph::canvas_point(
                f32::from(g.pivot[0]),
                f32::from(g.pivot[1]),
                f32::from(g.pivot[2]),
            ),
            g.translation.map(f32::from),
        )
    };
    let (center, orientation, extent) = node.placed(rigid(parent).compose(rigid(child)));
    let half: [f32; 3] = std::array::from_fn(|i| {
        (0..3)
            .map(|j| orientation.axes[j][i].abs() * extent[j])
            .sum()
    });
    let [x, y, w, h] = viewport.map(f32::from);
    let cx = center[0] + 500.;
    let cy = 280. - center[1];
    cx - half[0] >= x
        && cx + half[0] <= x + w
        && cy - half[1] >= y
        && cy + half[1] <= y + h
        && center[2] - half[2] >= 0.
        && center[2] + half[2] <= 180.
}

/// Connection-local ordinary mouse listener state. Hover is observational;
/// only an admitted click executes the existing Browser default action.
struct MouseEvents {
    router: Router,
    started: Instant,
    hovered: Option<Target>,
    last_click: Option<(PathBuf, Instant, [f32; 2])>,
    pressed: Option<(u64, Target, Sample)>,
}
impl MouseEvents {
    fn new() -> Self {
        Self {
            router: Router::default(),
            started: Instant::now(),
            hovered: None,
            last_click: None,
            pressed: None,
        }
    }
    fn receive_edge(
        &mut self,
        browser: &mut Browser,
        scene: &Scene,
        event: RootInput,
    ) -> io::Result<()> {
        use pointer::MousePhase;
        let RootInput::MouseEdge {
            node,
            phase,
            client,
            canvas,
            modifiers,
        } = event
        else {
            return Err(invalid("not a button notice"));
        };
        if !event.valid() || !viewport_clip::mouse_edges_advertised(scene) {
            return Err(invalid("unnegotiated button notice"));
        }
        let root = Target(pointer::ROOT_INPUT_NODE);
        let tree = EventTree::new(
            std::iter::once((root, None)).chain(
                scene
                    .nodes
                    .iter()
                    .filter(|n| n.actionable && u16::try_from(n.id).is_ok())
                    .map(|n| (Target(n.id), Some(root))),
            ),
        )
        .map_err(|_| invalid("invalid button event tree"))?;
        let now = Instant::now()
            .saturating_duration_since(self.started)
            .as_secs_f64()
            * 1000.;
        let target = Target(u32::from(node));
        let sample = Sample {
            pointer_id: 1,
            pointer_type: PointerType::Mouse,
            is_primary: true,
            client,
            canvas,
            button: phase.button(),
            buttons: if phase.down() {
                if phase.button() == 0 { 1 } else { 2 }
            } else {
                0
            },
            pressure: if phase.down() { 0.5 } else { 0. },
            width: 1.,
            height: 1.,
            tilt_x: 0,
            tilt_y: 0,
            twist: 0,
            modifiers,
            timestamp_ms: now,
        };
        if phase == MousePhase::Cancel {
            if let Some((revision, target, old)) = self.pressed.take() {
                if revision == scene.revision && tree.contains(target) {
                    let e = UiEvent::pointer(wyndlet_surface::spatial_pointer::Event {
                        kind: Kind::Cancel,
                        target,
                        related_target: None,
                        sample: Sample {
                            button: -1,
                            buttons: 0,
                            pressure: 0.,
                            timestamp_ms: now,
                            ..old
                        },
                    });
                    tree.dispatch(&e, |_| {});
                }
            }
            self.last_click = None;
            return Ok(());
        }
        if target == root || !tree.contains(target) {
            return Err(invalid("disabled button target"));
        }
        let kind = if phase.down() { Kind::Down } else { Kind::Up };
        let e = UiEvent::pointer(wyndlet_surface::spatial_pointer::Event {
            kind,
            target,
            related_target: None,
            sample,
        });
        if phase.down() {
            if self.pressed.is_some() {
                return Err(invalid("overlapping ordinary press"));
            }
            if tree
                .dispatch(&e, |_| {})
                .is_some_and(|r| !r.default_prevented)
            {
                self.pressed = Some((scene.revision, target, sample));
            }
            if phase.button() != 0 {
                self.last_click = None;
            }
            return Ok(());
        }
        let valid = self.pressed.take().is_some_and(|(revision, old, p)| {
            revision == scene.revision
                && old == target
                && p.button == sample.button
                && (p.client[0] - client[0]).hypot(p.client[1] - client[1]) <= 4.
        });
        if !valid
            || !tree
                .dispatch(&e, |_| {})
                .is_some_and(|r| !r.default_prevented)
        {
            self.last_click = None;
            return Ok(());
        }
        if phase == MousePhase::LeftUp {
            return self.receive(
                browser,
                scene,
                RootInput::Mouse {
                    node,
                    click: true,
                    client,
                    canvas,
                    modifiers,
                },
            );
        }
        let aux = UiEvent {
            kind: EventKind::AuxClick,
            target,
            related_target: None,
            sample,
            detail: 1,
        };
        tree.dispatch(&aux, |_| {});
        let menu = UiEvent {
            kind: EventKind::ContextMenu,
            detail: 0,
            ..aux
        };
        let menu_allowed = tree
            .dispatch(&menu, |_| {})
            .is_some_and(|r| !r.default_prevented);
        if menu_allowed && modifiers & 14 == 0 && (100..=111).contains(&target.0) {
            // Resolve the live slot before selecting it; never open by an old ID.
            let path = browser
                .view
                .visible_gallery
                .get((target.0 - 100) as usize)
                .and_then(|&i| browser.entries.get(i))
                .map(|entry| entry.path.clone());
            if let Some(path) = path {
                // A new right-click retargets an already open menu. Keep the
                // actual rest-space intersection, not the recycled slot ID.
                browser.view.context_menu = false;
                browser.view.sort_menu = false;
                browser.view.sort_nested = false;
                browser.activate(target.0);
                if browser.selected_path().as_ref() == Some(&path) {
                    browser.view.context_anchor = canvas;
                    browser.view.context_focus = MenuFocus3D::default();
                    browser.view.context_menu = true;
                }
            }
        }
        self.last_click = None;
        Ok(())
    }
    fn receive(
        &mut self,
        browser: &mut Browser,
        scene: &Scene,
        event: RootInput,
    ) -> io::Result<()> {
        if event.mouse_edge() {
            return self.receive_edge(browser, scene, event);
        }
        let RootInput::Mouse {
            node,
            click,
            client,
            canvas,
            modifiers,
        } = event
        else {
            return Err(invalid("not a mouse notice"));
        };
        if !event.valid() || !viewport_clip::mouse_advertised(scene) {
            return Err(invalid("unnegotiated mouse notice"));
        }
        let target = (node != 0).then_some(Target(u32::from(node)));
        if target.is_some_and(|t| {
            !scene.actionable(Command {
                revision: scene.revision,
                node: t.0,
            })
        }) {
            return Err(invalid("disabled mouse target"));
        }
        let root = Target(pointer::ROOT_INPUT_NODE);
        let tree = EventTree::new(
            std::iter::once((root, None)).chain(
                scene
                    .nodes
                    .iter()
                    .filter(|n| n.actionable && u16::try_from(n.id).is_ok())
                    .map(|n| (Target(n.id), Some(root))),
            ),
        )
        .map_err(|_| invalid("invalid mouse event tree"))?;
        let now = Instant::now();
        let sample = Sample {
            pointer_id: 1,
            pointer_type: PointerType::Mouse,
            is_primary: true,
            client,
            canvas,
            button: if click { 0 } else { -1 },
            buttons: 0,
            pressure: 0.,
            width: 1.,
            height: 1.,
            tilt_x: 0,
            tilt_y: 0,
            twist: 0,
            modifiers,
            timestamp_ms: now.saturating_duration_since(self.started).as_secs_f64() * 1000.,
        };
        if !click {
            if self.hovered.is_some_and(|t| !tree.contains(t)) {
                self.router.cancel_all();
                self.hovered = None;
            }
            let mut events = Vec::new();
            for e in self.router.route(sample, target) {
                tree.expand_pointer(e, &mut events);
            }
            for e in events {
                tree.dispatch(&e, |listener| {
                    if listener.phase != EventPhase::AtTarget
                        || listener.capture_listener
                        || listener.current_target == root
                    {
                        return;
                    }
                    match listener.event.kind {
                        EventKind::Pointer(Kind::Enter) => {
                            self.hovered = Some(listener.current_target)
                        }
                        EventKind::Pointer(Kind::Leave)
                            if self.hovered == Some(listener.current_target) =>
                        {
                            self.hovered = None
                        }
                        _ => {}
                    }
                });
            }
            return Ok(());
        }
        let target = target.ok_or_else(|| invalid("click requires target"))?;
        let gallery = (100..=111).contains(&target.0);
        // Resolve against the exact published slot mapping, not an old slot ID.
        let path = if gallery {
            browser
                .view
                .visible_gallery
                .get((target.0 - 100) as usize)
                .and_then(|&i| browser.entries.get(i))
                .map(|e| e.path.clone())
        } else {
            None
        };
        let previous = self.last_click.take();
        let double = modifiers == 0
            && path.as_ref().is_some_and(|path| {
                previous.as_ref().is_some_and(|(old, time, point)| {
                    old == path
                        && now.saturating_duration_since(*time) <= Duration::from_millis(500)
                        && (point[0] - client[0]).hypot(point[1] - client[1]) <= 4.
                })
            });
        let click = UiEvent {
            kind: EventKind::Click,
            target,
            related_target: None,
            sample,
            detail: if double { 2 } else { 1 },
        };
        if !tree
            .dispatch(&click, |_| {})
            .is_some_and(|r| !r.default_prevented)
        {
            return Ok(());
        }
        let dismissing =
            browser.view.context_menu && !browser.context_actions().iter().any(|a| a.0 == target.0);
        browser.activate(target.0);
        if dismissing {
            self.last_click = None;
            return Ok(());
        }
        if let Some(path) = path.filter(|p| browser.selected_path().as_ref() == Some(p)) {
            if double {
                let dbl = UiEvent {
                    kind: EventKind::DoubleClick,
                    ..click
                };
                if tree
                    .dispatch(&dbl, |_| {})
                    .is_some_and(|r| !r.default_prevented)
                {
                    browser.activate(8);
                }
            } else if modifiers == 0 {
                self.last_click = Some((path, now, client));
            }
        }
        Ok(())
    }
}

fn serve_connection(
    browser: &mut Browser,
    mut input: impl io::Read,
    mut output: impl io::Write,
) -> io::Result<()> {
    use wyndlet_surface::spatial_hover as hover;
    // Scene revisions are scoped to the connection; directory, selection and
    // presentation mode remain owned by the persistent application process.
    let mut current: Option<Scene> = None;
    let mut held = None;
    let mut mouse = MouseEvents::new();
    let mut hover_cache = PreviewCache::hover();
    let mut hover_generation = browser.preview_cache.generation();
    browser.stop_scroll(); // Do not carry a timed gesture across reattachments.
    browser.view.renderer_clip = false;
    browser.view.context_menu = false;
    browser.view.sort_menu = false;
    browser.view.sort_nested = false;
    while let Some((request, clipped)) = viewport_clip::read_request(&mut input)? {
        if clipped && !current.as_ref().is_some_and(viewport_clip::advertised) {
            return Err(invalid("unnegotiated viewport clipping"));
        }
        if let Some(node) = hover::request_node(request) {
            let scene = current
                .as_ref()
                .ok_or_else(|| invalid("initial scene required"))?;
            if !hover::advertised(scene)
                || !scene.actionable(Command {
                    revision: request.revision(),
                    node: u32::from(node),
                })
                || held.is_some()
                || mouse.pressed.is_some()
                || browser.view.context_menu
            {
                return Err(invalid("stale or unsupported hover query"));
            }
            let generation = browser.preview_cache.generation();
            if generation != hover_generation {
                hover_cache.clear();
                hover_generation = generation;
            }
            let reply = hover_reply(browser, &mut hover_cache, scene.revision, node)?;
            hover::write_reply(&mut output, &reply)?;
            continue; // Separate reply; do not mutate scene, selection or mouse lifecycle.
        }
        if let Request::Input(frame) = request {
            if frame.event.observation() {
                let scene = current
                    .as_ref()
                    .ok_or_else(|| invalid("initial scene required"))?;
                if !frame.valid() || frame.revision != scene.revision || held.is_some() {
                    return Err(invalid("stale hover notice"));
                }
                mouse.receive(browser, scene, frame.event)?;
                continue; // Observations never produce a response or change revisions.
            }
        }
        browser.view.renderer_clip = clipped;
        if !matches!(request, Request::Input(frame) if frame.event.mouse())
            && !matches!(request, Request::Activation(command) if command.node==wire::POLL_NODE)
        {
            mouse.last_click = None;
        }
        if !matches!(request,Request::Input(frame) if frame.event.mouse_edge()) {
            mouse.pressed = None;
        }
        let revision = if let Some(scene) = &current {
            match request {
                Request::Activation(command) => {
                    let poll = scene.revision == command.revision
                        && command.node == wire::POLL_NODE
                        && scene
                            .nodes
                            .iter()
                            .any(|n| n.id == wire::POLL_NODE && !n.actionable);
                    if !scene.actionable(command) && !poll {
                        return Err(invalid("stale or disabled spatial action"));
                    }
                    held = None;
                    browser.activate(command.node);
                }
                Request::Pointer(frame) => {
                    if !frame.admitted(scene) || !drag_control(frame.event.target.0) {
                        return Err(invalid("stale or unsupported pointer target"));
                    }
                    // Logical ancestry is independent of render transforms.
                    // Use the already-merged dispatcher; reject unsupported
                    // pointer types in root capture, even for noncancelable events.
                    let root = Target(pointer::ROOT_INPUT_NODE);
                    let target = frame.event.target;
                    let tree = EventTree::new([(root, None), (target, Some(root))])
                        .map_err(|_| invalid("invalid control event tree"))?;
                    let event = UiEvent::pointer(frame.event);
                    let mut reached_target = false;
                    let result = tree
                        .dispatch(&event, |listener| {
                            if listener.current_target == root && listener.capture_listener {
                                let sample = listener.event.sample;
                                if sample.pointer_type != PointerType::Mouse || !sample.is_primary {
                                    listener.prevent_default();
                                    listener.stop_immediate_propagation();
                                }
                            }
                            if listener.phase == EventPhase::AtTarget && !listener.capture_listener
                            {
                                reached_target = true;
                            }
                        })
                        .ok_or_else(|| invalid("invalid control event dispatch"))?;
                    if reached_target && !result.default_prevented {
                        browser.pointer_event(frame, scene, &mut held);
                    }
                }
                Request::Input(frame) => {
                    if !frame.valid()
                        || frame.revision != scene.revision
                        || held.is_some()
                        || !scene
                            .nodes
                            .iter()
                            .any(|n| n.id == pointer::ROOT_INPUT_NODE && !n.actionable)
                    {
                        return Err(invalid("stale or conflicting root input"));
                    }
                    if frame.event.mouse() {
                        mouse.receive(browser, scene, frame.event)?;
                    } else {
                        browser.root_input(frame.event, scene);
                    }
                }
            }
            scene
                .revision
                .checked_add(1)
                .ok_or_else(|| invalid("scene revision exhausted"))?
        } else {
            if request != Request::Activation(Command::INITIAL) {
                return Err(invalid("initial spatial command required"));
            }
            1
        };
        let mut scene = browser.scene(revision);
        // A successful Down handler owns the control's capture request.
        // Up, Cancel, LostCapture and ordinary activation clear the intent.
        let target = held
            .as_ref()
            .filter(|h| h.key.0 == 1)
            .map(|h| Target(h.key.1))
            .filter(|t| {
                scene.actionable(Command {
                    revision,
                    node: t.0,
                })
            });
        if target.is_none() {
            held = None;
        }
        scene.groups.push(pointer::capture_marker(target)?);
        if scene.groups.len() < graph::MAX_GROUPS {
            scene.groups.push(hover::marker());
        }
        wire::write_scene(&mut output, &scene)?;
        current = Some(scene);
    }
    Ok(())
}

fn hover_reply(
    browser: &Browser,
    cache: &mut PreviewCache,
    revision: u64,
    node: u16,
) -> io::Result<wyndlet_surface::spatial_hover::HoverReply> {
    use wyndlet_surface::spatial_hover::{HoverReply, MAX_TEXT};
    cache.begin_frame();
    let (name, details, path) = if (100..=111).contains(&node) {
        let entry = browser
            .view
            .visible_gallery
            .get(usize::from(node - 100))
            .and_then(|&i| browser.entries.get(i))
            .ok_or_else(|| invalid("missing hover item"))?;
        let kind = if entry.directory {
            "DIRECTORY".into()
        } else {
            format!(
                "{} FILE",
                entry.path.extension().unwrap_or_default().to_string_lossy()
            )
        };
        let details = if entry.directory {
            format!("{kind} | UTC {}", modified_date(entry.modified))
        } else {
            format!(
                "{kind} | {} B | UTC {}",
                entry.bytes,
                modified_date(entry.modified)
            )
        };
        (
            label(&entry.name.to_string_lossy(), MAX_TEXT),
            label(&details, MAX_TEXT),
            (!entry.directory).then_some(entry.path.as_path()),
        )
    } else if (200..=206).contains(&node) {
        let path = browser
            .tree
            .visible
            .get(usize::from(node - 200))
            .ok_or_else(|| invalid("missing hover folder"))?;
        (
            label(
                &path
                    .file_name()
                    .unwrap_or_else(|| std::ffi::OsStr::new("ROOT"))
                    .to_string_lossy(),
                MAX_TEXT,
            ),
            "DIRECTORY".into(),
            None,
        )
    } else {
        return Err(invalid("invalid hover node"));
    };
    let preview = path.and_then(|p| cache.get(&browser.root, p));
    Ok(HoverReply {
        revision,
        node,
        pending: cache.waiting(),
        name,
        details,
        preview,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hover_query_does_not_advance_scene_or_select_folder() {
        use wyndlet_surface::spatial_hover as hover;
        let fixture = Fixture::new();
        fs::create_dir(fixture.0.join("album")).unwrap();
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        let mut input = Vec::new();
        pointer::write_request(&mut input, Request::Activation(Command::INITIAL)).unwrap();
        pointer::write_request(&mut input, hover::request(1, 100)).unwrap();
        pointer::write_request(
            &mut input,
            Request::Activation(Command {
                revision: 1,
                node: 100,
            }),
        )
        .unwrap();
        let mut output = Vec::new();
        serve_connection(&mut browser, input.as_slice(), &mut output).unwrap();
        let mut stream = output.as_slice();
        let hover::Packet::Scene(initial) = hover::read_packet(&mut stream).unwrap() else {
            panic!()
        };
        assert_eq!(initial.revision, 1);
        assert!(hover::advertised(&initial));
        let hover::Packet::Hover(reply) = hover::read_packet(&mut stream).unwrap() else {
            panic!()
        };
        assert!(reply.matches(1, 100));
        assert_eq!(reply.name, "album");
        assert!(!reply.pending);
        assert!(reply.preview.is_none());
        let hover::Packet::Scene(next) = hover::read_packet(&mut stream).unwrap() else {
            panic!()
        };
        assert_eq!(next.revision, 2);
        assert!(stream.is_empty());
        assert_eq!(browser.directory, browser.root);
    }
    #[test]
    fn mouse_observations_do_not_advance_revisions_and_double_click_opens() {
        let fixture = Fixture::new();
        fs::create_dir(fixture.0.join("album")).unwrap();
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        let mut input = Vec::new();
        pointer::write_request(&mut input, Request::Activation(Command::INITIAL)).unwrap();
        for (revision, node, click) in [
            (1, 100, false),
            (1, 0, false),
            (1, 100, true),
            (2, 100, true),
        ] {
            let event = RootInput::Mouse {
                node,
                click,
                client: [10., 10.],
                canvas: [20., 20.],
                modifiers: 0,
            };
            pointer::write_request(
                &mut input,
                Request::Input(pointer::InputFrame { revision, event }),
            )
            .unwrap();
        }
        let mut output = Vec::new();
        serve_connection(&mut browser, input.as_slice(), &mut output).unwrap();
        let mut stream = output.as_slice();
        for revision in 1..=3 {
            assert_eq!(wire::read_scene(&mut stream).unwrap().revision, revision);
        }
        assert!(stream.is_empty());
        assert_eq!(browser.directory, browser.root.join("album"));
    }
    #[test]
    fn button_notices_and_context_menu_are_revision_bound() {
        use pointer::MousePhase::*;
        let fixture = Fixture::new();
        fs::create_dir(fixture.0.join("album")).unwrap();
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        let mut input = Vec::new();
        pointer::write_request(&mut input, Request::Activation(Command::INITIAL)).unwrap();
        for (revision, node, phase) in [
            (1, 100, LeftDown),
            (1, 0, Cancel),
            (1, 100, LeftUp),
            (2, 100, RightDown),
            (2, 100, RightUp),
        ] {
            let event = RootInput::MouseEdge {
                node,
                phase,
                client: [10., 10.],
                canvas: [20., 20.],
                modifiers: 0,
            };
            pointer::write_request(
                &mut input,
                Request::Input(pointer::InputFrame { revision, event }),
            )
            .unwrap();
        }
        let mut output = Vec::new();
        serve_connection(&mut browser, input.as_slice(), &mut output).unwrap();
        let mut stream = output.as_slice();
        for revision in 1..=3 {
            let scene = wire::read_scene(&mut stream).unwrap();
            assert_eq!(scene.revision, revision);
            assert_eq!(scene.nodes.iter().any(|n| n.id == 320), revision == 3);
            if revision == 3 {
                assert!(scene.nodes.iter().any(|n| n.id == 1)); // original toolbar remains
                let popup = scene.nodes.iter().find(|n| n.id == 320).unwrap();
                assert_eq!(popup.rect, [28, 28, 214, 36]);
                assert_eq!(popup.elevation, 88);
                assert!(
                    scene
                        .groups
                        .iter()
                        .any(|g| g.id == popup.parent && g.translation == [0, 0, 80])
                );
            }
            scene.validate().unwrap();
        }
        assert!(stream.is_empty());
        assert_eq!(browser.directory, browser.root);
        assert!(browser.view.context_menu);
        browser.activate(320);
        assert_eq!(browser.directory, browser.root.join("album"));
        assert!(!browser.view.context_menu);
    }
    #[test]
    fn cascading_sort_menu_preserves_selection_and_returns_to_parent() {
        let fixture = Fixture::new();
        for i in 0..40 {
            fs::write(fixture.0.join(format!("file-{i:02}.txt")), vec![0u8; i + 1]).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.select(12);
        let path = browser.selected_path();
        let key = |key| RootInput::Key {
            key,
            down: true,
            repeat: false,
            modifiers: 0,
        };
        for mode in MODES {
            browser.set_mode(mode);
            for size in 0..=2 {
                browser.view.size = size;
                browser.repage();
                for flags in 0..16 {
                    browser.view.tree = flags & 1 != 0;
                    browser.view.info = flags & 2 != 0;
                    browser.view.nav_hidden = flags & 4 != 0;
                    browser.view.options = flags & 8 != 0;
                    browser.view.context_anchor = [980., 540.];
                    browser.view.context_menu = true;
                    browser.view.context_focus = MenuFocus3D::default();
                    let parent = browser.scene(1);
                    parent.validate().unwrap();
                    let slots = browser.view.visible_gallery.clone();
                    assert!(parent.nodes.iter().any(|n| n.id == 322 && n.actionable));
                    browser.activate(322);
                    let child = browser.scene(2);
                    child.validate().unwrap();
                    assert!(browser.view.sort_nested && browser.view.sort_menu);
                    assert_eq!(browser.view.visible_gallery, slots);
                    assert_eq!(
                        child
                            .nodes
                            .iter()
                            .filter(|n| (330..=337).contains(&n.id))
                            .count(),
                        8
                    );
                    assert!(child.nodes.iter().any(|n| n.id == 323 && n.actionable));
                    assert!(child.nodes.iter().any(|n| n.id == 322 && n.actionable));
                    browser.root_input(key(NavigationKey::ArrowLeft), &child);
                    let parent = browser.scene(3);
                    parent.validate().unwrap();
                    assert!(!browser.view.sort_nested && !browser.view.sort_menu);
                    assert_eq!(
                        parent.nodes.iter().find(|n| n.id == 322).unwrap().colour,
                        ACTIVE
                    );
                    browser.root_input(key(NavigationKey::ArrowRight), &parent);
                    let child = browser.scene(4);
                    child.validate().unwrap();
                    assert!(browser.view.sort_nested);
                    browser.activate(333);
                    assert_eq!(browser.view.sort, Sort::SizeDesc);
                    assert_eq!(browser.selected_path(), path);
                    assert!(!browser.view.context_menu && !browser.view.sort_nested);
                }
            }
        }
        // A roomy scene really displays both panels, rather than only the
        // compact fallback. All action IDs remain unique.
        browser.view.tree = false;
        browser.view.info = false;
        browser.view.context_menu = true;
        browser.activate(322);
        let scene = browser.scene(5);
        scene.validate().unwrap();
        assert!(scene.nodes.iter().any(|n| n.id == 320));
        let parent = scene.nodes.iter().find(|n| n.id == 322).unwrap();
        let child = scene.nodes.iter().find(|n| n.id == 330).unwrap();
        assert!(
            parent.rect[0] + parent.rect[2] <= child.rect[0]
                || child.rect[0] + child.rect[2] <= parent.rect[0]
        );
        browser.activate(323);
        assert!(!browser.view.context_menu);
    }
    #[test]
    fn sort_dropdown_preserves_selection_and_scene_budget() {
        let fixture = Fixture::new();
        for i in 0..40 {
            fs::write(fixture.0.join(format!("file-{i:02}.txt")), vec![0u8; i + 1]).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.select(12);
        let path = browser.selected_path();
        let key = |key| RootInput::Key {
            key,
            down: true,
            repeat: false,
            modifiers: 0,
        };
        for mode in MODES {
            browser.set_mode(mode);
            browser.view.options = true;
            for flags in 0..4 {
                browser.view.tree = flags & 1 != 0;
                browser.view.info = flags & 2 != 0;
                for (i, sort) in Sort::ALL.into_iter().enumerate() {
                    browser.activate(23);
                    let scene = browser.scene(1);
                    scene.validate().unwrap();
                    assert!(browser.view.context_menu && browser.view.sort_menu);
                    assert_eq!(
                        scene
                            .nodes
                            .iter()
                            .filter(|n| (330..=337).contains(&n.id))
                            .count(),
                        8
                    );
                    assert!(scene.nodes.iter().any(|n| n.id == 323 && n.actionable));
                    browser.activate(330 + i as u32);
                    assert_eq!(browser.view.sort, sort);
                    assert_eq!(browser.selected_path(), path);
                    assert!(!browser.view.context_menu && !browser.view.sort_menu);
                }
            }
        }
        browser.activate(23);
        let scene = browser.scene(2);
        assert_eq!(
            scene.nodes.iter().find(|n| n.id == 337).unwrap().colour,
            ACTIVE
        );
        browser.root_input(key(NavigationKey::Home), &scene);
        browser.root_input(key(NavigationKey::Enter), &scene);
        assert_eq!(browser.view.sort, Sort::NameAsc);
        assert_eq!(browser.selected_path(), path);
        browser.activate(23);
        browser.activate(323);
        assert!(!browser.view.context_menu && !browser.view.sort_menu);
    }
    #[test]
    fn popup_navigation_is_modal_and_uses_enabled_focused_action() {
        let fixture = Fixture::new();
        fs::create_dir(fixture.0.join("album")).unwrap();
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.select(0);
        browser.view.context_menu = true;
        let selected = browser.selected_path();
        let key = |key, down, repeat| RootInput::Key {
            key,
            down,
            repeat,
            modifiers: 0,
        };
        let scene = browser.scene(1);
        browser.root_input(key(NavigationKey::ArrowDown, true, false), &scene);
        assert_eq!(browser.selected_path(), selected);
        let scene = browser.scene(2);
        assert_eq!(
            scene.nodes.iter().find(|n| n.id == 321).unwrap().colour,
            ACTIVE
        );
        browser.root_input(key(NavigationKey::Enter, true, true), &scene);
        assert!(browser.view.context_menu);
        browser.root_input(key(NavigationKey::Enter, false, false), &scene);
        assert!(browser.view.context_menu);
        browser.root_input(key(NavigationKey::Enter, true, false), &scene);
        assert!(browser.view.info && !browser.view.context_menu);
        assert_eq!(browser.directory, browser.root);
        browser.view.context_menu = true;
        browser.view.context_focus = MenuFocus3D::default();
        browser.root_input(key(NavigationKey::End, true, false), &scene);
        browser.root_input(key(NavigationKey::Space, true, false), &scene);
        assert!(!browser.view.context_menu);
        browser.view.context_menu = true;
        browser.root_input(
            RootInput::Wheel {
                region: ScrollRegion::Gallery,
                mode: DeltaMode::Line,
                delta: [0., 1.],
                client: [0., 0.],
                modifiers: 0,
            },
            &scene,
        );
        assert!(!browser.view.context_menu);
        assert_eq!(browser.selected_path(), selected);
    }
    #[test]
    fn floating_menu_preserves_gallery_slots_and_scene_budgets() {
        let fixture = Fixture::new();
        for i in 0..40 {
            fs::create_dir(fixture.0.join(format!("album-{i:02}"))).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.select(0);
        for mode in MODES {
            browser.set_mode(mode);
            for size in 0..=2 {
                browser.view.size = size;
                for flags in 0..16 {
                    browser.view.tree = flags & 1 != 0;
                    browser.view.info = flags & 2 != 0;
                    browser.view.nav_hidden = flags & 4 != 0;
                    browser.view.options = flags & 8 != 0;
                    browser.view.context_menu = false;
                    let before = browser.scene(1);
                    let slots = browser.view.visible_gallery.clone();
                    for anchor in [[10., 8.], [990., 550.], [500., 280.]] {
                        browser.view.context_anchor = anchor;
                        browser.view.context_menu = true;
                        let scene = browser.scene(2);
                        scene.validate().unwrap();
                        assert_eq!(browser.view.visible_gallery, slots);
                        assert!(scene.nodes.len() <= wire::MAX_NODES);
                        assert!(scene.groups.len() < graph::MAX_GROUPS); // CAP1 adds one marker
                        assert_eq!(
                            scene
                                .nodes
                                .iter()
                                .filter(|n| matches!(n.id, 320 | 321 | 323))
                                .count(),
                            3
                        );
                        for n in before.nodes.iter().filter(|n| (100..=111).contains(&n.id)) {
                            let card = scene.nodes.iter().find(|c| c.id == n.id).unwrap();
                            assert_eq!(card.rect, n.rect);
                        }
                        assert!(
                            !scene
                                .nodes
                                .iter()
                                .any(|n| drag_control(n.id) && n.actionable)
                        );
                    }
                    let selected = browser.selected_path();
                    browser.activate(1); // outside action dismisses, not navigates
                    assert!(!browser.view.context_menu);
                    assert_eq!(browser.mode, mode);
                    assert_eq!(browser.selected_path(), selected);
                }
            }
        }
    }
    #[test]
    fn mouse_notice_rejects_stale_recycled_slot() {
        let fixture = Fixture::new();
        fs::create_dir(fixture.0.join("album")).unwrap();
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        let mut input = Vec::new();
        pointer::write_request(&mut input, Request::Activation(Command::INITIAL)).unwrap();
        let event = RootInput::Mouse {
            node: 100,
            click: true,
            client: [10., 10.],
            canvas: [20., 20.],
            modifiers: 0,
        };
        for _ in 0..2 {
            pointer::write_request(
                &mut input,
                Request::Input(pointer::InputFrame { revision: 1, event }),
            )
            .unwrap();
        }
        assert!(serve_connection(&mut browser, input.as_slice(), Vec::new()).is_err());
        assert_eq!(browser.directory, browser.root);
    }
    #[test]
    fn modes_share_selection_and_all_scenes_are_bounded() {
        let mut browser = Browser {
            root: PathBuf::from("root"),
            directory: PathBuf::from("root"),
            entries: (0..13)
                .map(|i| Entry {
                    path: PathBuf::from(format!("root/file-{i}.txt")),
                    name: format!("file-{i}.txt").into(),
                    directory: false,
                    bytes: i,
                    modified: None,
                })
                .collect(),
            selected: Some(0),
            page: 0,
            mode: Mode::Thumbnails,
            tilted: false,
            status: "13 ITEMS".into(),
            preview_cache: Default::default(),
            tree: Default::default(),
            view: Default::default(),
            history: Default::default(),
            slideshow: None,
        };
        browser.activate(7);
        browser.activate(102);
        assert_eq!(browser.selected, Some(8));
        for mode in 1..=4 {
            browser.activate(mode);
            browser.scene(u64::from(mode)).validate().unwrap();
            assert_eq!(browser.selected, Some(8));
        }
        assert_eq!(browser.page, 1);
    }
    #[test]
    fn all_selection_positions_and_tilt_modes_stay_inside_volume() {
        let mut browser = Browser {
            root: PathBuf::from("root"),
            directory: PathBuf::from("root"),
            entries: (0..13)
                .map(|i| Entry {
                    path: PathBuf::from(format!("root/file-{i}.txt")),
                    name: format!("file-{i}.txt").into(),
                    directory: false,
                    bytes: i,
                    modified: None,
                })
                .collect(),
            selected: Some(0),
            page: 0,
            mode: Mode::Thumbnails,
            tilted: false,
            status: "13 ITEMS".into(),
            preview_cache: Default::default(),
            tree: Default::default(),
            view: Default::default(),
            history: Default::default(),
            slideshow: None,
        };
        for mode in MODES {
            browser.mode = mode;
            for selected in 0..browser.entries.len() {
                browser.select(selected);
                for tilted in [false, true] {
                    browser.tilted = tilted;
                    let scene = browser.scene(1);
                    scene.validate().unwrap();
                    if matches!(mode, Mode::Thumbnails | Mode::Slide) {
                        let card = scene
                            .nodes
                            .iter()
                            .find(|node| node.id == 100 + (selected % PAGE) as u32)
                            .unwrap();
                        assert!(scene.groups.iter().any(|group| group.id == card.parent
                            && group.parent == 1000
                            && group.translation[2] == 24));
                    }
                }
            }
        }
    }

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "wyndlet-mediaslide-{}-{}-{}",
                std::process::id(),
                stamp,
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn root_input_wire_roundtrip_updates_scene() {
        let fixture = Fixture::new();
        for i in 0..20 {
            fs::write(fixture.0.join(format!("file-{i:02}.txt")), b"x").unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        let mut requests = Vec::new();
        pointer::write_request(&mut requests, Request::Activation(Command::INITIAL)).unwrap();
        for (revision, event) in [
            (
                1,
                RootInput::Wheel {
                    region: ScrollRegion::Gallery,
                    mode: DeltaMode::Line,
                    delta: [0., 7.],
                    client: [50., 50.],
                    modifiers: 0,
                },
            ),
            (
                2,
                RootInput::Key {
                    key: NavigationKey::ArrowRight,
                    down: true,
                    repeat: false,
                    modifiers: 0,
                },
            ),
            (
                3,
                RootInput::Key {
                    key: NavigationKey::ArrowRight,
                    down: false,
                    repeat: false,
                    modifiers: 0,
                },
            ),
        ] {
            pointer::write_request(
                &mut requests,
                Request::Input(pointer::InputFrame { revision, event }),
            )
            .unwrap();
        }
        let mut replies = Vec::new();
        serve_connection(&mut browser, requests.as_slice(), &mut replies).unwrap();
        let mut replies = Cursor::new(replies);
        for revision in 1..=4 {
            let scene = wire::read_scene(&mut replies).unwrap();
            assert_eq!(scene.revision, revision);
            assert!(
                scene
                    .nodes
                    .iter()
                    .any(|n| n.id == pointer::ROOT_INPUT_NODE && !n.actionable)
            );
            scene.validate().unwrap();
        }
        assert_eq!(browser.selected, Some(1));
        assert_eq!(browser.page, 0);
    }
    #[test]
    fn wheel_and_keyboard_navigation_preserve_bounds() {
        let fixture = Fixture::new();
        for i in 0..20 {
            fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        let scene = browser.scene(1);
        let scroll = |region, delta| RootInput::Wheel {
            region,
            mode: DeltaMode::Pixel,
            delta: [0., delta],
            client: [0., 0.],
            modifiers: 0,
        };
        browser.root_input(scroll(ScrollRegion::Tree, 20.), &scene);
        assert_eq!(browser.tree.offset, 0);
        browser.root_input(scroll(ScrollRegion::Tree, 60.), &scene);
        browser.advance_scroll(2.);
        let pitch = scene
            .nodes
            .iter()
            .find(|n| n.id == TREE_SCROLL)
            .unwrap()
            .rect[3] as usize
            / browser.tree.rows;
        assert_eq!(browser.tree.offset, (80. / pitch as f64).floor() as usize);
        assert_eq!(browser.selected, Some(0));
        browser.root_input(scroll(ScrollRegion::Gallery, 400.), &scene);
        browser.advance_scroll(2.);
        assert_eq!(browser.selected, Some(0));
        assert!(browser.gallery_start() > 0);
        let key = |key, down| RootInput::Key {
            key,
            down,
            repeat: false,
            modifiers: 0,
        };
        browser.root_input(key(NavigationKey::End, true), &scene);
        assert_eq!(browser.selected, Some(19));
        browser.root_input(key(NavigationKey::Home, false), &scene);
        assert_eq!(browser.selected, Some(19));
        browser.root_input(key(NavigationKey::Home, true), &scene);
        assert_eq!(browser.selected, Some(0));
        browser.scene(2).validate().unwrap();
    }
    #[test]
    fn tree_expansion_is_independent_and_navigation_is_root_scoped() {
        let fixture = Fixture::new();
        fs::create_dir_all(fixture.0.join("alpha/child")).unwrap();
        fs::create_dir_all(fixture.0.join("beta/deep")).unwrap();
        fs::write(fixture.0.join("alpha/file.txt"), b"a").unwrap();
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.scene(1).validate().unwrap();
        assert_eq!(browser.tree.branches.len(), 1);
        let slot = browser
            .tree
            .visible
            .iter()
            .position(|p| p.ends_with("alpha"))
            .unwrap() as u32;
        browser.activate(220 + slot);
        assert_eq!(browser.directory, browser.root);
        assert!(
            browser
                .tree
                .branches
                .contains_key(&browser.root.join("alpha"))
        );
        assert!(
            !browser
                .tree
                .branches
                .contains_key(&browser.root.join("beta"))
        );
        browser.scene(2).validate().unwrap();
        let slot = browser
            .tree
            .visible
            .iter()
            .position(|p| p.ends_with("child"))
            .unwrap() as u32;
        browser.activate(200 + slot);
        assert!(browser.directory.ends_with("alpha/child"));
        browser.activate(17);
        assert_eq!(browser.directory, browser.root);
        browser.activate(18);
        assert!(browser.directory.ends_with("alpha/child"));
        let before = browser.directory.clone();
        browser.navigate(browser.root.parent().unwrap().to_path_buf());
        assert_eq!(browser.directory, before);
        browser
            .tree
            .toggle(&browser.root, &browser.root.join("alpha"))
            .unwrap();
        assert!(
            !browser
                .tree
                .branches
                .keys()
                .any(|p| p.starts_with(browser.root.join("alpha")))
        );
    }
    #[cfg(unix)]
    #[test]
    fn tree_does_not_follow_symlinks() {
        let fixture = Fixture::new();
        let outside = Fixture::new();
        std::os::unix::fs::symlink(&outside.0, fixture.0.join("escape")).unwrap();
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        assert!(
            !browser
                .tree
                .flatten(&browser.root)
                .0
                .iter()
                .any(|(p, _)| p.ends_with("escape"))
        );
        assert!(
            browser
                .tree
                .expand(&browser.root, &browser.root.join("escape"))
                .is_err()
        );
    }
    #[test]
    fn controls_preserve_identity_and_scene_budget_across_layouts() {
        let fixture = Fixture::new();
        for i in 0..14 {
            fs::write(fixture.0.join(format!("file-{i:02}.txt")), vec![0u8; i + 1]).unwrap();
        }
        for i in 0..12 {
            fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.select(15);
        let selected = browser.selected_path();
        browser.activate(23);
        browser.activate(24);
        browser.activate(27);
        assert_eq!(browser.selected_path(), selected);
        assert_eq!(browser.page, browser.selected.unwrap() / browser.page_len());
        for mode in MODES {
            browser.set_mode(mode);
            for size in 0..=2 {
                browser.view.size = size;
                browser.repage();
                for flags in 0..128u8 {
                    browser.view.tree = flags & 1 != 0;
                    browser.view.info = flags & 2 != 0;
                    browser.view.options = flags & 4 != 0;
                    browser.view.nav_hidden = flags & 8 != 0;
                    browser.view.stage_hidden = flags & 16 != 0;
                    browser.view.stage_full = flags & 32 != 0;
                    browser.tilted = flags & 64 != 0;
                    for spacing in [0, 4] {
                        browser.view.spacing = spacing;
                        let scene = browser.scene(1);
                        scene.validate().unwrap_or_else(|e| {
                            panic!("{mode:?}, size {size}, flags {flags}, spacing {spacing}: {e}")
                        });
                        assert_eq!(browser.selected_path(), selected);
                        assert!(scene.nodes.len() <= wire::MAX_NODES);
                    }
                }
            }
        }
    }

    #[test]
    fn fractional_scene_clips_and_maps_visible_items() {
        let fixture = Fixture::new();
        for i in 0..40 {
            fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.select(0);
        for mode in MODES {
            browser.set_mode(mode);
            for size in 0..=2 {
                browser.view.size = size;
                for flags in [0u8, 1, 2, 3, 7, 11, 19, 35, 67, 127] {
                    browser.view.tree = flags & 1 != 0;
                    browser.view.info = flags & 2 != 0;
                    browser.view.options = flags & 4 != 0;
                    browser.view.nav_hidden = flags & 8 != 0;
                    browser.view.stage_hidden = flags & 16 != 0;
                    browser.view.stage_full = false;
                    browser.tilted = flags & 64 != 0;
                    for (tree, info) in [(TREE_MIN, INFO_MIN), (TREE_MAX, INFO_MAX)] {
                        browser.view.tree_edge = tree;
                        browser.view.info_width = info;
                        for gap in [0, 4] {
                            browser.view.spacing = gap;
                            let (total, visible, _) = browser.smooth_units();
                            let max = total.saturating_sub(visible) as f64;
                            for position in [0., 0.25, 2.5, 2.95, max] {
                                browser.view.gallery_smooth =
                                    Some(SmoothScroll3D::new(position, max));
                                browser.tree.smooth = Some(SmoothScroll3D::new(position, 30.));
                                let scene = browser.scene(1);
                                scene.validate().unwrap_or_else(|e|panic!("{mode:?}/{size}/{flags}/{tree}/{info}/{gap}/{position}: {e}"));
                                assert_eq!(browser.selected, Some(0));
                                let transforms = scene.transforms().unwrap();
                                let cards = scene
                                    .nodes
                                    .iter()
                                    .filter(|n| (100..=111).contains(&n.id))
                                    .collect::<Vec<_>>();
                                assert_eq!(cards.len(), browser.view.visible_gallery.len());
                                let bar =
                                    scene.nodes.iter().find(|n| n.id == GALLERY_SCROLL).unwrap();
                                let left = f32::from(bar.rect[0]);
                                let right = left + f32::from(bar.rect[2]);
                                let bottom = f32::from(bar.rect[1]) - 6.;
                                for (slot, card) in cards.into_iter().enumerate() {
                                    assert_eq!(card.id, 100 + slot as u32);
                                    let (center, orientation, extent) =
                                        card.placed(transforms[&card.parent]);
                                    let half: [f32; 3] = std::array::from_fn(|i| {
                                        (0..3)
                                            .map(|j| orientation.axes[j][i].abs() * extent[j])
                                            .sum()
                                    });
                                    assert!(center[0] + 500. - half[0] >= left - 0.001);
                                    assert!(center[0] + 500. + half[0] <= right + 0.001);
                                    assert!(280. - center[1] + half[1] <= bottom + 0.001);
                                }
                            }
                        }
                    }
                }
            }
        }
        browser.set_mode(Mode::Slide);
        browser.view.stage_hidden = false;
        let (total, visible, _) = browser.smooth_units();
        browser.view.gallery_smooth = Some(SmoothScroll3D::new(
            5.5,
            total.saturating_sub(visible) as f64,
        ));
        browser.scene(2).validate().unwrap();
        let expected = browser.view.visible_gallery[0];
        browser.activate(100);
        assert_eq!(browser.selected, Some(expected));
        assert!(browser.view.gallery_smooth.is_some());
        let scene = browser.scene(3);
        browser.root_input(
            RootInput::Key {
                key: NavigationKey::End,
                down: true,
                repeat: false,
                modifiers: 0,
            },
            &scene,
        );
        assert_eq!(browser.selected, Some(39));
        assert!(browser.view.gallery_smooth.is_none());
    }
    #[test]
    fn renderer_clip_negotiation_resets_on_legacy_reattach() {
        let fixture = Fixture::new();
        for i in 0..40 {
            fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        let mut requests = Vec::new();
        viewport_clip::write_request(&mut requests, Request::Activation(Command::INITIAL), false)
            .unwrap();
        viewport_clip::write_request(
            &mut requests,
            Request::Input(pointer::InputFrame {
                revision: 1,
                event: RootInput::Wheel {
                    region: ScrollRegion::Gallery,
                    mode: DeltaMode::Pixel,
                    delta: [0., 75.],
                    client: [0., 0.],
                    modifiers: 0,
                },
            }),
            true,
        )
        .unwrap();
        let mut replies = Vec::new();
        serve_connection(&mut browser, requests.as_slice(), &mut replies).unwrap();
        let mut stream = replies.as_slice();
        let initial = wire::read_scene(&mut stream).unwrap();
        assert!(viewport_clip::advertised(&initial));
        assert!(
            !initial
                .groups
                .iter()
                .any(|g| viewport_clip::is_marker(g.id))
        );
        let negotiated = wire::read_scene(&mut stream).unwrap();
        assert!(
            negotiated
                .groups
                .iter()
                .any(|g| viewport_clip::is_marker(g.id))
        );
        assert!(browser.view.renderer_clip);
        let mut legacy = Vec::new();
        pointer::write_request(&mut legacy, Request::Activation(Command::INITIAL)).unwrap();
        let mut replies = Vec::new();
        serve_connection(&mut browser, legacy.as_slice(), &mut replies).unwrap();
        let reattached = wire::read_scene(replies.as_slice()).unwrap();
        assert!(
            !reattached
                .groups
                .iter()
                .any(|g| viewport_clip::is_marker(g.id))
        );
        assert!(!browser.view.renderer_clip);
    }
    #[test]
    fn signed_virtual_filmstrip_preserves_outer_edge_card() {
        let fixture = Fixture::new();
        for i in 0..40 {
            fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.set_mode(Mode::Slide);
        browser.view.tree = false;
        browser.view.info = false;
        browser.view.size = 2;
        browser.tilted = true;
        browser.select(0);
        let (total, visible, _) = browser.smooth_units();
        let max = total.saturating_sub(visible) as f64;
        browser.view.gallery_smooth = Some(SmoothScroll3D::new(0.5, max));
        browser.view.renderer_clip = true;
        let scene = browser.scene(1);
        scene.validate().unwrap();
        let clips = viewport_clip::ClipSet::from_groups(&scene.groups).unwrap();
        assert!(
            scene.nodes.iter().any(|n| (100..=111).contains(&n.id)
                && (n.rect[0] as i16) < 0
                && clips.for_parent(n.parent).is_some()),
            "partially visible left card should keep its signed original pose"
        );
        browser.view.renderer_clip = false;
        let legacy = browser.scene(2);
        legacy.validate().unwrap();
        assert!(
            legacy
                .nodes
                .iter()
                .all(|n| n.rect[0] <= 1000 && n.rect[1] <= 560)
        );
        assert!(
            legacy
                .groups
                .iter()
                .all(|g| g.pivot[0] <= 1000 && g.pivot[1] <= 560)
        );
    }
    #[test]
    fn native_viewport_clipping_keeps_valid_untrimmed_card_geometry() {
        let fixture = Fixture::new();
        for i in 0..40 {
            fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.select(0);
        let mut found_edge = false;
        for mode in [Mode::Thumbnails, Mode::Slide] {
            browser.set_mode(mode);
            browser.view.tree = true;
            browser.view.info = true;
            browser.tilted = true;
            browser.view.size = 1;
            let (total, visible, _) = browser.smooth_units();
            let max = total.saturating_sub(visible) as f64;
            for position in [0.25, 0.5, 0.75, 1.25, 1.5, 1.75] {
                browser.view.gallery_smooth = Some(SmoothScroll3D::new(position, max));
                browser.view.renderer_clip = false;
                let legacy = browser.scene(1);
                legacy.validate().unwrap();
                assert!(!legacy.groups.iter().any(|g| viewport_clip::is_marker(g.id)));
                browser.view.renderer_clip = true;
                let scene = browser.scene(2);
                scene.validate().unwrap();
                let clips = viewport_clip::ClipSet::from_groups(&scene.groups).unwrap();
                assert!(!clips.is_empty());
                assert_eq!(legacy.nodes.len(), scene.nodes.len());
                for card in scene.nodes.iter().filter(|n| (100..=111).contains(&n.id)) {
                    let old = legacy.nodes.iter().find(|n| n.id == card.id).unwrap();
                    if clips.for_parent(card.parent).is_some() && card.rect != old.rect {
                        found_edge = true;
                        assert!(card.rect[2] >= old.rect[2] && card.rect[3] >= old.rect[3]);
                    }
                }
                assert_eq!(browser.selected, Some(0));
            }
        }
        assert!(
            found_edge,
            "at least one clipped edge must retain its untrimmed geometry"
        );
    }
    #[test]
    fn wheel_schedules_and_finishes_polling_without_changing_selection() {
        let fixture = Fixture::new();
        for i in 0..40 {
            fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.set_mode(Mode::Slide);
        let scene = browser.scene(1);
        browser.root_input(
            RootInput::Wheel {
                region: ScrollRegion::Gallery,
                mode: DeltaMode::Pixel,
                delta: [75., 0.],
                client: [0., 0.],
                modifiers: 0,
            },
            &scene,
        );
        assert!(browser.scrolling());
        let scene = browser.scene(2);
        assert!(
            scene
                .nodes
                .iter()
                .any(|n| n.id == wire::POLL_NODE && n.label.starts_with("SCROLLING - "))
        );
        browser.advance_scroll(2.);
        assert!(!browser.scrolling());
        let scene = browser.scene(3);
        assert!(
            !scene
                .nodes
                .iter()
                .any(|n| n.id == wire::POLL_NODE && n.label.starts_with("SCROLLING - "))
        );
        assert_eq!(browser.selected, Some(0));
        assert!(browser.view.gallery_smooth.unwrap().position() > 0.);
    }
    #[test]
    fn scrollbars_and_splitters_keep_selection_and_bounds() {
        let fixture = Fixture::new();
        for i in 0..40 {
            fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.view.info = true;
        let mut held = None;
        let scene = browser.scene(1);
        for id in [TREE_SCROLL, GALLERY_SCROLL, TREE_SPLIT, INFO_SPLIT] {
            assert!(scene.nodes.iter().any(|n| n.id == id && n.actionable));
        }
        browser.pointer_event(
            pointer_frame(1, TREE_SPLIT, Kind::Down, 0, 1, 5.),
            &scene,
            &mut held,
        );
        let scene = browser.scene(2);
        browser.pointer_event(
            pointer_frame(2, TREE_SPLIT, Kind::Move, -1, 1, 1000.),
            &scene,
            &mut held,
        );
        assert_eq!(browser.view.tree_edge, TREE_MAX);
        let scene = browser.scene(3);
        browser.pointer_event(
            pointer_frame(3, TREE_SPLIT, Kind::Up, 0, 0, -1000.),
            &scene,
            &mut held,
        );
        assert_eq!(browser.view.tree_edge, TREE_MIN);
        assert!(held.is_none());
        let scene = browser.scene(4);
        browser.pointer_event(
            pointer_frame(4, GALLERY_SCROLL, Kind::Down, 0, 1, 10000.),
            &scene,
            &mut held,
        );
        assert_eq!(browser.gallery_start(), 40 - browser.page_len());
        assert_eq!(browser.selected, Some(0));
        let scene = browser.scene(5);
        browser.pointer_event(
            pointer_frame(5, GALLERY_SCROLL, Kind::Cancel, -1, 0, 0.),
            &scene,
            &mut held,
        );
        assert!(held.is_none());
        browser.activate(100);
        assert_eq!(browser.selected, Some(40 - browser.page_len()));
        assert_eq!(browser.gallery_start(), 40 - browser.page_len());
        for tree in [TREE_MIN, TREE_MAX] {
            for info in [INFO_MIN, INFO_MAX] {
                browser.view.tree_edge = tree;
                browser.view.info_width = info;
                for mode in MODES {
                    browser.set_mode(mode);
                    for size in 0..=2 {
                        browser.view.size = size;
                        browser.repage();
                        browser.view.spacing = 4;
                        browser.tilted = true;
                        browser.scene(6).validate().unwrap();
                    }
                }
            }
        }
    }

    fn pointer_frame(
        revision: u64,
        id: u32,
        kind: Kind,
        button: i8,
        buttons: u16,
        x: f32,
    ) -> PointerFrame {
        use wyndlet_surface::{
            spatial_pointer::{Event, Sample, Target},
            spatial_pointer_wire::HitGeometry,
        };
        PointerFrame {
            revision,
            event: Event {
                kind,
                target: Target(id),
                related_target: None,
                sample: Sample {
                    pointer_id: 1,
                    pointer_type: PointerType::Mouse,
                    is_primary: true,
                    client: [x, 0.],
                    canvas: [x, 0.],
                    button,
                    buttons,
                    pressure: if buttons == 0 { 0. } else { 0.5 },
                    width: 1.,
                    height: 1.,
                    tilt_x: 0,
                    tilt_y: 0,
                    twist: 0,
                    modifiers: 0,
                    timestamp_ms: revision as f64,
                },
            },
            geometry: Some(HitGeometry {
                offset: [x, 24.],
                position: [x, 0., 0.],
                normal: [0., 0., 1.],
            }),
        }
    }
    #[test]
    fn mixed_scrollbar_and_splitter_wire_stream_preserves_selection() {
        let fixture = Fixture::new();
        for i in 0..40 {
            fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        let mut input = Vec::new();
        let tree_frame = |revision, kind, button, buttons, y| {
            let mut frame = pointer_frame(revision, TREE_SCROLL, kind, button, buttons, 7.);
            frame.geometry.as_mut().unwrap().offset[1] = y;
            Request::Pointer(frame)
        };
        let requests = [
            Request::Activation(Command::INITIAL),
            Request::Activation(Command {
                revision: 1,
                node: 14,
            }),
            Request::Activation(Command {
                revision: 2,
                node: 16,
            }),
            tree_frame(3, Kind::Down, 0, 1, 20.),
            tree_frame(4, Kind::Move, -1, 1, 10000.),
            tree_frame(5, Kind::Up, 0, 0, 10000.),
            Request::Pointer(pointer_frame(6, INFO_SPLIT, Kind::Down, 0, 1, 5.)),
            Request::Pointer(pointer_frame(7, INFO_SPLIT, Kind::Move, -1, 1, 10000.)),
            Request::Pointer(pointer_frame(8, INFO_SPLIT, Kind::Up, 0, 0, -10000.)),
        ];
        for request in requests {
            pointer::write_request(&mut input, request).unwrap();
        }
        let mut output = Vec::new();
        serve_connection(&mut browser, input.as_slice(), &mut output).unwrap();
        let mut r = output.as_slice();
        for revision in 1..=9 {
            let scene = wire::read_scene(&mut r).unwrap();
            assert_eq!(scene.revision, revision);
            scene.validate().unwrap();
        }
        assert!(r.is_empty());
        assert_eq!(browser.tree.offset, browser.tree_view().max_offset());
        assert_eq!(browser.view.info_width, INFO_MAX);
        assert_eq!(browser.selected, Some(0));
        assert_eq!(browser.gallery_start(), 0);
    }
    #[test]
    fn unchanged_scrollbar_press_keeps_partial_legacy_page() {
        let fixture = Fixture::new();
        for i in 0..13 {
            fs::create_dir(fixture.0.join(format!("folder-{i:02}"))).unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.select(12);
        assert_eq!(browser.gallery_start(), 12);
        browser.set_gallery_offset(browser.gallery_view().max_offset());
        assert_eq!(browser.gallery_start(), 12);
        assert_eq!(browser.selected, Some(12));
        assert!(browser.view.gallery_offset.is_none());
        browser.set_gallery_offset(3);
        assert_eq!(browser.gallery_start(), 3);
        assert_eq!(browser.selected, Some(12));
    }

    #[test]
    fn mixed_activation_and_captured_slider_stream_preserves_selection() {
        let fixture = Fixture::new();
        for i in 0..15 {
            fs::write(fixture.0.join(format!("file-{i:02}.txt")), b"x").unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.select(11);
        let selected = browser.selected_path();
        let mut input = Vec::new();
        let sequence = [
            Request::Activation(Command::INITIAL),
            Request::Activation(Command {
                revision: 1,
                node: 14,
            }),
            // A move without a press cannot change the slider.
            Request::Pointer(pointer_frame(2, SIZE_SLIDER, Kind::Move, -1, 1, 1000.)),
            Request::Pointer(pointer_frame(3, SIZE_SLIDER, Kind::Down, 0, 1, -100.)),
            Request::Pointer(pointer_frame(4, SIZE_SLIDER, Kind::Move, -1, 1, 1000.)),
            // Release outside the other end; no second click is required.
            Request::Pointer(pointer_frame(5, SIZE_SLIDER, Kind::Up, 0, 0, -100.)),
            Request::Pointer(pointer_frame(6, GAP_SLIDER, Kind::Down, 0, 1, 1000.)),
            Request::Pointer(pointer_frame(7, GAP_SLIDER, Kind::Cancel, -1, 0, -100.)),
            Request::Pointer(pointer_frame(8, GAP_SLIDER, Kind::Move, -1, 1, -100.)),
        ];
        for request in sequence {
            pointer::write_request(&mut input, request).unwrap();
        }
        let mut output = Vec::new();
        serve_connection(&mut browser, input.as_slice(), &mut output).unwrap();
        let mut r = output.as_slice();
        let sizes = [
            None,
            Some("SIZE 2/3"),
            Some("SIZE 2/3"),
            Some("SIZE 1/3"),
            Some("SIZE 3/3"),
            Some("SIZE 1/3"),
            Some("SIZE 1/3"),
            Some("SIZE 1/3"),
            Some("SIZE 1/3"),
        ];
        for (i, size) in sizes.into_iter().enumerate() {
            let scene = wire::read_scene(&mut r).unwrap();
            assert_eq!(scene.revision, i as u64 + 1);
            scene.validate().unwrap();
            let found = scene
                .nodes
                .iter()
                .find(|n| n.id == SIZE_SLIDER)
                .map(|n| n.label.as_str());
            assert_eq!(found, size);
        }
        assert!(r.is_empty());
        assert_eq!(browser.selected_path(), selected);
        assert_eq!(browser.view.size, 0);
        assert_eq!(browser.view.spacing, 4);
        assert_eq!(browser.page, 11 / 8);
    }
    #[test]
    fn slider_projection_clamps_and_rounds_to_steps() {
        for max in [2, 4] {
            assert_eq!(slider_value(-100., 118, max), 0);
            assert_eq!(slider_value(1000., 118, max), max);
            for value in 0..=max {
                let x = 118.
                    * (TRACK_START + (TRACK_END - TRACK_START) * f32::from(value) / f32::from(max));
                assert_eq!(slider_value(x, 118, max), value);
                let preview = slider_preview(value, max);
                assert_eq!(
                    preview.rgba.len(),
                    usize::from(preview.width) * usize::from(preview.height) * 4
                );
            }
        }
    }
    #[test]
    fn stale_or_non_slider_pointer_fails_closed() {
        let fixture = Fixture::new();
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        for (revision, id) in [(1, SIZE_SLIDER), (2, 14)] {
            let mut input = Vec::new();
            for request in [
                Request::Activation(Command::INITIAL),
                Request::Activation(Command {
                    revision: 1,
                    node: 14,
                }),
                Request::Pointer(pointer_frame(revision, id, Kind::Down, 0, 1, 100.)),
            ] {
                pointer::write_request(&mut input, request).unwrap();
            }
            assert!(serve_connection(&mut browser, input.as_slice(), Vec::new()).is_err());
            browser.view.options = false;
        }
    }
    #[test]
    fn slideshow_skips_directories_and_non_images_and_stops_at_end() {
        let fixture = Fixture::new();
        fs::create_dir(fixture.0.join("dir.png")).unwrap();
        for name in ["a.png", "b.txt", "c.PNG"] {
            fs::write(fixture.0.join(name), b"fixture").unwrap();
        }
        let mut browser = Browser::new(fixture.0.clone()).unwrap();
        browser.set_mode(Mode::Slide);
        let start = Instant::now();
        browser.toggle_slideshow(start);
        assert!(browser.selected_path().unwrap().ends_with("a.png"));
        let scene = browser.scene(1);
        scene.validate().unwrap();
        assert!(
            scene
                .nodes
                .iter()
                .any(|n| n.id == wire::POLL_NODE && !n.actionable)
        );
        browser.tick_slideshow(start + Duration::from_secs(1));
        assert!(browser.selected_path().unwrap().ends_with("a.png"));
        browser.tick_slideshow(start + SLIDE_INTERVAL);
        assert!(browser.selected_path().unwrap().ends_with("c.PNG"));
        browser.tick_slideshow(start + SLIDE_INTERVAL * 2);
        assert!(browser.slideshow.is_none());
        assert!(
            !browser
                .scene(2)
                .nodes
                .iter()
                .any(|n| n.id == wire::POLL_NODE && n.label.starts_with("PLAYING - "))
        );
    }
    #[test]
    fn date_labels_are_utc() {
        assert_eq!(modified_date(Some(UNIX_EPOCH)), "1970-01-01");
        assert_eq!(
            modified_date(Some(UNIX_EPOCH - Duration::from_millis(1))),
            "1969-12-31"
        );
        assert_eq!(
            modified_date(Some(UNIX_EPOCH + Duration::from_secs(951782400))),
            "2000-02-29"
        );
    }
}
