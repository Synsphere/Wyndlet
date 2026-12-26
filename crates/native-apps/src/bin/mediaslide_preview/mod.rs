//! Cache-first preview loading. The cog owns file identities; the viewer never
//! receives paths. One background worker and one persistent ThumbMoves process
//! per active browser, with bounded work and cached hit/miss results.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Mutex,
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    thread,
    time::Duration,
};
use wyndlet_surface::spatial_ui::{MAX_IMAGE_EDGE, Preview};

const EDGE: u16 = MAX_IMAGE_EDGE;
const HOVER_EDGE: u16 = wyndlet_surface::spatial_hover::MAX_EDGE;
const MAX_PATH_BYTES: usize = 32768;
const MAX_QUEUE: usize = 16;
const MAX_CACHED: usize = 64;
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);

struct Bridge {
    child: Mutex<Child>,
    input: ChildStdin,
    output: ChildStdout,
}
impl Bridge {
    fn start(edge: u16) -> io::Result<Self> {
        let python = std::env::var_os("WYNDLET_THUMBMOVES_PYTHON").unwrap_or_else(|| {
            if cfg!(windows) {
                "python".into()
            } else {
                "python3".into()
            }
        });
        let mut command = Command::new(python);
        command
            .args(["-u", "-c", include_str!("bridge.py")])
            .arg(edge.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command.spawn()?;
        let input = child.stdin.take().expect("piped stdin");
        let output = child.stdout.take().expect("piped stdout");
        Ok(Self {
            child: Mutex::new(child),
            input,
            output,
        })
    }
    fn lookup(&mut self, path: &Path, edge: u16) -> io::Result<Option<Preview>> {
        let Some(path) = path
            .to_str()
            .filter(|p| !p.is_empty() && p.len() <= MAX_PATH_BYTES)
        else {
            return Ok(None);
        };
        let child = &self.child;
        let input = &mut self.input;
        let output = &mut self.output;
        // OS cache calls are not necessarily instantaneous. Kill a wedged
        // helper from a watchdog even if a pipe write/read is blocked.
        thread::scope(|scope| {
            let (done, wait) = mpsc::channel::<()>();
            scope.spawn(move || {
                if matches!(
                    wait.recv_timeout(LOOKUP_TIMEOUT),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    if let Ok(mut child) = child.lock() {
                        let _ = child.kill();
                    }
                }
            });
            let result = (|| {
                input.write_all(&(path.len() as u32).to_le_bytes())?;
                input.write_all(path.as_bytes())?;
                input.flush()?;
                read_preview(output, edge)
            })();
            let _ = done.send(());
            result
        })
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        if let Ok(child) = self.child.get_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
fn read_preview(mut input: impl Read, edge: u16) -> io::Result<Option<Preview>> {
    let mut header = [0; 4];
    input.read_exact(&mut header)?;
    let width = u16::from_le_bytes([header[0], header[1]]);
    let height = u16::from_le_bytes([header[2], header[3]]);
    if width == 0 && height == 0 {
        return Ok(None);
    }
    if width == 0 || height == 0 || width > edge || height > edge {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid ThumbMoves preview size",
        ));
    }
    let mut rgba = vec![0; usize::from(width) * usize::from(height) * 4];
    input.read_exact(&mut rgba)?;
    Ok(Some(Preview {
        width,
        height,
        rgba,
    }))
}

#[derive(Default)]
struct Loader {
    attempted: bool,
    bridge: Option<Bridge>,
}
impl Loader {
    fn load(&mut self, root: &Path, path: &Path, edge: u16) -> Option<Preview> {
        let path = super::inside(root, path).ok()?;
        if !std::fs::metadata(&path).ok()?.is_file() {
            return None;
        }
        if !self.attempted {
            self.attempted = true;
            self.bridge = Bridge::start(edge).ok();
        }
        if let Some(bridge) = self.bridge.as_mut() {
            match bridge.lookup(&path, edge) {
                Ok(Some(hit)) => return Some(hit),
                Ok(None) => {}
                Err(_) => {
                    self.bridge = None;
                } // missing package, malformed response or timeout
            }
        }
        // The only source decode is the existing bounded PNG fallback.
        super::png_preview(root, &path, edge)
    }
}
struct Job {
    generation: u64,
    root: PathBuf,
    path: PathBuf,
}
struct ResultFrame {
    generation: u64,
    path: PathBuf,
    preview: Option<Preview>,
}
struct Worker {
    jobs: SyncSender<Job>,
    results: Receiver<ResultFrame>,
}
impl Worker {
    fn start(edge: u16) -> io::Result<Self> {
        let mut loader = Loader::default();
        Self::spawn(move |root, path| loader.load(root, path, edge))
    }
    fn spawn(
        mut load: impl FnMut(&Path, &Path) -> Option<Preview> + Send + 'static,
    ) -> io::Result<Self> {
        let (jobs, receive) = mpsc::sync_channel::<Job>(MAX_QUEUE);
        let (send, results) = mpsc::sync_channel(MAX_QUEUE);
        thread::Builder::new()
            .name("mediaslide-preview".into())
            .spawn(move || {
                while let Ok(job) = receive.recv() {
                    let preview = load(&job.root, &job.path);
                    if send
                        .send(ResultFrame {
                            generation: job.generation,
                            path: job.path,
                            preview,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(Self { jobs, results })
    }
}
pub(super) struct PreviewCache {
    edge: u16,
    worker: Option<Worker>,
    unavailable: bool,
    generation: u64,
    pending: BTreeSet<PathBuf>,
    values: BTreeMap<PathBuf, Option<Preview>>,
    order: VecDeque<PathBuf>,
    waiting: bool,
}
impl Default for PreviewCache {
    fn default() -> Self {
        Self::with_edge(EDGE)
    }
}
impl PreviewCache {
    fn with_edge(edge: u16) -> Self {
        Self {
            edge,
            worker: None,
            unavailable: false,
            generation: 0,
            pending: BTreeSet::new(),
            values: BTreeMap::new(),
            order: VecDeque::new(),
            waiting: false,
        }
    }
    pub(super) fn hover() -> Self {
        Self::with_edge(HOVER_EDGE)
    }
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }
    fn entry_limit(&self) -> usize {
        if self.edge == EDGE { MAX_CACHED } else { 4 }
    }
    fn queue_limit(&self) -> usize {
        if self.edge == EDGE { MAX_QUEUE } else { 2 }
    }
    pub(super) fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending.clear();
        self.values.clear();
        self.order.clear();
        self.waiting = false;
    }
    fn insert(&mut self, path: PathBuf, preview: Option<Preview>) {
        if !self.values.contains_key(&path) {
            if self.values.len() >= self.entry_limit() {
                if let Some(old) = self.order.pop_front() {
                    self.values.remove(&old);
                }
            }
            self.order.push_back(path.clone());
        }
        self.values.insert(path, preview);
    }
    fn unavailable(&mut self) {
        self.unavailable = true;
        self.worker = None;
        self.pending.clear();
        self.waiting = false;
    }
    pub(super) fn begin_frame(&mut self) {
        self.waiting = false;
        loop {
            let result = match self.worker.as_ref() {
                Some(worker) => worker.results.try_recv(),
                None => break,
            };
            match result {
                Ok(frame) if frame.generation == self.generation => {
                    self.pending.remove(&frame.path);
                    self.insert(frame.path, frame.preview);
                }
                Ok(_) => {} // directory refresh invalidated this result
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.unavailable();
                    break;
                }
            }
        }
    }
    pub(super) fn get(&mut self, root: &Path, path: &Path) -> Option<Preview> {
        if let Some(value) = self.values.get(path) {
            return value.clone();
        }
        if self.unavailable {
            return None;
        }
        if self.worker.is_none() {
            match Worker::start(self.edge) {
                Ok(worker) => self.worker = Some(worker),
                Err(_) => {
                    self.unavailable();
                    return None;
                }
            }
        }
        if !self.pending.contains(path) && self.pending.len() < self.queue_limit() {
            let job = Job {
                generation: self.generation,
                root: root.to_path_buf(),
                path: path.to_path_buf(),
            };
            match self
                .worker
                .as_ref()
                .expect("started worker")
                .jobs
                .try_send(job)
            {
                Ok(()) => {
                    self.pending.insert(path.to_path_buf());
                }
                Err(TrySendError::Full(_)) => {} // retry on next bounded refresh
                Err(TrySendError::Disconnected(_)) => {
                    self.unavailable();
                    return None;
                }
            }
        }
        self.waiting = true;
        None
    }
    pub(super) fn waiting(&self) -> bool {
        self.waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bridge_packet_is_bounded_and_rejects_truncation() {
        assert_eq!(read_preview(&[0; 4][..], EDGE).unwrap(), None);
        let packet = [1, 0, 1, 0, 10, 20, 30, 255];
        assert_eq!(
            read_preview(&packet[..], EDGE).unwrap().unwrap().rgba,
            vec![10, 20, 30, 255]
        );
        for n in 0..packet.len() {
            assert!(read_preview(&packet[..n], EDGE).is_err());
        }
        assert!(read_preview(&[1, 1, 1, 0][..], EDGE).is_err());
        assert!(read_preview(&[0, 0, 1, 0][..], EDGE).is_err());
    }
    #[test]
    fn stale_generation_and_duplicate_requests_do_not_publish_old_data() {
        let (jobs, receive) = mpsc::sync_channel(MAX_QUEUE);
        let (send, results) = mpsc::sync_channel(MAX_QUEUE);
        let mut cache = PreviewCache {
            worker: Some(Worker { jobs, results }),
            ..Default::default()
        };
        let path = Path::new("root/item.png");
        assert_eq!(cache.get(Path::new("root"), path), None);
        assert_eq!(cache.get(Path::new("root"), path), None);
        let old = receive.try_recv().unwrap();
        assert!(receive.try_recv().is_err());
        assert!(cache.waiting());
        cache.clear();
        cache.get(Path::new("root"), path);
        let new = receive.try_recv().unwrap();
        assert_ne!(old.generation, new.generation);
        send.send(ResultFrame {
            generation: old.generation,
            path: old.path,
            preview: Some(Preview {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
            }),
        })
        .unwrap();
        cache.begin_frame();
        assert!(cache.pending.contains(path));
        assert!(!cache.values.contains_key(path));
        send.send(ResultFrame {
            generation: new.generation,
            path: new.path,
            preview: None,
        })
        .unwrap();
        cache.begin_frame();
        assert!(!cache.pending.contains(path));
        assert_eq!(cache.get(Path::new("root"), path), None);
        assert!(!cache.waiting());
        assert!(receive.try_recv().is_err());
    }
    #[test]
    fn hover_cache_has_separate_bounds() {
        let mut cache = PreviewCache::hover();
        for i in 0..10 {
            cache.insert(PathBuf::from(i.to_string()), None);
        }
        assert_eq!(cache.values.len(), 4);
        assert_eq!(cache.queue_limit(), 2);
        let mut packet = Vec::from([0, 3, 1, 0]); // 768 x 1
        packet.resize(4 + 768 * 4, 255);
        assert!(read_preview(packet.as_slice(), EDGE).is_err());
        assert_eq!(
            read_preview(packet.as_slice(), HOVER_EDGE)
                .unwrap()
                .unwrap()
                .width,
            768
        );
    }
    #[test]
    fn cached_entries_are_bounded() {
        let mut cache = PreviewCache::default();
        for i in 0..1000 {
            cache.insert(PathBuf::from(i.to_string()), None);
        }
        assert_eq!(cache.values.len(), MAX_CACHED);
        assert_eq!(cache.order.len(), MAX_CACHED);
        assert!(!cache.values.contains_key(Path::new("0")));
        assert!(cache.values.contains_key(Path::new("999")));
    }
}
