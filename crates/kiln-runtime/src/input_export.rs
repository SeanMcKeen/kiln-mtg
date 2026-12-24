//! Owner-only, portable inputs from the frozen registry, without engine/data
//! setup or reopening original paths. The manifest is the completion marker.
use crate::{Result, SubmitJob, Workspace, invalid};
use kiln_protocol::{
    spec::DeckSource,
    workspace::{artifacts::FileDigest, *},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

mod verify;
pub use verify::{verify, verify_controlled};

pub const FORMAT: &str = "kiln-input-export/1";
pub const MANIFEST: &str = "workspace-run.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputExportManifest {
    pub format: String,
    pub workspace_id: Id,
    pub run_id: Id,
    pub job_revision: U64,
    pub input_hash: String,
    pub identity: EngineIdentity,
    pub profile: ExecutionProfile,
    pub submitted_spec_hash: String,
    pub portable_spec_hash: String,
    pub deck_bindings: BTreeMap<String, String>,
    pub playbook_bindings: BTreeMap<String, String>,
    pub files: BTreeMap<String, FileDigest>,
    pub warnings: Vec<String>,
}

/// Requires workspace ownership and a new destination with an existing parent.
/// This exports inputs/provenance, not job state, game evidence or credentials.
pub fn export(workspace: &Workspace, run: Id, destination: &Path) -> Result<InputExportManifest> {
    export_controlled(workspace, run, destination, &crate::cancel::NEVER)
}
pub fn export_controlled(
    workspace: &Workspace,
    run: Id,
    destination: &Path,
    cancel: &AtomicBool,
) -> Result<InputExportManifest> {
    let result = export_inner(workspace, run, destination, cancel);
    let result = match result {
        Err(crate::Error::Io(error)) if error.kind() == io::ErrorKind::StorageFull => {
            Err(WorkspaceError::new(
                ErrorCode::ResourceLimit,
                "input export exhausted destination storage",
            )
            .into())
        }
        other => other,
    };
    crate::cancel::finish(cancel, result)
}
fn export_inner(
    workspace: &Workspace,
    run: Id,
    destination: &Path,
    cancel: &AtomicBool,
) -> Result<InputExportManifest> {
    crate::cancel::check(cancel)?;
    let name = destination
        .file_name()
        .ok_or_else(|| invalid("export needs a new directory name"))?;
    let parent = fs::canonicalize(
        destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let destination = parent.join(name);
    if protected_destination(workspace, &parent, &destination)? {
        return Err(invalid(
            "input exports must be outside the source workspace's managed .kiln and runs directories",
        ));
    }
    if fs::symlink_metadata(&destination).is_ok() {
        return Err(invalid(
            "export destination already exists; choose a new directory",
        ));
    }
    let registry = workspace.registry()?;
    let job = registry.get(run)?;
    let input = registry.inputs(run)?;
    input.validate()?;
    let profile = ExecutionProfile {
        worker_slots: job.profile.worker_slots,
        retention: job.profile.retention,
        billing_route: job.profile.billing_route,
    };
    let request = SubmitJob {
        name: job.name.clone(),
        input,
        profile: profile.clone(),
    };
    request.input.check_job_controlled(&job, cancel)?;
    let input = &request.input;
    let frozen_bytes = input
        .decks
        .values()
        .chain(input.playbooks.values())
        .try_fold(0usize, |total, text| total.checked_add(text.len()));
    if frozen_bytes.is_none_or(|bytes| bytes > verify::MAX_FROZEN_TEXT) {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "input export exceeds 64 MiB expanded frozen-text limit",
        )
        .into());
    }
    space(workspace, &parent)?;
    let stage = tempfile::Builder::new()
        .prefix(".kiln-input-export-")
        .tempdir_in(&parent)?;
    let mut manifest = InputExportManifest {
        format: FORMAT.into(), workspace_id: workspace.id(), run_id: run,
        job_revision: job.revision, input_hash: job.input_hash, identity: job.identity,
        profile, submitted_spec_hash: kiln_protocol::validate(input.spec.clone()).map_err(|e| invalid(e.to_string()))?.hash,
        portable_spec_hash: String::new(), deck_bindings: BTreeMap::new(), playbook_bindings: BTreeMap::new(), files: BTreeMap::new(),
        warnings: vec!["Inputs/provenance only: no saved games, reports, card database or executable. A new submission creates a new job; this is not resume or workspace restore.".into(), "Portable paths and outputs.dir change the spec hash. The original job/input identity remains separate; seeds and engine settings are preserved.".into(), "Owner-only source spec and bindings can contain original local paths. Review before sharing; never parse original spec integers through JavaScript numbers.".into()],
    };
    for (source, text) in &input.decks {
        crate::cancel::check(cancel)?;
        let name = format!("deck-{:x}.txt", Sha256::digest(text.as_bytes()));
        if !manifest.files.contains_key(&name) {
            manifest.files.insert(
                name.clone(),
                write_file(workspace, stage.path(), &name, cancel, |out| {
                    out.write_all(text.as_bytes())?;
                    Ok(())
                })?,
            );
        }
        manifest.deck_bindings.insert(source.clone(), name);
    }
    for (source, text) in &input.playbooks {
        crate::cancel::check(cancel)?;
        let name = format!("playbook-{:x}.rhai", Sha256::digest(text.as_bytes()));
        if !manifest.files.contains_key(&name) {
            manifest.files.insert(
                name.clone(),
                write_file(workspace, stage.path(), &name, cancel, |out| {
                    out.write_all(text.as_bytes())?;
                    Ok(())
                })?,
            );
        }
        manifest.playbook_bindings.insert(source.clone(), name);
    }
    manifest.files.insert(
        "spec.source.json".into(),
        write_file(workspace, stage.path(), "spec.source.json", cancel, |out| {
            serde_json::to_writer_pretty(out, &input.spec)?;
            Ok(())
        })?,
    );
    let mut portable = input.spec.clone();
    for deck in &mut portable.decks {
        if let DeckSource::File(path) = &mut deck.source {
            *path = manifest
                .deck_bindings
                .get(path)
                .ok_or_else(|| invalid("missing frozen deck binding"))?
                .clone();
        }
    }
    for policy in portable.policies.values_mut() {
        crate::executor::rewrite(policy, &manifest.playbook_bindings)?;
    }
    portable.outputs.dir = None;
    let portable = kiln_protocol::validate(portable).map_err(|e| invalid(e.to_string()))?;
    manifest.portable_spec_hash = portable.hash;
    manifest.files.insert(
        "spec.json".into(),
        write_file(workspace, stage.path(), "spec.json", cancel, |out| {
            serde_json::to_writer_pretty(out, &portable.spec)?;
            Ok(())
        })?,
    );
    let manifest_digest = write_file(workspace, stage.path(), MANIFEST, cancel, |out| {
        serde_json::to_writer_pretty(out, &manifest)?;
        Ok(())
    })?;
    let total = manifest
        .files
        .values()
        .try_fold(manifest_digest.bytes.0, |total, file| {
            total.checked_add(file.bytes.0)
        });
    if total.is_none_or(|bytes| bytes > verify::MAX_TOTAL as u64) {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "input export exceeds 128 MiB total file limit",
        )
        .into());
    }
    crate::cancel::check(cancel)?;
    space(workspace, &parent)?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&destination)?; // Exclusive reservation: never replace an existing directory.
    let mut published = Vec::new();
    let result: Result<()> = (|| {
        for name in manifest
            .files
            .keys()
            .map(String::as_str)
            .chain(std::iter::once(MANIFEST))
        {
            crate::cancel::check(cancel)?;
            // Staging shares the destination filesystem. Hard links publish
            // complete synced files without ever replacing an existing name.
            fs::hard_link(stage.path().join(name), destination.join(name))?;
            published.push(name);
        }
        #[cfg(unix)]
        File::open(&destination)?.sync_all()?;
        #[cfg(unix)]
        File::open(&parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        // Remove only names this invocation created. Never recursively remove
        // unrelated files that might have appeared in the destination.
        for name in published {
            let _ = fs::remove_file(destination.join(name));
        }
        let _ = fs::remove_dir(&destination);
    }
    result?;
    Ok(manifest)
}

pub(crate) fn protected_destination(
    workspace: &Workspace,
    parent: &Path,
    destination: &Path,
) -> Result<bool> {
    let protected = [
        workspace.root().join(".kiln"),
        workspace.root().join("runs"),
    ];
    let reserved_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("runs") || name.eq_ignore_ascii_case(".kiln")
        });
    if protected.iter().any(|root| destination.starts_with(root))
        || (parent == workspace.root() && reserved_name)
    {
        return Ok(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let identity = |path: &Path| -> io::Result<(u64, u64)> {
            let metadata = fs::metadata(path)?;
            Ok((metadata.dev(), metadata.ino()))
        };
        let workspace_identity = identity(workspace.root())?;
        if identity(parent)? == workspace_identity && reserved_name {
            return Ok(true);
        }
        let mut identities = Vec::new();
        for root in &protected {
            match identity(root) {
                Ok(identity) => identities.push(identity),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        for ancestor in parent.ancestors() {
            if identities.contains(&identity(ancestor)?) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn space(workspace: &Workspace, path: &Path) -> Result<()> {
    if let Some(reason) = workspace.storage_policy().export_reason(path) {
        return Err(WorkspaceError::new(ErrorCode::ResourceLimit, reason).into());
    }
    Ok(())
}
fn write_file(
    workspace: &Workspace,
    directory: &Path,
    name: &str,
    cancel: &AtomicBool,
    write: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<FileDigest> {
    space(workspace, directory)?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join(name))?;
    let mut writer = ExportWriter {
        file: BufWriter::new(file),
        hash: Sha256::new(),
        bytes: 0,
        until_space: 0,
        resource_error: None,
        remaining: if name == MANIFEST {
            verify::MAX_MANIFEST
        } else {
            verify::MAX_FILE
        },
        workspace,
        directory,
        cancel,
    };
    let result = write(&mut writer).and_then(|()| {
        writer.flush()?;
        Ok(())
    });
    crate::cancel::check(cancel)?;
    if let Some(reason) = writer.resource_error {
        return Err(WorkspaceError::new(ErrorCode::ResourceLimit, reason).into());
    }
    result?;
    writer.file.get_ref().sync_all()?;
    crate::cancel::check(cancel)?;
    Ok(FileDigest {
        bytes: U64(writer.bytes),
        sha256: format!("{:x}", writer.hash.finalize()),
    })
}
struct ExportWriter<'a> {
    file: BufWriter<File>,
    hash: Sha256,
    bytes: u64,
    until_space: usize,
    resource_error: Option<String>,
    remaining: usize,
    workspace: &'a Workspace,
    directory: &'a Path,
    cancel: &'a AtomicBool,
}
impl Write for ExportWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::Error::other("input export cancelled"));
        }
        if !bytes.is_empty() && self.remaining == 0 {
            self.resource_error =
                Some("input export exceeds 16 MiB manifest or 32 MiB file limit".into());
            return Err(io::Error::other("input export file size limit"));
        }
        if self.until_space == 0 {
            if let Some(reason) = self
                .workspace
                .storage_policy()
                .export_reason(self.directory)
            {
                self.resource_error = Some(reason.clone());
                return Err(io::Error::other(reason));
            }
            self.until_space = 1024 * 1024;
        }
        let bytes = &bytes[..bytes
            .len()
            .min(64 * 1024)
            .min(self.until_space)
            .min(self.remaining)];
        let count = match self.file.write(bytes) {
            Err(error) if error.kind() == io::ErrorKind::StorageFull => {
                self.resource_error = Some("input export exhausted destination storage".into());
                return Err(error);
            }
            result => result?,
        };
        self.hash.update(&bytes[..count]);
        self.bytes = self
            .bytes
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::other("input export byte count overflow"))?;
        self.until_space -= count;
        self.remaining -= count;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
