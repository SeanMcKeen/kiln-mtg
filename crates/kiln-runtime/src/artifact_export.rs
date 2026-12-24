//! Owner-local exports: durable acceptance, bounded copies, completion marker
//! last. No model, policy or engine reconstruction is used by this module.
mod copy;
use crate::{Result, Workspace, invalid};
use kiln_protocol::workspace::{artifacts::FileDigest, *};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};

pub const MANIFEST: &str = "export.json";
pub const INVENTORY: &str = "inventory.jsonl";
const MARKER: &str = "export-operation.json";
const MAX_METADATA: usize = 16 * 1024 * 1024;
const FORMAT: ArtifactExportFormat = ArtifactExportFormat::V1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    job: Job,
    high_water: U64,
}
pub use kiln_protocol::workspace::ArtifactExportManifest as ExportManifest;
#[derive(Debug)]
pub struct Exports<'a> {
    workspace: &'a Workspace,
    connection: Connection,
}
impl<'a> Exports<'a> {
    pub fn open(workspace: &'a Workspace) -> Result<Self> {
        let connection = Connection::open(workspace.root().join(".kiln/exports.sqlite"))?;
        connection.busy_timeout(Duration::from_millis(500))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        connection.execute_batch("CREATE TABLE IF NOT EXISTS export_format(version INTEGER NOT NULL); INSERT INTO export_format SELECT 1 WHERE NOT EXISTS(SELECT 1 FROM export_format); CREATE TABLE IF NOT EXISTS exports(id TEXT PRIMARY KEY,caller TEXT NOT NULL,key TEXT NOT NULL,digest TEXT NOT NULL,request TEXT NOT NULL,snapshot TEXT NOT NULL,view TEXT NOT NULL,status TEXT NOT NULL,UNIQUE(caller,key)); CREATE INDEX IF NOT EXISTS export_status ON exports(status); CREATE UNIQUE INDEX IF NOT EXISTS export_single_active ON exports(status) WHERE status='running';")?;
        let version: i64 =
            connection.query_row("SELECT version FROM export_format", [], |row| row.get(0))?;
        if version != 1 {
            return Err(WorkspaceError::new(
                ErrorCode::VersionMismatch,
                "unsupported export journal format",
            )
            .into());
        }
        Ok(Self {
            workspace,
            connection,
        })
    }
    pub fn get(&self, id: Id) -> Result<ArtifactExportOperation> {
        let text: Option<String> = self
            .connection
            .query_row(
                "SELECT view FROM exports WHERE id=?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(serde_json::from_str(&text.ok_or_else(|| {
            WorkspaceError::new(ErrorCode::NotFound, "export operation does not exist")
        })?)?)
    }
    pub fn find(&self, id: Id) -> Result<Option<ArtifactExportOperation>> {
        let text: Option<String> = self
            .connection
            .query_row(
                "SELECT view FROM exports WHERE id=?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        text.map(|text| serde_json::from_str(&text).map_err(Into::into))
            .transpose()
    }
    pub fn has_running_reports(&self, run: Id) -> Result<bool> {
        Ok(self.connection.query_row("SELECT EXISTS(SELECT 1 FROM exports WHERE status='running' AND json_extract(view,'$.include_reports')=1 AND json_extract(view,'$.source_job.run_id')=?1)",[run.to_string()],|row|row.get(0))?)
    }
    fn store(&self, view: &ArtifactExportOperation) -> Result<()> {
        self.connection.execute("UPDATE exports SET view=json_set(json(?1),'$.cancel_requested',json(CASE WHEN json_extract(view,'$.cancel_requested') OR json_extract(?1,'$.cancel_requested') THEN 'true' ELSE 'false' END)),status=?3 WHERE id=?2",params![serde_json::to_string(view)?,view.operation_id.to_string(),serde_json::to_value(&view.status)?.as_str().ok_or_else(||invalid("invalid export status"))?])?;
        Ok(())
    }
    /// Retry lookup precedes admission/revision/destination validation.
    pub fn prior(
        &self,
        caller: &str,
        p: &ArtifactExportParams,
    ) -> Result<Option<ArtifactExportOperation>> {
        let digest = crate::json_hash::hash(&("artifacts.export", p))?;
        let row: Option<(String, String)> = self
            .connection
            .query_row(
                "SELECT digest,view FROM exports WHERE caller=?1 AND key=?2",
                params![caller, p.idempotency_key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match row {
            Some((old, view)) if old == digest => Ok(Some(serde_json::from_str(&view)?)),
            Some(_) => Err(WorkspaceError::new(
                ErrorCode::IdempotencyConflict,
                "export key was used with a different request",
            )
            .into()),
            None => Ok(None),
        }
    }
    pub fn begin(
        &mut self,
        caller: &str,
        p: &ArtifactExportParams,
    ) -> Result<ArtifactExportOperation> {
        if p.idempotency_key.is_empty() || p.idempotency_key.len() > 256 {
            return Err(invalid("export key must be 1–256 bytes"));
        }
        if let Some(view) = self.prior(caller, p)? {
            return Ok(view);
        }
        let active: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM exports WHERE status='running')",
            [],
            |row| row.get(0),
        )?;
        if active {
            let mut error = WorkspaceError::new(
                ErrorCode::ResourceLimit,
                "one artifact export is already running",
            );
            error.retryable = true;
            return Err(error.into());
        }
        let destination = destination(self.workspace, &p.destination)?;
        if fs::symlink_metadata(&destination).is_ok() {
            return Err(invalid(
                "export destination already exists; choose a new directory",
            ));
        }
        let registry = self.workspace.registry()?;
        let (job, high_water) =
            registry.export_snapshot(p.selection.run_id(), p.expected_revision)?;
        if p.include_reports
            && (job.state != JobState::Complete || job.report_status != ReportStatus::Ready)
        {
            return Err(invalid(
                "report export requires a completed run with a ready saved report",
            ));
        }
        if let ArtifactSelection::Game { game } = &p.selection {
            if p.include_reports {
                return Err(invalid("whole-run reports require run export scope"));
            }
            if !registry.committed_game_at(game, high_water)? {
                return Err(WorkspaceError::new(
                    ErrorCode::NotFound,
                    "selected game has not been committed",
                )
                .into());
            }
        }
        let snapshot = Snapshot {
            job: job.clone(),
            high_water,
        };
        let view = ArtifactExportOperation {
            kind: ArtifactExportKind::ArtifactExport,
            operation_id: crate::new_id(),
            status: OperationStatus::Running,
            selection: p.selection.clone(),
            viewer: p.viewer,
            destination: destination
                .to_str()
                .ok_or_else(|| invalid("export destination is not UTF-8"))?
                .into(),
            include_inputs: p.include_inputs,
            include_reports: p.include_reports,
            source_job: job,
            files: U64(0),
            bytes: U64(0),
            games: U64(0),
            cancel_requested: false,
            result: None,
            error: None,
        };
        let inserted = self.connection.execute(
            "INSERT OR IGNORE INTO exports VALUES(?1,?2,?3,?4,?5,?6,?7,'running')",
            params![
                view.operation_id.to_string(),
                caller,
                p.idempotency_key,
                crate::json_hash::hash(&("artifacts.export", p))?,
                serde_json::to_string(p)?,
                serde_json::to_string(&snapshot)?,
                serde_json::to_string(&view)?
            ],
        )?;
        if inserted == 0 {
            if let Some(view) = self.prior(caller, p)? {
                return Ok(view);
            }
            let mut error = WorkspaceError::new(
                ErrorCode::ResourceLimit,
                "one artifact export is already active",
            );
            error.retryable = true;
            return Err(error.into());
        }
        Ok(view)
    }
    pub fn cancel(&self, id: Id) -> Result<OperationCancelResult> {
        let view = self.get(id)?;
        let requested = view.status == OperationStatus::Running;
        if requested {
            self.connection.execute("UPDATE exports SET view=json_set(view,'$.cancel_requested',json('true')) WHERE id=?1 AND status='running'",[id.to_string()])?;
        }
        Ok(OperationCancelResult {
            kind: OperationCancelKind::CancelRequest,
            operation_id: id,
            status: view.status,
            cancel_requested: requested,
        })
    }
    pub fn progress(&self, id: Id, files: u64, bytes: u64, games: u64) -> Result<()> {
        let mut view = self.get(id)?;
        if view.status == OperationStatus::Running {
            view.files = U64(files);
            view.bytes = U64(bytes);
            view.games = U64(games);
            self.store(&view)?;
        }
        Ok(())
    }
    pub fn fail(&self, id: Id, error: WorkspaceError) -> Result<()> {
        let mut view = self.get(id)?;
        if view.status == OperationStatus::Running {
            view.status = OperationStatus::Failed;
            view.error = Some(error);
            view.result = None;
            self.store(&view)?;
        }
        Ok(())
    }
    /// A prepared result is durable before its completion marker is published.
    fn prepare(&self, id: Id, result: ArtifactExportResult) -> Result<ArtifactExportOperation> {
        let mut view = self.get(id)?;
        view.files = result.files;
        view.bytes = result.bytes;
        view.games = result.games;
        view.result = Some(result);
        self.store(&view)?;
        Ok(view)
    }
    fn complete(&self, id: Id) -> Result<ArtifactExportOperation> {
        let mut view = self.get(id)?;
        view.status = OperationStatus::Complete;
        view.error = None;
        self.store(&view)?;
        self.get(id)
    }
    /// Interrupted copies are not restarted into an existing destination.
    /// A durable prepared result + exact published marker recovers lost success.
    pub fn recover(&self) -> Result<()> {
        let mut stmt = self
            .connection
            .prepare("SELECT id FROM exports WHERE status='running' ORDER BY id")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        for id in rows {
            let id: Id = id?
                .parse()
                .map_err(|_| invalid("invalid export journal identifier"))?;
            let view = self.get(id)?;
            let recovered = self.published(&view);
            if matches!(recovered, Ok(true)) {
                self.complete(id)?;
            } else {
                self.fail(id,WorkspaceError::new(ErrorCode::OperationCancelled,"export interrupted by service restart; incomplete output was preserved; choose a new destination for a new export"))?;
            }
        }
        Ok(())
    }
    fn published(&self, view: &ArtifactExportOperation) -> Result<bool> {
        let Some(result) = &view.result else {
            return Ok(false);
        };
        let root = Path::new(&view.destination);
        copy::plain_directory(root)?;
        let bytes = copy::read_small(&root.join(MANIFEST), MAX_METADATA)?;
        let saved: ExportManifest = serde_json::from_slice(&bytes)?;
        if saved != manifest(view, result.clone()) {
            return Ok(false);
        }
        let inventory = copy::plain_file(&root.join(INVENTORY))?;
        Ok(inventory.len() == result.inventory_bytes.0)
    }
    pub fn execute(&self, id: Id, cancel: &AtomicBool) -> Result<ArtifactExportOperation> {
        let view = self.get(id)?;
        if view.status != OperationStatus::Running {
            return Ok(view);
        };
        if self.published(&view).unwrap_or(false) {
            return self.complete(id);
        }
        let snapshot: String = self.connection.query_row(
            "SELECT snapshot FROM exports WHERE id=?1",
            [id.to_string()],
            |row| row.get(0),
        )?;
        let snapshot: Snapshot = serde_json::from_str(&snapshot)?;
        match copy::execute(self, &view, &snapshot, cancel) {
            Ok(result) => Ok(result),
            Err(error) => {
                if self.published(&self.get(id)?).unwrap_or(false) {
                    return self.complete(id);
                }
                let detail = match &error {
                    crate::Error::Command(error) => error.clone(),
                    crate::Error::Io(error) if error.kind() == std::io::ErrorKind::StorageFull => {
                        WorkspaceError::new(
                            ErrorCode::ResourceLimit,
                            "export destination exhausted storage",
                        )
                    }
                    _ => WorkspaceError::new(
                        ErrorCode::Internal,
                        "artifact export failed; inspect service diagnostics and any incomplete destination",
                    ),
                };
                eprintln!("kiln artifact export {id}: {error}");
                self.fail(id, detail)?;
                self.get(id)
            }
        }
    }
}
fn manifest(view: &ArtifactExportOperation, result: ArtifactExportResult) -> ExportManifest {
    ExportManifest{format:FORMAT,operation_id:view.operation_id,workspace_id:view.source_job.workspace_id,viewer:view.viewer,selection:view.selection.clone(),source_job:view.source_job.clone(),include_inputs:view.include_inputs,include_reports:view.include_reports,result,warnings:vec!["Owner-only: original setup, seeds, private hands, source specifications and local paths may be included. No credential store or terminal environment is read. Frozen source text is copied as provided.".into(),"A finite committed-ledger snapshot; unfinished attempts, future commits and execution failures are excluded. No engine, card database or executable is bundled. This is not workspace restore.".into(),"Copied original bundles preserve their bytes and source workspace identity. Inventory paths are relative to this export. Counts exclude the inventory and publication markers.".into()]}
}
fn destination(workspace: &Workspace, value: &str) -> Result<PathBuf> {
    if value.is_empty() || value.len() > 4096 || !Path::new(value).is_absolute() {
        return Err(invalid(
            "export destination must be an absolute path of at most 4096 bytes",
        ));
    }
    let path = Path::new(value);
    let name = path
        .file_name()
        .ok_or_else(|| invalid("export needs a new directory name"))?;
    let parent = fs::canonicalize(
        path.parent()
            .ok_or_else(|| invalid("export needs a parent directory"))?,
    )?;
    let destination = parent.join(name);
    if crate::input_export::protected_destination(workspace, &parent, &destination)? {
        return Err(invalid(
            "artifact exports must be outside the source workspace's managed .kiln and runs directories",
        ));
    }
    Ok(destination)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InventoryRow {
    path: String,
    digest: FileDigest,
}
