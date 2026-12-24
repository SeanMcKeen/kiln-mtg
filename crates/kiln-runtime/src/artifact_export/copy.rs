use super::*;
use crate::artifacts::{ArtifactStore, COMMIT};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::Component,
    time::Instant,
};

const MAX_TOTAL: u64 = 1024 * 1024 * 1024 * 1024; // Explicit per-export 1 TiB bound.
const MAX_FILE: u64 = 64 * 1024 * 1024 * 1024;
const MAX_ROW: u64 = 4096;

pub(super) fn plain_directory(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(invalid("export path must be a plain directory"));
    }
    Ok(())
}
pub(super) fn plain_file(path: &Path) -> Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() {
        return Err(invalid(
            "export source must be a regular file, never a symlink",
        ));
    }
    Ok(metadata)
}
fn read_file(path: &Path) -> Result<File> {
    plain_file(path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("export source changed to a non-file"));
    }
    Ok(file)
}
pub(super) fn read_small(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    read_file(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(invalid("export metadata exceeds its byte limit"));
    }
    Ok(bytes)
}
fn private_directory(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    Ok(())
}
fn create_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}
fn safe_path(value: &str) -> Result<&Path> {
    let path = Path::new(value);
    if value.is_empty()
        || value.len() > 1024
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(invalid("unsafe export inventory path"));
    }
    Ok(path)
}
fn space(workspace: &Workspace, path: &Path) -> Result<()> {
    if let Some(reason) = workspace.storage_policy().export_reason(path) {
        return Err(WorkspaceError::new(ErrorCode::ResourceLimit, reason).into());
    }
    Ok(())
}

struct Writer<'a, 'b> {
    journal: &'a Exports<'b>,
    view: &'a ArtifactExportOperation,
    root: PathBuf,
    inventory: BufWriter<File>,
    inventory_hash: Sha256,
    inventory_bytes: u64,
    files: u64,
    bytes: u64,
    games: u64,
    last_progress: Instant,
    cancel: &'a AtomicBool,
}
impl Writer<'_, '_> {
    fn parents(&self, relative: &Path) -> Result<PathBuf> {
        let mut parent = self.root.clone();
        if let Some(path) = relative.parent() {
            for part in path.components() {
                parent.push(part);
                match fs::symlink_metadata(&parent) {
                    Ok(info) if info.is_dir() => {}
                    Ok(_) => return Err(invalid("export parent changed to a non-directory")),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        private_directory(&parent)?;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        }
        Ok(self.root.join(relative))
    }
    fn record(&mut self, name: &str, digest: &FileDigest) -> Result<()> {
        let row = serde_json::to_vec(&InventoryRow {
            path: name.into(),
            digest: digest.clone(),
        })?;
        if row.len() as u64 >= MAX_ROW {
            return Err(invalid("export inventory row is too large"));
        }
        self.inventory.write_all(&row)?;
        self.inventory.write_all(b"\n")?;
        self.inventory_hash.update(&row);
        self.inventory_hash.update(b"\n");
        self.inventory_bytes += row.len() as u64 + 1;
        self.files = self
            .files
            .checked_add(1)
            .ok_or_else(|| invalid("export file count overflow"))?;
        self.bytes = self
            .bytes
            .checked_add(digest.bytes.0)
            .ok_or_else(|| invalid("export byte count overflow"))?;
        self.progress(false)
    }
    fn progress(&mut self, force: bool) -> Result<()> {
        if force || self.last_progress.elapsed() >= Duration::from_millis(250) {
            self.journal
                .progress(self.view.operation_id, self.files, self.bytes, self.games)?;
            self.last_progress = Instant::now();
        }
        Ok(())
    }
    fn copy(&mut self, source: &Path, name: &str, expected: Option<&FileDigest>) -> Result<()> {
        crate::cancel::check(self.cancel)?;
        space(self.journal.workspace, &self.root)?;
        let target = self.parents(safe_path(name)?)?;
        let mut input = read_file(source)?;
        let before = input.metadata()?;
        if before.len() > MAX_FILE
            || self
                .bytes
                .checked_add(before.len())
                .is_none_or(|value| value > MAX_TOTAL)
        {
            return Err(WorkspaceError::new(
                ErrorCode::ResourceLimit,
                "export exceeds 64 GiB per file or 1 TiB total",
            )
            .into());
        }
        let mut output = create_file(&target)?;
        let result = (|| -> Result<FileDigest> {
            let mut hash = Sha256::new();
            let mut bytes = 0u64;
            let mut buffer = [0u8; 65536];
            let mut until_space = 0u64;
            loop {
                crate::cancel::check(self.cancel)?;
                let size = input.read(&mut buffer)?;
                if size == 0 {
                    break;
                }
                bytes += size as u64;
                if bytes > MAX_FILE || self.bytes + bytes > MAX_TOTAL {
                    return Err(WorkspaceError::new(
                        ErrorCode::ResourceLimit,
                        "export byte limit reached",
                    )
                    .into());
                }
                if until_space == 0 {
                    space(self.journal.workspace, &self.root)?;
                    until_space = 16 * 1024 * 1024;
                }
                until_space = until_space.saturating_sub(size as u64);
                output.write_all(&buffer[..size])?;
                hash.update(&buffer[..size]);
                if self.last_progress.elapsed() >= Duration::from_millis(250) {
                    self.journal.progress(
                        self.view.operation_id,
                        self.files,
                        self.bytes + bytes,
                        self.games,
                    )?;
                    self.last_progress = Instant::now();
                }
            }
            let after = input.metadata()?;
            if before.len() != after.len()
                || before.modified()? != after.modified()?
                || bytes != before.len()
            {
                return Err(WorkspaceError::new(
                    ErrorCode::ArtifactCorrupt,
                    "export source changed during copy",
                )
                .into());
            }
            let digest = FileDigest {
                bytes: U64(bytes),
                sha256: format!("{:x}", hash.finalize()),
            };
            if expected.is_some_and(|expected| expected != &digest) {
                return Err(WorkspaceError::new(
                    ErrorCode::ArtifactCorrupt,
                    "copied artifact differs from its committed checksum",
                )
                .into());
            }
            output.sync_all()?;
            Ok(digest)
        })();
        match result {
            Ok(digest) => self.record(name, &digest),
            Err(error) => {
                let _ = fs::remove_file(target);
                Err(error)
            }
        }
    }
    fn json(&mut self, name: &str, value: &impl Serialize) -> Result<()> {
        let stage = tempfile::NamedTempFile::new_in(&self.root)?;
        serde_json::to_writer_pretty(stage.as_file(), value)?;
        stage.as_file().sync_all()?;
        self.copy(stage.path(), name, None)
    }
    fn bundle(&mut self, path: &Path, expected: &str, snapshot: &Snapshot) -> Result<()> {
        let bundle = ArtifactStore::new(self.journal.workspace)
            .verify_directory_controlled(path, self.cancel)?;
        let original = bundle.manifest();
        if bundle.commit_hash() != expected
            || original.failure.is_some()
            || original.key.run_id != snapshot.job.run_id
            || original.identity != snapshot.job.identity
            || original.input_hash != snapshot.job.input_hash
        {
            return Err(WorkspaceError::new(
                ErrorCode::ArtifactCorrupt,
                "export original differs from committed job evidence",
            )
            .into());
        }
        if let ArtifactSelection::Game { game } = &self.view.selection
            && original.key != *game
        {
            return Err(WorkspaceError::new(
                ErrorCode::ArtifactCorrupt,
                "export original key differs from selected game",
            )
            .into());
        }
        let prefix = format!(
            "games/{}/{}",
            original.key.config_id, original.key.game_index
        );
        for (name, digest) in &original.files {
            self.copy(&path.join(name), &format!("{prefix}/{name}"), Some(digest))?;
        }
        let commit = FileDigest {
            bytes: U64(plain_file(&path.join(COMMIT))?.len()),
            sha256: expected.into(),
        };
        self.copy(
            &path.join(COMMIT),
            &format!("{prefix}/{COMMIT}"),
            Some(&commit),
        )?;
        self.games += 1;
        self.progress(false)
    }
}

pub(super) fn execute(
    journal: &Exports<'_>,
    view: &ArtifactExportOperation,
    snapshot: &Snapshot,
    cancel: &AtomicBool,
) -> Result<ArtifactExportOperation> {
    crate::cancel::check(cancel)?;
    if view.cancel_requested {
        return Err(WorkspaceError::new(
            ErrorCode::OperationCancelled,
            "export cancelled before copying",
        )
        .into());
    }
    let root = destination(journal.workspace, &view.destination)?;
    space(
        journal.workspace,
        root.parent()
            .ok_or_else(|| invalid("missing export parent"))?,
    )?;
    private_directory(&root)?; // Exclusive reservation, never reuse an existing destination.
    let result = (|| -> Result<ArtifactExportOperation> {
        let marker = create_file(&root.join(MARKER))?;
        serde_json::to_writer(&marker, &view.operation_id)?;
        marker.sync_all()?;
        let inventory = create_file(&root.join(INVENTORY))?;
        let mut writer = Writer {
            journal,
            view,
            root: root.clone(),
            inventory: BufWriter::new(inventory),
            inventory_hash: Sha256::new(),
            inventory_bytes: 0,
            files: 0,
            bytes: 0,
            games: 0,
            last_progress: Instant::now(),
            cancel,
        };
        let result = (|| -> Result<ArtifactExportOperation> {
            writer.json("job.json", &snapshot.job)?;
            let store = ArtifactStore::new(journal.workspace);
            let registry = journal.workspace.registry()?;
            if view.include_reports {
                let run = store.run_directory(snapshot.job.run_id);
                plain_directory(&run)?;
                let lock = read_file(&run.join(".execution.lock"))?;
                let deadline = Instant::now() + Duration::from_secs(2);
                loop {
                    crate::cancel::check(cancel)?;
                    match lock.try_lock_shared() {
                        Ok(()) => break,
                        Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                        Err(std::fs::TryLockError::WouldBlock) => {
                            let mut error = WorkspaceError::new(
                                ErrorCode::ResourceLimit,
                                "saved report is still in use; retry when its writer finishes",
                            );
                            error.retryable = true;
                            return Err(error.into());
                        }
                        Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
                    }
                }
                let current = registry.get(snapshot.job.run_id)?;
                if current.revision != snapshot.job.revision
                    || current.report_status != ReportStatus::Ready
                {
                    return Err(WorkspaceError::new(
                        ErrorCode::RevisionConflict,
                        "saved report changed before export copying",
                    )
                    .into());
                }
                crate::reports::get_controlled(
                    journal.workspace,
                    &ReportGetParams {
                        run_id: snapshot.job.run_id,
                        viewer: AnalysisViewer::WorkspaceOwner,
                        config_id: None,
                        cursor: None,
                        page_size: Some(1),
                    },
                    cancel,
                )?;
                for name in [
                    "report.json",
                    "report.md",
                    "games.jsonl",
                    "run.json",
                    "spec.resolved.yaml",
                ] {
                    writer.copy(&run.join(name), &format!("reports/{name}"), None)?;
                }
                for name in ["games.csv", "workspace-run.json"] {
                    match fs::symlink_metadata(run.join(name)) {
                        Ok(_) => writer.copy(&run.join(name), &format!("reports/{name}"), None)?,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error.into()),
                    }
                }
            }
            if view.include_inputs {
                let stage = tempfile::Builder::new()
                    .prefix(".kiln-export-inputs-")
                    .tempdir_in(&root)?;
                let input_root = stage.path().join("inputs");
                crate::input_export::export_controlled(
                    journal.workspace,
                    snapshot.job.run_id,
                    &input_root,
                    cancel,
                )?;
                for entry in fs::read_dir(&input_root)? {
                    crate::cancel::check(cancel)?;
                    let entry = entry?;
                    let name = entry.file_name();
                    let name = name
                        .to_str()
                        .ok_or_else(|| invalid("non-UTF8 input export name"))?;
                    writer.copy(&entry.path(), &format!("inputs/{name}"), None)?;
                }
            }
            match &view.selection {
                ArtifactSelection::Game { game } => {
                    let (path, hash) = registry.committed_game(game)?.ok_or_else(|| {
                        WorkspaceError::new(
                            ErrorCode::ArtifactCorrupt,
                            "selected committed game disappeared",
                        )
                    })?;
                    writer.bundle(&journal.workspace.root().join(path), &hash, snapshot)?;
                }
                ArtifactSelection::Run { run_id } => {
                    let mut after = U64(0);
                    loop {
                        crate::cancel::check(cancel)?;
                        let page = registry.evidence_page(*run_id, after)?;
                        if page.is_empty() {
                            break;
                        }
                        let mut done = false;
                        for (sequence, path, hash) in page {
                            if sequence > snapshot.high_water {
                                done = true;
                                break;
                            }
                            writer.bundle(&journal.workspace.root().join(path), &hash, snapshot)?;
                            after = sequence;
                        }
                        if done {
                            break;
                        }
                    }
                    if writer.games != snapshot.job.committed_games.0 {
                        return Err(WorkspaceError::new(
                            ErrorCode::ArtifactCorrupt,
                            "exported game count differs from pinned ledger",
                        )
                        .into());
                    }
                }
            }
            crate::cancel::check(cancel)?;
            writer.inventory.flush()?;
            writer.inventory.get_ref().sync_all()?;
            writer.progress(true)?;
            let result = ArtifactExportResult {
                manifest: MANIFEST.into(),
                inventory_sha256: format!("{:x}", writer.inventory_hash.clone().finalize()),
                inventory_bytes: U64(writer.inventory_bytes),
                files: U64(writer.files),
                bytes: U64(writer.bytes),
                games: U64(writer.games),
            };
            let prepared = journal.prepare(view.operation_id, result.clone())?;
            crate::cancel::check(cancel)?;
            let stage = tempfile::NamedTempFile::new_in(&root)?;
            serde_json::to_writer_pretty(stage.as_file(), &manifest(&prepared, result))?;
            if stage.as_file().metadata()?.len() > MAX_METADATA as u64 {
                return Err(WorkspaceError::new(
                    ErrorCode::ResourceLimit,
                    "export completion manifest exceeds 16 MiB",
                )
                .into());
            }
            stage.as_file().sync_all()?;
            // Flush all newly created directory entries before the final marker.
            sync_directories(&root)?;
            stage
                .persist_noclobber(root.join(MANIFEST))
                .map_err(|error| error.error)?;
            #[cfg(unix)]
            {
                File::open(&root)?.sync_all()?;
                File::open(root.parent().ok_or_else(|| invalid("missing parent"))?)?.sync_all()?;
            }
            journal.complete(view.operation_id)
        })();
        if result.is_err() {
            let _ = writer.inventory.flush();
        }
        result
    })();
    if result.is_err() && !root.join(MANIFEST).exists() {
        cleanup(&root, view.operation_id);
    }
    result
}
fn sync_directories(root: &Path) -> Result<()> {
    // Depth is fixed by generated export paths, not by renderer input.
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_directories(&entry.path())?;
        }
    }
    #[cfg(unix)]
    File::open(root)?.sync_all()?;
    Ok(())
}
fn cleanup(root: &Path, id: Id) {
    let owned = (|| -> Result<bool> {
        plain_directory(root)?;
        let marker: Id = serde_json::from_slice(&read_small(&root.join(MARKER), 128)?)?;
        Ok(marker == id)
    })();
    if !matches!(owned, Ok(true)) {
        return;
    }
    let _ = (|| -> Result<()> {
        let mut reader = BufReader::new(read_file(&root.join(INVENTORY))?);
        loop {
            let mut row = Vec::new();
            let count = reader
                .by_ref()
                .take(MAX_ROW + 1)
                .read_until(b'\n', &mut row)?;
            if count == 0 {
                break;
            }
            if count as u64 > MAX_ROW || row.last() != Some(&b'\n') {
                break;
            }
            let row: InventoryRow = serde_json::from_slice(&row)?;
            let relative = safe_path(&row.path)?;
            let mut parent = root.to_path_buf();
            if let Some(parts) = relative.parent() {
                for part in parts.components() {
                    parent.push(part);
                    plain_directory(&parent)?;
                }
            }
            let _ = fs::remove_file(root.join(relative));
            for parent in root
                .join(relative)
                .parent()
                .into_iter()
                .flat_map(Path::ancestors)
            {
                if parent == root {
                    break;
                }
                let _ = fs::remove_dir(parent);
            }
        }
        Ok(())
    })();
    let _ = fs::remove_file(root.join(INVENTORY));
    let _ = fs::remove_file(root.join(MARKER));
    let _ = fs::remove_dir(root);
}
