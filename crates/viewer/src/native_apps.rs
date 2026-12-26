//! Process-backed surfaces. Only the fixed, reviewed sibling executables can
//! be launched. Child IO and decoding never execute on the renderer thread.
use crate::{DesktopCamera, Interaction, Model, PieceKind, WindowPiece, keyboard_desk::KeyboardDesk};
use crate::{camera_view::View, presentation::Presentation};
use bevy::{asset::RenderAssetUsages, prelude::*, render::render_resource::{Extent3d, TextureDimension, TextureFormat}, window::PrimaryWindow};
use std::{
    collections::VecDeque,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}, mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError}},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use wyndlet_core::{AppId, Mode, surface_pixel};
use wyndlet_surface::{Frame, HEIGHT, Input, Resolution, Update, WIDTH, read_frame, write_input};

const TIMEOUT: Duration = Duration::from_secs(5);
const POINTER_INTERVAL: Duration = Duration::from_millis(33);
const MAX_CLICKS: usize = 32;

#[derive(Component)]
pub(crate) struct NativeTexture(pub AppId, pub Handle<Image>);

pub(crate) fn placeholder(failed: bool) -> Image {
    let colour = if failed { [99, 31, 42, 255] } else { [19, 34, 50, 255] };
    Image::new_fill(Extent3d { width: WIDTH, height: HEIGHT, depth_or_array_layers: 1 },
        TextureDimension::D2, &colour, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::default())
}

#[derive(Clone, Copy)]
pub(crate) struct SurfacePress {
    pub app: AppId,
    pub button: MouseButton,
    pub cursor: Vec2,
    pub pixel: (i32, i32),
}

/// Intersect the actual unit content plane, not the larger bezel collider.
/// Eyes may look outside their own plane; clicks require an in-bounds front hit.
pub(crate) fn coords(camera: (&Camera, &GlobalTransform), transform: &GlobalTransform, cursor: Vec2, inside: bool) -> Option<(i32, i32)> {
    let ray = camera.0.viewport_to_world(camera.1, cursor).ok()?;
    let inverse = transform.affine().inverse();
    let o = inverse.transform_point3(ray.origin);
    let d = inverse.transform_vector3(*ray.direction);
    if !o.is_finite() || !d.is_finite() || d.z >= -1e-7 { return None; }
    let t = -o.z / d.z;
    if t < 0.0 || !t.is_finite() { return None; }
    let p = o + d * t;
    if !p.is_finite() { return None; }
    if inside {
        return surface_pixel(p.x, p.y, WIDTH, HEIGHT).map(|(x, y)| (x as i32, y as i32));
    }
    let x = ((p.x + 0.5) * WIDTH as f32).clamp(-1920.0, 1920.0);
    let y = ((0.5 - p.y) * HEIGHT as f32).clamp(-1120.0, 1120.0);
    Some((x as i32, y as i32))
}

fn executable(app: AppId) -> Result<PathBuf, String> {
    let name = match app {
        AppId::Xeyes => "wyndlet-xeyes",
        AppId::Minesweeper => "wyndlet-minesweeper",
        _ => return Err("not a native application".into()),
    };
    let mut path = std::env::current_exe().map_err(|e| e.to_string())?;
    path.set_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    Ok(path)
}

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

enum Reply {
    Started(u32),
    Frame(Frame),
    Failed(String),
}

struct Worker {
    tx: SyncSender<Input>,
    rx: Mutex<Receiver<Reply>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn spawn(app: AppId) -> Result<Self, String> {
        let path = executable(app)?;
        let (tx, commands) = mpsc::sync_channel(1);
        let (replies, rx) = mpsc::sync_channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let thread = thread::Builder::new().name(format!("wyndlet-app-{app:?}")).spawn(move || {
            if let Err(error) = run_child(path, &signal, commands, &replies) {
                if !signal.load(Ordering::Acquire) {
                    // Never block the supervisor on a closing renderer.
                    let _ = replies.try_send(Reply::Failed(error));
                }
            }
        }).map_err(|e| e.to_string())?;
        Ok(Self { tx, rx: Mutex::new(rx), stop, thread: Some(thread) })
    }

    fn stopping(&self) { self.stop.store(true, Ordering::Release); }
    fn finished(&self) -> bool { self.thread.as_ref().is_none_or(|t| t.is_finished()) }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stopping();
        if let Some(thread) = self.thread.take() { let _ = thread.join(); }
    }
}

fn run_child(path: PathBuf, stop: &AtomicBool, commands: Receiver<Input>, replies: &SyncSender<Reply>) -> Result<(), String> {
    let mut command = Command::new(&path);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let child = command.spawn().map_err(|e| format!("{}: {e}; build the workspace first", path.display()))?;
    let mut child = ChildGuard(child);
    let mut stdin = child.0.stdin.take().ok_or("child input unavailable")?;
    let mut stdout = child.0.stdout.take().ok_or("child output unavailable")?;
    let pid = child.0.id();
    let (frame_tx, frame_rx) = mpsc::sync_channel(1);
    let reader = thread::Builder::new().name(format!("wyndlet-pixels-{pid}")).spawn(move || {
        loop {
            let frame = read_frame(&mut stdout);
            let done = frame.is_err();
            if frame_tx.send(frame).is_err() || done { break; }
        }
    }).map_err(|e| e.to_string())?;
    let result: Result<(), String> = (|| {
        replies.try_send(Reply::Started(pid)).map_err(|_| "viewer disconnected")?;
        let mut seq = 1_u32;
        let mut input = Input::Configure(Resolution::Standard);
        let mut resolution = None;
        loop {
            if stop.load(Ordering::Acquire) { return Ok(()); }
            write_input(&mut stdin, seq, input).map_err(|e| e.to_string())?;
            let deadline = Instant::now() + TIMEOUT;
            let frame = loop {
                if stop.load(Ordering::Acquire) { return Ok(()); }
                if Instant::now() >= deadline { return Err("application frame timed out".into()); }
                match frame_rx.recv_timeout(Duration::from_millis(20)) {
                    Ok(frame) => break frame.map_err(|e| e.to_string())?,
                    Err(mpsc::RecvTimeoutError::Timeout) => {},
                    Err(_) => return Err("application output disconnected".into()),
                }
            };
            frame.validate_reply(seq, input, resolution).map_err(|e| e.to_string())?;
            resolution = Some(frame.size);
            let mut reply = Reply::Frame(frame);
            loop {
                if stop.load(Ordering::Acquire) { return Ok(()); }
                if Instant::now() >= deadline { return Err("viewer did not drain frame queue".into()); }
                match replies.try_send(reply) {
                    Ok(()) => break,
                    Err(TrySendError::Full(pending)) => { reply = pending; thread::sleep(Duration::from_millis(10)); }
                    Err(TrySendError::Disconnected(_)) => return Ok(()),
                }
            }
            seq = seq.checked_add(1).ok_or("application sequence exhausted")?;
            input = loop {
                if stop.load(Ordering::Acquire) { return Ok(()); }
                match commands.recv_timeout(Duration::from_millis(20)) {
                    Ok(input) => break input,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if let Some(status) = child.0.try_wait().map_err(|e| e.to_string())? {
                            return Err(format!("application exited: {status}"));
                        }
                    },
                    Err(_) => return Ok(()),
                }
            };
        }
    })();
    // Release the reader even if the child never completes its current frame.
    drop(stdin);
    drop(child);
    drop(frame_rx);
    let _ = reader.join();
    result
}

enum ImageChange { Clear(bool), Frame(Frame) }

#[derive(Default)]
struct Slot {
    worker: Option<Worker>,
    stopped: bool,
    failed: bool,
    pid: Option<u32>,
    seq: u32,
    inflight: bool,
    clicks: VecDeque<Input>,
    pointer: Option<Input>,
    last_pointer: Option<Input>,
    last_sent: Option<Instant>,
    resolution: Resolution,
    desired: Resolution,
    last_payload: usize,
    full_updates: u64,
    damage_updates: u64,
    unchanged_updates: u64,
    total_payload: u64,
}

impl Slot {
    fn stop(&mut self) {
        if let Some(worker) = &self.worker { worker.stopping(); }
        self.stopped = true;
        self.pid = None;
        self.seq = 0;
        self.resolution = Resolution::Standard;
        self.desired = Resolution::Standard;
        self.last_payload = 0;
        self.full_updates = 0;
        self.damage_updates = 0;
        self.unchanged_updates = 0;
        self.total_payload = 0;
        self.clicks.clear();
        self.pointer = None;
        self.last_pointer = None;
    }

    fn fail(&mut self, app: AppId, error: &str) {
        eprintln!("Wyndlet {app:?}: {error}");
        self.stop();
        self.failed = true;
    }

    fn poll(&mut self, app: AppId, mode: Mode, visible: bool, can_configure: bool) -> Option<ImageChange> {
        let mut change = None;
        if mode == Mode::Closed && (!self.stopped || self.failed) {
            self.stop();
            self.failed = false;
            // Retain the last texture during the shell close animation.
            // A fresh launch clears it before showing the new child frame.
        }
        if self.stopped {
            if self.worker.as_ref().is_some_and(Worker::finished) { self.worker = None; }
            if self.worker.is_some() || mode == Mode::Closed || self.failed { return change; }
            self.stopped = false;
            change = Some(ImageChange::Clear(false));
        }
        if self.worker.is_none() && mode != Mode::Closed && !self.failed {
            match Worker::spawn(app) {
                Ok(worker) => { self.worker = Some(worker); self.inflight = true; self.last_sent = None; }
                Err(error) => { self.fail(app, &error); return Some(ImageChange::Clear(true)); }
            }
        }
        let mut failure = None;
        let Some(worker) = &self.worker else { return change; };
        // A bounded drain; normally at most the startup PID and one frame.
        for _ in 0..3 {
            let reply = worker.rx.lock().expect("private frame receiver").try_recv();
            match reply {
                Ok(Reply::Started(pid)) => self.pid = Some(pid),
                Ok(Reply::Frame(frame)) => {
                    self.seq = frame.seq;
                    self.inflight = false;
                    self.resolution = frame.size;
                    self.last_payload = frame.payload_len();
                    self.total_payload = self.total_payload.saturating_add(self.last_payload as u64);
                    match &frame.update {
                        Update::Full(_) => self.full_updates = self.full_updates.saturating_add(1),
                        Update::Damage(..) => self.damage_updates = self.damage_updates.saturating_add(1),
                        Update::Unchanged => self.unchanged_updates = self.unchanged_updates.saturating_add(1),
                    }
                    // A zero-payload acknowledgement advances the sequence but
                    // does not mark a GPU image dirty.
                    if !matches!(&frame.update, Update::Unchanged) {
                        change = Some(ImageChange::Frame(frame));
                    }
                },
                Ok(Reply::Failed(error)) => { failure = Some(error); break; },
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => { failure = Some("application worker disconnected".into()); break; }
            }
        }
        if let Some(error) = failure {
            self.fail(app, &error);
            return Some(ImageChange::Clear(true));
        }
        if !visible { self.clicks.clear(); self.pointer = None; return change; }
        if self.inflight { return change; }
        let input = self.clicks.front().copied().or_else(|| {
            (can_configure && self.desired != self.resolution).then_some(Input::Configure(self.desired))
        }).or_else(|| {
            if self.last_sent.is_none_or(|t| t.elapsed() >= POINTER_INTERVAL) { self.pointer } else { None }
        });
        if let Some(input) = input {
            match worker.tx.try_send(input) {
                Ok(()) => {
                    self.inflight = true;
                    if self.clicks.front() == Some(&input) { self.clicks.pop_front(); }
                    else if !matches!(input, Input::Configure(_)) { self.pointer = None; self.last_pointer = Some(input); self.last_sent = Some(Instant::now()); }
                },
                Err(TrySendError::Full(_)) => {},
                Err(TrySendError::Disconnected(_)) => {
                    self.fail(app, "application command channel disconnected");
                    return Some(ImageChange::Clear(true));
                },
            }
        }
        change
    }
}

#[derive(Resource, Default)]
pub(crate) struct NativeApps([Slot; 2]);

impl NativeApps {
    fn slot(&mut self, app: AppId) -> Option<&mut Slot> {
        match app { AppId::Xeyes => Some(&mut self.0[0]), AppId::Minesweeper => Some(&mut self.0[1]), _ => None }
    }
    pub fn click(&mut self, press: SurfacePress) {
        let Some(slot) = self.slot(press.app) else { return; };
        if slot.pid.is_none() || slot.seq == 0 || slot.stopped || slot.failed || slot.clicks.len() >= MAX_CLICKS { return; }
        let (x, y) = press.pixel;
        let input = match press.button { MouseButton::Left => Input::Left(x, y), MouseButton::Right => Input::Right(x, y), _ => return };
        slot.clicks.push_back(input);
    }
    pub fn reset(&mut self) { for slot in &mut self.0 { slot.stop(); slot.failed = false; } }
    pub fn report(&self) -> [(Option<u32>, u32, bool); 2] {
        self.0.each_ref().map(|slot| (slot.pid, slot.seq, slot.failed))
    }
    pub fn surface_report(&self) -> [SurfaceReport; 2] {
        self.0.each_ref().map(|slot| SurfaceReport {
            width: slot.resolution.width(),
            height: slot.resolution.height(),
            last_payload: slot.last_payload,
            full_updates: slot.full_updates,
            damage_updates: slot.damage_updates,
            unchanged_updates: slot.unchanged_updates,
            total_payload: slot.total_payload,
        })
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SurfaceReport {
    width: u32,
    height: u32,
    last_payload: usize,
    full_updates: u64,
    damage_updates: u64,
    unchanged_updates: u64,
    total_payload: u64,
}

/// Use the longest projected horizontal and vertical edges, in physical
/// pixels. Hysteresis avoids repeated Configure while near a tier boundary.
fn choose_resolution(current: Resolution, extent: Vec2) -> Resolution {
    if !extent.is_finite() || extent.min_element() <= 0.0 {
        return current;
    }
    match current {
        Resolution::Standard if extent.x > 560.0 || extent.y > 330.0 => Resolution::Double,
        Resolution::Double if extent.x < 420.0 && extent.y < 245.0 => Resolution::Standard,
        _ => current,
    }
}

fn projected_extent(camera: (&Camera, &GlobalTransform), transform: &GlobalTransform, dpi: f32) -> Option<Vec2> {
    let project = |x, y| {
        camera.0.world_to_viewport(camera.1, transform.affine().transform_point3(Vec3::new(x, y, 0.0))).ok()
    };
    let a = project(-0.5, 0.5)?;
    let b = project(0.5, 0.5)?;
    let c = project(-0.5, -0.5)?;
    let d = project(0.5, -0.5)?;
    Some(Vec2::new(a.distance(b).max(c.distance(d)), a.distance(c).max(b.distance(d))) * dpi)
}

fn update_texture(image: &mut Image, frame: Frame) -> std::io::Result<()> {
    let size = frame.size;
    match frame.update {
        Update::Full(pixels) => {
            if image.texture_descriptor.size.width != size.width() || image.texture_descriptor.size.height != size.height() {
                *image = Image::new(
                    Extent3d { width: size.width(), height: size.height(), depth_or_array_layers: 1 },
                    TextureDimension::D2, pixels, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::default(),
                );
            } else {
                image.data = Some(pixels);
            }
        }
        Update::Damage(rect, pixels) => {
            if image.texture_descriptor.size.width != size.width() || image.texture_descriptor.size.height != size.height() {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "stale texture baseline"));
            }
            let dest = image.data.as_mut().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "missing texture baseline"))?;
            Frame::apply_damage(size, rect, &pixels, dest)?;
        }
        Update::Unchanged => {}
    }
    Ok(())
}

pub(crate) fn update(
    mut apps: ResMut<NativeApps>, model: Res<Model>, presentation: Res<Presentation>,
    interaction: Res<Interaction>, desk: Res<KeyboardDesk>, view: Res<View>, windows: Query<&Window, With<PrimaryWindow>>,
    camera: Query<(&Camera, &GlobalTransform), With<DesktopCamera>>,
    pieces: Query<(&WindowPiece, &GlobalTransform)>, textures: Query<&NativeTexture>,
    mut images: ResMut<Assets<Image>>,
) {
    let pointer = if desk.blocks_scene() || !windows.single().is_ok_and(|w| w.focused) { None }
        else { interaction.pointer.cursor() };
    for texture in &textures {
        let app = texture.0;
        let visible = model.0.presented(app) && presentation.window(app).interactive();
        let Some(slot) = apps.slot(app) else { continue; };
        // Density changes only when the shell and camera are settled and no
        // input is captured. Logical click coordinates never change.
        let can_configure = visible && !view.transitioning() && interaction.grab.is_none()
            && interaction.surface_press.is_none() && interaction.press.held().is_none();
        if can_configure {
            if let (Ok(window), Ok(cam), Some((_, transform))) = (
                windows.single(), camera.single(), pieces.iter().find(|(piece, _)| piece.app == app && matches!(piece.kind, PieceKind::Content)),
            ) {
                if let Some(extent) = projected_extent(cam, transform, window.scale_factor() as f32) {
                    slot.desired = choose_resolution(slot.resolution, extent);
                }
            }
        }
        if app == AppId::Xeyes && visible {
            let gaze = pointer.and_then(|cursor| {
                let cam = camera.single().ok()?;
                let (_, transform) = pieces.iter().find(|(piece, _)| piece.app == app && matches!(piece.kind, PieceKind::Content))?;
                coords(cam, transform, cursor, false)
            }).map_or(Input::PointerGone, |(x, y)| Input::Pointer(x, y));
            // Coalesce to the latest sample, even if it returns to the last sent point.
            slot.pointer = (slot.last_pointer != Some(gaze)).then_some(gaze);
        }
        // Only mark a texture changed when a new frame or lifecycle update arrives.
        if let Some(change) = slot.poll(app, model.0.window(app).mode, visible, can_configure) {
            if let Some(mut image) = images.get_mut(&texture.1) {
                match change {
                    ImageChange::Clear(failed) => *image = placeholder(failed),
                    ImageChange::Frame(frame) => {
                        if let Err(error) = update_texture(&mut image, frame) {
                            slot.fail(app, &error.to_string());
                            *image = placeholder(true);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn density_hysteresis_and_invalid_projection() {
        assert_eq!(choose_resolution(Resolution::Standard, Vec2::new(800.0, 400.0)), Resolution::Double);
        assert_eq!(choose_resolution(Resolution::Double, Vec2::new(500.0, 290.0)), Resolution::Double);
        assert_eq!(choose_resolution(Resolution::Standard, Vec2::new(500.0, 290.0)), Resolution::Standard);
        assert_eq!(choose_resolution(Resolution::Double, Vec2::new(400.0, 200.0)), Resolution::Standard);
        assert_eq!(choose_resolution(Resolution::Double, Vec2::splat(f32::NAN)), Resolution::Double);
    }
    #[test]
    fn image_baseline_changes_density_and_applies_delta() {
        use wyndlet_surface::DamageRect;
        let size = Resolution::Double;
        let mut image = placeholder(false);
        let patch = || Frame { seq: 2, size, update: Update::Damage(DamageRect { x: 10, y: 4, width: 1, height: 1 }, vec![1, 2, 3, 255]) };
        assert!(update_texture(&mut image, patch()).is_err());
        update_texture(&mut image, Frame { seq: 1, size, update: Update::Full(vec![0; size.byte_len()]) }).unwrap();
        assert_eq!(image.texture_descriptor.size.width, 960);
        update_texture(&mut image, patch()).unwrap();
        let offset = (4 * 960 + 10) * 4;
        let data = image.data.as_ref().unwrap();
        assert_eq!(&data[offset..offset+4], &[1, 2, 3, 255]);
        assert_eq!(data.iter().filter(|&&v| v != 0).count(), 4);
    }
}
