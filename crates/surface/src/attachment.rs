//! Local-only, mutually authenticated reconnectable app transport. The viewer
//! owns the profile lease and the private endpoint record. A child never trusts
//! a PID or an unauthenticated port as proof of ownership.
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

pub const RECORD_ENV: &str = "WYNDLET_ATTACHMENT_RECORD";
pub const TOKEN_ENV: &str = "WYNDLET_ATTACHMENT_TOKEN";
const MAGIC: &[u8; 8] = b"WYATT001";
const RECORD_SIZE: usize = 46;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
const IDLE_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
const FIRST_ATTACH_TIMEOUT: Duration = Duration::from_secs(60);

fn error(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub fn profile_key(parts: &[&[u8]]) -> String {
    let mut hash = blake3::Hasher::new();
    for part in parts {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize().to_hex().to_string()
}

pub fn secret() -> io::Result<[u8; 32]> {
    let mut value = [0; 32];
    getrandom::fill(&mut value).map_err(|_| io::Error::other("OS randomness unavailable"))?;
    Ok(value)
}

pub fn encode_token(token: &[u8; 32]) -> String {
    token.iter().map(|byte| format!("{byte:02x}")).collect()
}
fn decode_token(text: &str) -> io::Result<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(error("invalid attachment credential"));
    }
    let mut token = [0; 32];
    for (index, byte) in token.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
            .map_err(|_| error("invalid attachment credential"))?;
    }
    Ok(token)
}

#[derive(Clone, PartialEq, Eq)]
pub struct Record {
    pub pid: u32,
    port: u16,
    token: [u8; 32],
}
impl Record {
    pub fn matches_launch(&self, pid: u32, token: &[u8; 32]) -> bool {
        self.pid == pid && equal(&self.token, token)
    }

    pub fn read(path: &Path) -> io::Result<Option<Self>> {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        if !meta.is_file() || meta.len() != RECORD_SIZE as u64 {
            return Err(error("invalid attachment record; refusing to replace it"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return Err(error("attachment record is not private"));
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(error("attachment record is a reparse point"));
            }
        }
        // Bound the read even if a malformed file grows after the metadata check.
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(RECORD_SIZE as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() != RECORD_SIZE || &bytes[..8] != MAGIC {
            return Err(error("unsupported attachment record"));
        }
        let pid = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let port = u16::from_le_bytes(bytes[12..14].try_into().unwrap());
        if pid == 0 || port == 0 {
            return Err(error("invalid attachment endpoint"));
        }
        Ok(Some(Self {
            pid,
            port,
            token: bytes[14..46].try_into().unwrap(),
        }))
    }

    fn publish(&self, path: &Path) -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        // Publish fully written bytes without replacing a previous endpoint.
        // A hard link is atomic and fails if another process owns the name.
        let parent = path
            .parent()
            .ok_or_else(|| error("missing attachment directory"))?;
        let temporary = parent.join(format!(".attach-{}-{}", self.pid, encode_token(&secret()?)));
        let result = (|| {
            let mut file = options.open(&temporary)?;
            file.write_all(MAGIC)?;
            file.write_all(&self.pid.to_le_bytes())?;
            file.write_all(&self.port.to_le_bytes())?;
            file.write_all(&self.token)?;
            file.sync_all()?;
            drop(file);
            fs::hard_link(&temporary, path)
        })();
        let _ = fs::remove_file(&temporary);
        result
    }

    pub fn connect(&self, quit: bool) -> io::Result<TcpStream> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let mut stream = TcpStream::connect_timeout(&address, HANDSHAKE_TIMEOUT)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
        stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
        let client = secret()?;
        let mode = u8::from(quit);
        stream.write_all(MAGIC)?;
        stream.write_all(&[mode])?;
        stream.write_all(&client)?;
        let mut response = [0; 68];
        stream.read_exact(&mut response)?;
        let server: [u8; 32] = response[..32].try_into().unwrap();
        let pid = u32::from_le_bytes(response[32..36].try_into().unwrap());
        let expected = proof(&self.token, b"server", mode, &client, &server, pid);
        if pid != self.pid || !equal(&response[36..], &expected) {
            return Err(error("attachment server authentication failed"));
        }
        stream.write_all(&proof(&self.token, b"client", mode, &client, &server, pid))?;
        let mut ack = [0];
        stream.read_exact(&mut ack)?;
        if ack != [1] {
            return Err(error("attachment authentication rejected"));
        }
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        Ok(stream)
    }
}

fn equal(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (&x, &y)| d | (x ^ y)) == 0
}
fn proof(
    token: &[u8; 32],
    role: &[u8],
    mode: u8,
    client: &[u8; 32],
    server: &[u8; 32],
    pid: u32,
) -> [u8; 32] {
    let mut mac = blake3::Hasher::new_keyed(token);
    mac.update(MAGIC);
    mac.update(role);
    mac.update(&[mode]);
    mac.update(client);
    mac.update(server);
    mac.update(&pid.to_le_bytes());
    *mac.finalize().as_bytes()
}

fn authenticate(stream: &mut TcpStream, record: &Record) -> io::Result<bool> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let mut hello = [0; 41];
    stream.read_exact(&mut hello)?;
    if &hello[..8] != MAGIC || hello[8] > 1 {
        return Err(error("invalid attachment handshake"));
    }
    let mode = hello[8];
    let client: [u8; 32] = hello[9..].try_into().unwrap();
    let server = secret()?;
    stream.write_all(&server)?;
    stream.write_all(&record.pid.to_le_bytes())?;
    stream.write_all(&proof(
        &record.token,
        b"server",
        mode,
        &client,
        &server,
        record.pid,
    ))?;
    let mut received = [0; 32];
    stream.read_exact(&mut received)?;
    if !equal(
        &received,
        &proof(&record.token, b"client", mode, &client, &server, record.pid),
    ) {
        return Err(error("attachment client authentication failed"));
    }
    stream.write_all(&[1])?;
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    Ok(mode == 1)
}

/// Optional child-side attachment host. Without the private launch environment,
/// native applications keep their original stdio contract for isolated runs.
pub struct Host {
    path: PathBuf,
    token: [u8; 32],
}
impl Host {
    pub fn from_env() -> io::Result<Option<Self>> {
        match (std::env::var_os(RECORD_ENV), std::env::var(TOKEN_ENV)) {
            (None, Err(std::env::VarError::NotPresent)) => Ok(None),
            (Some(path), Ok(token)) => {
                let path = PathBuf::from(path);
                if !path.is_absolute() {
                    return Err(error("attachment path must be absolute"));
                }
                Ok(Some(Self {
                    path,
                    token: decode_token(&token)?,
                }))
            }
            _ => Err(error("incomplete attachment launch environment")),
        }
    }

    pub fn serve(self, mut connection: impl FnMut(TcpStream) -> io::Result<()>) -> io::Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let record = Record {
            pid: std::process::id(),
            port: listener.local_addr()?.port(),
            token: self.token,
        };
        record.publish(&self.path)?;
        let mut deadline = Instant::now() + FIRST_ATTACH_TIMEOUT;
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, peer)) => {
                    if !peer.ip().is_loopback() {
                        continue;
                    }
                    match authenticate(&mut stream, &record) {
                        Ok(true) => return Ok(()), // explicit authenticated application close
                        Ok(false) => {
                            // One attached viewer at a time. A new connection receives a
                            // fresh wire baseline, while the application state stays here.
                            if let Err(err) = connection(stream.try_clone()?) {
                                eprintln!("Wyndlet native attachment disconnected: {err}");
                            }
                            let _ = stream.shutdown(Shutdown::Both);
                            deadline = Instant::now() + IDLE_TIMEOUT;
                        }
                        Err(_) => {
                            let _ = stream.shutdown(Shutdown::Both);
                        }
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(25))
                }
                Err(err) => return Err(err),
            }
        }
        // Do not remove a path which may have been replaced. The next viewer
        // under its exclusive profile lease may discard a refused endpoint.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proofs_bind_role_mode_nonces_and_pid() {
        let token = [9; 32];
        let expected = proof(&token, b"server", 0, &[1; 32], &[2; 32], 5);
        assert_ne!(expected, proof(&token, b"client", 0, &[1; 32], &[2; 32], 5));
        assert_ne!(expected, proof(&token, b"server", 1, &[1; 32], &[2; 32], 5));
        assert_ne!(expected, proof(&token, b"server", 0, &[1; 32], &[3; 32], 5));
        assert_ne!(expected, proof(&token, b"server", 0, &[1; 32], &[2; 32], 6));
        assert_eq!(decode_token(&encode_token(&token)).unwrap(), token);
    }
    #[test]
    fn authenticated_stream_preserves_server_state_and_quits() {
        let path = std::env::temp_dir().join(format!(
            "wyndlet-attach-test-{}",
            encode_token(&secret().unwrap())
        ));
        fs::create_dir(&path).unwrap();
        let record_path = path.join("app");
        let host = Host {
            path: record_path.clone(),
            token: secret().unwrap(),
        };
        let task = thread::spawn(move || {
            let mut state = 0u8;
            host.serve(|mut stream| {
                let mut input = [0];
                stream.read_exact(&mut input)?;
                state += input[0];
                stream.write_all(&[state])
            })
            .unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let record = loop {
            if let Some(record) = Record::read(&record_path).unwrap() {
                break record;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        };
        let mut forged = record.clone();
        forged.token[0] ^= 1;
        assert!(forged.connect(false).is_err());
        for expected in [3, 6] {
            let mut stream = record.connect(false).unwrap();
            stream.write_all(&[3]).unwrap();
            let mut reply = [0];
            stream.read_exact(&mut reply).unwrap();
            assert_eq!(reply[0], expected);
            let _ = stream.shutdown(Shutdown::Both);
        }
        drop(record.connect(true).unwrap());
        task.join().unwrap();
        fs::remove_dir_all(path).unwrap();
    }
}
