//! Immutable, owner-only original game evidence (M14 W03).
//! Preparation writes a private partial directory; publication atomically
//! exposes it. The registry separately reconciles published bundles. There
//! is deliberately no Policy or model-client dependency in the replay path.

mod decision_rows;
pub(crate) use decision_rows::DecisionRows;
mod event_index;
mod fact_objects;
mod json_limits;
mod live_flush;
pub(crate) use live_flush::FlushScheduler;
mod read;
mod replay_input;
mod spool;
mod stream_replay;
pub use spool::EventSpool;
mod stream;
mod write;
pub use stream::StreamingCapture;

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use kiln_protocol::workspace::{
    ErrorCode, Id, WorkspaceError,
    artifacts::{BundleManifest, FileDigest, GameKey},
};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use crate::{Result, Workspace};

pub const SEGMENT_ROWS: usize = 1024;
pub const SEGMENT_BYTES: usize = 1024 * 1024;
pub const COMMIT: &str = "commit.json";

#[derive(Debug)]
pub struct ArtifactStore<'workspace> {
    pub(crate) workspace: &'workspace Workspace,
}

/// Only verified/published evidence may be adopted into the job registry.
#[derive(Debug, Clone)]
pub struct VerifiedBundle {
    manifest: BundleManifest,
    directory: PathBuf,
    commit_hash: String,
    record: kiln_protocol::GameRecord,
}

impl VerifiedBundle {
    pub fn manifest(&self) -> &BundleManifest {
        &self.manifest
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub fn commit_hash(&self) -> &str {
        &self.commit_hash
    }
    pub fn recorded_game(&self) -> &kiln_protocol::GameRecord {
        &self.record
    }
}

#[derive(Debug)]
pub struct PreparedBundle<'workspace> {
    store: ArtifactStore<'workspace>,
    partial: PathBuf,
    destination: PathBuf,
    manifest: BundleManifest,
}

impl<'workspace> ArtifactStore<'workspace> {
    pub fn new(workspace: &'workspace Workspace) -> Self {
        Self { workspace }
    }

    pub fn game_directory(&self, key: &GameKey) -> PathBuf {
        self.run_directory(key.run_id)
            .join("games")
            .join(key.config_id.to_string())
            .join(key.game_index.to_string())
    }

    pub fn run_directory(&self, run_id: Id) -> PathBuf {
        self.workspace.root().join("runs").join(run_id.to_string())
    }

    pub(crate) fn publication_lock(&self, run_id: Id) -> Result<File> {
        self.publication_lock_controlled(run_id, &crate::cancel::NEVER)
    }

    pub(crate) fn publication_lock_controlled(
        &self,
        run_id: Id,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<File> {
        crate::cancel::check(cancel)?;
        private_directory(&self.workspace.root().join("runs"))?;
        private_directory(&self.run_directory(run_id))?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.run_directory(run_id).join(".publish.lock"))?;
        loop {
            crate::cancel::check(cancel)?;
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(std::fs::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        }
    }
}

/// Stable opaque UUID for a configuration within a run. Display names never
/// become filesystem components, even if they contain slashes or '..'.
pub use kiln_protocol::workspace::artifacts::configuration_id;

fn corrupt(message: impl Into<String>) -> crate::Error {
    WorkspaceError::new(ErrorCode::ArtifactCorrupt, message).into()
}

fn digest(path: &Path) -> Result<FileDigest> {
    digest_controlled(path, &crate::cancel::NEVER)
}

fn digest_controlled(path: &Path, cancel: &std::sync::atomic::AtomicBool) -> Result<FileDigest> {
    crate::cancel::check(cancel)?;
    require_file(path)?;
    let mut reader = File::open(path)?;
    let mut hash = Sha256::new();
    let mut count = 0u64;
    let mut bytes = [0; 64 * 1024];
    loop {
        crate::cancel::check(cancel)?;
        let n = reader.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        hash.update(&bytes[..n]);
        count = count
            .checked_add(n as u64)
            .ok_or_else(|| corrupt("artifact length overflow"))?;
    }
    Ok(FileDigest {
        bytes: count.into(),
        sha256: format!("{:x}", hash.finalize()),
    })
}

fn require_file(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(corrupt("artifact must be a regular file, not a symlink"));
    }
    Ok(())
}

fn require_directory(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path)?.file_type().is_dir() {
        return Err(corrupt("artifact path must be a directory, not a symlink"));
    }
    Ok(())
}

fn private_directory(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    require_directory(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn new_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut file = new_file(path)?;
    serde_json::to_writer(&mut file, value)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    require_file(path)?;
    Ok(serde_json::from_reader(std::io::BufReader::new(
        File::open(path)?,
    ))?)
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn safe_file(name: &str) -> bool {
    if [
        "record.json",
        "replay.json",
        "events.index.json",
        "decisions.jsonl.zst",
    ]
    .contains(&name)
    {
        return true;
    }
    let Some(number) = name
        .strip_prefix("events/")
        .and_then(|n| n.strip_suffix(".jsonl.zst"))
    else {
        return false;
    };
    number
        .parse::<u64>()
        .is_ok_and(|n| format!("{n:06}") == number)
}
