//! Real child-process reconnect tests; no Bevy or display required.
use std::{
    ffi::OsStr,
    fs,
    net::{Shutdown, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use wyndlet_surface::{
    Input, Resolution, Update,
    attachment::{self, RECORD_ENV, Record, TOKEN_ENV},
    multiplex::{self, Message, PRIMARY, Request},
    spatial_ui as scene,
};

struct Fixture {
    child: Option<Child>,
    directory: PathBuf,
    record: Record,
}
impl Fixture {
    fn spawn(binary: &str, directory: PathBuf, args: &[&OsStr]) -> Self {
        let token = attachment::secret().unwrap();
        let endpoint = directory.join("endpoint");
        let mut child = Command::new(binary)
            .args(args)
            .env(RECORD_ENV, &endpoint)
            .env(TOKEN_ENV, attachment::encode_token(&token))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("test app exited: {status}");
            }
            match Record::read(&endpoint) {
                Ok(Some(record)) if record.matches_launch(child.id(), &token) => {
                    return Self {
                        child: Some(child),
                        directory,
                        record,
                    };
                }
                Ok(None) => {}
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("unexpected attachment endpoint");
                }
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("test attachment timeout");
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    fn connect(&mut self) -> TcpStream {
        assert!(self.child.as_mut().unwrap().try_wait().unwrap().is_none());
        assert_eq!(self.record.pid, self.child.as_ref().unwrap().id());
        let stream = self.record.connect(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        stream
    }
    fn finish(&mut self) {
        drop(self.record.connect(true).unwrap());
        let child = self.child.as_mut().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                self.child = None;
                return;
            }
            assert!(
                Instant::now() < deadline,
                "authenticated shutdown did not exit"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_dir_all(&self.directory);
    }
}
fn temporary() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "wyndlet-reconnect-{}",
        attachment::encode_token(&attachment::secret().unwrap())
    ));
    fs::create_dir(&path).unwrap();
    path
}
fn request(stream: &mut TcpStream, seq: u32, input: Input) -> multiplex::Reply {
    multiplex::write_request(
        &mut *stream,
        seq,
        Request {
            surface: PRIMARY,
            input,
        },
    )
    .unwrap();
    loop {
        match multiplex::read_message(&mut *stream).unwrap() {
            Message::Reply(reply) => {
                assert_eq!(reply.frame.seq, seq);
                return reply;
            }
            Message::Event(_) => {}
        }
    }
}
fn full(reply: multiplex::Reply) -> Vec<u8> {
    match reply.frame.update {
        Update::Full(bytes) => bytes,
        _ => panic!("expected complete baseline"),
    }
}
fn detach(stream: TcpStream) {
    let _ = stream.shutdown(Shutdown::Both);
}

#[test]
fn minesweeper_reconnect_retains_flag_and_same_pid() {
    let mut app = Fixture::spawn(env!("CARGO_BIN_EXE_wyndlet-minesweeper"), temporary(), &[]);
    let mut first = app.connect();
    let initial = full(request(
        &mut first,
        1,
        Input::Configure(Resolution::Standard),
    ));
    request(&mut first, 2, Input::Right(338, 256));
    let flagged = full(request(&mut first, 3, Input::Resync));
    assert_ne!(initial, flagged);
    detach(first);
    let mut second = app.connect();
    assert_eq!(
        flagged,
        full(request(
            &mut second,
            1,
            Input::Configure(Resolution::Standard)
        ))
    );
    detach(second);
    app.finish();
}

#[test]
fn xeyes_resumes_autonomous_updates_after_reconnect() {
    let mut app = Fixture::spawn(env!("CARGO_BIN_EXE_wyndlet-xeyes"), temporary(), &[]);
    let mut first = app.connect();
    request(&mut first, 1, Input::Configure(Resolution::Standard));
    request(&mut first, 2, Input::Left(141, 142));
    detach(first);
    let mut second = app.connect();
    request(&mut second, 1, Input::Configure(Resolution::Standard));
    match multiplex::read_message(&mut second).unwrap() {
        Message::Event(event) => {
            assert_eq!(event.frame.seq, 1);
            assert_eq!(event.surface, PRIMARY);
        }
        Message::Reply(_) => panic!("expected autonomous animation after reconnect"),
    }
    detach(second);
    app.finish();
}

// A preview worker can finish between two reads, including while the
// viewer is detached. Compare fully settled scenes, not transient status.
fn settle_mediaslide_previews(stream: &mut TcpStream, mut current: scene::Scene) -> scene::Scene {
    let deadline = Instant::now() + Duration::from_secs(20);
    while let Some(status) = current
        .nodes
        .iter()
        .find(|node| node.id == scene::POLL_NODE)
    {
        assert!(
            !status.actionable && status.label.starts_with("PREVIEWS - "),
            "unexpected autonomous state: {}",
            status.label
        );
        assert!(
            Instant::now() < deadline,
            "MediaSlide preview worker did not settle"
        );
        thread::sleep(Duration::from_millis(25));
        let revision = current.revision;
        scene::write_command(
            &mut *stream,
            scene::Command {
                revision,
                node: scene::POLL_NODE,
            },
        )
        .unwrap();
        current = scene::read_scene(&mut *stream).unwrap();
        assert_eq!(current.revision, revision + 1);
    }
    current
}

#[test]
fn mediaslide_reconnect_retains_selected_view_and_directory() {
    let directory = temporary();
    let root = directory.join("fixtures");
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("child")).unwrap();
    fs::write(root.join("child").join("sample.txt"), "fixture").unwrap();
    let mut app = Fixture::spawn(
        env!("CARGO_BIN_EXE_wyndlet-mediaslide"),
        directory,
        &[OsStr::new("--root"), root.as_os_str()],
    );
    let mut first = app.connect();
    scene::write_command(&mut first, scene::Command::INITIAL).unwrap();
    let mut current = scene::read_scene(&mut first).unwrap();
    for node in [100, 8, 4, 12] {
        // select child, OPEN, SLIDE, TILT
        let command = scene::Command {
            revision: current.revision,
            node,
        };
        assert!(current.actionable(command));
        scene::write_command(&mut first, command).unwrap();
        current = scene::read_scene(&mut first).unwrap();
    }
    current = settle_mediaslide_previews(&mut first, current);
    assert!(
        current
            .nodes
            .iter()
            .any(|node| node.label.to_ascii_uppercase().contains("CHILD"))
    );
    assert!(
        current
            .groups
            .iter()
            .any(|group| group.id == 1000 && group.angles == [0, 12, 0])
    );
    detach(first);
    let mut second = app.connect();
    scene::write_command(&mut second, scene::Command::INITIAL).unwrap();
    let restored = scene::read_scene(&mut second).unwrap();
    assert_eq!(restored.revision, 1);
    let restored = settle_mediaslide_previews(&mut second, restored);
    assert_eq!(restored.nodes, current.nodes);
    assert_eq!(restored.groups, current.groups);
    detach(second);
    app.finish();
}
