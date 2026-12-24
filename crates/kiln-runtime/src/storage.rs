//! Workspace admission reserve. This is host safety policy, not a game input
//! or retention setting. Space checks cannot reserve bytes against other apps.
use crate::{Result, invalid};
use kiln_protocol::workspace::U64;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

pub const STORAGE_POLICY_FORMAT: &str = "kiln-storage-policy/1";
pub const DEFAULT_DISK_RESERVE: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoragePolicy {
    pub format: String,
    /// Zero explicitly disables reserve admission checks. Does not make failed
    /// writes safe or authorize deleting evidence/changing logging retention.
    pub reserve_bytes: U64,
}
impl Default for StoragePolicy {
    fn default() -> Self {
        Self {
            format: STORAGE_POLICY_FORMAT.into(),
            reserve_bytes: U64(DEFAULT_DISK_RESERVE),
        }
    }
}
impl StoragePolicy {
    pub(crate) fn load(metadata: &Path) -> Result<Self> {
        let path = metadata.join("storage.json");
        let info = match fs::symlink_metadata(&path) {
            Ok(info) => info,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(error.into()),
        };
        if !info.file_type().is_file() || info.len() > 4096 {
            return Err(invalid(
                "storage policy must be a regular file of at most 4096 bytes",
            ));
        }
        let mut bytes = Vec::new();
        fs::File::open(path)?.take(4097).read_to_end(&mut bytes)?;
        if bytes.len() > 4096 {
            return Err(invalid("storage policy exceeds 4096 bytes"));
        }
        let policy: Self = serde_json::from_slice(&bytes)?;
        if policy.format != STORAGE_POLICY_FORMAT {
            return Err(invalid("unsupported storage policy format"));
        }
        Ok(policy)
    }
    /// Unknown availability pauses admission; it is not measured zero space.
    pub fn pause_reason(&self, root: &Path) -> Option<String> {
        self.reserve_reason(root, "admission paused; free space and explicitly resume")
    }
    pub(crate) fn report_reason(&self, root: &Path) -> Option<String> {
        self.reserve_reason(
            root,
            "report generation stopped; free space and explicitly retry the report",
        )
    }
    pub(crate) fn export_reason(&self, root: &Path) -> Option<String> {
        self.reserve_reason(
            root,
            "input export stopped; free space and retry with a new destination",
        )
    }
    fn reserve_reason(&self, root: &Path, followup: &str) -> Option<String> {
        if self.reserve_bytes.0 == 0 {
            return None;
        }
        match available_bytes(root) {
            Ok(available) if available >= self.reserve_bytes.0 => None,
            Ok(available) => Some(format!(
                "storage reserve: {available} writable bytes available; {} required; {followup}",
                self.reserve_bytes.0,
            )),
            Err(error) => Some(format!("storage availability unknown: {error}; {followup}")),
        }
    }
}
#[cfg(unix)]
pub fn available_bytes(root: &Path) -> std::io::Result<u64> {
    let info = nix::sys::statvfs::statvfs(root).map_err(std::io::Error::from)?;
    // POSIX f_bavail is writable by this unprivileged owner; total free blocks
    // can include reserved blocks that this process may not use.
    let bytes = u128::from(info.blocks_available()) * u128::from(info.fragment_size());
    u64::try_from(bytes).map_err(|_| std::io::Error::other("filesystem capacity exceeds u64"))
}
#[cfg(not(unix))]
pub fn available_bytes(_root: &Path) -> std::io::Result<u64> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "writable filesystem capacity is not implemented on this platform",
    ))
}

/// Periodic reserve checks while copying a derived file. This does not reserve
/// space against other writers or preempt the current read/write syscall.
pub(crate) struct ReportCopyReader<'a, R> {
    inner: R,
    workspace: &'a crate::Workspace,
    bytes: usize,
}
impl<'a, R> ReportCopyReader<'a, R> {
    pub fn new(inner: R, workspace: &'a crate::Workspace) -> Self {
        Self {
            inner,
            workspace,
            bytes: 8 * 1024 * 1024,
        }
    }
}
impl<R: Read> Read for ReportCopyReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.bytes >= 8 * 1024 * 1024 {
            if let Some(reason) = self
                .workspace
                .storage_policy()
                .report_reason(self.workspace.root())
            {
                return Err(io::Error::new(io::ErrorKind::StorageFull, reason));
            }
            self.bytes = 0;
        }
        let count = self.inner.read(buffer)?;
        self.bytes = self.bytes.saturating_add(count);
        Ok(count)
    }
}
