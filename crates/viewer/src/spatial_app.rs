//! Independently admitted local spatial Cog invocations on reusable static shells. The reusable
//! scene protocol is not a webview, shader upload or executable plugin API.
use crate::spatial_drag::Drag;
use crate::{
    Hit, Model, Part, WindowRoot,
    app_connection::{Link, Profile},
    presentation::Presentation,
};
use bevy::{
    asset::RenderAssetUsages,
    light::{NotShadowCaster, NotShadowReceiver},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use wyndlet_core::{
    AppId, Mode, WindowLayout,
    motion::{Progress, smoothstep},
};
use wyndlet_surface::{
    spatial_graph::Rigid,
    spatial_motion::{Pose, SceneMotion},
    spatial_pointer_wire::{
        self as pointer, DeltaMode, InputFrame, NavigationKey, Request, RootInput, ScrollRegion,
    },
    spatial_ui::{self as wire, Command, Node, Preview, Scene},
};

pub(crate) fn descriptors() -> serde_json::Value {
    serde_json::Value::Array(
        [
            include_str!("../../../interfaces/mediaslide-directory.json"),
            include_str!("../../../interfaces/stemlab-timeline.json"),
            include_str!("../../../interfaces/framerudiments-timeline.json"),
            include_str!("../../../interfaces/tunemoves-timeline.json"),
        ]
        .into_iter()
        .map(|s| serde_json::from_str(s).expect("checked Cog descriptor"))
        .collect(),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cog {
    MediaSlide,
    StemLab,
    FrameRudiments,
    TuneMoves,
}
impl Cog {
    pub(crate) fn from_option(option: &std::ffi::OsStr) -> Option<Self> {
        match option.to_str()? {
            "--directory" => Some(Self::MediaSlide),
            "--stemlab-timeline" => Some(Self::StemLab),
            "--framerudiments-timeline" => Some(Self::FrameRudiments),
            "--tunemoves-timeline" => Some(Self::TuneMoves),
            _ => None,
        }
    }
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::MediaSlide => "MediaSlide",
            Self::StemLab => "StemLab Timeline",
            Self::FrameRudiments => "FrameRudiments Timeline",
            Self::TuneMoves => "TuneMoves Timeline",
        }
    }
    pub(crate) fn endpoint(self) -> &'static str {
        match self {
            Self::MediaSlide => "mediaslide",
            Self::StemLab => "stemlab-timeline",
            Self::FrameRudiments => "framerudiments-timeline",
            Self::TuneMoves => "tunemoves-timeline",
        }
    }
    fn executable(self) -> &'static str {
        if self == Self::MediaSlide {
            "wyndlet-mediaslide"
        } else {
            "wyndlet-timeline"
        }
    }
    fn argument(self) -> &'static str {
        match self {
            Self::MediaSlide => "--root",
            Self::StemLab => "--stemlab-timeline",
            Self::FrameRudiments => "--framerudiments-timeline",
            Self::TuneMoves => "--tunemoves-timeline",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) cog: Cog,
    pub(crate) path: PathBuf,
    pub(crate) audio: Option<PathBuf>,
}

pub(crate) const COG_SHELLS: [AppId; 4] =
    [AppId::Files, AppId::Terminal, AppId::Monitor, AppId::Notes];
impl Source {
    pub(crate) fn canonical(mut self) -> std::io::Result<Self> {
        let meta = std::fs::symlink_metadata(&self.path)?;
        let allowed = match self.cog {
            Cog::MediaSlide => meta.is_dir(),
            Cog::StemLab => meta.is_dir() || meta.is_file(),
            _ => meta.is_file(),
        };
        if !allowed {
            return Err(std::io::Error::other("Invalid spatial Cog source kind"));
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(std::io::Error::other("Reparse source refused"));
            }
        }
        self.path = self.path.canonicalize()?;
        if let Some(path) = &mut self.audio {
            if self.cog == Cog::MediaSlide {
                return Err(std::io::Error::other("MediaSlide is not a timeline"));
            }
            let meta = std::fs::symlink_metadata(&*path)?;
            if !meta.is_file() {
                return Err(std::io::Error::other(
                    "Timeline audio must be an explicitly selected regular file",
                ));
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(std::io::Error::other("Reparse audio refused"));
                }
            }
            *path = path.canonicalize()?;
        }
        Ok(self)
    }
}

const TIMEOUT: Duration = Duration::from_secs(15);
use wyndlet_surface::spatial_hover as hover;
enum Reply {
    Started(u32),
    Scene(Scene),
    Hover(hover::HoverReply),
    Failed,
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
        source: Source,
        endpoint: String,
        profile: Option<Arc<Profile>>,
    ) -> std::io::Result<Self> {
        let mut exe = std::env::current_exe()?;
        exe.set_file_name(format!(
            "{}{}",
            source.cog.executable(),
            std::env::consts::EXE_SUFFIX
        ));
        // Bounded space for a burst of revision-neutral notices followed by up.
        let (tx, commands) = mpsc::sync_channel(8);
        let (replies, rx) = mpsc::sync_channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let terminate = Arc::new(AtomicBool::new(false));
        let quit = terminate.clone();
        let thread = thread::Builder::new()
            .name("wyndlet-spatial-cog".into())
            .spawn(move || {
                if let Err(error) = run_child(
                    exe, source, endpoint, &signal, &quit, commands, &replies, profile,
                ) {
                    if !signal.load(Ordering::Acquire) {
                        eprintln!("Spatial Cog connection: {error}");
                        let _ = replies.try_send(Reply::Failed);
                    }
                }
            })?;
        Ok(Self {
            tx,
            rx: Mutex::new(rx),
            stop,
            terminate,
            thread: Some(thread),
        })
    }
}
impl Worker {
    fn stopping(&self, terminate: bool) {
        if terminate {
            self.terminate.store(true, Ordering::Release);
        }
        self.stop.store(true, Ordering::Release);
    }
    fn finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }
    fn is_stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}
fn run_child(
    exe: PathBuf,
    source: Source,
    endpoint: String,
    stop: &AtomicBool,
    terminate: &AtomicBool,
    commands: Receiver<Request>,
    replies: &SyncSender<Reply>,
    profile: Option<Arc<Profile>>,
) -> Result<(), String> {
    // Root input is now admitted by the advertised badge for every Cog.
    // MediaSlide-only extensions retain their separate capability checks.
    let media = source.cog == Cog::MediaSlide;
    let mut args = vec![source.cog.argument().into(), source.path.into_os_string()];
    if let Some(audio) = source.audio {
        args.extend(["--audio".into(), audio.into_os_string()]);
    }
    let (mut link, mut input, mut output) =
        Link::open(&exe, &args, profile, &endpoint, false).map_err(|e| e.to_string())?;
    replies
        .try_send(Reply::Started(link.pid))
        .map_err(|_| "viewer disconnected")?;
    let (send, receive) = mpsc::sync_channel(1);
    let reader = thread::Builder::new()
        .name("wyndlet-spatial-reader".into())
        .spawn(move || {
            loop {
                let result = hover::read_packet(&mut output);
                let failed = result.is_err();
                if send.send(result).is_err() || failed {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let result = (|| {
        let mut next = Request::Activation(Command::INITIAL);
        let mut clip_enabled = false;
        loop {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            wyndlet_surface::spatial_clip::write_request(&mut input, next, clip_enabled)
                .map_err(|e| e.to_string())?;
            let expected = next
                .revision()
                .checked_add(1)
                .ok_or("scene revision exhausted")?;
            let deadline = Instant::now() + TIMEOUT;
            let scene = loop {
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err("spatial scene timed out".into());
                }
                match receive.recv_timeout(Duration::from_millis(15)) {
                    Ok(result) => match result.map_err(|e| e.to_string())? {
                        hover::Packet::Scene(scene) => break scene,
                        hover::Packet::Hover(_) => return Err("unexpected hover reply".into()),
                    },
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => return Err("spatial process disconnected".into()),
                }
            };
            if scene.revision != expected {
                return Err("uncorrelated spatial revision".into());
            }
            if !clip_enabled
                && scene
                    .groups
                    .iter()
                    .any(|g| wyndlet_surface::spatial_clip::is_marker(g.id))
            {
                return Err("unnegotiated viewport metadata".into());
            }
            clip_enabled = media && wyndlet_surface::spatial_clip::advertised(&scene);
            let mouse_enabled = media && wyndlet_surface::spatial_clip::mouse_advertised(&scene);
            let edges_enabled =
                media && wyndlet_surface::spatial_clip::mouse_edges_advertised(&scene);
            let hover_enabled = media && hover::advertised(&scene);
            let root_input = scene.nodes.iter().any(|n| {
                n.id == pointer::ROOT_INPUT_NODE
                    && !n.actionable
                    && (media || n.label == "TIMELINE INPUT1")
            });
            let current = scene
                .nodes
                .iter()
                .filter(|node| {
                    if node.id == pointer::ROOT_INPUT_NODE {
                        root_input && !node.actionable
                    } else {
                        node.actionable || (node.id == wire::POLL_NODE && !node.actionable)
                    }
                })
                .map(|node| node.id)
                .collect::<Vec<_>>();
            let revision = scene.revision;
            replies
                .try_send(Reply::Scene(scene))
                .map_err(|_| "spatial response backpressure")?;
            next = loop {
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                if link.exited().map_err(|e| e.to_string())? {
                    return Err("spatial process exited".into());
                }
                if !matches!(receive.try_recv(), Err(TryRecvError::Empty)) {
                    return Err("unsolicited spatial scene".into());
                }
                match commands.recv_timeout(Duration::from_millis(15)) {
                    Ok(request) if hover::request_node(request).is_some() => {
                        let node = hover::request_node(request).unwrap();
                        if !hover_enabled
                            || request.revision() != revision
                            || !current.contains(&u32::from(node))
                        {
                            return Err("stale or unnegotiated hover query".into());
                        }
                        wyndlet_surface::spatial_clip::write_request(
                            &mut input,
                            request,
                            clip_enabled,
                        )
                        .map_err(|e| e.to_string())?;
                        let deadline = Instant::now() + TIMEOUT;
                        let reply = loop {
                            if stop.load(Ordering::Acquire) {
                                return Ok(());
                            }
                            if Instant::now() >= deadline {
                                return Err("hover reply timed out".into());
                            }
                            match receive.recv_timeout(Duration::from_millis(15)) {
                                Ok(result) => match result.map_err(|e| e.to_string())? {
                                    hover::Packet::Hover(reply)
                                        if reply.matches(revision, node) =>
                                    {
                                        break reply;
                                    }
                                    _ => return Err("uncorrelated hover reply".into()),
                                },
                                Err(mpsc::RecvTimeoutError::Timeout) => {}
                                Err(_) => return Err("spatial process disconnected".into()),
                            }
                        };
                        replies
                            .try_send(Reply::Hover(reply))
                            .map_err(|_| "hover response backpressure")?;
                    }
                    Ok(request)
                        if request.admitted(revision, &current)
                            && (!matches!(request, Request::Input(_)) || root_input)
                            && (!matches!(request, Request::Input(i) if i.event.mouse())
                                || mouse_enabled)
                            && (!matches!(request, Request::Input(i) if i.event.mouse_edge())
                                || edges_enabled) =>
                    {
                        if matches!(request, Request::Input(i) if i.event.observation()) {
                            // Hover is a notification, not a scene-producing command.
                            wyndlet_surface::spatial_clip::write_request(
                                &mut input,
                                request,
                                clip_enabled,
                            )
                            .map_err(|e| e.to_string())?;
                        } else {
                            break request;
                        }
                    }
                    Ok(_) => return Err("stale spatial action".into()),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => return Ok(()),
                }
            };
        }
    })();
    drop(input);
    drop(receive);
    let closed = link
        .close(terminate.load(Ordering::Acquire))
        .map_err(|e| e.to_string());
    let _ = reader.join();
    if let Err(error) = &closed {
        eprintln!("Spatial Cog detach/close: {error}");
    }
    result.and(closed)
}

struct Instance {
    root: Source,
    endpoint: String,
    profile: Option<Arc<Profile>>,
    worker: Option<Worker>,
    scene: Option<Arc<Scene>>,
    epoch: u64,
    pid: Option<u32>,
    busy: bool,
    failed: bool,
    last_poll: Instant,
    displayed: Option<(u64, u64, bool)>,
    retained: RetainedScene,
    drag: Option<Drag>,
    input: VecDeque<RootInput>,
    input_reply: Option<u64>,
    hover_sent: Option<(u64, RootInput)>,
    ordinary_press: Option<(Hit, RootInput)>,
    popup_dismiss: bool,
    tooltip: HoverTooltip,
    hover_reply: Option<hover::HoverReply>,
    hover_inflight: Option<TooltipKey>,
    hover_retry: Option<(TooltipKey, Instant)>,
}
impl Instance {
    fn new(root: Source, endpoint: String, profile: Option<Arc<Profile>>) -> Self {
        Self {
            root,
            endpoint,
            profile,
            worker: None,
            scene: None,
            epoch: 0,
            pid: None,
            busy: false,
            failed: false,
            last_poll: Instant::now(),
            displayed: None,
            retained: RetainedScene::default(),
            drag: None,
            input: VecDeque::new(),
            input_reply: None,
            hover_sent: None,
            ordinary_press: None,
            popup_dismiss: false,
            tooltip: HoverTooltip::default(),
            hover_reply: None,
            hover_inflight: None,
            hover_retry: None,
        }
    }
    pub(crate) fn reset(&mut self) {
        self.clear(true);
    }
    fn clear(&mut self, terminate: bool) {
        if let Some(worker) = &self.worker {
            worker.stopping(terminate);
        }
        // Do not join a possibly blocked IO worker in the render loop.
        self.scene = None;
        self.pid = None;
        self.busy = false;
        self.failed = false;
        self.retained.motion = None;
        self.drag = None;
        self.input.clear();
        self.input_reply = None;
        self.hover_sent = None;
        self.ordinary_press = None;
        self.popup_dismiss = false;
        self.tooltip.dwell.clear();
        self.hover_reply = None;
        self.hover_inflight = None;
        self.hover_retry = None;
    }
    // Cancel at the original revision only. Retry on backpressure; never
    // rebase an old press onto a newly recycled card slot.
    fn cancel_ordinary(&mut self) {
        let Some((
            hit,
            RootInput::MouseEdge {
                client,
                canvas,
                modifiers,
                ..
            },
        )) = self.ordinary_press
        else {
            return;
        };
        let Part::Spatial {
            epoch, revision, ..
        } = hit.part
        else {
            self.ordinary_press = None;
            return;
        };
        if self.epoch != epoch
            || self.scene.as_ref().is_none_or(|s| s.revision != revision)
            || self.failed
        {
            self.ordinary_press = None;
            return;
        }
        let event = RootInput::MouseEdge {
            node: 0,
            phase: pointer::MousePhase::Cancel,
            client,
            canvas,
            modifiers,
        };
        if self.worker.as_ref().is_some_and(|w| {
            w.tx.try_send(Request::Input(InputFrame { revision, event }))
                .is_ok()
        }) {
            self.ordinary_press = None;
        }
    }
    pub(crate) fn retry(&mut self) -> bool {
        if self.failed {
            self.failed = false;
            true
        } else {
            false
        }
    }
    pub(crate) fn activate(&mut self, epoch: u64, revision: u64, node: u32) -> bool {
        let command = Command { revision, node };
        if self.ordinary_press.is_some()
            || self.drag.is_some()
            || self.busy
            || self.retained.motion.is_some()
            || self.failed
            || self.epoch != epoch
            || self.displayed != Some((epoch, revision, false))
            || !self
                .scene
                .as_ref()
                .is_some_and(|scene| scene.actionable(command))
        {
            return false;
        }
        self.input.clear(); // A discrete click supersedes queued scrolling.
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.tx.try_send(Request::Activation(command)).is_ok())
        {
            self.busy = true;
            true
        } else {
            false
        }
    }
    fn accepts_root_input(&self) -> bool {
        self.scene.as_ref().is_some_and(|scene| {
            scene.nodes.iter().any(|n| {
                n.id == pointer::ROOT_INPUT_NODE
                    && !n.actionable
                    && (self.root.cog == Cog::MediaSlide || n.label == "TIMELINE INPUT1")
            })
        })
    }
    fn queue_input(&mut self, event: RootInput) {
        if !event.valid() || !self.accepts_root_input() {
            return;
        }
        // Combine only adjacent wheel samples from the same region, mode and
        // modifiers. Preserve key order; there is no held-key state in the Cog.
        if let RootInput::Wheel {
            region,
            mode,
            delta,
            client,
            modifiers,
        } = event
        {
            if let Some(RootInput::Wheel {
                region: r,
                mode: m,
                delta: d,
                client: c,
                modifiers: mods,
            }) = self.input.back_mut()
            {
                if *r == region
                    && *m == mode
                    && *mods == modifiers
                    && (0..2)
                        .all(|i| d[i] == 0. || delta[i] == 0. || d[i].signum() == delta[i].signum())
                {
                    for i in 0..2 {
                        d[i] = (d[i] + delta[i]).clamp(-16_384., 16_384.);
                    }
                    *c = client;
                    return;
                }
            }
        }
        if self.input.len() < 32 {
            self.input.push_back(event);
        }
    }
    pub(crate) fn node_trace(&self) -> Vec<(u32, u16, u16, i8, bool, bool)> {
        self.scene.as_ref().map_or_else(Vec::new, |scene| {
            scene
                .nodes
                .iter()
                .map(|n| {
                    (
                        n.id,
                        n.depth,
                        n.elevation,
                        n.yaw,
                        n.preview.is_some(),
                        n.actionable,
                    )
                })
                .collect()
        })
    }
    pub(crate) fn group_trace(&self) -> Vec<(u32, u32, [i16; 3], [i8; 3])> {
        self.scene.as_ref().map_or_else(Vec::new, |scene| {
            scene
                .groups
                .iter()
                .map(|g| (g.id, g.parent, g.translation, g.angles))
                .collect()
        })
    }
    pub(crate) fn render_trace(&self) -> RenderTrace {
        RenderTrace {
            solids: self.retained.objects.len(),
            created: self.retained.created,
            removed: self.retained.removed,
            label_uploads: self.retained.label_uploads,
            preview_uploads: self.retained.preview_uploads,
            motion_frames: self.retained.motion_frames,
            completed_motions: self.retained.completed_motions,
            bounds_fallbacks: self.retained.bounds_fallbacks,
            animating: self.retained.motion.is_some(),
        }
    }
    pub(crate) fn trace(&self) -> (Option<u32>, u64, u64, usize, bool, bool) {
        // No paths or filenames in the acceptance trace.
        (
            self.pid,
            self.epoch,
            self.scene.as_ref().map_or(0, |s| s.revision),
            self.scene.as_ref().map_or(0, |s| s.nodes.len()),
            self.busy || self.retained.motion.is_some(),
            self.failed,
        )
    }
}
#[derive(Resource)]
pub(crate) struct SpatialApp {
    instances: [Option<Instance>; 4],
}
impl SpatialApp {
    pub(crate) fn new(sources: Vec<Source>, profile: Option<Arc<Profile>>) -> Self {
        let multi = sources.len() > 1;
        let mut instances = std::array::from_fn(|_| None);
        for (id, source) in COG_SHELLS.into_iter().zip(sources) {
            let endpoint = if multi {
                format!("{}-{}", source.cog.endpoint(), id.index())
            } else {
                source.cog.endpoint().into()
            };
            instances[id.index()] = Some(Instance::new(source, endpoint, profile.clone()));
        }
        Self { instances }
    }
    fn get(&self, id: AppId) -> Option<&Instance> {
        self.instances.get(id.index()).and_then(Option::as_ref)
    }
    fn get_mut(&mut self, id: AppId) -> Option<&mut Instance> {
        self.instances.get_mut(id.index()).and_then(Option::as_mut)
    }
    pub(crate) fn enabled_for(&self, id: AppId) -> bool {
        self.get(id).is_some()
    }
    pub(crate) fn reset(&mut self) {
        for app in self.instances.iter_mut().flatten() {
            app.reset();
        }
    }
    pub(crate) fn retry(&mut self, id: AppId) -> bool {
        self.get_mut(id).is_some_and(Instance::retry)
    }
    pub(crate) fn restart(&mut self, id: AppId) -> bool {
        if let Some(app) = self.get_mut(id) {
            app.reset();
            true
        } else {
            false
        }
    }
    pub(crate) fn activate(&mut self, id: AppId, epoch: u64, revision: u64, node: u32) -> bool {
        self.get_mut(id)
            .is_some_and(|app| app.activate(epoch, revision, node))
    }
    fn mouse_event(
        app: &Instance,
        hit: Hit,
        solid: &GlobalTransform,
        camera: (&Camera, &GlobalTransform),
        cursor: Vec2,
        modifiers: u8,
        click: bool,
    ) -> Option<(u64, RootInput)> {
        let Part::Spatial {
            epoch,
            revision,
            node,
        } = hit.part
        else {
            return None;
        };
        let scene = app.scene.as_ref()?;
        if app.root.cog != Cog::MediaSlide
            || app.failed
            || app.busy
            || app.drag.is_some()
            || app.retained.motion.is_some()
            || app.epoch != epoch
            || scene.revision != revision
            || app.displayed != Some((epoch, revision, false))
            || !wyndlet_surface::spatial_clip::mouse_advertised(scene)
        {
            return None;
        }
        let node16 = u16::try_from(node).ok()?;
        let canvas = crate::spatial_drag::canvas_at(scene, node, solid, camera, cursor)?;
        let event = RootInput::Mouse {
            node: node16,
            click,
            client: cursor.to_array(),
            canvas,
            modifiers,
        };
        event.valid().then_some((revision, event))
    }
    pub(crate) fn mouse_edges_enabled(&self, hit: Hit) -> bool {
        let Part::Spatial {
            epoch,
            revision,
            node,
        } = hit.part
        else {
            return false;
        };
        self.get(hit.app).is_some_and(|app| {
            app.root.cog == Cog::MediaSlide
                && app.epoch == epoch
                && app.scene.as_ref().is_some_and(|scene| {
                    scene.revision == revision
                        && u16::try_from(node).is_ok()
                        && scene.actionable(Command { revision, node })
                        && wyndlet_surface::spatial_clip::mouse_edges_advertised(scene)
                })
        })
    }
    pub(crate) fn button_control(
        &mut self,
        hit: Hit,
        solid: &GlobalTransform,
        camera: (&Camera, &GlobalTransform),
        cursor: Vec2,
        modifiers: u8,
        phase: pointer::MousePhase,
    ) -> bool {
        if !self.mouse_edges_enabled(hit) {
            return false;
        }
        let Some(app) = self.get_mut(hit.app) else {
            return false;
        };
        let Some((
            revision,
            RootInput::Mouse {
                node,
                client,
                canvas,
                ..
            },
        )) = Self::mouse_event(app, hit, solid, camera, cursor, modifiers, false)
        else {
            return false;
        };
        if phase.down() {
            if app.ordinary_press.is_some() {
                return false;
            }
        } else if !phase.up() || !app.ordinary_press.is_some_and(|(old, event)| {
            old == hit
                && matches!(event,RootInput::MouseEdge {phase:p,..} if p.button()==phase.button())
        }) {
            return false;
        }
        let event = RootInput::MouseEdge {
            node,
            phase,
            client,
            canvas,
            modifiers,
        };
        if !app.worker.as_ref().is_some_and(|w| {
            w.tx.try_send(Request::Input(InputFrame { revision, event }))
                .is_ok()
        }) {
            return false;
        }
        app.input.clear();
        if phase.down() {
            app.ordinary_press = Some((hit, event));
        } else {
            app.ordinary_press = None;
            app.busy = true;
        }
        true
    }
    pub(crate) fn click_control(
        &mut self,
        hit: Hit,
        solid: &GlobalTransform,
        camera: (&Camera, &GlobalTransform),
        cursor: Vec2,
        modifiers: u8,
    ) -> bool {
        let Some(app) = self.get_mut(hit.app) else {
            return false;
        };
        let Some((revision, event)) =
            Self::mouse_event(app, hit, solid, camera, cursor, modifiers, true)
        else {
            return false;
        };
        if app.worker.as_ref().is_some_and(|w| {
            w.tx.try_send(Request::Input(InputFrame { revision, event }))
                .is_ok()
        }) {
            app.input.clear();
            app.busy = true;
            true
        } else {
            false
        }
    }
    pub(crate) fn hover_control(
        &mut self,
        hit: Option<(Hit, &GlobalTransform)>,
        camera: (&Camera, &GlobalTransform),
        cursor: Option<Vec2>,
        modifiers: u8,
    ) {
        for id in COG_SHELLS {
            let Some(app) = self.get_mut(id) else {
                continue;
            };
            if app.ordinary_press.is_some()
                || app.busy
                || app.failed
                || app.drag.is_some()
                || app.retained.motion.is_some()
                || !app.input.is_empty()
            {
                continue;
            }
            let Some(scene) = app.scene.as_ref() else {
                continue;
            };
            if !wyndlet_surface::spatial_clip::mouse_advertised(scene)
                || app.displayed != Some((app.epoch, scene.revision, false))
            {
                continue;
            }
            let next = hit
                .filter(|(h, _)| h.app == id)
                .zip(cursor)
                .and_then(|((h, solid), p)| {
                    Self::mouse_event(app, h, solid, camera, p, modifiers, false)
                });
            let next = next.or_else(|| {
                let (
                    _,
                    RootInput::Mouse {
                        node,
                        client,
                        canvas,
                        ..
                    },
                ) = app.hover_sent?
                else {
                    return None;
                };
                (node != 0).then_some((
                    scene.revision,
                    RootInput::Mouse {
                        node: 0,
                        click: false,
                        client,
                        canvas,
                        modifiers,
                    },
                ))
            });
            let Some((revision, event)) = next else {
                continue;
            };
            if app.hover_sent == Some((revision, event)) {
                continue;
            }
            if app.worker.as_ref().is_some_and(|w| {
                w.tx.try_send(Request::Input(InputFrame { revision, event }))
                    .is_ok()
            }) {
                app.hover_sent = Some((revision, event));
            }
        }
    }
    pub(crate) fn begin_pointer(
        &mut self,
        hit: Hit,
        solid: &GlobalTransform,
        camera: (&Camera, &GlobalTransform),
        cursor: Vec2,
        modifiers: u8,
    ) -> bool {
        let Part::Spatial {
            epoch, revision, ..
        } = hit.part
        else {
            return false;
        };
        let Some(app) = self.get_mut(hit.app) else {
            return false;
        };
        if app.ordinary_press.is_some()
            || app.drag.is_some()
            || app.busy
            || app.failed
            || app.retained.motion.is_some()
            || app.epoch != epoch
            || app.displayed != Some((epoch, revision, false))
        {
            return false;
        }
        let Some(scene) = &app.scene else {
            return false;
        };
        app.input.clear();
        app.drag = Drag::begin(hit, scene, solid, camera, cursor, modifiers);
        app.drag.is_some()
    }
    fn captured(&mut self, hit: Hit) -> Option<&mut Drag> {
        self.get_mut(hit.app)?
            .drag
            .as_mut()
            .filter(|d| d.hit == hit && d.active())
    }
    pub(crate) fn move_pointer(
        &mut self,
        hit: Hit,
        camera: (&Camera, &GlobalTransform),
        cursor: Vec2,
        modifiers: u8,
        over: Option<Hit>,
    ) {
        if let Some(drag) = self.captured(hit) {
            drag.sample(camera, cursor, modifiers, false, same_control(hit, over));
        }
    }
    pub(crate) fn finish_pointer(
        &mut self,
        hit: Hit,
        camera: (&Camera, &GlobalTransform),
        cursor: Option<Vec2>,
        modifiers: u8,
        over: Option<Hit>,
    ) -> bool {
        let Some(drag) = self.captured(hit) else {
            return false;
        };
        if let Some(cursor) = cursor {
            drag.sample(camera, cursor, modifiers, true, same_control(hit, over));
            true
        } else {
            drag.cancel();
            false
        }
    }
    pub(crate) fn cancel_pointer(&mut self, hit: Hit) {
        if let Some(drag) = self.captured(hit) {
            drag.cancel();
        }
    }
    /// Only the rebuilt MediaSlide Cog opts in. Old timeline children retain
    /// their activation-only transport. Wheel targets are resolved from the
    /// actual ray hit, not from an arbitrary focused window.
    pub(crate) fn wheel_input(
        &mut self,
        hit: Hit,
        mode: DeltaMode,
        delta: [f32; 2],
        client: [f32; 2],
        modifiers: u8,
    ) -> bool {
        let Part::Spatial {
            epoch,
            revision,
            node,
        } = hit.part
        else {
            return false;
        };
        let Some(app) = self.get_mut(hit.app) else {
            return false;
        };
        if !app.accepts_root_input()
            || app.epoch != epoch
            || app.failed
            || app.drag.is_some()
            || app.displayed != Some((epoch, revision, false))
        {
            return false;
        }
        let region = if app.root.cog == Cog::MediaSlide {
            match node {
                200..=206 | 220..=226 | 240..=242 => ScrollRegion::Tree,
                21 | 100..=111 => ScrollRegion::Gallery,
                id if id == pointer::DRAG_CONTROL_BASE + 2 => ScrollRegion::Tree,
                id if id == pointer::DRAG_CONTROL_BASE + 3 => ScrollRegion::Gallery,
                _ => return false,
            }
        } else {
            match node {
                40..=45 => ScrollRegion::Tree,
                21 | 30..=35 | 1000..=100_000_059 => ScrollRegion::Gallery,
                id if id == pointer::DRAG_CONTROL_BASE + 16
                    || (pointer::DRAG_CONTROL_BASE + 20..=pointer::DRAG_CONTROL_BASE + 22)
                        .contains(&id) =>
                {
                    ScrollRegion::Gallery
                }
                id if (pointer::DRAG_CONTROL_BASE + 17..=pointer::DRAG_CONTROL_BASE + 19)
                    .contains(&id) =>
                {
                    ScrollRegion::Tree
                }
                _ => return false,
            }
        };
        app.queue_input(RootInput::Wheel {
            region,
            mode,
            delta,
            client,
            modifiers,
        });
        true
    }
    pub(crate) fn root_input_enabled(&self, id: AppId) -> bool {
        self.get(id)
            .is_some_and(|app| !app.failed && app.accepts_root_input())
    }
    /// Use the existing menu's close action, including with a surviving older
    /// child. Hold the dismissal until its latest scene is actually displayed.
    pub(crate) fn dismiss_popup(&mut self, id: AppId) -> bool {
        let Some(app) = self.get_mut(id) else {
            return false;
        };
        if app.root.cog != Cog::MediaSlide
            || app.failed
            || app.scene.as_ref().is_none_or(|scene| {
                !scene.actionable(Command {
                    revision: scene.revision,
                    node: 323,
                })
            })
        {
            return false;
        }
        app.input.clear();
        app.popup_dismiss = true;
        true
    }
    pub(crate) fn key_input(
        &mut self,
        id: AppId,
        key: NavigationKey,
        down: bool,
        repeat: bool,
        modifiers: u8,
    ) {
        let Some(app) = self.get_mut(id) else {
            return;
        };
        if !app.accepts_root_input()
            || app.failed
            || app.drag.is_some()
            || !app.displayed.is_some_and(|(epoch, revision, failed)| {
                epoch == app.epoch && revision > 0 && !failed
            })
        {
            return;
        }
        app.queue_input(RootInput::Key {
            key,
            down,
            repeat,
            modifiers,
        });
    }
    pub(crate) fn clear_input(&mut self) {
        for app in self.instances.iter_mut().flatten() {
            app.input.clear();
            app.cancel_ordinary();
            if app.busy || app.drag.is_some() || app.ordinary_press.is_some() {
                continue;
            }
            let Some(scene) = app.scene.as_ref() else {
                continue;
            };
            let Some((
                _,
                RootInput::Mouse {
                    node,
                    client,
                    canvas,
                    modifiers,
                    ..
                },
            )) = app.hover_sent
            else {
                continue;
            };
            if node == 0 || !wyndlet_surface::spatial_clip::mouse_advertised(scene) {
                continue;
            }
            let revision = scene.revision;
            let event = RootInput::Mouse {
                node: 0,
                click: false,
                client,
                canvas,
                modifiers,
            };
            if app.worker.as_ref().is_some_and(|w| {
                w.tx.try_send(Request::Input(InputFrame { revision, event }))
                    .is_ok()
            }) {
                app.hover_sent = Some((revision, event));
            }
        }
    }
    // Keep the original Files trace for single-Cog acceptance tools.
    pub(crate) fn trace(&self) -> (Option<u32>, u64, u64, usize, bool, bool) {
        self.get(AppId::Files)
            .map_or((None, 0, 0, 0, false, false), Instance::trace)
    }
    pub(crate) fn node_trace(&self) -> Vec<(u32, u16, u16, i8, bool, bool)> {
        self.get(AppId::Files)
            .map_or_else(Vec::new, Instance::node_trace)
    }
    pub(crate) fn group_trace(&self) -> Vec<(u32, u32, [i16; 3], [i8; 3])> {
        self.get(AppId::Files)
            .map_or_else(Vec::new, Instance::group_trace)
    }
    pub(crate) fn render_trace(&self) -> RenderTrace {
        self.get(AppId::Files)
            .map_or_else(RenderTrace::default, Instance::render_trace)
    }
    pub(crate) fn all_traces(
        &self,
    ) -> Vec<(
        usize,
        &'static str,
        (Option<u32>, u64, u64, usize, bool, bool),
    )> {
        COG_SHELLS
            .into_iter()
            .filter_map(|id| {
                self.get(id)
                    .map(|app| (id.index(), app.root.cog.endpoint(), app.trace()))
            })
            .collect()
    }
}
// Scene revisions advance during a drag; the epoch and node identity do not.
fn same_control(hit: Hit, over: Option<Hit>) -> bool {
    let Some(other) = over else {
        return false;
    };
    if hit.app != other.app {
        return false;
    }
    match (hit.part, other.part) {
        (
            Part::Spatial {
                epoch: a, node: x, ..
            },
            Part::Spatial {
                epoch: b, node: y, ..
            },
        ) => a == b && x == y,
        _ => false,
    }
}

pub(crate) fn update(
    mut apps: ResMut<SpatialApp>,
    model: Res<Model>,
    interaction: Res<crate::Interaction>,
    desk: Res<crate::keyboard_desk::KeyboardDesk>,
) {
    let quiet = interaction.grab.is_none()
        && interaction.press.held().is_none()
        && interaction.surface_press.is_none()
        && !desk.blocks_scene();
    for id in COG_SHELLS {
        if let Some(app) = apps.get_mut(id) {
            if !model.0.presented(id) || desk.blocks_scene() {
                app.input.clear();
            } else if model.0.focused() != Some(id) {
                app.input.retain(|e| !matches!(e, RootInput::Key { .. }));
            }
            if app.ordinary_press.is_some_and(|(hit, _)| {
                interaction.press.held() != Some(hit)
                    || !model.0.presented(id)
                    || desk.blocks_scene()
            }) {
                app.cancel_ordinary();
            }
            // No other revision-producing command may overtake a held press
            // or a cancellation which is waiting for queue space.
            let quiet = quiet && app.ordinary_press.is_none();
            if let Some(drag) = app.drag.as_mut() {
                // Early shortcut/focus-loss returns and lost releases clear
                // desktop capture. Never leave the child in a held state.
                if drag.active()
                    && (interaction.press.held() != Some(drag.hit)
                        || !model.0.presented(id)
                        || desk.blocks_scene())
                {
                    drag.cancel();
                }
            }
            update_instance(app, model.0.window(id).mode == Mode::Closed, quiet);
        }
    }
}
fn update_instance(app: &mut Instance, closed: bool, quiet: bool) {
    if closed {
        app.reset();
    }
    if app.worker.as_ref().is_some_and(Worker::is_stopping) {
        if app.worker.as_ref().is_some_and(Worker::finished) {
            app.worker = None;
        } else {
            return;
        }
    }
    if closed {
        return;
    }
    if app.worker.is_none() && !app.failed {
        let Some(epoch) = app.epoch.checked_add(1) else {
            app.failed = true;
            return;
        };
        match Worker::spawn(app.root.clone(), app.endpoint.clone(), app.profile.clone()) {
            Ok(worker) => {
                app.worker = Some(worker);
                app.epoch = epoch;
                app.busy = true;
            }
            Err(error) => {
                eprintln!("Spatial Cog launch: {error}");
                app.failed = true;
            }
        }
    }
    loop {
        let reply = match app.worker.as_ref() {
            Some(worker) => worker.rx.lock().expect("spatial receiver").try_recv(),
            None => break,
        };
        match reply {
            Ok(Reply::Started(pid)) => app.pid = Some(pid),
            Ok(Reply::Scene(scene)) => {
                if let Some(drag) = app.drag.as_mut() {
                    drag.acknowledge(&scene);
                }
                app.hover_reply = None;
                app.hover_retry = None;
                app.scene = Some(Arc::new(scene));
                app.busy = false;
            }
            Ok(Reply::Hover(reply)) => {
                let key = (app.epoch, reply.revision, reply.node);
                if app.hover_inflight.take() == Some(key)
                    && app
                        .scene
                        .as_ref()
                        .is_some_and(|s| s.revision == reply.revision)
                {
                    app.hover_retry = Some((key, Instant::now()));
                    if !reply.pending {
                        app.hover_reply = Some(reply);
                    }
                }
            }
            Ok(Reply::Failed) | Err(TryRecvError::Disconnected) => {
                app.clear(false);
                app.failed = true;
                break;
            }
            Err(TryRecvError::Empty) => break,
        }
    }
    // Dismissal wins over queued navigation. It is not rebased onto a new
    // item: only the dedicated live close control may receive this action.
    if app.popup_dismiss && !app.busy && !app.failed && app.drag.is_none() {
        let revision = app
            .scene
            .as_ref()
            .filter(|s| {
                s.actionable(Command {
                    revision: s.revision,
                    node: 323,
                })
            })
            .map(|s| s.revision);
        match revision {
            None => app.popup_dismiss = false,
            Some(revision) if quiet => {
                if app.activate(app.epoch, revision, 323) {
                    app.popup_dismiss = false;
                }
                return;
            }
            Some(_) => return,
        }
    }
    // Keep one request in flight. Stamp unsent events with the last acknowledged
    // revision, not the stale press revision. Retain the press-time geometry.
    // Polling and legacy activation cannot interleave with a captured stream.
    if let Some(drag) = app.drag.as_mut() {
        let mut discard = false;
        if !app.busy && !app.failed {
            if let Some(scene) = &app.scene {
                if let Some(frame) = drag.front(scene.revision) {
                    if !frame.admitted(scene) {
                        discard = true;
                    } else if app
                        .worker
                        .as_ref()
                        .is_some_and(|w| w.tx.try_send(Request::Pointer(frame)).is_ok())
                    {
                        drag.sent();
                        app.busy = true;
                    }
                } else if !drag.active() {
                    discard = true;
                }
            } else {
                discard = true;
            }
        }
        if discard {
            app.drag = None;
        }
        return;
    }
    // An older reattached process never receives the new packet format.
    if !app.accepts_root_input() {
        app.input.clear();
    }
    // Root input shares the existing single-in-flight request/revision rule.
    // Do not interleave it with a captured drag or legacy activation.
    if !app.input.is_empty() {
        if quiet && !app.busy && !app.failed {
            if let (Some(scene), Some(&event)) = (&app.scene, app.input.front()) {
                let frame = InputFrame {
                    revision: scene.revision,
                    event,
                };
                if app
                    .worker
                    .as_ref()
                    .is_some_and(|w| w.tx.try_send(Request::Input(frame)).is_ok())
                {
                    app.input.pop_front();
                    app.input_reply = scene.revision.checked_add(1);
                    app.busy = true;
                }
            }
        }
        return;
    }
    // Only an opt-in Cog advertises the non-actionable polling sentinel.
    // Smooth MediaSlide scrolling is already time-eased by the child. Request
    // snapshots at up to 30Hz without also starting compositor interpolation.
    let scrolling = app.root.cog == Cog::MediaSlide
        && app.scene.as_ref().is_some_and(|s| {
            s.nodes.iter().any(|n| {
                n.id == wire::POLL_NODE && !n.actionable && n.label.starts_with("SCROLLING - ")
            })
        });
    let interval = Duration::from_millis(if scrolling { 33 } else { 100 });
    if quiet
        && !app.busy
        && !app.failed
        && app.retained.motion.is_none()
        && app.last_poll.elapsed() >= interval
    {
        if let Some(scene) = &app.scene {
            let revision = scene.revision;
            if scene
                .nodes
                .iter()
                .any(|n| n.id == wire::POLL_NODE && !n.actionable)
                && app.displayed == Some((app.epoch, revision, false))
            {
                if app.worker.as_ref().is_some_and(|w| {
                    w.tx.try_send(Request::Activation(Command {
                        revision,
                        node: wire::POLL_NODE,
                    }))
                    .is_ok()
                }) {
                    if scrolling
                        || scene
                            .nodes
                            .iter()
                            .any(|n| n.id == wire::POLL_NODE && n.label.starts_with("PREVIEWS - "))
                    {
                        app.input_reply = revision.checked_add(1);
                    }
                    app.last_poll = Instant::now();
                    app.busy = true;
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Visual {
    center: Vec3,
    size: Vec3,
    rotation: Quat,
    kind: VisualKind,
}
#[derive(Clone, Copy)]
enum VisualKind {
    Solid,
    Label { count: usize, preview: bool },
    Image { aspect: f32 },
    TimelineRuler,
}
impl Visual {
    #[cfg(test)]
    fn from_node(node: &Node, parent: Rigid, kind: VisualKind) -> Self {
        Self::from_pose(Pose::from_node(node, parent), kind)
    }
    fn from_pose(pose: Pose, kind: VisualKind) -> Self {
        let [x, y, z] = pose.orientation.axes.map(Vec3::from_array);
        Self {
            center: Vec3::from_array(pose.center),
            size: Vec3::from_array(pose.extent) * 2.,
            rotation: Quat::from_mat3(&Mat3::from_cols(x, y, z)).normalize(),
            kind,
        }
    }
    fn transform(self, layout: WindowLayout) -> Transform {
        // Use one uniform logical unit for all three dimensions. Nonuniform
        // X/Y scaling would shear pitched groups and invalidate the box test.
        let unit = (layout.content_width / f32::from(wire::WIDTH))
            .min(layout.content_height / f32::from(wire::HEIGHT));
        let center = Vec3::new(layout.center_x, layout.screen_y(), 0.164) + self.center * unit;
        let [width, height, depth] = (self.size * unit).to_array();
        let (offset, scale) = match self.kind {
            VisualKind::Solid => (Vec3::ZERO, Vec3::new(width, height, depth)),
            VisualKind::Label { count, preview } => {
                let scale = (width * 0.9 / (count.max(1) as f32 * 0.06))
                    .min(height * (if preview { 0.24 } else { 0.66 }) / 0.07)
                    .min(2.6);
                (
                    Vec3::new(
                        0.,
                        if preview { -height * 0.35 } else { 0. },
                        depth / 2. + 0.009,
                    ),
                    Vec3::splat(scale),
                )
            }
            VisualKind::Image { aspect } => {
                let ih = (height * 0.68).min(width * 0.90 / aspect);
                (
                    Vec3::new(0., height * 0.10, depth / 2. + 0.003),
                    Vec3::new(ih * aspect, ih, 1.),
                )
            }
            // Ruler coordinates must align with event positions across the
            // entire timeline, not the aspect-fitted gallery image region.
            VisualKind::TimelineRuler => (
                Vec3::new(0., 0., depth / 2. + 0.003),
                Vec3::new(width, height * 0.68, 1.),
            ),
        };
        Transform::from_translation(center + self.rotation * offset)
            .with_rotation(self.rotation)
            .with_scale(scale)
    }
}

// Retention is scoped to one connection epoch. This marker also keeps the
// system's mutable Transform query disjoint from every other visual subsystem.
#[derive(Component)]
pub(crate) struct SpatialVisual;

struct SharedAssets {
    cube: Handle<Mesh>,
    quad: Handle<Mesh>,
    white: Handle<StandardMaterial>,
}
struct RetainedNode {
    solid: Entity,
    material: Handle<StandardMaterial>,
    label: Option<Entity>,
    label_source: Option<Handle<Mesh>>,
    preview: Option<Entity>,
    clip: Option<wyndlet_surface::spatial_clip::ClipRect>,
    label_style: VisualKind,
    preview_style: Option<VisualKind>,
}
impl RetainedNode {
    fn update_clip(
        &self,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
        assets: &SharedAssets,
        pose: Pose,
        layout: WindowLayout,
    ) {
        let mut update = |entity, source: &Handle<Mesh>, kind, solid| {
            crate::spatial_clip::apply(
                commands,
                meshes,
                entity,
                source,
                visual_transform(pose, kind, layout),
                layout,
                self.clip,
                solid,
            );
        };
        update(self.solid, &assets.cube, VisualKind::Solid, true);
        if let Some((entity, source)) = self.label.zip(self.label_source.as_ref()) {
            update(entity, source, self.label_style, false);
        }
        if let Some((entity, kind)) = self.preview.zip(self.preview_style) {
            update(entity, &assets.quad, kind, false);
        }
    }
    fn despawn(self, commands: &mut Commands) {
        commands.entity(self.solid).despawn();
        if let Some(entity) = self.label {
            commands.entity(entity).despawn();
        }
        if let Some(entity) = self.preview {
            commands.entity(entity).despawn();
        }
    }
}
struct ActiveMotion {
    plan: SceneMotion,
    progress: Progress,
}
#[derive(Default)]
struct RetainedScene {
    assets: Option<SharedAssets>,
    objects: BTreeMap<u32, RetainedNode>,
    // Shared ownership of validated snapshots avoids duplicating preview buffers.
    previous: Option<Arc<Scene>>,
    target_poses: BTreeMap<u32, Pose>,
    last_layout: Option<WindowLayout>,
    motion: Option<ActiveMotion>,
    created: u64,
    removed: u64,
    label_uploads: u64,
    preview_uploads: u64,
    motion_frames: u64,
    completed_motions: u64,
    bounds_fallbacks: u64,
}
#[derive(Default, serde::Serialize)]
pub(crate) struct RenderTrace {
    solids: usize,
    created: u64,
    removed: u64,
    label_uploads: u64,
    preview_uploads: u64,
    motion_frames: u64,
    completed_motions: u64,
    bounds_fallbacks: u64,
    animating: bool,
}
fn solid_colour(node: &Node) -> Color {
    let [r, g, b] = node.colour.map(|n| f32::from(n) / 255.);
    let shade = if node.actionable { 1. } else { 0.72 };
    Color::srgb(r * shade, g * shade, b * shade)
}
fn preview_material(
    preview: &Preview,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
) -> Handle<StandardMaterial> {
    let image = images.add(Image::new(
        Extent3d {
            width: u32::from(preview.width),
            height: u32::from(preview.height),
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        preview.rgba.clone(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    ));
    materials.add(StandardMaterial {
        base_color_texture: Some(image),
        unlit: true,
        ..default()
    })
}
fn visual_transform(pose: Pose, kind: VisualKind, layout: WindowLayout) -> Transform {
    Visual::from_pose(pose, kind).transform(layout)
}
fn label_kind(node: &Node) -> VisualKind {
    VisualKind::Label {
        count: node.label.len(),
        preview: node.preview.is_some(),
    }
}
fn image_kind(preview: &Preview) -> VisualKind {
    VisualKind::Image {
        aspect: f32::from(preview.width) / f32::from(preview.height),
    }
}
fn node_image_kind(node: &Node, preview: &Preview) -> VisualKind {
    if node.id == pointer::DRAG_CONTROL_BASE + 16 {
        VisualKind::TimelineRuler
    } else {
        image_kind(preview)
    }
}

// Passive host-local decoration: no Hit, no revision or scene-node budget.
// HPR1 may enrich the current admitted card without replacing its scene.
type TooltipKey = (u64, u64, u16);
type TooltipCandidate = (TooltipKey, [f32; 2], [f32; 2]);
#[derive(Default)]
struct HoverTooltip {
    dwell: wyndlet_surface::spatial_controls::HoverDwell3D<TooltipKey>,
    shown: Option<(TooltipKey, WindowLayout, bool)>,
    entities: Vec<Entity>,
}
impl HoverTooltip {
    fn hide(&mut self, commands: &mut Commands) {
        for entity in self.entities.drain(..) {
            commands.entity(entity).despawn();
        }
        self.shown = None;
    }
    fn update(
        &mut self,
        commands: &mut Commands,
        candidate: Option<TooltipCandidate>,
        scene: Option<&Scene>,
        rich: Option<&hover::HoverReply>,
        root: Option<Entity>,
        layout: WindowLayout,
        assets: Option<&SharedAssets>,
        now: Instant,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
        images: &mut Assets<Image>,
    ) {
        let ready = self.dwell.observe(
            candidate.map(|(key, client, _)| (key, client)),
            now,
            Duration::from_millis(450),
            4.,
        );
        let Some((key, _, anchor)) = candidate.filter(|_| ready) else {
            self.hide(commands);
            return;
        };
        let Some((root, assets)) = root.zip(assets) else {
            self.hide(commands);
            return;
        };
        let Some(node) = scene
            .filter(|s| s.revision == key.1)
            .and_then(|s| s.nodes.iter().find(|n| n.id == u32::from(key.2)))
        else {
            self.hide(commands);
            return;
        };
        let rich = rich.filter(|r| r.matches(key.1, key.2) && !r.pending);
        if self.shown == Some((key, layout, rich.is_some())) {
            return;
        }
        self.hide(commands);
        let preview = rich
            .and_then(|r| r.preview.as_ref())
            .or(node.preview.as_ref());
        let size = match (rich.is_some(), preview.is_some()) {
            (true, true) => [440, 320],
            (true, false) => [440, 96],
            (false, true) => [340, 228],
            (false, false) => [340, 48],
        };
        let Some(popup) =
            wyndlet_surface::spatial_controls::Popover3D::place(anchor, [10, 8, 980, 542], size)
        else {
            return;
        };
        let [x, y, w, h] = popup.bounds().map(f32::from);
        // Keep the decoration at the front of the existing Cog volume.
        let pose = Pose {
            center: [x + w / 2. - 500., 280. - y - h / 2., 174.],
            orientation: Rigid::IDENTITY,
            extent: [w / 2., h / 2., 4.],
        };
        let material = materials.add(StandardMaterial {
            base_color: Color::srgb(0.08, 0.14, 0.19),
            unlit: true,
            ..default()
        });
        self.entities.push(
            commands
                .spawn((
                    Name::new("Spatial hover popover"),
                    Mesh3d(assets.cube.clone()),
                    MeshMaterial3d(material),
                    visual_transform(pose, VisualKind::Solid, layout),
                    ChildOf(root),
                    NotShadowCaster,
                    NotShadowReceiver,
                ))
                .id(),
        );
        if let Some(r) = rich {
            // Separate filename and metadata faces below the image.
            for (line, text) in [&r.name, &r.details].into_iter().enumerate() {
                if text.is_empty() {
                    continue;
                }
                let mut row = pose;
                row.center[1] = pose.center[1] - h / 2. + (if line == 0 { 54. } else { 22. });
                row.extent[1] = 13.;
                let mesh = meshes.add(crate::geometry::lettering(text, 0.01, 0.004));
                self.entities.push(
                    commands
                        .spawn((
                            Name::new("Spatial hover metadata"),
                            Mesh3d(mesh),
                            MeshMaterial3d(assets.white.clone()),
                            visual_transform(
                                row,
                                VisualKind::Label {
                                    count: text.len(),
                                    preview: false,
                                },
                                layout,
                            ),
                            ChildOf(root),
                            NotShadowCaster,
                            NotShadowReceiver,
                        ))
                        .id(),
                );
            }
        } else if !node.label.is_empty() {
            let mesh = meshes.add(crate::geometry::lettering(&node.label, 0.01, 0.004));
            self.entities.push(
                commands
                    .spawn((
                        Name::new("Spatial hover label"),
                        Mesh3d(mesh),
                        MeshMaterial3d(assets.white.clone()),
                        visual_transform(pose, label_kind(node), layout),
                        ChildOf(root),
                        NotShadowCaster,
                        NotShadowReceiver,
                    ))
                    .id(),
            );
        }
        if let Some(preview) = preview {
            let material = preview_material(preview, materials, images);
            self.entities.push(
                commands
                    .spawn((
                        Name::new("Spatial hover image"),
                        Mesh3d(assets.quad.clone()),
                        MeshMaterial3d(material),
                        visual_transform(pose, image_kind(preview), layout),
                        ChildOf(root),
                        NotShadowCaster,
                        NotShadowReceiver,
                    ))
                    .id(),
            );
        }
        self.shown = Some((key, layout, rich.is_some()));
    }
}
impl Instance {
    fn tooltip_candidate(
        &self,
        id: AppId,
        interaction: &crate::Interaction,
    ) -> Option<TooltipCandidate> {
        if self.root.cog != Cog::MediaSlide
            || self.failed
            || self.busy
            || self.drag.is_some()
            || self.ordinary_press.is_some()
            || self.popup_dismiss
            || !self.input.is_empty()
            || self.retained.motion.is_some()
            || interaction.grab.is_some()
            || interaction.press.held().is_some()
            || interaction.surface_press.is_some()
        {
            return None;
        }
        let scene = self.scene.as_ref()?;
        if self.displayed != Some((self.epoch, scene.revision, false))
            || scene.nodes.iter().any(|n| n.id == 323 && n.actionable)
        {
            return None;
        }
        let (
            revision,
            RootInput::Mouse {
                node,
                click: false,
                client,
                canvas,
                ..
            },
        ) = self.hover_sent?
        else {
            return None;
        };
        if revision != scene.revision
            || !(100..=111).contains(&node) && !(200..=206).contains(&node)
        {
            return None;
        }
        if interaction.hovered
            != Some(Hit {
                app: id,
                part: Part::Spatial {
                    epoch: self.epoch,
                    revision,
                    node: u32::from(node),
                },
            })
        {
            return None;
        }
        // Reject stale hover samples if the queue was full or input lost focus.
        if interaction
            .pointer
            .cursor()?
            .distance(Vec2::from_array(client))
            > 0.5
        {
            return None;
        }
        let card = scene
            .nodes
            .iter()
            .find(|n| n.id == u32::from(node) && n.actionable)?;
        if card.label.is_empty() && card.preview.is_none() {
            return None;
        }
        Some(((self.epoch, revision, node), client, canvas))
    }
}

impl RetainedScene {
    fn reset(&mut self, commands: &mut Commands) {
        self.removed += self.objects.len() as u64;
        for (_, node) in std::mem::take(&mut self.objects) {
            node.despawn(commands);
        }
        self.previous = None;
        self.target_poses.clear();
        self.last_layout = None;
        self.motion = None;
    }
    fn install(
        &mut self,
        commands: &mut Commands,
        root: Entity,
        id: AppId,
        target: (u64, u64, bool),
        scene: Option<Arc<Scene>>,
        layout: WindowLayout,
        seconds: f32,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
        images: &mut Assets<Image>,
    ) {
        let assets = self.assets.get_or_insert_with(|| SharedAssets {
            cube: meshes.add(Cuboid::new(1., 1., 1.)),
            quad: meshes.add(Rectangle::new(1., 1.)),
            white: materials.add(StandardMaterial {
                base_color: Color::srgb(0.94, 0.97, 1.),
                unlit: true,
                ..default()
            }),
        });
        let previous = self.previous.take();
        let fallback = Node {
            id: 1,
            parent: 0,
            actionable: false,
            rect: [40, 180, 920, 140],
            depth: 20,
            elevation: 3,
            yaw: 0,
            colour: [45, 63, 80],
            label: if target.2 {
                "FAILED - CLOSE AND REOPEN".into()
            } else {
                "LOADING INTERFACE".into()
            },
            preview: None,
        };
        let nodes = scene
            .as_ref()
            .map_or(std::slice::from_ref(&fallback), |s| s.nodes.as_slice());
        let previous_nodes = previous
            .as_ref()
            .map(|s| {
                s.nodes
                    .iter()
                    .map(|n| (n.id, n))
                    .collect::<BTreeMap<_, _>>()
            })
            .unwrap_or_default();
        use wyndlet_surface::spatial_clip::ClipSet;
        let clips = scene
            .as_ref()
            .map(|s| ClipSet::from_groups(&s.groups).expect("validated viewport metadata"))
            .unwrap_or_default();
        let previous_clips = previous.as_ref().is_some_and(|s| {
            s.groups
                .iter()
                .any(|g| wyndlet_surface::spatial_clip::is_marker(g.id))
        });
        // A moving viewport and pose must use the exact same clipping planes.
        // Scroll snapshots already carry child-side easing; do not independently
        // interpolate clipped geometry in the compositor.
        self.motion = if seconds > 0.0 && clips.is_empty() && !previous_clips {
            previous
                .as_ref()
                .zip(scene.as_ref())
                .and_then(|(from, to)| SceneMotion::between(from, to))
                .map(|plan| ActiveMotion {
                    plan,
                    progress: Progress::new(seconds),
                })
        } else {
            None
        };
        let transforms = scene
            .as_ref()
            .map(|s| s.transforms().expect("validated scene graph"));
        self.target_poses = nodes
            .iter()
            .map(|node| {
                let parent = if node.parent == 0 {
                    Rigid::IDENTITY
                } else {
                    transforms.as_ref().expect("scene graph")[&node.parent]
                };
                (node.id, Pose::from_node(node, parent))
            })
            .collect();
        // Start newly created faces at the exact same sampled pose as the
        // retained solid. No one-frame jumps caused by deferred ECS commands.
        let initial_poses = self
            .motion
            .as_ref()
            .and_then(|motion| motion.plan.sample(0.));
        let poses = initial_poses.as_ref().unwrap_or(&self.target_poses);
        let ids = nodes.iter().map(|n| n.id).collect::<BTreeSet<_>>();
        let mut removed = 0;
        self.objects.retain(|id, node| {
            if ids.contains(id) {
                true
            } else {
                commands.entity(node.solid).despawn();
                if let Some(entity) = node.label {
                    commands.entity(entity).despawn();
                }
                if let Some(entity) = node.preview {
                    commands.entity(entity).despawn();
                }
                removed += 1;
                false
            }
        });
        self.removed += removed;
        for node in nodes {
            let pose = poses[&node.id];
            let old = previous_nodes.get(&node.id).copied();
            let hit = Hit {
                app: id,
                part: Part::Spatial {
                    epoch: target.0,
                    revision: target.1,
                    node: node.id,
                },
            };
            let retained = match self.objects.entry(node.id) {
                std::collections::btree_map::Entry::Occupied(entry) => {
                    let retained = entry.into_mut();
                    // Keep the actual ECS entity even when its pose, colour or
                    // action revision changes. The current Hit still occludes
                    // other controls even if this particular node is disabled.
                    commands.entity(retained.solid).insert(hit);
                    if old
                        .is_none_or(|n| n.colour != node.colour || n.actionable != node.actionable)
                    {
                        if let Some(mut material) = materials.get_mut(&retained.material) {
                            material.base_color = solid_colour(node);
                        }
                    }
                    retained
                }
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let material = materials.add(StandardMaterial {
                        base_color: solid_colour(node),
                        perceptual_roughness: 0.72,
                        ..default()
                    });
                    let solid = commands
                        .spawn((
                            Name::new("Spatial app solid"),
                            Mesh3d(assets.cube.clone()),
                            MeshMaterial3d(material.clone()),
                            visual_transform(pose, VisualKind::Solid, layout),
                            SpatialVisual,
                            ChildOf(root),
                            hit,
                        ))
                        .id();
                    self.created += 1;
                    entry.insert(RetainedNode {
                        solid,
                        material,
                        label: None,
                        label_source: None,
                        preview: None,
                        clip: None,
                        label_style: label_kind(node),
                        preview_style: None,
                    })
                }
            };
            retained.label_style = label_kind(node);
            retained.preview_style = node
                .preview
                .as_ref()
                .map(|preview| node_image_kind(node, preview));
            if node.label.is_empty() {
                retained.label_source = None;
                if let Some(entity) = retained.label.take() {
                    commands.entity(entity).despawn();
                }
            } else if retained.label.is_none() || old.is_none_or(|n| n.label != node.label) {
                let mesh = meshes.add(crate::geometry::lettering(&node.label, 0.01, 0.004));
                retained.label_source = Some(mesh.clone());
                self.label_uploads += 1;
                if let Some(entity) = retained.label {
                    commands.entity(entity).insert(Mesh3d(mesh));
                } else {
                    retained.label = Some(
                        commands
                            .spawn((
                                Name::new("Spatial app extruded label"),
                                Mesh3d(mesh),
                                MeshMaterial3d(assets.white.clone()),
                                visual_transform(pose, label_kind(node), layout),
                                SpatialVisual,
                                ChildOf(root),
                                NotShadowCaster,
                                NotShadowReceiver,
                            ))
                            .id(),
                    );
                }
            }
            if let Some(preview) = &node.preview {
                if retained.preview.is_none()
                    || old.is_none_or(|n| n.preview.as_ref() != Some(preview))
                {
                    let material = preview_material(preview, materials, images);
                    self.preview_uploads += 1;
                    if let Some(entity) = retained.preview {
                        commands.entity(entity).insert(MeshMaterial3d(material));
                    } else {
                        retained.preview = Some(
                            commands
                                .spawn((
                                    Name::new("Spatial app preview face"),
                                    Mesh3d(assets.quad.clone()),
                                    MeshMaterial3d(material),
                                    visual_transform(pose, node_image_kind(node, preview), layout),
                                    SpatialVisual,
                                    ChildOf(root),
                                    NotShadowCaster,
                                    NotShadowReceiver,
                                ))
                                .id(),
                        );
                    }
                }
            } else if let Some(entity) = retained.preview.take() {
                commands.entity(entity).despawn();
            }
            let next_clip = clips.for_parent(node.parent);
            let was_clipped = retained.clip.is_some();
            retained.clip = next_clip;
            if was_clipped || next_clip.is_some() {
                retained.update_clip(commands, meshes, assets, pose, layout);
            }
        }
        self.previous = scene;
    }
    fn animate(
        &mut self,
        delta: f32,
        installed: bool,
        layout: WindowLayout,
        visuals: &mut Query<&mut Transform, With<SpatialVisual>>,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
    ) {
        if !installed && self.motion.is_none() && self.last_layout == Some(layout) {
            return;
        }
        let resized = self.last_layout != Some(layout);
        self.last_layout = Some(layout);
        let mut sample = None;
        if let Some(motion) = &mut self.motion {
            // Installation uses fraction zero; the next update advances it.
            // This aligns deferred new faces with existing entities.
            if !installed {
                motion.progress.advance(delta);
            }
            if motion.progress.finished() {
                self.completed_motions += 1;
                self.motion = None;
            } else {
                sample = motion.plan.sample(smoothstep(motion.progress.fraction()));
                if sample.is_some() {
                    self.motion_frames += 1;
                } else {
                    self.bounds_fallbacks += 1;
                    self.motion = None;
                }
            }
        }
        let poses = sample.as_ref().unwrap_or(&self.target_poses);
        let mut apply = |entity, next: Transform| {
            if let Ok(mut current) = visuals.get_mut(entity) {
                if *current != next {
                    *current = next;
                }
            }
        };
        for (id, node) in &self.objects {
            let Some(&pose) = poses.get(id) else {
                continue;
            };
            apply(
                node.solid,
                visual_transform(pose, VisualKind::Solid, layout),
            );
            if let Some(entity) = node.label {
                apply(entity, visual_transform(pose, node.label_style, layout));
            }
            if let Some((entity, kind)) = node.preview.zip(node.preview_style) {
                apply(entity, visual_transform(pose, kind, layout));
            }
            if resized && !installed && node.clip.is_some() {
                if let Some(assets) = &self.assets {
                    node.update_clip(commands, meshes, assets, pose, layout);
                }
            }
        }
    }
}

pub(crate) fn sync(
    mut commands: Commands,
    mut apps: ResMut<SpatialApp>,
    presentation: Res<Presentation>,
    interaction: Res<crate::Interaction>,
    capture: Res<crate::app_input::Capture>,
    desk: Res<crate::keyboard_desk::KeyboardDesk>,
    settings: Res<crate::theme::ThemeConfig>,
    time: Res<Time>,
    roots: Query<(Entity, &WindowRoot)>,
    mut visuals: Query<&mut Transform, With<SpatialVisual>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    for id in COG_SHELLS {
        let Some(app) = apps.get_mut(id) else {
            continue;
        };
        let layout = presentation.window(id).current.layout;
        let revision = app.scene.as_ref().map_or(0, |s| s.revision);
        let target = (app.epoch, revision, app.failed);
        let installed = app.displayed != Some(target);
        if installed {
            let Some(root) = roots
                .iter()
                .find_map(|(entity, root)| (root.0 == id).then_some(entity))
            else {
                continue;
            };
            // No ECS identity may carry across a disconnected epoch or a loading
            // placeholder. Only consecutive live snapshots reuse scene objects.
            if !app.displayed.is_some_and(|(epoch, old_revision, failed)| {
                epoch == target.0
                    && old_revision != 0
                    && revision != 0
                    && !failed
                    && !target.2
                    && old_revision.checked_add(1) == Some(revision)
            }) {
                app.retained.reset(&mut commands);
            }
            // Track the slider directly while the pointer is captured; repeatedly
            // restarting an easing animation would lag behind the physical hand.
            let seconds = if app.drag.is_some() || app.input_reply.is_some() {
                0.
            } else {
                settings.motion.transition_seconds
            };
            if app.input_reply == Some(revision) {
                app.input_reply = None;
            }
            app.retained.install(
                &mut commands,
                root,
                id,
                target,
                app.scene.clone(),
                layout,
                seconds,
                &mut meshes,
                &mut materials,
                &mut images,
            );
            app.displayed = Some(target);
        }
        app.retained.animate(
            time.delta_secs(),
            installed,
            layout,
            &mut visuals,
            &mut commands,
            &mut meshes,
        );
        let candidate = if presentation.window(id).interactive()
            && !capture.blocks_shortcuts()
            && !desk.blocks_scene()
        {
            app.tooltip_candidate(id, &interaction)
        } else {
            None
        };
        let root = roots
            .iter()
            .find_map(|(entity, root)| (root.0 == id).then_some(entity));
        if app
            .hover_reply
            .as_ref()
            .is_some_and(|r| !candidate.is_some_and(|(key, _, _)| r.matches(key.1, key.2)))
        {
            app.hover_reply = None;
        }
        let now = Instant::now();
        app.tooltip.update(
            &mut commands,
            candidate,
            app.scene.as_deref(),
            app.hover_reply.as_ref(),
            root,
            layout,
            app.retained.assets.as_ref(),
            now,
            &mut meshes,
            &mut materials,
            &mut images,
        );
        // Request only after dwell, one at a time. Pending cache jobs return
        // promptly; retry no more often than four times per second.
        if let Some((key, _, _)) = app.tooltip.shown {
            if app.hover_reply.is_none()
                && app.hover_inflight.is_none()
                && app.scene.as_ref().is_some_and(|s| hover::advertised(s))
                && app.hover_retry.is_none_or(|(old, t)| {
                    old != key || now.saturating_duration_since(t) >= Duration::from_millis(250)
                })
                && app
                    .worker
                    .as_ref()
                    .is_some_and(|w| w.tx.try_send(hover::request(key.1, key.2)).is_ok())
            {
                app.hover_inflight = Some(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn solid_geometry_has_depth_and_rotation_at_every_shell_size() {
        let node = Node {
            id: 1,
            parent: 0,
            actionable: true,
            rect: [100, 100, 150, 120],
            depth: 20,
            elevation: 25,
            yaw: 15,
            colour: [90, 130, 160],
            label: "FILE".into(),
            preview: None,
        };
        let layout = wyndlet_core::Desktop::default().layout(AppId::Files);
        let solid = Visual::from_node(&node, Rigid::IDENTITY, VisualKind::Solid).transform(layout);
        assert!(solid.scale.z > 0.0);
        assert!(solid.translation.z > 0.164);
        assert_ne!(solid.rotation, Quat::IDENTITY);
        let text = Visual::from_node(
            &node,
            Rigid::IDENTITY,
            VisualKind::Label {
                count: 4,
                preview: false,
            },
        )
        .transform(layout);
        assert!(
            (text.translation - solid.translation).dot(solid.rotation * Vec3::Z)
                > solid.scale.z / 2.
        );
    }
    #[test]
    fn descendants_and_faces_share_resolved_group_pose() {
        let node = Node {
            id: 1,
            parent: 2,
            actionable: true,
            rect: [300, 200, 150, 120],
            depth: 20,
            elevation: 25,
            yaw: 0,
            colour: [90, 130, 160],
            label: "FILE".into(),
            preview: None,
        };
        let layout = wyndlet_core::Desktop::default().layout(AppId::Files);
        let parent = Rigid::rotation([0, 12, 0]).at([0., 0., 40.], [0., 0., 15.]);
        let child = Rigid::IDENTITY.at([0.; 3], [0., 0., 18.]);
        let pose = parent.compose(child);
        let solid = Visual::from_node(&node, pose, VisualKind::Solid).transform(layout);
        let text = Visual::from_node(
            &node,
            pose,
            VisualKind::Label {
                count: 4,
                preview: false,
            },
        )
        .transform(layout);
        let image =
            Visual::from_node(&node, pose, VisualKind::Image { aspect: 1.5 }).transform(layout);
        let normal = solid.rotation * Vec3::Z;
        assert_eq!(solid.rotation, text.rotation);
        assert_eq!(solid.rotation, image.rotation);
        assert!((text.translation - solid.translation).dot(normal) > solid.scale.z / 2.);
        assert!((image.translation - solid.translation).dot(normal) > solid.scale.z / 2.);
        assert!(
            solid.translation.z
                > Visual::from_node(&node, Rigid::IDENTITY, VisualKind::Solid)
                    .transform(layout)
                    .translation
                    .z
        );
    }

    #[test]
    fn retained_scene_reuses_entities_and_uploads_only_changed_faces() {
        use bevy::ecs::world::CommandQueue;
        let mut world = World::new();
        let root = world
            .spawn((Transform::default(), Visibility::default()))
            .id();
        let mut meshes = Assets::<Mesh>::default();
        let mut materials = Assets::<StandardMaterial>::default();
        let mut images = Assets::<Image>::default();
        let mut renderer = RetainedScene::default();
        let layout = wyndlet_core::Desktop::default().layout(AppId::Files);
        let mut scene = Scene {
            revision: 1,
            groups: vec![],
            nodes: vec![Node {
                id: 1,
                parent: 0,
                actionable: true,
                rect: [200, 100, 150, 100],
                depth: 20,
                elevation: 25,
                yaw: 0,
                colour: [90, 130, 160],
                label: "FILE".into(),
                preview: Some(Preview {
                    width: 1,
                    height: 1,
                    rgba: vec![1, 2, 3, 255],
                }),
            }],
        };
        let mut install = |renderer: &mut RetainedScene, world: &mut World, scene: &Scene| {
            scene.validate().unwrap();
            let mut queue = CommandQueue::default();
            renderer.install(
                &mut Commands::new(&mut queue, world),
                root,
                AppId::Files,
                (1, scene.revision, false),
                Some(Arc::new(scene.clone())),
                layout,
                0.28,
                &mut meshes,
                &mut materials,
                &mut images,
            );
            queue.apply(world);
        };
        install(&mut renderer, &mut world, &scene);
        let original = &renderer.objects[&1];
        let (solid, label, preview) = (
            original.solid,
            original.label.unwrap(),
            original.preview.unwrap(),
        );
        let label_mesh = world.get::<Mesh3d>(label).unwrap().0.clone();
        let preview_material = world
            .get::<MeshMaterial3d<StandardMaterial>>(preview)
            .unwrap()
            .0
            .clone();
        let solid_material = original.material.clone();
        scene.revision = 2;
        scene.nodes[0].elevation = 35;
        scene.nodes[0].colour = [50, 60, 70];
        install(&mut renderer, &mut world, &scene);
        let current = &renderer.objects[&1];
        assert_eq!(
            (current.solid, current.label, current.preview),
            (solid, Some(label), Some(preview))
        );
        assert_eq!(current.material, solid_material);
        assert_eq!(world.get::<Mesh3d>(label).unwrap().0, label_mesh);
        assert_eq!(
            world
                .get::<MeshMaterial3d<StandardMaterial>>(preview)
                .unwrap()
                .0,
            preview_material
        );
        assert_eq!(
            world.get::<Hit>(solid).unwrap().part,
            Part::Spatial {
                epoch: 1,
                revision: 2,
                node: 1
            }
        );
        assert_eq!(
            (
                renderer.created,
                renderer.removed,
                renderer.label_uploads,
                renderer.preview_uploads
            ),
            (1, 0, 1, 1)
        );
        assert!(renderer.motion.is_some());
        // Changing only the preview leaves the solid and label untouched.
        scene.revision = 3;
        scene.nodes[0].preview.as_mut().unwrap().rgba[0] = 9;
        install(&mut renderer, &mut world, &scene);
        assert_eq!(renderer.objects[&1].preview, Some(preview));
        assert_ne!(
            world
                .get::<MeshMaterial3d<StandardMaterial>>(preview)
                .unwrap()
                .0,
            preview_material
        );
        assert_eq!(world.get::<Mesh3d>(label).unwrap().0, label_mesh);
        assert_eq!(
            (
                renderer.created,
                renderer.removed,
                renderer.label_uploads,
                renderer.preview_uploads
            ),
            (1, 0, 1, 2)
        );
        assert!(renderer.motion.is_none());
        scene.revision = 4;
        scene.nodes[0].id = 2;
        scene.nodes[0].preview = None;
        install(&mut renderer, &mut world, &scene);
        assert!(!renderer.objects.contains_key(&1));
        assert!(world.get::<Hit>(solid).is_none());
        assert!(world.get::<Mesh3d>(label).is_none());
        assert!(world.get::<Mesh3d>(preview).is_none());
        assert_eq!((renderer.created, renderer.removed), (2, 1));
        // Reset on detach cannot resurrect old entity or hit identities.
        let mut queue = CommandQueue::default();
        let last = renderer.objects[&2].solid;
        renderer.reset(&mut Commands::new(&mut queue, &world));
        queue.apply(&mut world);
        assert!(renderer.objects.is_empty());
        assert!(world.get::<Hit>(last).is_none());
    }
}
