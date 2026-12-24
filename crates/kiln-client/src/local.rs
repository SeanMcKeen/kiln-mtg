//! Bounded framing and Unix peer checks, shared by client and listener.
use crate::{Error, Result};
use kiln_protocol::workspace::MAX_FRAME_BYTES;
use std::{
    fs,
    io::{self, BufRead, Write},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        net::UnixStream,
    },
    path::Path,
};

/// Never read/allocate past the frame bound, including when no LF arrives.
/// Partial EOF is an error; a clean EOF at a frame boundary is a disconnect.
pub fn read_frame(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut frame = Vec::new();
    let started = std::time::Instant::now();
    loop {
        if started.elapsed() >= std::time::Duration::from_secs(10) {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "workspace frame deadline exceeded",
            ));
        }
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if frame.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete workspace frame",
                ))
            };
        }
        let newline = available.iter().position(|b| *b == b'\n');
        let count = newline.unwrap_or(available.len());
        if count > MAX_FRAME_BYTES - frame.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "workspace frame exceeds 8 MiB",
            ));
        }
        frame.extend_from_slice(&available[..count]);
        reader.consume(count + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(Some(frame));
        }
    }
}
/// Serialize without retaining bytes beyond the frame limit. No partial
/// frame reaches a transport when serialization/size validation fails.
pub fn encode_frame(value: &impl serde::Serialize) -> Result<Vec<u8>> {
    encode_frame_limited(value, MAX_FRAME_BYTES)
}

/// A stricter bound for notifications or retained replay results. This never
/// raises the protocol limit, even if the caller supplies a larger value.
pub fn encode_frame_limited(value: &impl serde::Serialize, limit: usize) -> Result<Vec<u8>> {
    struct Buffer {
        bytes: Vec<u8>,
        limit: usize,
        exceeded: bool,
    }
    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.limit - self.bytes.len() {
                self.exceeded = true;
                return Err(io::Error::other("workspace frame size limit"));
            }
            let end = self.bytes.len() + bytes.len();
            if end > self.bytes.capacity() {
                let capacity = end
                    .max(self.bytes.capacity().saturating_mul(2).max(1024))
                    .min(self.limit);
                self.bytes.reserve_exact(capacity - self.bytes.len());
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut buffer = Buffer {
        bytes: Vec::new(),
        limit: limit.min(MAX_FRAME_BYTES),
        exceeded: false,
    };
    let result = serde_json::to_writer(&mut buffer, value);
    if buffer.exceeded {
        return Err(Error::FrameTooLarge);
    }
    result?;
    Ok(buffer.bytes)
}

pub fn write_frame(writer: &mut impl Write, value: &impl serde::Serialize) -> Result<()> {
    let bytes = encode_frame(value)?;
    writer.write_all(&bytes)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

/// Nonblocking EOF probe while a server connection awaits a worker reply.
/// Peek leaves pipelined bytes untouched and never consumes another request.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn peer_disconnected(stream: &UnixStream) -> io::Result<bool> {
    use nix::{
        errno::Errno,
        sys::socket::{MsgFlags, recv},
    };
    use std::os::fd::AsRawFd;
    match recv(
        stream.as_raw_fd(),
        &mut [0u8; 1],
        MsgFlags::MSG_PEEK | MsgFlags::MSG_DONTWAIT,
    ) {
        Ok(0) => Ok(true),
        Ok(_) | Err(Errno::EAGAIN | Errno::EINTR) => Ok(false),
        Err(Errno::ECONNRESET | Errno::ENOTCONN) => Ok(true),
        Err(error) => Err(io::Error::from_raw_os_error(error as i32)),
    }
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn peer_disconnected(_stream: &UnixStream) -> io::Result<bool> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "peer EOF probing is implemented for macOS/Linux only",
    ))
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn owner_uid() -> u32 {
    nix::unistd::geteuid().as_raw()
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn owner_uid() -> u32 {
    u32::MAX
}

pub fn authenticate(stream: &UnixStream) -> Result<u32> {
    #[cfg(target_os = "macos")]
    let uid = nix::unistd::getpeereid(stream)
        .map_err(|e| Error::Invalid(format!("peer credentials: {e}")))?
        .0
        .as_raw();
    #[cfg(target_os = "linux")]
    let uid = nix::sys::socket::getsockopt(stream, nix::sys::socket::sockopt::PeerCredentials)
        .map_err(|e| Error::Invalid(format!("peer credentials: {e}")))?
        .uid();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let uid = {
        let _ = stream;
        return Err(Error::Invalid(
            "peer authentication is implemented for macOS/Linux only".into(),
        ));
    };
    if uid != owner_uid() {
        return Err(Error::Invalid("local peer belongs to another user".into()));
    }
    Ok(uid)
}
/// Refuse symlinked, shared or foreign-owned runtime directories/files.
pub fn private_metadata(path: &Path, directory: bool) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    check_private_metadata(&m, directory)
}
fn check_private_metadata(m: &fs::Metadata, directory: bool) -> Result<()> {
    if m.uid() != owner_uid()
        || m.permissions().mode() & 0o077 != 0
        || (directory && !m.is_dir())
        || (!directory && !m.is_file())
    {
        return Err(Error::Invalid(
            "local metadata must be private and owned by the current user".into(),
        ));
    }
    Ok(())
}

/// Create only the final directory with private permissions, or validate an
/// existing one. Never chmod through an existing symlink or change its target.
pub fn ensure_private_directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    private_metadata(path, true)
}

/// Open a private regular diagnostic log without truncation or following the
/// final symlink. Nonblocking open also prevents a swapped FIFO from stalling
/// startup. Directory replacement by the same owner is not an openat sandbox.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn private_append_log(path: &Path) -> Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    check_private_metadata(&file.metadata()?, false)?;
    Ok(file)
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn private_append_log(_path: &Path) -> Result<fs::File> {
    Err(Error::Invalid(
        "private diagnostic logs are implemented for macOS/Linux only".into(),
    ))
}

/// Bounded discovery/identity reads. Workspace identity files may predate
/// private file modes, but their containing metadata directory is private.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn read_owned_metadata(path: &Path, limit: usize) -> Result<Vec<u8>> {
    use std::{io::Read, os::unix::fs::OpenOptionsExt};
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if metadata.uid() != owner_uid() || !metadata.is_file() || metadata.len() > limit as u64 {
        return Err(Error::Invalid(
            "discovery metadata must be a bounded regular file owned by the current user".into(),
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(Error::Invalid(
            "discovery metadata grew beyond its size limit".into(),
        ));
    }
    Ok(bytes)
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn read_owned_metadata(_path: &Path, _limit: usize) -> Result<Vec<u8>> {
    Err(Error::Invalid(
        "bounded discovery reads are implemented for macOS/Linux only".into(),
    ))
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod private_file_tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, symlink};

    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("kiln-private-files-{}", uuid::Uuid::new_v4()));
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .expect("new scratch");
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn private_directory_refuses_alias_without_changing_target_permissions() {
        let root = Scratch::new();
        let target = root.0.join("target");
        fs::create_dir(&target).expect("target");
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).expect("mode");
        let alias = root.0.join("alias");
        symlink(&target, &alias).expect("alias");
        assert!(ensure_private_directory(&alias).is_err());
        assert_eq!(
            fs::metadata(&target)
                .expect("target metadata")
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        let private = root.0.join("metadata");
        ensure_private_directory(&private).expect("create");
        ensure_private_directory(&private).expect("reopen");
        assert_eq!(
            fs::metadata(private)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }

    #[test]
    fn diagnostic_logs_append_and_refuse_aliases_shared_files_and_directories() {
        let root = Scratch::new();
        let path = root.0.join("service.log");
        private_append_log(&path)
            .expect("new log")
            .write_all(b"first\n")
            .expect("first write");
        private_append_log(&path)
            .expect("reopen log")
            .write_all(b"second\n")
            .expect("second write");
        assert_eq!(fs::read(&path).expect("log"), b"first\nsecond\n");
        assert_eq!(
            fs::metadata(&path).expect("metadata").permissions().mode() & 0o777,
            0o600
        );
        let alias = root.0.join("alias.log");
        symlink(&path, &alias).expect("alias");
        assert!(private_append_log(&alias).is_err());
        assert!(private_append_log(&root.0).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("shared mode");
        assert!(private_append_log(&path).is_err());
        assert_eq!(fs::read(&path).expect("unchanged log"), b"first\nsecond\n");
    }

    #[test]
    fn discovery_reads_are_bounded_and_refuse_aliases_and_directories() {
        let root = Scratch::new();
        let path = root.0.join("workspace.json");
        fs::write(&path, b"1234").expect("identity");
        assert_eq!(read_owned_metadata(&path, 4).expect("exact bound"), b"1234");
        assert!(read_owned_metadata(&path, 3).is_err());
        let alias = root.0.join("alias");
        symlink(&path, &alias).expect("alias");
        assert!(read_owned_metadata(&alias, 4).is_err());
        assert!(read_owned_metadata(&root.0, 4096).is_err());
    }
}

/// Incremental frame state for subscription connections: idle timeouts yield
/// Pending without dropping a partial frame or accepting an unbounded trickle.
#[derive(Debug, Default)]
pub struct FrameReader {
    bytes: Vec<u8>,
    started: Option<std::time::Instant>,
}
#[derive(Debug)]
pub enum FramePoll {
    Pending,
    Frame(Vec<u8>),
    Closed,
}
impl FrameReader {
    pub fn poll(&mut self, reader: &mut impl BufRead) -> io::Result<FramePoll> {
        if self
            .started
            .is_some_and(|at| at.elapsed() >= std::time::Duration::from_secs(10))
        {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "partial frame deadline exceeded",
            ));
        }
        let available = match reader.fill_buf() {
            Ok(bytes) => bytes,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                return Ok(FramePoll::Pending);
            }
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return if self.bytes.is_empty() {
                Ok(FramePoll::Closed)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "partial frame at disconnect",
                ))
            };
        }
        self.started.get_or_insert_with(std::time::Instant::now);
        let end = available.iter().position(|b| *b == b'\n');
        let count = end.unwrap_or(available.len());
        if count > MAX_FRAME_BYTES - self.bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "workspace frame exceeds 8 MiB",
            ));
        }
        self.bytes.extend_from_slice(&available[..count]);
        reader.consume(count + usize::from(end.is_some()));
        if end.is_some() {
            self.started = None;
            Ok(FramePoll::Frame(std::mem::take(&mut self.bytes)))
        } else {
            Ok(FramePoll::Pending)
        }
    }
}
