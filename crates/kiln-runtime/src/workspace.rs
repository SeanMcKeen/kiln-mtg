//! A canonical workspace has one owner. OS-held locks release on process
//! death; neither stale PIDs nor the presence of a lock file convey ownership.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use kiln_protocol::workspace::{ErrorCode, Id, WorkspaceError};
use serde::{Deserialize, Serialize};

use crate::{Error, Registry, Result, new_id};

const CONFIG_FORMAT: &str = "kiln-workspace-config/1";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    format: String,
    workspace_id: Id,
}

/// Holds exclusive workspace ownership until dropped. Registries borrow this
/// guard so they cannot outlive its lock.
#[derive(Debug)]
pub struct Workspace {
    root: PathBuf,
    id: Id,
    _owner: File,
    workers: crate::scheduler::WorkerBudget,
    reports: crate::scheduler::WorkerBudget,
    storage: crate::storage::StoragePolicy,
    live_logs: crate::live_logs::LiveLogs,
    log_flush: crate::artifacts::FlushScheduler,
}

impl Workspace {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_worker_budget(path, default_capacity())
    }

    /// Open existing metadata under the same exclusive ownership contract.
    /// Missing workspaces/configs are errors, never an initialization request.
    pub fn open_existing(path: &Path) -> Result<Self> {
        Self::open_inner(path, default_capacity(), false)
    }

    pub fn open_with_worker_budget(path: &Path, capacity: u32) -> Result<Self> {
        Self::open_inner(path, capacity, true)
    }

    fn open_inner(path: &Path, capacity: u32, create: bool) -> Result<Self> {
        let workers = crate::scheduler::WorkerBudget::new(capacity)?;
        if create {
            fs::create_dir_all(path)?;
        }
        let root = fs::canonicalize(path)?;
        let metadata = root.join(".kiln");
        match fs::symlink_metadata(&metadata) {
            Ok(info) if info.is_dir() => {}
            Ok(_) => {
                return Err(crate::invalid(
                    "workspace .kiln metadata must be a regular directory",
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
                match fs::create_dir(&metadata) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        if !fs::symlink_metadata(&metadata)?.is_dir() {
                            return Err(crate::invalid(
                                "workspace .kiln metadata must be a regular directory",
                            ));
                        }
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            Err(error) => return Err(error.into()),
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&metadata, fs::Permissions::from_mode(0o700))?;
        }
        let init = lock_file(&metadata.join("init.lock"))?;
        init.lock()?;
        let config_path = metadata.join("workspace.json");
        let config = match fs::symlink_metadata(&config_path) {
            Ok(info) if info.is_file() => read_config(&config_path)?,
            Ok(_) => return Err(crate::invalid("workspace config must be a regular file")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
                let config = Config {
                    format: CONFIG_FORMAT.into(),
                    workspace_id: new_id(),
                };
                let temp = metadata.join(format!("workspace-{}.partial", new_id()));
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&temp)?;
                file.write_all(&serde_json::to_vec_pretty(&config)?)?;
                file.write_all(b"\n")?;
                file.sync_all()?;
                drop(file);
                fs::rename(temp, &config_path)?;
                #[cfg(unix)]
                File::open(&metadata)?.sync_all()?;
                config
            }
            Err(error) => return Err(error.into()),
        };
        if config.format != CONFIG_FORMAT {
            return Err(WorkspaceError::new(
                ErrorCode::VersionMismatch,
                "unsupported workspace config version",
            )
            .into());
        }
        let owner = lock_file(&metadata.join("service.lock"))?;
        owner.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => Error::Command(WorkspaceError::new(
                ErrorCode::WorkspaceBusy,
                "another process owns this workspace",
            )),
            std::fs::TryLockError::Error(e) => Error::Io(e),
        })?;
        let storage = crate::storage::StoragePolicy::load(&metadata)?;
        // Drop init only after lifetime ownership is established.
        drop(init);
        Ok(Self {
            root,
            id: config.workspace_id,
            _owner: owner,
            workers,
            reports: crate::scheduler::WorkerBudget::new(1)?,
            storage,
            live_logs: crate::live_logs::LiveLogs::default(),
            log_flush: crate::artifacts::FlushScheduler::default(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn id(&self) -> Id {
        self.id
    }

    pub fn workers(&self) -> &crate::scheduler::WorkerBudget {
        &self.workers
    }

    /// Managed statistics retain one configuration plus accumulated results.
    /// Serialize construction across automatic reports and explicit retries.
    pub(crate) fn report_workers(&self) -> &crate::scheduler::WorkerBudget {
        &self.reports
    }

    pub fn storage_policy(&self) -> &crate::storage::StoragePolicy {
        &self.storage
    }

    pub fn registry(&self) -> Result<Registry<'_>> {
        Registry::open(self)
    }

    /// Private owner previews, separate from durable committed log queries.
    pub fn live_logs(&self) -> &crate::live_logs::LiveLogs {
        &self.live_logs
    }

    pub(crate) fn log_flush(&self) -> &crate::artifacts::FlushScheduler {
        &self.log_flush
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        self.live_logs.close();
        self.log_flush.close();
    }
}

fn default_capacity() -> u32 {
    let cores =
        std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1).max(1));
    u32::try_from(cores).unwrap_or(u32::MAX)
}
fn read_config(path: &Path) -> Result<Config> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let info = file.metadata()?;
    if !info.is_file() || info.len() > 4096 {
        return Err(crate::invalid(
            "workspace config must be a regular file of at most 4096 bytes",
        ));
    }
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    if bytes.len() > 4096 {
        return Err(crate::invalid("workspace config exceeds 4096 bytes"));
    }
    Ok(serde_json::from_slice(&bytes)?)
}
fn lock_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(crate::invalid("workspace lock must be a regular file"));
    }
    Ok(file)
}
