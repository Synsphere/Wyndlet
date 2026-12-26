//! Versioned local layout storage. File I/O runs off the render thread after
//! startup, with at most one queued snapshot and an idle debounce.
use crate::camera_view::{CameraMode, View};
use crate::{Interaction, Model};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, SyncSender, TrySendError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use wyndlet_core::{
    APP_COUNT, AppId, Desktop, Mode, Pose, WindowState, groups::WindowSet,
    snapshot::DesktopSnapshot, spatial::DockSlot,
};

const PROFILE: &str = "wyndlet.layout/4";
const MULTI_PROFILE: &str = "wyndlet.layout/3";
const NATIVE_PROFILE: &str = "wyndlet.layout/2";
const LEGACY_PROFILE: &str = "wyndlet.layout/1";
const LIMIT: u64 = 64 * 1024;
const DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum LayoutChoice {
    #[default]
    Default,
    Disabled,
    Explicit(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    desktop: DesktopSnapshot,
    camera_mode: CameraMode,
    orbits: [[f32; 2]; 2],
    radius: f32,
}

impl Snapshot {
    fn capture(desktop: &Desktop, view: &View) -> Self {
        // Runtime child-owned surfaces cannot survive a process connection.
        let mut durable = desktop.clone();
        durable.close_all_auxiliary();
        Self {
            desktop: durable.snapshot(),
            camera_mode: view.target(),
            orbits: view.saved_orbits(),
            radius: view.radius(),
        }
    }

    fn restore(self) -> Result<(Desktop, View), String> {
        let desktop = Desktop::from_snapshot(self.desktop).map_err(str::to_owned)?;
        let view =
            View::restored(self.camera_mode, self.orbits, self.radius).map_err(str::to_owned)?;
        Ok((desktop, view))
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    profile: String,
    windows: Vec<SavedWindow>,
    back_to_front: Vec<String>,
    focused: Option<String>,
    groups: Vec<Vec<String>>,
    camera: SavedCamera,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedWindow {
    id: String,
    mode: String,
    pose: [f32; 6],
    dock: Option<SavedDock>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedDock {
    slot: String,
    floating_pose: [f32; 6],
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedCamera {
    mode: String,
    perspective_orbit: [f32; 2],
    orthographic_orbit: [f32; 2],
    radius: f32,
}

fn id_name(id: AppId) -> String {
    match id {
        AppId::Terminal => "terminal",
        AppId::Files => "files",
        AppId::Monitor => "monitor",
        AppId::Notes => "notes",
        AppId::Xeyes => "xeyes",
        AppId::Minesweeper => "minesweeper",
        AppId::Auxiliary1 => "surface-1",
        AppId::Auxiliary2 => "surface-2",
        AppId::Auxiliary3 => "surface-3",
        AppId::Auxiliary4 => "surface-4",
    }
    .to_owned()
}

fn parse_id(name: &str) -> Result<AppId, String> {
    if name == "minesweeper-help" {
        return Ok(AppId::Auxiliary1);
    }
    AppId::ALL
        .into_iter()
        .find(|&id| id_name(id) == name)
        .ok_or_else(|| format!("unknown window id: {name}"))
}

fn pose_array(pose: Pose) -> [f32; 6] {
    [
        pose.x,
        pose.y,
        pose.yaw,
        pose.pitch,
        pose.width_scale,
        pose.height_scale,
    ]
}

fn parse_pose([x, y, yaw, pitch, width_scale, height_scale]: [f32; 6]) -> Pose {
    Pose {
        x,
        y,
        yaw,
        pitch,
        width_scale,
        height_scale,
    }
}

fn parse_mode(name: &str) -> Result<Mode, String> {
    match name {
        "Normal" => Ok(Mode::Normal),
        "Minimised" => Ok(Mode::Minimised),
        "Maximised" => Ok(Mode::Maximised),
        "Closed" => Ok(Mode::Closed),
        _ => Err("unknown window mode".into()),
    }
}

fn parse_slot(name: &str) -> Result<DockSlot, String> {
    match name {
        "Left" => Ok(DockSlot::Left),
        "Right" => Ok(DockSlot::Right),
        "Top" => Ok(DockSlot::Top),
        "Bottom" => Ok(DockSlot::Bottom),
        _ => Err("unknown dock slot".into()),
    }
}

impl Wire {
    fn from_snapshot(snapshot: &Snapshot) -> Self {
        let desktop = &snapshot.desktop;
        let groups = AppId::ALL
            .into_iter()
            .filter_map(|id| {
                let group = desktop.groups[id.index()];
                (group.iter().next() == Some(id)).then(|| group.iter().map(id_name).collect())
            })
            .collect();
        Self {
            profile: PROFILE.into(),
            windows: AppId::ALL
                .into_iter()
                .map(|id| {
                    let state = desktop.windows[id.index()];
                    SavedWindow {
                        id: id_name(id),
                        mode: format!("{:?}", state.mode),
                        pose: pose_array(state.pose),
                        dock: desktop.docking[id.index()].map(|(slot, pose)| SavedDock {
                            slot: format!("{slot:?}"),
                            floating_pose: pose_array(pose),
                        }),
                    }
                })
                .collect(),
            back_to_front: desktop.order.into_iter().map(id_name).collect(),
            focused: desktop.focused.map(id_name),
            groups,
            camera: SavedCamera {
                mode: format!("{:?}", snapshot.camera_mode),
                perspective_orbit: snapshot.orbits[0],
                orthographic_orbit: snapshot.orbits[1],
                radius: snapshot.radius,
            },
        }
    }

    fn decode(self) -> Result<Snapshot, String> {
        let legacy = self.profile == LEGACY_PROFILE;
        let previous = self.profile == NATIVE_PROFILE;
        let multi = self.profile == MULTI_PROFILE;
        if !legacy && !previous && !multi && self.profile != PROFILE {
            return Err(format!("unsupported layout profile: {}", self.profile));
        }
        let count = if legacy {
            AppId::STATIC.len()
        } else if previous {
            6
        } else if multi {
            7
        } else {
            APP_COUNT
        };
        if self.windows.len() != count || self.back_to_front.len() != count {
            return Err("layout window count does not match profile".into());
        }
        let parse = |name: &str| -> Result<AppId, String> {
            let id = parse_id(name)?;
            if id.index() >= count {
                return Err("window is not part of layout profile".into());
            }
            Ok(id)
        };
        let mut desktop = Desktop::default().snapshot();
        let mut seen = WindowSet::default();
        for window in self.windows {
            let id = parse(&window.id)?;
            if seen.contains(id) {
                return Err("duplicate window id".into());
            }
            seen.insert(id);
            desktop.windows[id.index()] = WindowState {
                mode: parse_mode(&window.mode)?,
                pose: parse_pose(window.pose),
            };
            desktop.docking[id.index()] = match window.dock {
                Some(dock) => Some((parse_slot(&dock.slot)?, parse_pose(dock.floating_pose))),
                None => None,
            };
        }
        // Preserve old order, prepending exactly the IDs not present in that profile.
        let missing: Vec<_> = desktop
            .order
            .into_iter()
            .filter(|id| id.index() >= count)
            .collect();
        desktop.order[..APP_COUNT - count].copy_from_slice(&missing);
        for (index, name) in self.back_to_front.iter().enumerate() {
            desktop.order[index + APP_COUNT - count] = parse(name)?;
        }
        desktop.focused = self.focused.as_deref().map(parse).transpose()?;
        if self.groups.len() > count / 2 {
            return Err("too many window groups".into());
        }
        let mut grouped = WindowSet::default();
        for names in self.groups {
            if !(2..=count).contains(&names.len()) {
                return Err("invalid group size".into());
            }
            let mut members = WindowSet::default();
            for name in names {
                let id = parse(&name)?;
                if grouped.contains(id) {
                    return Err("duplicate or overlapping group membership".into());
                }
                grouped.insert(id);
                members.insert(id);
            }
            for id in members.iter() {
                desktop.groups[id.index()] = members;
            }
        }
        let camera_mode = match self.camera.mode.as_str() {
            "Perspective" => CameraMode::Perspective,
            "Orthographic" => CameraMode::Orthographic,
            _ => return Err("unknown camera mode".into()),
        };
        let snapshot = Snapshot {
            desktop,
            camera_mode,
            orbits: [
                self.camera.perspective_orbit,
                self.camera.orthographic_orbit,
            ],
            radius: self.camera.radius,
        };
        // A saved file cannot create any child-owned transient surface.
        for id in AppId::AUXILIARY {
            let aux = id.index();
            if snapshot.desktop.windows[aux].mode != Mode::Closed
                || snapshot.desktop.docking[aux].is_some()
                || !snapshot.desktop.groups[aux].is_empty()
            {
                return Err("saved layout contains a live transient surface".into());
            }
        }
        // Validate before canonicalising the unused shells, including old layout/3.
        let (desktop, view) = snapshot.restore()?;
        Ok(Snapshot::capture(&desktop, &view))
    }
}

fn read_snapshot(path: &Path) -> Result<Option<Snapshot>, String> {
    // Reject links, devices and named pipes before opening a user-selected path.
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => return Err("layout is not a regular file".into()),
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    }
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("layout is not a regular file".into());
    }
    let mut data = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > LIMIT {
        return Err("layout exceeds 64 KiB".into());
    }
    let wire: Wire = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    wire.decode().map(Some)
}

pub(crate) fn default_path() -> Option<PathBuf> {
    let absolute_env = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    #[cfg(target_os = "windows")]
    let root = absolute_env("LOCALAPPDATA").map(|p| p.join("Wyndlet"));
    #[cfg(not(target_os = "windows"))]
    let root = absolute_env("XDG_STATE_HOME")
        .or_else(|| absolute_env("HOME").map(|p| p.join(".local/state")))
        .map(|p| p.join("wyndlet"));
    root.map(|p| p.join("layout.json"))
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// A separate lock file prevents two participating instances from writing the
/// same layout. The OS releases the lock if a process dies; never delete it.
fn lock_path(path: &Path) -> Result<File, String> {
    let parent = path.parent().ok_or("layout requires a parent directory")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let lock_file = sibling(path, ".lock");
    match fs::symlink_metadata(&lock_file) {
        Ok(metadata) if !metadata.is_file() => {
            return Err("layout lock is not a regular file".into());
        }
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_file)
        .map_err(|e| e.to_string())?;
    lock.try_lock()
        .map_err(|e| format!("layout already in use or lock unavailable: {e:?}"))?;
    Ok(lock)
}

fn atomic_save(path: &Path, snapshot: &Snapshot) -> Result<(), String> {
    // Do not replace a good file if a future model change breaks an invariant.
    snapshot.clone().restore()?;
    let mut data =
        serde_json::to_vec_pretty(&Wire::from_snapshot(snapshot)).map_err(|e| e.to_string())?;
    data.push(b'\n');
    if data.len() as u64 > LIMIT {
        return Err("encoded layout exceeds limit".into());
    }
    // Same-directory replacement preserves the previous file if writing or
    // syncing fails. create_new avoids overwriting unrelated/stale scratch.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = sibling(path, &format!(".tmp-{}-{stamp}", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| e.to_string())?;
    let result = file.write_all(&data).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(|e| e.to_string())
}

struct Writer {
    tx: SyncSender<Snapshot>,
    join: JoinHandle<()>,
}

#[derive(Resource)]
pub(crate) struct LayoutStore {
    writer: Option<Writer>,
    latest: Snapshot,
    submitted: Option<Snapshot>,
    changed: Instant,
}

impl LayoutStore {
    #[cfg(test)]
    pub(crate) fn open(choice: LayoutChoice) -> (Desktop, View, Self) {
        Self::open_with_default(choice, Desktop::default())
    }

    pub(crate) fn open_with_default(
        choice: LayoutChoice,
        desktop: Desktop,
    ) -> (Desktop, View, Self) {
        let view = View::default();
        let mut store = Self {
            writer: None,
            latest: Snapshot::capture(&desktop, &view),
            submitted: None,
            changed: Instant::now(),
        };
        let path = match choice {
            LayoutChoice::Disabled => return (desktop, view, store),
            LayoutChoice::Default => default_path(),
            LayoutChoice::Explicit(path) => Some(path),
        };
        let Some(path) = path else {
            eprintln!("Wyndlet: no writable user layout location configured; session only");
            return (desktop, view, store);
        };
        let path = if path.is_absolute() {
            path
        } else {
            match std::env::current_dir() {
                Ok(cwd) => cwd.join(path),
                Err(error) => {
                    eprintln!("Wyndlet layout path: {error}; session only");
                    return (desktop, view, store);
                }
            }
        };
        let lock = match lock_path(&path) {
            Ok(lock) => lock,
            Err(error) => {
                eprintln!("Wyndlet layout {}: {error}; session only", path.display());
                return (desktop, view, store);
            }
        };
        let (desktop, view) = match read_snapshot(&path) {
            Ok(Some(snapshot)) => match snapshot.clone().restore() {
                Ok(restored) => {
                    store.latest = snapshot.clone();
                    store.submitted = Some(snapshot);
                    restored
                }
                Err(error) => {
                    eprintln!(
                        "Wyndlet layout {}: {error}; original retained, saving disabled",
                        path.display()
                    );
                    return (desktop, view, store);
                }
            },
            Ok(None) => (desktop, view),
            Err(error) => {
                eprintln!(
                    "Wyndlet layout {}: {error}; original retained, saving disabled",
                    path.display()
                );
                return (desktop, view, store);
            }
        };
        let (tx, rx) = mpsc::sync_channel::<Snapshot>(1);
        let join = thread::Builder::new()
            .name("wyndlet-layout".into())
            .spawn(move || {
                let _lock = lock;
                for snapshot in rx {
                    if let Err(error) = atomic_save(&path, &snapshot) {
                        eprintln!(
                            "Wyndlet layout {}: {error}; automatic saving stopped",
                            path.display()
                        );
                        break;
                    }
                }
            });
        match join {
            Ok(join) => store.writer = Some(Writer { tx, join }),
            Err(error) => eprintln!("Wyndlet layout writer unavailable: {error}"),
        }
        (desktop, view, store)
    }

    fn observe(&mut self, snapshot: Snapshot, busy: bool) {
        if self.writer.is_none() {
            return;
        }
        if snapshot != self.latest {
            self.latest = snapshot;
            self.changed = Instant::now();
        }
        if busy
            || self.changed.elapsed() < DEBOUNCE
            || self.submitted.as_ref() == Some(&self.latest)
        {
            return;
        }
        if let Some(writer) = &self.writer {
            match writer.tx.try_send(self.latest.clone()) {
                Ok(()) => self.submitted = Some(self.latest.clone()),
                Err(TrySendError::Full(_)) => {} // next idle frame submits newest snapshot
                Err(TrySendError::Disconnected(_)) => self.submitted = Some(self.latest.clone()),
            }
        }
    }
}

impl Drop for LayoutStore {
    fn drop(&mut self) {
        if let Some(Writer { tx, join }) = self.writer.take() {
            // Only shutdown may wait for disk I/O. A hard kill leaves the last
            // complete save; no partially written layout replaces it.
            if self.submitted.as_ref() != Some(&self.latest) {
                let _ = tx.send(self.latest.clone());
            }
            drop(tx);
            let _ = join.join();
        }
    }
}

pub(crate) fn observe(
    mut store: ResMut<LayoutStore>,
    model: Res<Model>,
    view: Res<View>,
    interaction: Res<Interaction>,
    presentation: Res<crate::presentation::Presentation>,
) {
    if store.writer.is_none() {
        return;
    }
    let busy = interaction.grab.is_some()
        || interaction.press.held().is_some()
        || interaction.surface_press.is_some()
        || view.transitioning()
        || AppId::ALL
            .into_iter()
            .any(|id| presentation.window(id).animating());
    store.observe(Snapshot::capture(&model.0, &view), busy);
}

#[cfg(test)]
mod tests {
    use super::*;
    use wyndlet_core::Action;

    fn sandbox() -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("wyndlet-layout-{}-{stamp}", std::process::id()));
        fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn disk_round_trip_and_replacement() {
        let root = sandbox();
        let path = root.join("layout.json");
        let mut model = Desktop::default();
        let view =
            View::restored(CameraMode::Orthographic, [[0.2, 0.1], [-0.2, 0.0]], 14.0).unwrap();
        let first = Snapshot::capture(&model, &view);
        atomic_save(&path, &first).unwrap();
        assert_eq!(read_snapshot(&path).unwrap(), Some(first));
        model.dispatch(AppId::Notes, Action::Minimise);
        let second = Snapshot::capture(&model, &view);
        atomic_save(&path, &second).unwrap();
        assert_eq!(read_snapshot(&path).unwrap(), Some(second));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_layout_keeps_four_windows_and_appends_closed_native_slots() {
        let old = Desktop::default();
        let snapshot = Snapshot::capture(&old, &View::default());
        let mut wire = Wire::from_snapshot(&snapshot);
        wire.profile = LEGACY_PROFILE.into();
        wire.windows
            .retain(|w| !parse_id(&w.id).unwrap().is_native());
        wire.back_to_front
            .retain(|id| !parse_id(id).unwrap().is_native());
        let migrated = wire.decode().unwrap();
        assert_eq!(migrated, snapshot);
        let mut invalid = Wire::from_snapshot(&snapshot);
        invalid.profile = LEGACY_PROFILE.into();
        assert!(invalid.decode().is_err());
    }

    #[test]
    fn previous_layouts_migrate_and_live_auxiliaries_are_not_persisted() {
        let mut desktop = Desktop::native_demo();
        let before = Snapshot::capture(&desktop, &View::default());
        let mut wire = Wire::from_snapshot(&before);
        wire.profile = NATIVE_PROFILE.into();
        wire.windows
            .retain(|w| !parse_id(&w.id).unwrap().is_auxiliary());
        wire.back_to_front
            .retain(|id| !parse_id(id).unwrap().is_auxiliary());
        assert_eq!(wire.decode().unwrap(), before);
        let mut old = Wire::from_snapshot(&before);
        old.profile = MULTI_PROFILE.into();
        old.windows.retain(|w| parse_id(&w.id).unwrap().index() < 7);
        old.back_to_front
            .retain(|id| parse_id(id).unwrap().index() < 7);
        for w in &mut old.windows {
            if w.id == "surface-1" {
                w.id = "minesweeper-help".into();
            }
        }
        for id in &mut old.back_to_front {
            if id == "surface-1" {
                *id = "minesweeper-help".into();
            }
        }
        assert_eq!(old.decode().unwrap(), before);
        assert!(desktop.open_auxiliary(AppId::Auxiliary1));
        assert!(desktop.open_auxiliary(AppId::Auxiliary3));
        assert_eq!(Snapshot::capture(&desktop, &View::default()), before);
    }

    #[test]
    fn rejects_unknown_schema_duplicate_ids_and_invalid_camera() {
        let snapshot = Snapshot::capture(&Desktop::default(), &View::default());
        let mut wire = Wire::from_snapshot(&snapshot);
        wire.profile = "wyndlet.layout/999".into();
        assert!(wire.decode().is_err());
        let mut wire = Wire::from_snapshot(&snapshot);
        wire.windows[0].id = wire.windows[1].id.clone();
        assert!(wire.decode().is_err());
        let mut wire = Wire::from_snapshot(&snapshot);
        wire.camera.radius = 100.0;
        assert!(wire.decode().is_err());
        let mut wire = Wire::from_snapshot(&snapshot);
        wire.groups = vec![
            vec!["terminal".into(), "files".into()],
            vec!["files".into(), "notes".into()],
        ];
        assert!(wire.decode().is_err());
    }

    #[test]
    fn invalid_file_is_not_overwritten_and_oversized_file_rejected() {
        let root = sandbox();
        let path = root.join("layout.json");
        fs::write(&path, b"not a layout").unwrap();
        let (_, _, store) = LayoutStore::open(LayoutChoice::Explicit(path.clone()));
        assert!(store.writer.is_none());
        drop(store);
        assert_eq!(fs::read(&path).unwrap(), b"not a layout");
        fs::write(&path, vec![b' '; LIMIT as usize + 1]).unwrap();
        assert!(read_snapshot(&path).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn writer_excludes_second_instance_and_flushes_latest_on_drop() {
        let root = sandbox();
        let path = root.join("layout.json");
        let (mut model, view, mut store) = LayoutStore::open(LayoutChoice::Explicit(path.clone()));
        assert!(store.writer.is_some());
        let (_, _, other) = LayoutStore::open(LayoutChoice::Explicit(path.clone()));
        assert!(other.writer.is_none());
        drop(other);
        model.dispatch(AppId::Notes, Action::Close);
        let expected = Snapshot::capture(&model, &view);
        store.observe(expected.clone(), true);
        assert!(!path.exists());
        drop(store);
        assert_eq!(read_snapshot(&path).unwrap(), Some(expected));
        let (model, _, store) = LayoutStore::open(LayoutChoice::Explicit(path.clone()));
        assert_eq!(model.window(AppId::Notes).mode, Mode::Closed);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }
}
