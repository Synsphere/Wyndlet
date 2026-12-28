//! Process-backed surfaces. Only the fixed, reviewed sibling executables can
//! be launched. Child IO and decoding never execute on the renderer thread.
use crate::{
    DesktopCamera, Interaction, Model, PieceKind, WindowPiece,
    app_connection::{Link, Profile},
    keyboard_desk::KeyboardDesk,
};
use crate::{
    camera_view::View,
    presentation::Presentation,
    surface_scene::{self, SurfacePixels},
};
use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    window::PrimaryWindow,
};
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use wyndlet_core::{APP_COUNT, AppId, Desktop, Mode, SizeLimits, groups::WindowSet, surface_pixel};
use wyndlet_surface::metadata::Metadata;
pub(crate) use wyndlet_surface::scene::SurfaceKey;
use wyndlet_surface::scene::{
    BackendKind, ConnectionKey, RasterBaseline, RasterDecision, RasterUpdate,
};
use wyndlet_surface::{
    Frame, HEIGHT, Input, Resolution, Update, WIDTH,
    multiplex::{
        Message, PRIMARY, Reply as SurfaceReply, Request, SurfaceBook, SurfaceId, read_message,
        write_request,
    },
};

const TIMEOUT: Duration = Duration::from_secs(5);
const POINTER_INTERVAL: Duration = Duration::from_millis(33);
const MAX_CLICKS: usize = 32;

#[derive(Component)]
pub(crate) struct NativeTexture(pub AppId, pub Handle<Image>);

#[derive(Component)]
pub(crate) struct NativeLabel {
    app: AppId,
    dock: bool,
    rendered: Option<Metadata>,
}
impl NativeLabel {
    pub(crate) fn new(app: AppId, dock: bool) -> Self {
        Self {
            app,
            dock,
            rendered: None,
        }
    }
}

pub(crate) fn sync_labels(
    apps: Res<NativeApps>,
    mut labels: Query<(&mut NativeLabel, &Mesh3d)>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    for (mut label, mesh) in &mut labels {
        let metadata = apps.metadata(label.app);
        if label.rendered.as_ref() == metadata {
            continue;
        }
        let new_mesh = if let Some(metadata) = metadata {
            crate::geometry::window_badge(
                &metadata.title,
                metadata.icon,
                if label.dock { 1.42 } else { 1.64 },
                if label.dock { 0.020 } else { 0.023 },
                0.028,
            )
        } else {
            crate::geometry::lettering(
                label.app.title(),
                if label.dock { 0.020 } else { 0.023 },
                0.028,
            )
        };
        if let Some(mut existing) = meshes.get_mut(&mesh.0) {
            *existing = new_mesh;
            label.rendered = metadata.cloned();
        }
    }
}

pub(crate) fn placeholder(failed: bool) -> Image {
    let colour = if failed {
        [99, 31, 42, 255]
    } else {
        [19, 34, 50, 255]
    };
    Image::new_fill(
        Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &colour,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    )
}

fn connection(owner: AppId, epoch: u64) -> ConnectionKey {
    ConnectionKey {
        backend: BackendKind::LocalProcess,
        source: owner.index() as u64 + 1,
        epoch,
    }
}

fn surface_key(owner: AppId, epoch: u64, id: SurfaceId) -> SurfaceKey {
    connection(owner, epoch).surface(u64::from(id), u64::from(id))
}

#[derive(Clone, Copy)]
pub(crate) struct SurfacePress {
    pub app: AppId,
    pub key: SurfaceKey,
    pub button: MouseButton,
    pub cursor: Vec2,
    pub pixel: (i32, i32),
}

/// Intersect the actual unit content plane, not the larger bezel collider.
/// Eyes may look outside their own plane; clicks require an in-bounds front hit.
pub(crate) fn coords(
    camera: (&Camera, &GlobalTransform),
    transform: &GlobalTransform,
    cursor: Vec2,
    inside: bool,
) -> Option<(i32, i32)> {
    let ray = camera.0.viewport_to_world(camera.1, cursor).ok()?;
    let inverse = transform.affine().inverse();
    let o = inverse.transform_point3(ray.origin);
    let d = inverse.transform_vector3(*ray.direction);
    if !o.is_finite() || !d.is_finite() || d.z >= -1e-7 {
        return None;
    }
    let t = -o.z / d.z;
    if t < 0.0 || !t.is_finite() {
        return None;
    }
    let p = o + d * t;
    if !p.is_finite() {
        return None;
    }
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

enum Reply {
    Started(u32),
    Frame(SurfaceReply),
    Event(SurfaceReply),
    Failed(String),
}

struct Worker {
    tx: SyncSender<Request>,
    rx: Mutex<Receiver<Reply>>,
    stop: Arc<AtomicBool>,
    terminate: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn spawn(
        app: AppId,
        epoch: u64,
        profile: Option<Arc<Profile>>,
        fresh: bool,
    ) -> Result<Self, String> {
        let connection = connection(app, epoch);
        let path = executable(app)?;
        let (tx, commands) = mpsc::sync_channel(1);
        let (replies, rx) = mpsc::sync_channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let terminate = Arc::new(AtomicBool::new(false));
        let quit = terminate.clone();
        let name = match app {
            AppId::Xeyes => "xeyes",
            AppId::Minesweeper => "minesweeper",
            _ => return Err("invalid app".into()),
        };
        let thread = thread::Builder::new()
            .name(format!("wyndlet-app-{app:?}"))
            .spawn(move || {
                if let Err(error) = run_child(
                    path, connection, true, &signal, &quit, commands, &replies, profile, name,
                    fresh,
                ) {
                    if !signal.load(Ordering::Acquire) {
                        // Never block the supervisor on a closing renderer.
                        let _ = replies.try_send(Reply::Failed(error));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            tx,
            rx: Mutex::new(rx),
            stop,
            terminate,
            thread: Some(thread),
        })
    }

    fn stopping(&self, terminate: bool) {
        if terminate {
            self.terminate.store(true, Ordering::Release);
        }
        self.stop.store(true, Ordering::Release);
    }
    fn finished(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stopping(false);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run_child(
    path: PathBuf,
    connection: ConnectionKey,
    allow_auxiliary: bool,
    stop: &AtomicBool,
    terminate: &AtomicBool,
    commands: Receiver<Request>,
    replies: &SyncSender<Reply>,
    profile: Option<Arc<Profile>>,
    name: &str,
    fresh: bool,
) -> Result<(), String> {
    let (mut link, mut stdin, mut stdout) =
        Link::open(&path, &[], profile, name, fresh).map_err(|e| format!("{name}: {e}"))?;
    let pid = link.pid;
    let (frame_tx, frame_rx) = mpsc::sync_channel(1);
    let reader = thread::Builder::new()
        .name(format!("wyndlet-pixels-{pid}"))
        .spawn(move || {
            loop {
                let frame = read_message(&mut stdout);
                let done = frame.is_err();
                if frame_tx.send(frame).is_err() || done {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let result: Result<(), String> = (|| {
        replies
            .try_send(Reply::Started(pid))
            .map_err(|_| "viewer disconnected")?;
        let mut seq = 1_u32;
        let initial = Request {
            surface: PRIMARY,
            input: Input::Configure(Resolution::Standard),
        };
        let mut book =
            SurfaceBook::for_connection(connection, allow_auxiliary).map_err(|e| e.to_string())?;
        let mut pending = Some((initial, Instant::now() + TIMEOUT));
        write_request(&mut stdin, seq, initial).map_err(|e| e.to_string())?;
        loop {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            if pending.is_some_and(|(_, deadline)| Instant::now() >= deadline) {
                return Err("application command timed out".into());
            }
            if pending.is_none() {
                match commands.try_recv() {
                    Ok(request) => {
                        book.check_request(request).map_err(|e| e.to_string())?;
                        write_request(&mut stdin, seq, request).map_err(|e| e.to_string())?;
                        pending = Some((request, Instant::now() + TIMEOUT));
                    }
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => return Ok(()),
                }
            }
            // Drain the child even when no compositor command is outstanding.
            // Event sequence numbers never consume or extend a command deadline.
            let message = match frame_rx.recv_timeout(Duration::from_millis(10)) {
                Ok(message) => message.map_err(|e| e.to_string())?,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if link.exited().map_err(|e| e.to_string())? {
                        return Err("application exited".into());
                    }
                    continue;
                }
                Err(_) => return Err("application output disconnected".into()),
            };
            let mut reply = match message {
                Message::Reply(frame) => {
                    let (request, _) = pending
                        .take()
                        .ok_or("unsolicited command acknowledgement")?;
                    book.accept(seq, request, &frame)
                        .map_err(|e| e.to_string())?;
                    seq = seq.checked_add(1).ok_or("application sequence exhausted")?;
                    Reply::Frame(frame)
                }
                Message::Event(event) => {
                    book.accept_event(&event).map_err(|e| e.to_string())?;
                    Reply::Event(event)
                }
            };
            let deadline = Instant::now() + TIMEOUT;
            loop {
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                if Instant::now() >= deadline
                    || pending.is_some_and(|(_, limit)| Instant::now() >= limit)
                {
                    return Err("viewer did not drain frame queue before deadline".into());
                }
                match replies.try_send(reply) {
                    Ok(()) => break,
                    Err(TrySendError::Full(pending_reply)) => {
                        reply = pending_reply;
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(TrySendError::Disconnected(_)) => return Ok(()),
                }
            }
        }
    })();
    // Invalidate the old connection and release the reader before returning.
    // Viewer shutdown detaches; explicit Close/Restart asks the owner to quit.
    drop(stdin);
    drop(frame_rx);
    let closed = link
        .close(terminate.load(Ordering::Acquire))
        .map_err(|e| e.to_string());
    let _ = reader.join();
    if let Err(error) = &closed {
        eprintln!("Wyndlet {name} detach/close: {error}");
    }
    result.and(closed)
}

enum ImageChange {
    Clear(bool),
    Frame(SurfacePixels),
}

// One raster/click queue per surface, one supervisor and one in-flight
// command per process. Never merge or discard a delta across surface IDs.
#[derive(Default)]
struct SurfaceState {
    metadata: Option<Metadata>,
    seq: u32,
    event_seq: u32,
    event_updates: u64,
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
    refresh_requested: bool,
    baseline_missing: bool,
    resyncs: u64,
    baseline_losses: u64,
    pixel_revision: u64,
    baseline: RasterBaseline,
}

impl SurfaceState {
    fn accepts_damage(&self) -> bool {
        !self.baseline_missing
    }

    fn lost_baseline(&mut self) {
        self.baseline.invalidate();
        if !self.baseline_missing {
            self.baseline_losses = self.baseline_losses.saturating_add(1);
        }
        self.baseline_missing = true;
    }

    fn restored_baseline(&mut self) {
        self.baseline_missing = false;
    }

    fn observe(&mut self, frame: Frame, event: bool) -> std::io::Result<Option<RasterUpdate>> {
        if event {
            self.event_seq = frame.seq;
            self.event_updates = self.event_updates.saturating_add(1);
        } else {
            self.seq = frame.seq;
        }
        self.resolution = frame.size;
        self.last_payload = frame.payload_len();
        self.total_payload = self.total_payload.saturating_add(self.last_payload as u64);
        match &frame.update {
            Update::Full(_) => self.full_updates = self.full_updates.saturating_add(1),
            Update::Damage(..) => self.damage_updates = self.damage_updates.saturating_add(1),
            Update::Unchanged => self.unchanged_updates = self.unchanged_updates.saturating_add(1),
        }
        if matches!(&frame.update, Update::Unchanged) {
            return Ok(None);
        }
        let revision = self.pixel_revision.checked_add(1).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "decoded raster revision exhausted",
            )
        })?;
        let raster = RasterUpdate::new(revision, frame.size.raster_size(), frame.update)?;
        self.pixel_revision = revision;
        Ok(Some(raster))
    }

    fn next(
        &mut self,
        visible: bool,
        can_configure: bool,
        texture_available: bool,
    ) -> Option<Input> {
        // Recovery bypasses ordinary input and density negotiation, but not
        // the per-process in-flight command or child retirement ordering.
        if self.seq != 0 && (self.baseline_missing || self.refresh_requested) && texture_available {
            return Some(Input::Resync);
        }
        if !visible {
            self.clicks.retain(|input| *input == Input::Focus(false));
            self.pointer = None;
            return self.clicks.front().copied();
        }
        self.clicks
            .front()
            .copied()
            .or_else(|| {
                (can_configure && self.desired != self.resolution)
                    .then_some(Input::Configure(self.desired))
            })
            .or_else(|| {
                if self
                    .last_sent
                    .is_none_or(|t| t.elapsed() >= POINTER_INTERVAL)
                {
                    self.pointer
                } else {
                    None
                }
            })
    }

    fn sent(&mut self, input: Input) {
        if input == Input::Resync {
            self.refresh_requested = false;
        } else if self.clicks.front() == Some(&input) {
            self.clicks.pop_front();
        } else if !matches!(input, Input::Configure(_) | Input::CloseSurface) {
            self.pointer = None;
            self.last_pointer = Some(input);
            self.last_sent = Some(Instant::now());
        }
    }

    fn report(&self) -> SurfaceReport {
        SurfaceReport {
            width: self.resolution.width(),
            height: self.resolution.height(),
            last_payload: self.last_payload,
            full_updates: self.full_updates,
            damage_updates: self.damage_updates,
            unchanged_updates: self.unchanged_updates,
            total_payload: self.total_payload,
            event_seq: self.event_seq,
            event_updates: self.event_updates,
            resyncs: self.resyncs,
            baseline_losses: self.baseline_losses,
            baseline_missing: self.baseline_missing,
            pixel_revision: self.pixel_revision,
            installed_revision: self.baseline.revision(),
        }
    }
}

#[derive(Default)]
struct Slot {
    worker: Option<Worker>,
    stopped: bool,
    failed: bool,
    pid: Option<u32>,
    epoch: u64,
    primary: SurfaceState,
    auxiliary: BTreeMap<SurfaceId, Auxiliary>,
    last_served: SurfaceId,
    denied: u64,
    inflight: Option<Request>,
    restart_requested: bool,
    fresh: bool,
    restarts: u64,
}

// `None` means the announcement was valid, but no shell was available.
// It still needs a CloseSurface acknowledgement to retire the wire ID.
struct Auxiliary {
    parent: SurfaceId,
    shell: Option<AppId>,
    state: SurfaceState,
}

#[derive(Clone, Copy, Default)]
struct SurfacePolicy {
    visible: bool,
    configure: bool,
    texture_available: bool,
}

impl Slot {
    fn stop(&mut self) {
        self.retire(true);
    }

    fn retire(&mut self, terminate: bool) {
        if let Some(worker) = &self.worker {
            worker.stopping(terminate);
        }
        self.stopped = true;
        self.pid = None;
        self.primary = SurfaceState::default();
        self.auxiliary.clear();
        self.last_served = 0;
        self.denied = 0;
        self.inflight = None;
        self.restart_requested = false;
        self.fresh = false;
    }

    fn close_bound(&self, model: &mut Desktop) {
        for aux in self.auxiliary.values() {
            if let Some(shell) = aux.shell {
                model.close_auxiliary(shell);
            }
        }
    }

    fn fail(&mut self, app: AppId, error: &str, model: &mut Desktop) {
        eprintln!("Wyndlet {app:?}: {error}");
        self.close_bound(model);
        model.clear_window_metadata(app);
        self.retire(false);
        self.failed = true;
    }

    // IDs increase at announcement, so visiting them in ascending order
    // propagates closure to every descendant in a single bounded pass.
    fn close_descendants(&self, model: &mut Desktop) {
        for aux in self.auxiliary.values() {
            let parent_closed = aux.parent != PRIMARY
                && self
                    .auxiliary
                    .get(&aux.parent)
                    .and_then(|parent| parent.shell)
                    .is_none_or(|shell| model.window(shell).mode == Mode::Closed);
            if parent_closed {
                if let Some(shell) = aux.shell {
                    if model.window(shell).mode != Mode::Closed {
                        model.close_auxiliary(shell);
                    }
                }
            }
        }
    }

    fn state_mut(&mut self, surface: SurfaceId) -> Option<&mut SurfaceState> {
        if surface == PRIMARY {
            Some(&mut self.primary)
        } else {
            self.auxiliary.get_mut(&surface).map(|aux| &mut aux.state)
        }
    }

    fn poll(
        &mut self,
        app: AppId,
        model: &mut Desktop,
        policy: &[SurfacePolicy; APP_COUNT],
        free: &mut WindowSet,
        profile: Option<Arc<Profile>>,
    ) -> Vec<(AppId, ImageChange)> {
        let mut changes = Vec::new();
        let mode = model.window(app).mode;
        // A replacement connection may never race the previous worker. Stop
        // and retire it first; leave the primary's model/layout untouched.
        if self.restart_requested && mode != Mode::Closed {
            self.close_bound(model);
            model.clear_window_metadata(app);
            self.stop();
            self.fresh = true;
            self.failed = false;
            self.restarts = self.restarts.saturating_add(1);
            changes.push((app, ImageChange::Clear(false)));
        }
        if mode == Mode::Closed && (!self.stopped || self.failed) {
            self.close_bound(model);
            model.clear_window_metadata(app);
            self.stop();
            self.failed = false;
        }
        if self.stopped {
            if self.worker.as_ref().is_some_and(Worker::finished) {
                self.worker = None;
            }
            if self.worker.is_some() || mode == Mode::Closed || self.failed {
                return changes;
            }
            self.stopped = false;
            changes.push((app, ImageChange::Clear(false)));
        }
        if self.worker.is_none() && mode != Mode::Closed && !self.failed {
            let epoch = self
                .epoch
                .checked_add(1)
                .expect("application connection epoch exhausted");
            match Worker::spawn(app, epoch, profile, std::mem::take(&mut self.fresh)) {
                Ok(worker) => {
                    self.epoch = epoch;
                    self.worker = Some(worker);
                    self.inflight = Some(Request {
                        surface: PRIMARY,
                        input: Input::Configure(Resolution::Standard),
                    });
                }
                Err(error) => {
                    self.fail(app, &error, model);
                    return vec![(app, ImageChange::Clear(true))];
                }
            }
        }
        let mut failure = None;
        let mut recovery_arrived = false;
        // Drain a bounded number of messages without holding a worker borrow
        // while mutating process/surface state.
        for _ in 0..3 {
            let Some(worker) = &self.worker else {
                break;
            };
            let reply = worker.rx.lock().expect("private frame receiver").try_recv();
            match reply {
                Ok(Reply::Started(pid)) => self.pid = Some(pid),
                Ok(message @ (Reply::Frame(_) | Reply::Event(_))) => {
                    let (reply, event) = match message {
                        Reply::Frame(reply) => (reply, false),
                        Reply::Event(event) => (event, true),
                        _ => unreachable!(),
                    };
                    let mut resync = false;
                    if !event {
                        let request = self.inflight.take();
                        if request.is_none_or(|r| r.surface != reply.surface) {
                            failure = Some("unexpected surface reply".into());
                            break;
                        }
                        if request.is_some_and(|r| r.input == Input::CloseSurface) {
                            self.auxiliary.remove(&reply.surface);
                            continue;
                        }
                        resync = request.is_some_and(|r| r.input == Input::Resync);
                    }
                    let target = if reply.surface == PRIMARY {
                        Some(app)
                    } else {
                        self.auxiliary.get(&reply.surface).and_then(|aux| aux.shell)
                    };
                    let key = surface_key(app, self.epoch, reply.surface);
                    let Some(state) = self.state_mut(reply.surface) else {
                        failure = Some("unbound auxiliary reply".into());
                        break;
                    };
                    if let Some(metadata) = reply.metadata {
                        if state.metadata.is_none() {
                            if let Some(target) =
                                target.filter(|&id| model.window(id).mode != Mode::Closed)
                            {
                                // Supervisor already validated the metadata. Never allow a
                                // child to expand the desktop's geometry safety limits.
                                let Some(limits) = SizeLimits::new(metadata.limits) else {
                                    failure = Some("invalid size limits".into());
                                    break;
                                };
                                model.set_window_metadata(target, metadata.title.clone(), limits);
                            }
                            state.metadata = Some(metadata);
                        }
                    }
                    if resync {
                        state.resyncs = state.resyncs.saturating_add(1);
                        recovery_arrived = true;
                    }
                    match state.observe(reply.frame, event) {
                        Ok(Some(raster)) => {
                            if let Some(target) = target {
                                changes.push((
                                    target,
                                    ImageChange::Frame(SurfacePixels { key, raster }),
                                ));
                            }
                        }
                        Ok(None) => {}
                        Err(error) => {
                            failure = Some(error.to_string());
                            break;
                        }
                    }
                    if let Some(id) = reply.opened {
                        // A shared allocator, independent of process or wire ID.
                        // Denial is a normal retirement, not a process failure.
                        let shell = target
                            .filter(|&parent| model.window(parent).mode != Mode::Closed)
                            .and_then(|_| free.iter().next())
                            .filter(|&shell| model.open_auxiliary(shell));
                        if let Some(shell) = shell {
                            *free = free.without(shell);
                            changes.push((shell, ImageChange::Clear(false)));
                        } else {
                            self.denied = self.denied.saturating_add(1);
                        }
                        self.auxiliary.insert(
                            id,
                            Auxiliary {
                                parent: reply.surface,
                                shell,
                                state: SurfaceState::default(),
                            },
                        );
                    }
                }
                Ok(Reply::Failed(error)) => {
                    failure = Some(error);
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    failure = Some("application worker disconnected".into());
                    break;
                }
            }
        }
        if let Some(error) = failure {
            self.fail(app, &error, model);
            changes.push((app, ImageChange::Clear(true)));
            return changes;
        }
        self.close_descendants(model);
        // Give the renderer a chance to install a repaired baseline before
        // selecting the next command, otherwise it may request a duplicate.
        if recovery_arrived || self.inflight.is_some() {
            return changes;
        }
        // Give every live surface a turn even when the primary continuously
        // emits gaze/input events. Close acknowledgements have first priority.
        let closing = self
            .auxiliary
            .iter()
            .rev()
            .find(|(_, aux)| {
                aux.shell
                    .is_none_or(|shell| model.window(shell).mode == Mode::Closed)
            })
            .map(|(&id, _)| Request {
                surface: id,
                input: Input::CloseSurface,
            });
        let request = closing.or_else(|| {
            let mut ids = vec![PRIMARY];
            ids.extend(self.auxiliary.keys().copied());
            let start = ids.partition_point(|id| *id <= self.last_served);
            let n = ids.len();
            ids.rotate_left(start % n);
            for id in ids {
                let input = if id == PRIMARY {
                    let p = policy[app.index()];
                    self.primary
                        .next(p.visible, p.configure, p.texture_available)
                } else {
                    let aux = self.auxiliary.get_mut(&id).expect("live surface");
                    let Some(shell) = aux.shell else {
                        continue;
                    };
                    if aux.state.seq == 0 {
                        Some(Input::Configure(Resolution::Standard))
                    } else {
                        let p = policy[shell.index()];
                        aux.state.next(p.visible, p.configure, p.texture_available)
                    }
                };
                if let Some(input) = input {
                    return Some(Request { surface: id, input });
                }
            }
            None
        });
        if let Some(request) = request {
            let Some(worker) = &self.worker else {
                return changes;
            };
            match worker.tx.try_send(request) {
                Ok(()) => {
                    self.inflight = Some(request);
                    self.last_served = request.surface;
                    if let Some(state) = self.state_mut(request.surface) {
                        state.sent(request.input);
                    }
                }
                Err(TrySendError::Full(_)) => {}
                Err(TrySendError::Disconnected(_)) => {
                    self.fail(app, "application command channel disconnected", model);
                    changes.push((app, ImageChange::Clear(true)));
                }
            }
        }
        changes
    }
}

#[derive(Resource, Default)]
pub(crate) struct NativeApps([Slot; 2], Option<Arc<Profile>>);

impl NativeApps {
    pub(crate) fn new(profile: Option<Arc<Profile>>) -> Self {
        Self(Default::default(), profile)
    }
    fn binding(&self, app: AppId) -> Option<(usize, SurfaceId)> {
        if app == AppId::Xeyes {
            return Some((0, PRIMARY));
        }
        if app == AppId::Minesweeper {
            return Some((1, PRIMARY));
        }
        if !app.is_auxiliary() {
            return None;
        }
        self.0.iter().enumerate().find_map(|(owner, slot)| {
            slot.auxiliary
                .iter()
                .find_map(|(&id, aux)| (aux.shell == Some(app)).then_some((owner, id)))
        })
    }

    fn free_shells(&self, model: &Desktop, presentation: &Presentation, busy: bool) -> WindowSet {
        WindowSet::from_filter(|id| {
            !busy
                && id.is_auxiliary()
                && model.window(id).mode == Mode::Closed
                && !presentation.window(id).drawn()
                && self.binding(id).is_none()
        })
    }

    fn surface_mut(&mut self, app: AppId) -> Option<&mut SurfaceState> {
        let (owner, id) = self.binding(app)?;
        self.0[owner].state_mut(id)
    }

    pub(crate) fn metadata(&self, app: AppId) -> Option<&Metadata> {
        let (owner, id) = self.binding(app)?;
        let slot = &self.0[owner];
        if id == PRIMARY {
            slot.primary.metadata.as_ref()
        } else {
            slot.auxiliary.get(&id)?.state.metadata.as_ref()
        }
    }

    pub(crate) fn metadata_report(&self) -> [Option<MetadataReport<'_>>; APP_COUNT] {
        std::array::from_fn(|index| {
            let app = AppId::ALL[index];
            let metadata = self.metadata(app)?;
            let (owner, id) = self.binding(app)?;
            let parent = self.0[owner].auxiliary.get(&id).map(|aux| aux.parent);
            let parent_shell = parent.and_then(|p| {
                if p == PRIMARY {
                    Some(AppId::NATIVE[owner])
                } else {
                    self.0[owner].auxiliary.get(&p)?.shell
                }
            });
            Some(MetadataReport {
                title: &metadata.title,
                icon: metadata.icon,
                limits: metadata.limits,
                parent: parent_shell.map(AppId::index),
                parent_surface: parent,
            })
        })
    }

    pub fn key(&self, app: AppId) -> Option<SurfaceKey> {
        let (owner, id) = self.binding(app)?;
        let slot = &self.0[owner];
        if slot.pid.is_none() || slot.stopped || slot.failed {
            return None;
        }
        let state = if id == PRIMARY {
            &slot.primary
        } else {
            &slot.auxiliary.get(&id)?.state
        };
        (state.seq != 0).then_some(surface_key(AppId::NATIVE[owner], slot.epoch, id))
    }
    pub fn click(&mut self, press: SurfacePress) {
        // A click captured against a retired surface/connection must never
        // be delivered to a later incarnation of the same physical shell.
        if self.key(press.app) != Some(press.key) {
            return;
        }
        let Some(state) = self.surface_mut(press.app) else {
            return;
        };
        if state.seq == 0 || state.clicks.len() >= MAX_CLICKS {
            return;
        }
        let (x, y) = press.pixel;
        let input = match press.button {
            MouseButton::Left => Input::Left(x, y),
            MouseButton::Right => Input::Right(x, y),
            _ => return,
        };
        state.clicks.push_back(input);
    }
    pub(crate) fn enqueue_input(&mut self, app: AppId, key: SurfaceKey, input: &[Input]) -> bool {
        if self.key(app) != Some(key) || !input.iter().all(|i| i.is_keyboard_or_wheel()) {
            return false;
        }
        let Some(state) = self.surface_mut(app) else {
            return false;
        };
        if state.clicks.len() + input.len() > MAX_CLICKS {
            return false;
        }
        state.clicks.extend(input.iter().copied());
        true
    }

    pub(crate) fn cancel_input(&mut self, app: AppId, key: SurfaceKey) {
        if self.key(app) != Some(key) {
            return;
        }
        if let Some(state) = self.surface_mut(app) {
            state.clicks.retain(|input| !input.is_keyboard_or_wheel());
            // Reserve one reliable cancellation even if the click queue is full.
            state.clicks.push_front(Input::Focus(false));
        }
    }

    /// Request a full raster for just this live surface. Repeated requests
    /// coalesce while a refresh is queued or in flight.
    pub(crate) fn request_refresh(&mut self, app: AppId) -> bool {
        let Some((owner, id)) = self.binding(app) else {
            return false;
        };
        // On a failed primary, F10 retries attachment without discarding
        // state. A dead endpoint is replaced only if no listener remains.
        if id == PRIMARY && self.0[owner].failed {
            self.0[owner].failed = false;
            return true;
        }
        if self.key(app).is_none() {
            return false;
        }
        let slot = &mut self.0[owner];
        if slot.inflight
            == Some(Request {
                surface: id,
                input: Input::Resync,
            })
        {
            return true;
        }
        if let Some(state) = slot.state_mut(id) {
            state.refresh_requested = true;
            return true;
        }
        false
    }

    /// Explicit restart terminates the owning app, even if an authenticated
    /// detached process could otherwise be reused. The shell remains in place.
    pub(crate) fn request_restart(&mut self, app: AppId) -> bool {
        let Some((owner, _)) = self.binding(app) else {
            return false;
        };
        self.0[owner].restart_requested = true;
        true
    }

    pub(crate) fn connection_report(&self) -> [(u64, u64); 2] {
        self.0.each_ref().map(|slot| (slot.epoch, slot.restarts))
    }

    pub fn reset(&mut self) {
        for slot in &mut self.0 {
            slot.stop();
            slot.failed = false;
        }
    }
    pub fn report(&self) -> [(Option<u32>, u32, bool); 2] {
        self.0
            .each_ref()
            .map(|slot| (slot.pid, slot.primary.seq, slot.failed))
    }
    pub fn surface_report(&self) -> [SurfaceReport; 2] {
        self.0.each_ref().map(|slot| slot.primary.report())
    }
    // Retained for older smoke consumers that exercised a single Minesweeper Help.
    pub fn auxiliary_report(&self) -> Option<(SurfaceId, u32, u32, SurfaceReport)> {
        let slot = &self.0[1];
        let (&id, aux) = slot.auxiliary.iter().find(|(_, aux)| aux.shell.is_some())?;
        Some((id, slot.pid?, aux.state.seq, aux.state.report()))
    }

    pub fn denied_report(&self) -> [u64; 2] {
        self.0.each_ref().map(|slot| slot.denied)
    }

    pub fn auxiliaries_report(&self) -> Vec<(usize, usize, SurfaceId, u32, u32, SurfaceReport)> {
        let mut report = Vec::new();
        for (owner, slot) in self.0.iter().enumerate() {
            let Some(pid) = slot.pid else {
                continue;
            };
            for (&id, aux) in &slot.auxiliary {
                if let Some(shell) = aux.shell {
                    report.push((
                        shell.index(),
                        AppId::NATIVE[owner].index(),
                        id,
                        pid,
                        aux.state.seq,
                        aux.state.report(),
                    ));
                }
            }
        }
        report
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MetadataReport<'a> {
    title: &'a str,
    icon: [u8; 8],
    limits: [u8; 4],
    parent: Option<usize>,
    parent_surface: Option<SurfaceId>,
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
    event_seq: u32,
    event_updates: u64,
    resyncs: u64,
    baseline_losses: u64,
    baseline_missing: bool,
    pixel_revision: u64,
    installed_revision: u64,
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

fn projected_extent(
    camera: (&Camera, &GlobalTransform),
    transform: &GlobalTransform,
    dpi: f32,
) -> Option<Vec2> {
    let project = |x, y| {
        camera
            .0
            .world_to_viewport(
                camera.1,
                transform.affine().transform_point3(Vec3::new(x, y, 0.0)),
            )
            .ok()
    };
    let a = project(-0.5, 0.5)?;
    let b = project(0.5, 0.5)?;
    let c = project(-0.5, -0.5)?;
    let d = project(0.5, -0.5)?;
    Some(
        Vec2::new(
            a.distance(b).max(c.distance(d)),
            a.distance(c).max(b.distance(d)),
        ) * dpi,
    )
}

// Wire validation remains in the supervisor. This neutral sink tracks
// installed raster revisions separately from the app's command/event counters.
fn apply_surface_frame(
    state: &mut SurfaceState,
    image: &mut Image,
    raster: RasterUpdate,
) -> std::io::Result<()> {
    match surface_scene::install(&mut state.baseline, image, raster) {
        Ok(RasterDecision::Apply) => {
            state.restored_baseline();
            Ok(())
        }
        Ok(RasterDecision::IgnoreStale) => Ok(()),
        Ok(RasterDecision::NeedFull) => {
            if state.accepts_damage() {
                *image = placeholder(false);
            }
            state.lost_baseline();
            Ok(())
        }
        Err(error) => {
            state.lost_baseline();
            *image = placeholder(false);
            Err(error)
        }
    }
}

// A resize replaces the GPU texture, not just its contents. Keep the
// renderer binding and the ingress handle in the same generation. A fresh
// material handle also invalidates any cached bind group for the old image.
fn rebind_texture(
    texture: &mut NativeTexture,
    material: &mut MeshMaterial3d<StandardMaterial>,
    image: Image,
    images: &mut Assets<Image>,
    materials: &mut Assets<StandardMaterial>,
) {
    let next = images.add(image);
    let mut updated = materials
        .get(&material.0)
        .cloned()
        .unwrap_or_else(|| StandardMaterial {
            unlit: true,
            ..default()
        });
    updated.base_color_texture = Some(next.clone());
    material.0 = materials.add(updated);
    texture.1 = next;
}

pub(crate) fn update(
    mut apps: ResMut<NativeApps>,
    mut model: ResMut<Model>,
    presentation: Res<Presentation>,
    interaction: Res<Interaction>,
    desk: Res<KeyboardDesk>,
    view: Res<View>,
    windows: Query<&Window, With<PrimaryWindow>>,
    camera: Query<(&Camera, &GlobalTransform), With<DesktopCamera>>,
    pieces: Query<(&WindowPiece, &GlobalTransform)>,
    mut textures: Query<(&mut NativeTexture, &mut MeshMaterial3d<StandardMaterial>)>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let pointer = if desk.blocks_scene() || !windows.single().is_ok_and(|w| w.focused) {
        None
    } else {
        interaction.pointer.cursor()
    };
    let mut policy = [SurfacePolicy::default(); APP_COUNT];
    for (texture, _) in &textures {
        let app = texture.0;
        let visible = model.0.presented(app) && presentation.window(app).interactive();
        let can_configure = visible
            && !view.transitioning()
            && interaction.grab.is_none()
            && interaction.surface_press.is_none()
            && interaction.press.held().is_none();
        policy[app.index()] = SurfacePolicy {
            visible,
            configure: can_configure,
            texture_available: images.get(&texture.1).is_some(),
        };
        let Some(state) = apps.surface_mut(app) else {
            continue;
        };
        if can_configure {
            if let (Ok(window), Ok(cam), Some((_, transform))) = (
                windows.single(),
                camera.single(),
                pieces.iter().find(|(piece, _)| {
                    piece.app == app && matches!(piece.kind, PieceKind::Content)
                }),
            ) {
                if let Some(extent) = projected_extent(cam, transform, window.scale_factor() as f32)
                {
                    state.desired = choose_resolution(state.resolution, extent);
                }
            }
        }
        if app == AppId::Xeyes && visible {
            let gaze = pointer
                .and_then(|cursor| {
                    let cam = camera.single().ok()?;
                    let (_, transform) = pieces.iter().find(|(piece, _)| {
                        piece.app == app && matches!(piece.kind, PieceKind::Content)
                    })?;
                    coords(cam, transform, cursor, false)
                })
                .map_or(Input::PointerGone, |(x, y)| Input::Pointer(x, y));
            state.pointer = (state.last_pointer != Some(gaze)).then_some(gaze);
        }
    }
    let busy = desk.blocks_scene()
        || interaction.grab.is_some()
        || interaction.surface_press.is_some()
        || interaction.press.held().is_some();
    let mut free = apps.free_shells(&model.0, &presentation, busy);
    for (index, owner) in AppId::NATIVE.into_iter().enumerate() {
        let profile = apps.1.clone();
        let changes = apps.0[index].poll(owner, &mut model.0, &policy, &mut free, profile);
        for (app, change) in changes {
            match change {
                ImageChange::Clear(failed) => {
                    if let Some((mut texture, mut material)) =
                        textures.iter_mut().find(|(texture, _)| texture.0 == app)
                    {
                        rebind_texture(
                            &mut texture,
                            &mut material,
                            placeholder(failed),
                            &mut images,
                            &mut materials,
                        );
                    }
                }
                ImageChange::Frame(pixels) => {
                    // A queued frame may precede a retirement/failure in the
                    // same drain batch. Never apply it to the next incarnation.
                    if !pixels.matches(apps.key(app)) {
                        continue;
                    }
                    let Some(state) = apps.surface_mut(app) else {
                        continue;
                    };
                    let Some((mut texture, mut material)) =
                        textures.iter_mut().find(|(texture, _)| texture.0 == app)
                    else {
                        state.lost_baseline();
                        continue;
                    };
                    let replacement = if let Some(mut image) = images.get_mut(&texture.1) {
                        let old_size = image.texture_descriptor.size;
                        if let Err(error) = apply_surface_frame(state, &mut image, pixels.raster) {
                            eprintln!("Wyndlet {app:?}: {error}; requesting full baseline");
                        }
                        // Ordinary damage stays on the existing asset. Only a
                        // dimension change needs a new texture/material binding.
                        (image.texture_descriptor.size != old_size).then(|| (*image).clone())
                    } else {
                        // Dropping a validated update invalidates the local
                        // baseline; defer resync until the asset exists again.
                        state.lost_baseline();
                        None
                    };
                    if let Some(image) = replacement {
                        rebind_texture(
                            &mut texture,
                            &mut material,
                            image,
                            &mut images,
                            &mut materials,
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn auxiliary(shell: AppId) -> Auxiliary {
        Auxiliary {
            parent: PRIMARY,
            shell: Some(shell),
            state: SurfaceState {
                seq: 3,
                ..default()
            },
        }
    }

    #[test]
    fn replacement_raster_rebinds_both_texture_and_unlit_material() {
        let mut images = Assets::<Image>::default();
        let mut materials = Assets::<StandardMaterial>::default();
        let old_image = images.add(placeholder(false));
        let old_material = materials.add(StandardMaterial {
            base_color_texture: Some(old_image.clone()),
            unlit: true,
            ..default()
        });
        let mut texture = NativeTexture(AppId::Minesweeper, old_image.clone());
        let mut material = MeshMaterial3d(old_material.clone());
        let replacement = Image::new_fill(
            Extent3d {
                width: WIDTH * 2,
                height: HEIGHT * 2,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[1, 2, 3, 255],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );
        rebind_texture(
            &mut texture,
            &mut material,
            replacement,
            &mut images,
            &mut materials,
        );
        assert_ne!(texture.1, old_image);
        assert_ne!(material.0, old_material);
        let bound = materials.get(&material.0).unwrap();
        assert!(bound.unlit);
        assert_eq!(bound.base_color_texture.as_ref(), Some(&texture.1));
        assert_eq!(
            images
                .get(&texture.1)
                .unwrap()
                .texture_descriptor
                .size
                .width,
            WIDTH * 2
        );
    }

    #[test]
    fn baseline_recovery_is_per_surface_and_precedes_input() {
        let mut state = SurfaceState {
            seq: 1,
            ..default()
        };
        let peer = SurfaceState::default();
        state.clicks.push_back(Input::Left(1, 1));
        state.lost_baseline();
        state.lost_baseline();
        assert!(!state.accepts_damage());
        assert!(peer.accepts_damage());
        assert_eq!(state.baseline_losses, 1);
        assert_eq!(state.next(true, true, true), Some(Input::Resync));
        assert_ne!(state.next(true, true, false), Some(Input::Resync));
        state.sent(Input::Resync);
        // Sending a command doesn't make a damaged raster trustworthy.
        assert!(!state.accepts_damage());
        state.restored_baseline();
        assert_eq!(state.next(true, true, true), Some(Input::Left(1, 1)));
        assert!(state.accepts_damage());
        state.refresh_requested = true;
        assert_eq!(state.next(false, false, true), Some(Input::Resync));
        state.sent(Input::Resync);
        assert!(!state.refresh_requested);
    }

    #[test]
    fn lost_cpu_pixels_recover_from_full_then_accept_next_delta() {
        use wyndlet_surface::DamageRect;
        let size = Resolution::Standard.raster_size();
        let mut state = SurfaceState {
            seq: 1,
            ..default()
        };
        let mut image = placeholder(false);
        let full = |revision| {
            RasterUpdate::new(revision, size, Update::Full(vec![23; size.byte_len()])).unwrap()
        };
        let patch = |revision| {
            RasterUpdate::new(
                revision,
                size,
                Update::Damage(
                    DamageRect {
                        x: 1,
                        y: 0,
                        width: 1,
                        height: 1,
                    },
                    vec![9, 8, 7, 255],
                ),
            )
            .unwrap()
        };
        apply_surface_frame(&mut state, &mut image, full(1)).unwrap();
        image.data = None;
        assert!(apply_surface_frame(&mut state, &mut image, patch(2)).is_err());
        assert_eq!(state.baseline_losses, 1);
        let placeholder_pixels = image.data.clone();
        assert!(apply_surface_frame(&mut state, &mut image, patch(3)).is_ok());
        assert_eq!(image.data, placeholder_pixels);
        apply_surface_frame(&mut state, &mut image, full(4)).unwrap();
        assert!(state.accepts_damage());
        apply_surface_frame(&mut state, &mut image, patch(5)).unwrap();
        assert_eq!(&image.data.as_ref().unwrap()[4..8], &[9, 8, 7, 255]);
        assert_eq!(&image.data.as_ref().unwrap()[..4], &[23; 4]);
    }

    #[test]
    fn restart_only_marks_the_owner_and_retains_connection_generation() {
        let mut apps = NativeApps::default();
        apps.0[0].epoch = 7;
        apps.0[0].auxiliary.insert(2, auxiliary(AppId::Auxiliary1));
        assert!(!apps.request_restart(AppId::Terminal));
        assert!(apps.request_restart(AppId::Auxiliary1));
        assert!(apps.0[0].restart_requested);
        assert!(!apps.0[1].restart_requested);
        apps.0[0].stop();
        assert_eq!(apps.0[0].epoch, 7);
        assert!(apps.0[0].auxiliary.is_empty());
        assert!(!apps.0[0].restart_requested);
    }

    #[test]
    fn unsolicited_frames_do_not_advance_the_command_counter() {
        let mut state = SurfaceState::default();
        let size = Resolution::Standard;
        let first = state
            .observe(
                Frame {
                    seq: 7,
                    size,
                    update: Update::Full(vec![0; size.byte_len()]),
                },
                false,
            )
            .unwrap()
            .unwrap();
        let event = state
            .observe(
                Frame {
                    seq: 1,
                    size,
                    update: Update::Full(vec![1; size.byte_len()]),
                },
                true,
            )
            .unwrap()
            .unwrap();
        assert_eq!(first.revision(), 1);
        assert_eq!(event.revision(), 2);
        assert_eq!(state.seq, 7);
        assert_eq!(state.event_seq, 1);
        assert_eq!(state.report().event_updates, 1);
        assert!(
            state
                .observe(
                    Frame {
                        seq: 8,
                        size,
                        update: Update::Unchanged
                    },
                    false
                )
                .unwrap()
                .is_none()
        );
        assert_eq!(state.pixel_revision, 2);
        assert_eq!(state.seq, 8);
        assert_eq!(state.event_seq, 1);
    }

    #[test]
    fn stale_capture_rejected_after_id_epoch_or_owner_change() {
        let mut apps = NativeApps::default();
        let shell = AppId::Auxiliary1;
        apps.0[1].pid = Some(123);
        apps.0[1].epoch = 1;
        apps.0[1].auxiliary.insert(2, auxiliary(shell));
        let key = apps.key(shell).unwrap();
        let press = SurfacePress {
            app: shell,
            key,
            button: MouseButton::Left,
            cursor: Vec2::ZERO,
            pixel: (1, 1),
        };
        apps.0[1].auxiliary.clear();
        apps.0[1].auxiliary.insert(3, auxiliary(shell));
        apps.click(press);
        assert!(apps.surface_mut(shell).unwrap().clicks.is_empty());
        apps.0[1].epoch = 2;
        apps.0[1].auxiliary.clear();
        apps.0[1].auxiliary.insert(2, auxiliary(shell));
        apps.click(press);
        assert!(apps.surface_mut(shell).unwrap().clicks.is_empty());
        apps.0[1].auxiliary.clear();
        apps.0[0].pid = Some(321);
        apps.0[0].epoch = 1;
        apps.0[0].auxiliary.insert(2, auxiliary(shell));
        apps.click(press);
        assert!(apps.surface_mut(shell).unwrap().clicks.is_empty());
        apps.click(SurfacePress {
            key: apps.key(shell).unwrap(),
            ..press
        });
        assert_eq!(apps.surface_mut(shell).unwrap().clicks.len(), 1);
    }

    #[test]
    fn shared_shells_are_exclusive_until_acknowledged_and_not_reallocated_mid_grab() {
        let mut apps = NativeApps::default();
        let mut model = Desktop::native_demo();
        let presentation = Presentation::new(&model);
        assert_eq!(apps.free_shells(&model, &presentation, false).len(), 4);
        assert!(apps.free_shells(&model, &presentation, true).is_empty());
        let a = AppId::Auxiliary1;
        let b = AppId::Auxiliary2;
        assert!(model.open_auxiliary(a));
        assert!(model.open_auxiliary(b));
        apps.0[0].auxiliary.insert(2, auxiliary(a));
        apps.0[1].auxiliary.insert(2, auxiliary(b));
        assert_eq!(apps.binding(a), Some((0, 2)));
        assert_eq!(apps.binding(b), Some((1, 2)));
        let visible = Presentation::new(&model);
        model.close_auxiliary(a);
        assert!(!apps.free_shells(&model, &presentation, false).contains(a));
        apps.0[0].auxiliary.remove(&2);
        assert!(!apps.free_shells(&model, &visible, false).contains(a));
        assert!(apps.free_shells(&model, &presentation, false).contains(a));
        apps.0[1].close_bound(&mut model);
        assert_eq!(model.window(b).mode, Mode::Closed);
        assert_eq!(model.window(AppId::Xeyes).mode, Mode::Normal);
    }

    #[test]
    fn closing_parent_retires_nested_descendants_but_not_siblings() {
        let mut apps = NativeApps::default();
        let mut model = Desktop::native_demo();
        let [a, b, c, d] = AppId::AUXILIARY;
        for shell in [a, b, c, d] {
            assert!(model.open_auxiliary(shell));
        }
        apps.0[0].auxiliary.insert(2, auxiliary(a));
        apps.0[0].auxiliary.insert(
            3,
            Auxiliary {
                parent: 2,
                ..auxiliary(b)
            },
        );
        apps.0[0].auxiliary.insert(
            4,
            Auxiliary {
                parent: 3,
                ..auxiliary(c)
            },
        );
        apps.0[1].auxiliary.insert(2, auxiliary(d));
        model.close_auxiliary(a);
        apps.0[0].close_descendants(&mut model);
        assert_eq!(model.window(b).mode, Mode::Closed);
        assert_eq!(model.window(c).mode, Mode::Closed);
        assert_eq!(model.window(d).mode, Mode::Normal);
        assert_eq!(model.window(AppId::Xeyes).mode, Mode::Normal);
    }

    #[test]
    fn input_queue_rejects_stale_epochs_and_cancels_when_hidden() {
        let mut apps = NativeApps::default();
        apps.0[1].pid = Some(123);
        apps.0[1].epoch = 2;
        apps.0[1].primary.seq = 1;
        let app = AppId::Minesweeper;
        let key = apps.key(app).unwrap();
        assert!(apps.enqueue_input(app, key, &[Input::Focus(true), Input::Text('n')]));
        assert!(!apps.enqueue_input(
            app,
            SurfaceKey {
                connection: ConnectionKey {
                    epoch: 1,
                    ..key.connection
                },
                ..key
            },
            &[Input::Text('f')]
        ));
        assert!(!apps.enqueue_input(app, key, &[Input::Text('a'); MAX_CLICKS]));
        apps.cancel_input(app, key);
        let state = apps.surface_mut(app).unwrap();
        assert_eq!(state.next(false, false, true), Some(Input::Focus(false)));
        state.sent(Input::Focus(false));
        assert_eq!(state.next(false, false, true), None);
    }

    #[test]
    fn density_hysteresis_and_invalid_projection() {
        assert_eq!(
            choose_resolution(Resolution::Standard, Vec2::new(800.0, 400.0)),
            Resolution::Double
        );
        assert_eq!(
            choose_resolution(Resolution::Double, Vec2::new(500.0, 290.0)),
            Resolution::Double
        );
        assert_eq!(
            choose_resolution(Resolution::Standard, Vec2::new(500.0, 290.0)),
            Resolution::Standard
        );
        assert_eq!(
            choose_resolution(Resolution::Double, Vec2::new(400.0, 200.0)),
            Resolution::Standard
        );
        assert_eq!(
            choose_resolution(Resolution::Double, Vec2::splat(f32::NAN)),
            Resolution::Double
        );
    }
    #[test]
    fn image_baseline_changes_density_and_applies_delta() {
        use wyndlet_surface::DamageRect;
        let size = Resolution::Double.raster_size();
        let mut image = placeholder(false);
        let mut state = SurfaceState::default();
        let patch = |revision| {
            RasterUpdate::new(
                revision,
                size,
                Update::Damage(
                    DamageRect {
                        x: 10,
                        y: 4,
                        width: 1,
                        height: 1,
                    },
                    vec![1, 2, 3, 255],
                ),
            )
            .unwrap()
        };
        apply_surface_frame(&mut state, &mut image, patch(1)).unwrap();
        assert!(!state.accepts_damage());
        apply_surface_frame(
            &mut state,
            &mut image,
            RasterUpdate::new(2, size, Update::Full(vec![0; size.byte_len()])).unwrap(),
        )
        .unwrap();
        assert_eq!(image.texture_descriptor.size.width, 960);
        apply_surface_frame(&mut state, &mut image, patch(3)).unwrap();
        let offset = (4 * 960 + 10) * 4;
        let data = image.data.as_ref().unwrap();
        assert_eq!(&data[offset..offset + 4], &[1, 2, 3, 255]);
        assert_eq!(data.iter().filter(|&&v| v != 0).count(), 4);
    }
}
