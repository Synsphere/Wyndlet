//! One admitted local spatial Cog, on the existing Files shell. The reusable
//! scene protocol is not a webview, shader upload or executable plugin API.
use crate::{Hit, Model, Part, WindowRoot, presentation::Presentation, app_connection::{Link, Profile}};
use bevy::{asset::RenderAssetUsages, light::{NotShadowCaster, NotShadowReceiver}, prelude::*, render::render_resource::{Extent3d, TextureDimension, TextureFormat}};
use std::{path::PathBuf, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}, mpsc::{self, Receiver, SyncSender, TryRecvError}}, thread::{self, JoinHandle}, time::{Duration, Instant}};
use wyndlet_core::{AppId, Mode, WindowLayout};
use wyndlet_surface::{spatial_graph::Rigid, spatial_ui::{self as wire, Command, Node, Scene}};

pub(crate) const COG_DESCRIPTOR: &str = include_str!("../../../interfaces/mediaslide-directory.json");

const TIMEOUT: Duration = Duration::from_secs(15);
enum Reply { Started(u32), Scene(Scene), Failed }
struct Worker {
    tx: SyncSender<Command>,
    rx: Mutex<Receiver<Reply>>,
    stop: Arc<AtomicBool>,
    terminate: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Worker {
    fn spawn(root: PathBuf, profile: Option<Arc<Profile>>) -> std::io::Result<Self> {
        let mut exe = std::env::current_exe()?;
        exe.set_file_name(format!("wyndlet-mediaslide{}", std::env::consts::EXE_SUFFIX));
        let (tx, commands) = mpsc::sync_channel(1);
        let (replies, rx) = mpsc::sync_channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let terminate = Arc::new(AtomicBool::new(false));
        let quit = terminate.clone();
        let thread = thread::Builder::new().name("wyndlet-spatial-cog".into()).spawn(move || {
            if let Err(error) = run_child(exe, root, &signal, &quit, commands, &replies, profile) {
                if !signal.load(Ordering::Acquire) { eprintln!("MediaSlide connection: {error}"); let _ = replies.try_send(Reply::Failed); }
            }
        })?;
        Ok(Self { tx, rx: Mutex::new(rx), stop, terminate, thread: Some(thread) })
    }
}
impl Worker {
    fn stopping(&self, terminate: bool) {
        if terminate { self.terminate.store(true, Ordering::Release); }
        self.stop.store(true, Ordering::Release);
    }
    fn finished(&self) -> bool { self.thread.as_ref().is_none_or(|thread| thread.is_finished()) }
    fn is_stopping(&self) -> bool { self.stop.load(Ordering::Acquire) }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.thread.take() { let _ = worker.join(); }
    }
}
fn run_child(exe: PathBuf, root: PathBuf, stop: &AtomicBool, terminate: &AtomicBool, commands: Receiver<Command>, replies: &SyncSender<Reply>, profile: Option<Arc<Profile>>) -> Result<(), String> {
    let (mut link, mut input, mut output) = Link::open(&exe, &["--root".into(), root.into_os_string()], profile, "mediaslide", false)
        .map_err(|e| e.to_string())?;
    replies.try_send(Reply::Started(link.pid)).map_err(|_| "viewer disconnected")?;
    let (send, receive) = mpsc::sync_channel(1);
    let reader = thread::Builder::new().name("wyndlet-spatial-reader".into()).spawn(move || {
        loop {
            let result = wire::read_scene(&mut output);
            let failed = result.is_err();
            if send.send(result).is_err() || failed { break; }
        }
    }).map_err(|e| e.to_string())?;
    let result = (|| {
        let mut next = Command::INITIAL;
        loop {
            if stop.load(Ordering::Acquire) { return Ok(()); }
            wire::write_command(&mut input, next).map_err(|e| e.to_string())?;
            let expected = next.revision.checked_add(1).ok_or("scene revision exhausted")?;
            let deadline = Instant::now() + TIMEOUT;
            let scene = loop {
                if stop.load(Ordering::Acquire) { return Ok(()); }
                if Instant::now() >= deadline { return Err("spatial scene timed out".into()); }
                match receive.recv_timeout(Duration::from_millis(15)) {
                    Ok(result) => break result.map_err(|e| e.to_string())?,
                    Err(mpsc::RecvTimeoutError::Timeout) => {},
                    Err(_) => return Err("spatial process disconnected".into()),
                }
            };
            if scene.revision != expected { return Err("uncorrelated spatial revision".into()); }
            let current = scene.nodes.iter().filter(|node| node.actionable).map(|node| node.id).collect::<Vec<_>>();
            let revision = scene.revision;
            replies.try_send(Reply::Scene(scene)).map_err(|_| "spatial response backpressure")?;
            next = loop {
                if stop.load(Ordering::Acquire) { return Ok(()); }
                if link.exited().map_err(|e| e.to_string())? { return Err("spatial process exited".into()); }
                if !matches!(receive.try_recv(), Err(TryRecvError::Empty)) { return Err("unsolicited spatial scene".into()); }
                match commands.recv_timeout(Duration::from_millis(15)) {
                    Ok(command) if command.revision == revision && current.contains(&command.node) => break command,
                    Ok(_) => return Err("stale spatial action".into()),
                    Err(mpsc::RecvTimeoutError::Timeout) => {},
                    Err(_) => return Ok(()),
                }
            };
        }
    })();
    drop(input);
    drop(receive);
    let closed = link.close(terminate.load(Ordering::Acquire)).map_err(|e| e.to_string());
    let _ = reader.join();
    if let Err(error) = &closed { eprintln!("MediaSlide detach/close: {error}"); }
    result.and(closed)
}

#[derive(Resource)]
pub(crate) struct SpatialApp {
    root: Option<PathBuf>, profile: Option<Arc<Profile>>, worker: Option<Worker>, scene: Option<Scene>, epoch: u64,
    pid: Option<u32>, busy: bool, failed: bool, displayed: Option<(u64, u64, bool)>, entities: Vec<Entity>,
}
impl SpatialApp {
    pub(crate) fn new(root: Option<PathBuf>, profile: Option<Arc<Profile>>) -> Self {
        Self { root, profile, worker: None, scene: None, epoch: 0, pid: None, busy: false, failed: false, displayed: None, entities: vec![] }
    }
    pub(crate) fn enabled(&self) -> bool { self.root.is_some() }
    pub(crate) fn reset(&mut self) { self.clear(true); }
    fn clear(&mut self, terminate: bool) {
        if let Some(worker) = &self.worker { worker.stopping(terminate); }
        // Do not join a possibly blocked IO worker in the render loop.
        self.scene = None; self.pid = None; self.busy = false; self.failed = false;
    }
    pub(crate) fn retry(&mut self) -> bool {
        if self.failed && self.enabled() { self.failed = false; true } else { false }
    }
    pub(crate) fn activate(&mut self, epoch: u64, revision: u64, node: u32) -> bool {
        let command = Command { revision, node };
        if self.busy || self.failed || self.epoch != epoch || !self.scene.as_ref().is_some_and(|scene| scene.actionable(command)) { return false; }
        if self.worker.as_ref().is_some_and(|worker| worker.tx.try_send(command).is_ok()) { self.busy = true; true } else { false }
    }
    pub(crate) fn node_trace(&self) -> Vec<(u32,u16,u16,i8,bool,bool)> {
        self.scene.as_ref().map_or_else(Vec::new, |scene| scene.nodes.iter().map(|n| (n.id,n.depth,n.elevation,n.yaw,n.preview.is_some(),n.actionable)).collect())
    }
    pub(crate) fn group_trace(&self) -> Vec<(u32,u32,[i16;3],[i8;3])> {
        self.scene.as_ref().map_or_else(Vec::new, |scene| scene.groups.iter().map(|g| (g.id,g.parent,g.translation,g.angles)).collect())
    }
    pub(crate) fn trace(&self) -> (Option<u32>, u64, u64, usize, bool, bool) {
        // No paths or filenames in the acceptance trace.
        (self.pid, self.epoch, self.scene.as_ref().map_or(0, |s| s.revision), self.scene.as_ref().map_or(0, |s| s.nodes.len()), self.busy, self.failed)
    }
}
pub(crate) fn update(mut app: ResMut<SpatialApp>, model: Res<Model>) {
    if !app.enabled() { return; }
    let closed = model.0.window(AppId::Files).mode == Mode::Closed;
    if closed { app.reset(); }
    if app.worker.as_ref().is_some_and(Worker::is_stopping) {
        if app.worker.as_ref().is_some_and(Worker::finished) { app.worker = None; }
        else { return; }
    }
    if closed { return; }
    if app.worker.is_none() && !app.failed {
        let Some(epoch) = app.epoch.checked_add(1) else { app.failed = true; return; };
        match Worker::spawn(app.root.clone().expect("enabled directory"), app.profile.clone()) {
            Ok(worker) => { app.worker = Some(worker); app.epoch = epoch; app.busy = true; }
            Err(error) => { eprintln!("MediaSlide launch: {error}"); app.failed = true; }
        }
    }
    loop {
        let reply = match app.worker.as_ref() {
            Some(worker) => worker.rx.lock().expect("spatial receiver").try_recv(),
            None => break,
        };
        match reply {
            Ok(Reply::Started(pid)) => app.pid = Some(pid),
            Ok(Reply::Scene(scene)) => { app.scene = Some(scene); app.busy = false; }
            Ok(Reply::Failed) | Err(TryRecvError::Disconnected) => {
                app.clear(false); app.failed = true; break;
            }
            Err(TryRecvError::Empty) => break,
        }
    }
}

#[derive(Component, Clone, Copy)]
pub(crate) struct Visual { center: Vec3, size: Vec3, rotation: Quat, kind: VisualKind }
#[derive(Clone, Copy)]
enum VisualKind { Solid, Label { count: usize, preview: bool }, Image { aspect: f32 } }
impl Visual {
    fn from_node(node: &Node, parent: Rigid, kind: VisualKind) -> Self {
        let (center, orientation, extent) = node.placed(parent);
        let [x,y,z] = orientation.axes.map(Vec3::from_array);
        Self { center: Vec3::from_array(center), size: Vec3::from_array(extent)*2.,
            rotation: Quat::from_mat3(&Mat3::from_cols(x,y,z)).normalize(), kind }
    }
    fn transform(self, layout: WindowLayout) -> Transform {
        // Use one uniform logical unit for all three dimensions. Nonuniform
        // X/Y scaling would shear pitched groups and invalidate the box test.
        let unit = (layout.content_width / f32::from(wire::WIDTH)).min(layout.content_height / f32::from(wire::HEIGHT));
        let center = Vec3::new(layout.center_x, layout.screen_y(), 0.164) + self.center*unit;
        let [width,height,depth] = (self.size * unit).to_array();
        let (offset, scale) = match self.kind {
            VisualKind::Solid => (Vec3::ZERO, Vec3::new(width, height, depth)),
            VisualKind::Label { count, preview } => {
                let scale = (width*0.9 / (count.max(1) as f32 * 0.06)).min(height * (if preview {0.24} else {0.66}) / 0.07).min(2.6);
                (Vec3::new(0., if preview {-height*0.35} else {0.}, depth/2. + 0.009), Vec3::splat(scale))
            }
            VisualKind::Image { aspect } => {
                let ih = (height*0.68).min(width*0.90 / aspect);
                (Vec3::new(0., height*0.10, depth/2. + 0.003), Vec3::new(ih*aspect, ih, 1.))
            }
        };
        Transform::from_translation(center + self.rotation * offset).with_rotation(self.rotation).with_scale(scale)
    }
}

pub(crate) fn sync(mut commands: Commands, mut app: ResMut<SpatialApp>, presentation: Res<Presentation>, roots: Query<(Entity, &WindowRoot)>, mut visuals: Query<(&Visual, &mut Transform)>, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>, mut images: ResMut<Assets<Image>>) {
    if !app.enabled() { return; }
    let layout = presentation.window(AppId::Files).current.layout;
    let revision = app.scene.as_ref().map_or(0, |s| s.revision);
    let target = (app.epoch, revision, app.failed);
    if app.displayed == Some(target) {
        for (visual, mut transform) in &mut visuals {
            let next = visual.transform(layout);
            if *transform != next { *transform = next; }
        }
        return;
    }
    let Some(root) = roots.iter().find_map(|(entity, root)| (root.0 == AppId::Files).then_some(entity)) else { return; };
    for entity in app.entities.drain(..) { commands.entity(entity).despawn(); }
    app.displayed = Some(target);
    let epoch = app.epoch;
    let transforms = app.scene.as_ref().and_then(|scene| scene.transforms().ok());
    let nodes = if let Some(scene) = &app.scene { scene.nodes.clone() } else {
        vec![Node { id: 1, parent: 0, actionable: false, rect: [40,180,920,140], depth: 20, elevation: 3, yaw: 0, colour: [45,63,80], label: if app.failed {"FAILED - CLOSE AND REOPEN".into()} else {"LOADING DIRECTORY".into()}, preview: None }]
    };
    let cube = meshes.add(Cuboid::new(1., 1., 1.));
    let quad = meshes.add(Rectangle::new(1., 1.));
    let white = materials.add(StandardMaterial { base_color: Color::srgb(0.94,0.97,1.), unlit: true, ..default() });
    for node in &nodes {
        // The decoder already checked the entire graph. Never place a node
        // with an unresolved parent at the root as a fallback.
        let parent = if node.parent == 0 { Rigid::IDENTITY } else {
            let Some(parent) = transforms.as_ref().and_then(|groups| groups.get(&node.parent)).copied() else { continue; };
            parent
        };
        let [r,g,b] = node.colour.map(|n| f32::from(n)/255.);
        let color = if node.actionable { Color::srgb(r,g,b) } else { Color::srgb(r*0.72,g*0.72,b*0.72) };
        let mat = materials.add(StandardMaterial { base_color: color, perceptual_roughness: 0.72, ..default() });
        let visual = Visual::from_node(node, parent, VisualKind::Solid);
        let entity = commands.spawn((Name::new("Spatial app solid"), Mesh3d(cube.clone()), MeshMaterial3d(mat), visual.transform(layout), visual, ChildOf(root), Hit { app: AppId::Files, part: Part::Spatial { epoch, revision, node: node.id } })).id();
        app.entities.push(entity);
        if !node.label.is_empty() {
            let mesh = meshes.add(crate::geometry::lettering(&node.label, 0.01, 0.004));
            let visual = Visual::from_node(node, parent, VisualKind::Label { count: node.label.len(), preview: node.preview.is_some() });
            let entity = commands.spawn((Name::new("Spatial app extruded label"), Mesh3d(mesh), MeshMaterial3d(white.clone()), visual.transform(layout), visual, ChildOf(root), NotShadowCaster, NotShadowReceiver)).id();
            app.entities.push(entity);
        }
        if let Some(preview) = &node.preview {
            let image = images.add(Image::new(Extent3d { width: u32::from(preview.width), height: u32::from(preview.height), depth_or_array_layers: 1 }, TextureDimension::D2, preview.rgba.clone(), TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::default()));
            let material = materials.add(StandardMaterial { base_color_texture: Some(image), unlit: true, ..default() });
            let visual = Visual::from_node(node, parent, VisualKind::Image { aspect: f32::from(preview.width)/f32::from(preview.height) });
            let entity = commands.spawn((Name::new("Spatial app preview face"), Mesh3d(quad.clone()), MeshMaterial3d(material), visual.transform(layout), visual, ChildOf(root), NotShadowCaster, NotShadowReceiver)).id();
            app.entities.push(entity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn solid_geometry_has_depth_and_rotation_at_every_shell_size() {
        let node = Node { id: 1, parent: 0, actionable: true, rect: [100,100,150,120], depth: 20, elevation: 25, yaw: 15, colour: [90,130,160], label: "FILE".into(), preview: None };
        let layout = wyndlet_core::Desktop::default().layout(AppId::Files);
        let solid = Visual::from_node(&node, Rigid::IDENTITY, VisualKind::Solid).transform(layout);
        assert!(solid.scale.z > 0.0);
        assert!(solid.translation.z > 0.164);
        assert_ne!(solid.rotation, Quat::IDENTITY);
        let text = Visual::from_node(&node, Rigid::IDENTITY, VisualKind::Label { count: 4, preview: false }).transform(layout);
        assert!((text.translation - solid.translation).dot(solid.rotation * Vec3::Z) > solid.scale.z/2.);
    }
    #[test]
    fn descendants_and_faces_share_resolved_group_pose() {
        let node = Node { id: 1, parent: 2, actionable: true, rect: [300,200,150,120], depth: 20, elevation: 25, yaw: 0, colour: [90,130,160], label: "FILE".into(), preview: None };
        let layout = wyndlet_core::Desktop::default().layout(AppId::Files);
        let parent = Rigid::rotation([0,12,0]).at([0.,0.,40.], [0.,0.,15.]);
        let child = Rigid::IDENTITY.at([0.;3], [0.,0.,18.]);
        let pose = parent.compose(child);
        let solid = Visual::from_node(&node, pose, VisualKind::Solid).transform(layout);
        let text = Visual::from_node(&node, pose, VisualKind::Label { count: 4, preview: false }).transform(layout);
        let image = Visual::from_node(&node, pose, VisualKind::Image { aspect: 1.5 }).transform(layout);
        let normal = solid.rotation * Vec3::Z;
        assert_eq!(solid.rotation, text.rotation);
        assert_eq!(solid.rotation, image.rotation);
        assert!((text.translation - solid.translation).dot(normal) > solid.scale.z/2.);
        assert!((image.translation - solid.translation).dot(normal) > solid.scale.z/2.);
        assert!(solid.translation.z > Visual::from_node(&node,Rigid::IDENTITY,VisualKind::Solid).transform(layout).translation.z);
    }

}
