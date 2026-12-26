//! Process and transport ownership for both raster and spatial native Cogs.
//! One local viewer leases a profile. Stdio remains available for isolated
//! runs; reconnectable children preserve application state in their own process.
use crate::session_layout::{self, LayoutChoice};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use wyndlet_surface::attachment::{self, RECORD_ENV, Record, TOKEN_ENV};

pub(crate) struct Profile {
    root: PathBuf,
    _lease: File,
}

fn private_directory(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err),
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Err(io::Error::other(
            "attachment directory is not a real directory",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other(
                "attachment directory must be private (0700)",
            ));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other(
                "attachment directory must not be a reparse point",
            ));
        }
    }
    Ok(())
}

fn absolute_path(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    if let Ok(canonical) = absolute.canonicalize() {
        return Ok(canonical);
    }
    if let (Some(parent), Some(name)) = (absolute.parent(), absolute.file_name()) {
        if let Ok(parent) = parent.canonicalize() {
            return Ok(parent.join(name));
        }
    }
    Ok(absolute)
}

impl Profile {
    pub(crate) fn open(
        layout: &LayoutChoice,
        sources: &[crate::spatial_app::Source],
        isolated: bool,
    ) -> io::Result<Option<Arc<Self>>> {
        if isolated || (sources.is_empty() && *layout == LayoutChoice::Disabled) {
            return Ok(None);
        }
        let Some(default_layout) = session_layout::default_path() else {
            eprintln!("Wyndlet: no private per-user state directory; native apps are session-only");
            return Ok(None);
        };
        let parent = default_layout
            .parent()
            .ok_or_else(|| io::Error::other("missing state directory"))?;
        fs::create_dir_all(parent)?;
        // LayoutStore also creates missing explicit-layout parents. Do this
        // before hashing so the first launch and subsequent canonicalized
        // launches resolve the same profile, including Windows verbatim paths.
        if let LayoutChoice::Explicit(path) = layout {
            if let Some(parent) = std::path::absolute(path)?.parent() {
                fs::create_dir_all(parent)?;
            }
        }
        let layout = match layout {
            LayoutChoice::Explicit(path) => absolute_path(path)?,
            _ => absolute_path(&default_layout)?,
        };
        // Explicit sources were canonicalised before profile admission. Keep the
        // old directory hash unchanged; timelines also bind the adapter identity.
        let layout_key = layout.as_os_str().as_encoded_bytes();
        let key = match sources {
            // Preserve single-Cog reattachment keys for existing compatible apps.
            [] => attachment::profile_key(&[b"wyndlet-native-attachment/1", layout_key, b""]),
            [source]
                if source.audio.is_none() && source.cog == crate::spatial_app::Cog::MediaSlide =>
            {
                attachment::profile_key(&[
                    b"wyndlet-native-attachment/1",
                    layout_key,
                    source.path.as_os_str().as_encoded_bytes(),
                ])
            }
            [source] if source.audio.is_none() => attachment::profile_key(&[
                b"wyndlet-native-attachment/1",
                layout_key,
                source.path.as_os_str().as_encoded_bytes(),
                source.cog.endpoint().as_bytes(),
            ]),
            _ => {
                let mut parts: Vec<&[u8]> = vec![b"wyndlet-cog-collection/1", layout_key];
                for source in sources {
                    parts.extend([
                        source.cog.endpoint().as_bytes(),
                        source.path.as_os_str().as_encoded_bytes(),
                        source
                            .audio
                            .as_ref()
                            .map_or(&[][..], |p| p.as_os_str().as_encoded_bytes()),
                    ]);
                }
                attachment::profile_key(&parts)
            }
        };
        let sessions = parent.join("native-attachments-v1");
        private_directory(&sessions)?;
        let root = sessions.join(key);
        private_directory(&root)?;
        let lease_path = root.join("viewer.lock");
        match fs::symlink_metadata(&lease_path) {
            Ok(meta) if !meta.is_file() => {
                return Err(io::Error::other("invalid viewer attachment lease"));
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        let lease = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lease_path)?;
        lease.try_lock().map_err(|_| {
            io::Error::other("another viewer owns this app profile; close it or use --no-layout")
        })?;
        Ok(Some(Arc::new(Self {
            root,
            _lease: lease,
        })))
    }

    fn record_path(&self, name: &str) -> PathBuf {
        // Only fixed, reviewed built-in executables call this API. No remote names
        // or directory entries are ever used as endpoint filenames.
        self.root.join(format!("{name}.attachment"))
    }
}

struct ChildGuard(Option<Child>);
impl ChildGuard {
    fn child(&mut self) -> &mut Child {
        self.0.as_mut().expect("owned child")
    }
    fn disarm(mut self) {
        if let Some(mut child) = self.0.take() {
            // Reap an exited detached child while the viewer that spawned it
            // is still alive. This thread does not own or kill the app.
            let _ = thread::Builder::new()
                .name("wyndlet-native-reaper".into())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

enum Transport {
    Private(ChildGuard),
    Attached {
        stream: TcpStream,
        path: PathBuf,
        record: Record,
    },
}
pub(crate) struct Link {
    transport: Option<Transport>,
    pub(crate) pid: u32,
    _profile: Option<Arc<Profile>>,
}
pub(crate) type IoLink = (Link, Box<dyn Write + Send>, Box<dyn Read + Send>);

fn connect(record: &Record, quit: bool) -> io::Result<TcpStream> {
    // A previous viewer may have released its process lease immediately
    // before the child observes EOF. Retry a bounded handshake timeout once;
    // do not replace an endpoint which has not been authenticated.
    match record.connect(quit) {
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ) =>
        {
            record.connect(quit)
        }
        other => other,
    }
}

fn remove_record(path: &Path, record: &Record) -> io::Result<()> {
    if Record::read(path)?.as_ref() == Some(record) {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn attached(
    profile: Arc<Profile>,
    path: PathBuf,
    record: Record,
    stream: TcpStream,
) -> io::Result<IoLink> {
    let input = stream.try_clone()?;
    let output = stream.try_clone()?;
    let pid = record.pid;
    Ok((
        Link {
            transport: Some(Transport::Attached {
                stream,
                path,
                record,
            }),
            pid,
            _profile: Some(profile),
        },
        Box::new(input),
        Box::new(output),
    ))
}

impl Link {
    pub(crate) fn open(
        exe: &Path,
        args: &[OsString],
        profile: Option<Arc<Profile>>,
        name: &str,
        fresh: bool,
    ) -> io::Result<IoLink> {
        let mut command = Command::new(exe);
        command
            .args(args)
            .stderr(Stdio::inherit())
            .env_remove(RECORD_ENV)
            .env_remove(TOKEN_ENV);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let Some(profile) = profile else {
            let mut child = ChildGuard(Some(
                command
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()?,
            ));
            let input = child
                .child()
                .stdin
                .take()
                .ok_or_else(|| io::Error::other("missing child input"))?;
            let output = child
                .child()
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing child output"))?;
            let pid = child.child().id();
            return Ok((
                Self {
                    transport: Some(Transport::Private(child)),
                    pid,
                    _profile: None,
                },
                Box::new(input),
                Box::new(output),
            ));
        };
        let path = profile.record_path(name);
        if let Some(record) = Record::read(&path)? {
            match connect(&record, fresh) {
                Ok(stream) if !fresh => {
                    eprintln!("Wyndlet: reattached {name} (PID {})", record.pid);
                    return attached(profile, path, record, stream);
                }
                Ok(stream) => {
                    drop(stream); // authenticated explicit restart
                    remove_record(&path, &record)?;
                }
                Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => {
                    remove_record(&path, &record)?
                }
                Err(err) => {
                    return Err(io::Error::other(format!(
                        "{name} attachment not verified; existing record retained: {err}"
                    )));
                }
            }
        }
        let token = attachment::secret()?;
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .env(RECORD_ENV, &path)
            .env(TOKEN_ENV, attachment::encode_token(&token));
        let mut child = ChildGuard(Some(command.spawn()?));
        let pid = child.child().id();
        let deadline = Instant::now() + Duration::from_secs(20);
        let record = loop {
            if let Some(status) = child.child().try_wait()? {
                return Err(io::Error::other(format!(
                    "{name} exited during launch: {status}"
                )));
            }
            if let Some(record) = Record::read(&path)? {
                if !record.matches_launch(pid, &token) {
                    return Err(io::Error::other(
                        "unexpected native endpoint; not replacing it",
                    ));
                }
                break record;
            }
            if Instant::now() >= deadline {
                return Err(io::Error::other("native attachment startup timed out"));
            }
            thread::sleep(Duration::from_millis(25));
        };
        let stream = match connect(&record, false) {
            Ok(stream) => stream,
            Err(err) => {
                // Only this freshly spawned, exactly identified process may be killed.
                drop(child);
                let _ = remove_record(&path, &record);
                return Err(err);
            }
        };
        // Drop the Child handle without killing it. The authenticated host now
        // owns its own lifetime and has a finite detached idle timeout.
        child.disarm();
        eprintln!("Wyndlet: launched reconnectable {name} (PID {pid})");
        attached(profile, path, record, stream)
    }

    pub(crate) fn exited(&mut self) -> io::Result<bool> {
        match &mut self.transport {
            Some(Transport::Private(child)) => Ok(child.child().try_wait()?.is_some()),
            _ => Ok(false), // TCP EOF/errors are reported by the reader
        }
    }

    pub(crate) fn close(&mut self, terminate: bool) -> io::Result<()> {
        match self.transport.take() {
            Some(Transport::Private(child)) => {
                drop(child);
                Ok(())
            }
            Some(Transport::Attached {
                stream,
                path,
                record,
            }) => {
                let _ = stream.shutdown(Shutdown::Both);
                drop(stream);
                if terminate {
                    match connect(&record, true) {
                        Ok(ack) => drop(ack),
                        Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => {}
                        Err(err) => return Err(err),
                    }
                    remove_record(&path, &record)?;
                }
                Ok(())
            }
            None => Ok(()),
        }
    }
}
impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.close(false);
    }
}
