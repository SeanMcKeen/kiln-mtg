//! Synchronous managed orchestration. Transports can host this on a blocking
//! worker; dropping a transport is not a cancellation request. Only original
//! captured results are published. The legacy batch runner is never called.
use crate::{
    InputSnapshot, JobAction, JobMutation, Result, SubmitJob, Workspace, artifacts::ArtifactStore,
    invalid, new_id,
};
use kiln_data::CardDb;
use kiln_protocol::{
    Spec,
    spec::{DeckSource, PolicySpec},
    workspace::{
        EngineIdentity, ErrorCode, ExecutionProfile, Id, Job, JobState, ReportStatus,
        WorkspaceError, artifacts::GameKey,
    },
};
use kiln_sim::{experiment::Experiment, library::Library};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

pub const BUILD_ID: &str = env!("KILN_BUILD_ID");

/// Pause drains games already started. Cancel discards the current uncommitted
/// batch and is checked by the engine between decisions. Neither interrupts a
/// blocking policy call. No paid API policy is admitted by this executor.
#[derive(Debug, Default)]
pub struct RunControl {
    pause: AtomicBool,
    cancel: AtomicBool,
    halt: Arc<AtomicBool>,
}
impl RunControl {
    pub fn request_pause(&self) {
        self.pause.store(true, Ordering::Release);
        self.halt.store(true, Ordering::Release);
    }
    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        self.halt.store(true, Ordering::Release);
    }
    fn stopped(&self) -> bool {
        self.pause.load(Ordering::Acquire) || self.cancel.load(Ordering::Acquire)
    }
}

#[derive(Debug)]
pub struct PreparedSubmission {
    pub request: SubmitJob,
    pub submitted_spec_hash: String,
    pub execution_spec_hash: String,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub struct ManagedExecutor<'a> {
    workspace: &'a Workspace,
    db: &'a CardDb,
    library: &'a Library,
}
impl<'a> ManagedExecutor<'a> {
    pub fn new(workspace: &'a Workspace, db: &'a CardDb, library: &'a Library) -> Self {
        Self {
            workspace,
            db,
            library,
        }
    }

    /// Copy referenced inputs before validation; execution never reopens the
    /// caller's deck or playbook paths. Submission itself does not play games.
    pub fn submit(
        &self,
        caller: &str,
        key: &str,
        spec: Spec,
        spec_dir: &Path,
        profile: ExecutionProfile,
    ) -> Result<Job> {
        let prepared = self.prepare_submission(spec, spec_dir, profile)?;
        self.workspace
            .registry()?
            .submit(caller, key, &prepared.request)
    }

    pub fn prepare_submission(
        &self,
        spec: Spec,
        spec_dir: &Path,
        profile: ExecutionProfile,
    ) -> Result<PreparedSubmission> {
        self.prepare_submission_controlled(spec, spec_dir, profile, &crate::cancel::NEVER)
    }

    /// Cancel obsolete preparation without pinning/submitting any job. The
    /// current parser/compiler call is cooperative only at its outer boundary.
    pub fn prepare_submission_controlled(
        &self,
        spec: Spec,
        spec_dir: &Path,
        profile: ExecutionProfile,
        cancel: &AtomicBool,
    ) -> Result<PreparedSubmission> {
        crate::cancel::finish(
            cancel,
            self.prepare_submission_inner(spec, spec_dir, profile, cancel),
        )
    }

    fn prepare_submission_inner(
        &self,
        spec: Spec,
        spec_dir: &Path,
        profile: ExecutionProfile,
        cancel: &AtomicBool,
    ) -> Result<PreparedSubmission> {
        crate::cancel::check(cancel)?;
        self.check_slots(profile.worker_slots)?;
        let mut budget = crate::preparation::InputBudget::new(&spec, cancel)?;
        let spec = kiln_protocol::validate(spec)
            .map_err(|e| invalid(e.to_string()))?
            .spec;
        let decks = spec
            .decks
            .iter()
            .filter_map(|d| match &d.source {
                DeckSource::File(p) => Some(p),
                _ => None,
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|p| Ok((p.clone(), budget.read(&spec_dir.join(p), cancel)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let playbooks = kiln_protocol::parse::playbook_paths(&spec)
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|p| Ok((p.clone(), budget.read(&spec_dir.join(&p), cancel)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let mut input = InputSnapshot {
            spec,
            decks,
            playbooks,
            identity: EngineIdentity {
                engine_version: "pending".into(),
                build_hash: "pending".into(),
                card_db_hash: "pending".into(),
                pool_hash: "pending".into(),
            },
        };
        // Reject nested API recipes before constructing an experiment.
        input.validate()?;
        let experiment = self.prepare_controlled(&input, cancel)?;
        input.identity = identity(&experiment);
        Ok(PreparedSubmission {
            submitted_spec_hash: kiln_protocol::validate(input.spec.clone())
                .map_err(|e| invalid(e.to_string()))?
                .hash,
            execution_spec_hash: experiment.resolved.hash.clone(),
            warnings: experiment.warnings.clone(),
            request: SubmitJob {
                name: input.spec.name.clone(),
                input,
                profile,
            },
        })
    }

    /// Check a resume against installed immutable identities without mutating
    /// the job. The service then applies its caller's revision/key atomically.
    pub fn resume_identity(&self, run_id: Id) -> Result<EngineIdentity> {
        let registry = self.workspace.registry()?;
        let input = registry.inputs(run_id)?;
        input.check_job_controlled(&registry.get(run_id)?, &crate::cancel::NEVER)?;
        Ok(identity(&self.prepare(&input)?))
    }

    /// An explicit resume validates installed build/data before changing state.
    /// Startup recovery must be called once by the workspace owner, never by
    /// each concurrent executor (which could interrupt another live job).
    pub fn resume(&self, run_id: Id) -> Result<Job> {
        let mut registry = self.workspace.registry()?;
        let input = registry.inputs(run_id)?;
        input.check_job_controlled(&registry.get(run_id)?, &crate::cancel::NEVER)?;
        let experiment = self.prepare(&input)?;
        let current = identity(&experiment);
        self.change(
            run_id,
            JobAction::Resume { identity: current },
            &mut registry,
        )
    }

    /// Run an already queued job. Callback observes durable progress only and
    /// may request pause/cancel through control. Calls for different jobs share
    /// the same Workspace resource budget. Calls for one job never overlap.
    pub fn execute(
        &self,
        run_id: Id,
        control: &RunControl,
        on_progress: &(dyn Fn(&Job) + Sync),
    ) -> Result<Job> {
        self.workspace.registry()?.get(run_id)?;
        let store = ArtifactStore::new(self.workspace);
        // Establish the private run directory before creating its execution lock.
        let publication = store.publication_lock_controlled(run_id, &control.halt);
        if matches!(&publication, Err(crate::Error::Command(error)) if error.code == ErrorCode::OperationCancelled)
            && control.stopped()
        {
            let job = self.stop(run_id, control, &mut self.workspace.registry()?)?;
            on_progress(&job);
            return Ok(job);
        }
        drop(publication?);
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(store.run_directory(run_id).join(".execution.lock"))?;
        lock.try_lock()
            .map_err(|_| invalid("this job already has an executor"))?;
        let result = self.execute_inner(run_id, control, on_progress, &store);
        if let Err(error) = &result {
            let mut registry = self.workspace.registry()?;
            let job = registry.get(run_id)?;
            if matches!(error, crate::Error::Command(error) if error.code == ErrorCode::OperationCancelled)
                && control.stopped()
                && job.state != JobState::Complete
            {
                return self.stop(run_id, control, &mut registry);
            }
            if matches!(
                job.state,
                JobState::Running | JobState::PauseRequested | JobState::Cancelling
            ) {
                self.change(
                    run_id,
                    JobAction::Fail {
                        reason: format!("managed execution: {error}"),
                        recoverable: true,
                    },
                    &mut registry,
                )?;
            }
        }
        result
    }

    fn execute_inner(
        &self,
        run_id: Id,
        control: &RunControl,
        on_progress: &(dyn Fn(&Job) + Sync),
        store: &ArtifactStore<'_>,
    ) -> Result<Job> {
        let mut registry = self.workspace.registry()?;
        let input = registry.inputs(run_id)?;
        let mut job = registry.get(run_id)?;
        input.check_job_controlled(&job, &control.halt)?;
        let experiment = self.prepare_controlled(&input, &control.halt)?;
        if identity(&experiment) != job.identity {
            return Err(WorkspaceError::new(
                ErrorCode::VersionMismatch,
                "installed engine/data differs from frozen input",
            )
            .into());
        }
        self.check_slots(job.profile.worker_slots)?;
        self.write_run_metadata(&job, &input, &experiment, store, &control.halt)?;
        job = registry
            .reconcile_artifacts_controlled(run_id, &control.halt)?
            .job;
        if job.state == JobState::Complete {
            return self.ensure_report(
                job,
                &input,
                &experiment,
                store,
                &mut registry,
                &control.halt,
            );
        }
        if job.state != JobState::Queued {
            return Err(invalid(
                "execution requires a queued job; resume stopped jobs explicitly",
            ));
        }
        let lease = self
            .workspace
            .workers()
            .acquire(job.profile.worker_slots, || {
                control.stopped()
                    || registry
                        .get(run_id)
                        .map_or(true, |j| j.state != JobState::Queued)
            })?;
        if lease.is_none() {
            return self.stop(run_id, control, &mut registry);
        }
        // User intent may have changed while waiting for capacity.
        job = registry.get(run_id)?;
        if job.state != JobState::Queued {
            return Ok(job);
        }
        if control.stopped() {
            return self.stop(run_id, control, &mut registry);
        }
        job = self.change(run_id, JobAction::Start, &mut registry)?;
        let elapsed_base = job.checkpointed_active_ms;
        let execution_started = Instant::now();
        on_progress(&job);
        if job.state != JobState::Running {
            return Ok(job);
        }
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(job.profile.worker_slots as usize)
            .build()
            .map_err(|e| invalid(e.to_string()))?;
        // Lazy task enumeration: never allocate games * configurations tasks.
        let configs = experiment.configs();
        let config_ids: Vec<_> = configs
            .iter()
            .map(|c| crate::artifacts::configuration_id(run_id, &c.name))
            .collect();
        let mut tasks =
            (0..experiment.games()).flat_map(|index| (0..configs.len()).map(move |c| (c, index)));
        loop {
            if control.stopped() {
                job = self.stop(run_id, control, &mut registry)?;
                break;
            }
            job = registry.get(run_id)?;
            if job.state == JobState::Cancelling {
                job = self.change(run_id, JobAction::Stopped, &mut registry)?;
                break;
            }
            if job.state == JobState::PauseRequested {
                job = self.change(run_id, JobAction::Drained, &mut registry)?;
                break;
            }
            if job.state != JobState::Running {
                break;
            }
            let mut batch = Vec::with_capacity(job.profile.worker_slots as usize);
            let mut admission_stopped = false;
            let mut until_poll = 0u8;
            for (c, index) in tasks.by_ref() {
                if until_poll == 0
                    && (control.stopped() || registry.get(run_id)?.state != JobState::Running)
                {
                    admission_stopped = true;
                    break;
                }
                until_poll = (until_poll + 1) % 128;
                let key = GameKey {
                    run_id,
                    config_id: config_ids[c],
                    game_index: index.into(),
                };
                if !registry.has_committed_game(&key)? {
                    batch.push((c, index));
                }
                if batch.len() == job.profile.worker_slots as usize {
                    break;
                }
            }
            if admission_stopped {
                continue;
            }
            if batch.is_empty() {
                job = self.change(run_id, JobAction::Complete, &mut registry)?;
                break;
            }
            if let Some(reason) = self
                .workspace
                .storage_policy()
                .pause_reason(self.workspace.root())
            {
                job = self.pause_for_storage(run_id, &reason, &mut registry)?;
                break;
            }
            let played: Vec<_> = pool.install(|| {
                batch
                    .par_iter()
                    .map(|(c, i)| {
                        let key = GameKey {
                            run_id,
                            config_id: config_ids[*c],
                            game_index: (*i).into(),
                        };
                        let (mut capture, live) =
                            store.capture_observed(key, job.profile.retention)?;
                        let played = experiment.play_captured_to(
                            &configs[*c],
                            *i,
                            &control.cancel,
                            job.profile.retention,
                            &mut capture,
                        )?;
                        Ok::<_, crate::Error>(played.map(|played| (played, capture, live)))
                    })
                    .collect()
            });
            // Cancel never turns a partial game into a statistical cap. Pause
            // publishes all completed in-flight games before becoming paused.
            if control.cancel.load(Ordering::Acquire)
                || registry.get(run_id)?.state == JobState::Cancelling
            {
                job = self.stop_cancel(run_id, &mut registry)?;
                break;
            }
            let mut published = Vec::with_capacity(played.len());
            let mut previews = Vec::with_capacity(played.len());
            for game in played {
                let (game, capture, live) =
                    game?.ok_or_else(|| invalid("execution stopped without cancellation"))?;
                let bundle = store.prepare_streamed(&job, &game, capture)?.publish()?;
                published.push(bundle);
                previews.push(live);
            }
            job = registry
                .adopt_bundles(
                    run_id,
                    &published,
                    measured_elapsed(elapsed_base, execution_started)?,
                )?
                .job;
            for (live, bundle) in previews.iter().zip(&published) {
                live.adopted(bundle);
            }
            on_progress(&job);
            if job.state == JobState::Failed {
                break;
            }
        }
        if job.state == JobState::Cancelling {
            job = self.change(run_id, JobAction::Stopped, &mut registry)?;
        }
        drop(pool);
        let final_elapsed = measured_elapsed(elapsed_base, execution_started)?;
        drop(lease); // reports reserve no simulation workers
        if let Some(elapsed_ms) = final_elapsed {
            job = self.change(
                run_id,
                JobAction::RecordActiveTime { elapsed_ms },
                &mut registry,
            )?;
        }
        on_progress(&job);
        if job.state == JobState::Complete {
            self.ensure_report(
                job,
                &input,
                &experiment,
                store,
                &mut registry,
                &control.halt,
            )
        } else {
            Ok(job)
        }
    }

    /// Rebuild only saved projections. This entry point cannot enter the
    /// simulation task loop or acquire a simulation worker lease.
    pub fn retry_report(&self, run_id: Id) -> Result<Job> {
        self.retry_report_controlled(run_id, &Arc::new(AtomicBool::new(false)))
    }

    pub fn retry_report_controlled(&self, run_id: Id, cancel: &Arc<AtomicBool>) -> Result<Job> {
        let store = ArtifactStore::new(self.workspace);
        let mut registry = self.workspace.registry()?;
        if registry.get(run_id)?.state != JobState::Complete {
            return Err(invalid("report retry requires a completed job"));
        }
        let result = (|| {
            crate::cancel::check(cancel)?;
            drop(store.publication_lock_controlled(run_id, cancel)?);
            let lock = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(store.run_directory(run_id).join(".execution.lock"))?;
            lock.try_lock()
                .map_err(|_| invalid("this job already has an executor or report builder"))?;
            let input = registry.inputs(run_id)?;
            let current = registry.get(run_id)?;
            input.check_job_controlled(&current, cancel)?;
            let experiment = self.prepare_controlled(&input, cancel)?;
            if identity(&experiment) != current.identity {
                return Err(WorkspaceError::new(
                    ErrorCode::VersionMismatch,
                    "installed engine/data differs from frozen input",
                )
                .into());
            }
            let job = registry.reconcile_artifacts_controlled(run_id, cancel)?.job;
            if job.state != JobState::Complete {
                return Err(invalid("report retry lost completed original evidence"));
            }
            self.ensure_report(job, &input, &experiment, &store, &mut registry, cancel)
        })();
        if let Err(error) = &result {
            let job = registry.get(run_id)?;
            if job.state == JobState::Complete && job.report_status == ReportStatus::Building {
                self.change(
                    run_id,
                    JobAction::ReportFailure {
                        error: report_error(error),
                    },
                    &mut registry,
                )?;
            }
        }
        result
    }

    fn pause_for_storage(
        &self,
        run_id: Id,
        reason: &str,
        registry: &mut crate::Registry<'_>,
    ) -> Result<Job> {
        // Re-evaluate intent after revision races: a storage pause must not turn
        // an acknowledged cancel into a failure or resume a terminal job.
        for _ in 0..16 {
            let job = registry.get(run_id)?;
            let action = match job.state {
                JobState::Queued | JobState::Running => JobAction::PauseForStorage {
                    reason: reason.to_owned(),
                },
                JobState::PauseRequested => JobAction::Drained,
                JobState::Cancelling => return self.stop_cancel(run_id, registry),
                _ => return Ok(job),
            };
            let mutation = JobMutation {
                run_id,
                expected_revision: job.revision,
                action,
            };
            match registry.act("executor", &new_id().to_string(), &mutation) {
                Ok(job) if job.state == JobState::PauseRequested => continue,
                Ok(job) => return Ok(job),
                Err(crate::Error::Command(error)) if error.code == ErrorCode::RevisionConflict => {
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
        Err(WorkspaceError::new(
            ErrorCode::RevisionConflict,
            "job kept changing during storage pause",
        )
        .into())
    }

    fn stop_cancel(&self, run_id: Id, registry: &mut crate::Registry<'_>) -> Result<Job> {
        let mut job = registry.get(run_id)?;
        if matches!(
            job.state,
            JobState::Queued | JobState::Running | JobState::PauseRequested
        ) {
            job = self.change(run_id, JobAction::Cancel, registry)?;
        }
        if job.state == JobState::Cancelling {
            job = self.change(run_id, JobAction::Stopped, registry)?;
        }
        Ok(job)
    }
    fn stop(
        &self,
        run_id: Id,
        control: &RunControl,
        registry: &mut crate::Registry<'_>,
    ) -> Result<Job> {
        if control.cancel.load(Ordering::Acquire) {
            return self.stop_cancel(run_id, registry);
        }
        let mut job = registry.get(run_id)?;
        if matches!(job.state, JobState::Queued | JobState::Running) {
            job = self.change(run_id, JobAction::Pause, registry)?;
        }
        if job.state == JobState::PauseRequested {
            job = self.change(run_id, JobAction::Drained, registry)?;
        }
        Ok(job)
    }
    fn check_slots(&self, slots: u32) -> Result<()> {
        if slots == 0 || slots > self.workspace.workers().capacity() {
            Err(invalid("worker slots exceed workspace capacity"))
        } else {
            Ok(())
        }
    }
    fn change(
        &self,
        run_id: Id,
        action: JobAction,
        registry: &mut crate::Registry<'_>,
    ) -> Result<Job> {
        // Internal executor decisions always consult current revision. Public
        // user commands still reject stale revisions rather than auto retry.
        let mut mutation = JobMutation {
            run_id,
            expected_revision: kiln_protocol::workspace::U64(0),
            action,
        };
        for _ in 0..16 {
            let job = registry.get(run_id)?;
            if matches!(mutation.action, JobAction::Start | JobAction::Complete)
                && matches!(
                    job.state,
                    JobState::Paused
                        | JobState::Cancelled
                        | JobState::Cancelling
                        | JobState::Failed
                        | JobState::Interrupted
                        | JobState::Complete
                )
            {
                return Ok(job);
            }
            mutation.expected_revision = job.revision;
            match registry.act("executor", &new_id().to_string(), &mutation) {
                Err(crate::Error::Command(e)) if e.code == ErrorCode::RevisionConflict => {}
                result => return result,
            }
        }
        Err(invalid("job kept changing during executor transition"))
    }
    pub(crate) fn prepare(&self, input: &InputSnapshot) -> Result<Experiment> {
        self.prepare_controlled(input, &crate::cancel::NEVER)
    }
    fn prepare_controlled(&self, input: &InputSnapshot, cancel: &AtomicBool) -> Result<Experiment> {
        crate::cancel::finish(cancel, self.prepare_inner(input, cancel))
    }
    fn prepare_inner(&self, input: &InputSnapshot, cancel: &AtomicBool) -> Result<Experiment> {
        crate::cancel::check(cancel)?;
        input.validate()?;
        crate::cancel::check(cancel)?;
        let temp = tempfile::Builder::new()
            .prefix("prepare-")
            .tempdir_in(self.workspace.root().join(".kiln"))?;
        let mut spec = input.spec.clone();
        for deck in &mut spec.decks {
            crate::cancel::check(cancel)?;
            if let DeckSource::File(p) = &deck.source {
                deck.source = DeckSource::Text(
                    input
                        .decks
                        .get(p)
                        .ok_or_else(|| invalid("missing frozen deck"))?
                        .clone(),
                );
            }
        }
        let mut paths = BTreeMap::new();
        for (original, text) in &input.playbooks {
            crate::cancel::check(cancel)?;
            let safe = format!("{:x}.rhai", Sha256::digest(text.as_bytes()));
            fs::write(temp.path().join(&safe), text)?;
            paths.insert(original.clone(), safe);
        }
        for policy in spec.policies.values_mut() {
            crate::cancel::check(cancel)?;
            rewrite(policy, &paths)?;
        }
        // All execution inputs are owned by Experiment after preparation;
        // temporary scripts are no longer read once compilation completes.
        let resolved = kiln_protocol::validate(spec).map_err(|e| invalid(e.to_string()))?;
        crate::cancel::check(cancel)?;
        let mut exp =
            Experiment::prepare_controlled(resolved, temp.path(), self.db, self.library, cancel)
                .map_err(|e| invalid(e.to_string()))?;
        exp.spec_dir = None;
        Ok(exp)
    }
    fn write_run_metadata(
        &self,
        job: &Job,
        input: &InputSnapshot,
        experiment: &Experiment,
        store: &ArtifactStore<'_>,
        cancel: &AtomicBool,
    ) -> Result<()> {
        crate::cancel::check(cancel)?;
        let metadata =
            crate::run_metadata::RunMetadata::from_frozen(job, input, &experiment.resolved.hash)?;
        let result = derived_output(
            &store.run_directory(job.run_id),
            "workspace-run.json",
            |file| {
                crate::cancel::check(cancel)?;
                serde_json::to_writer_pretty(file, &metadata)?;
                Ok(())
            },
        );
        crate::cancel::finish(cancel, result)
    }
    fn ensure_report(
        &self,
        mut job: Job,
        input: &InputSnapshot,
        experiment: &Experiment,
        store: &ArtifactStore<'_>,
        registry: &mut crate::Registry<'_>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Job> {
        if job.report_status == ReportStatus::Ready {
            return Ok(job);
        }
        // A report builder lost on process death is safe to retry from bundles.
        if job.report_status != ReportStatus::Building {
            job = self.change(
                job.run_id,
                JobAction::Report {
                    status: ReportStatus::Building,
                },
                registry,
            )?;
        }
        let result = (|| -> Result<()> {
            crate::cancel::check(cancel)?;
            let _lease = self
                .workspace
                .report_workers()
                .acquire(1, || cancel.load(Ordering::Acquire))?
                .ok_or_else(|| {
                    WorkspaceError::new(
                        ErrorCode::OperationCancelled,
                        "report generation cancelled while queued",
                    )
                })?;
            self.write_run_metadata(&job, input, experiment, store, cancel)?;
            let manifest = kiln_protocol::RunManifest {
                run: input.spec.name.clone(),
                spec_hash: kiln_protocol::validate(input.spec.clone())
                    .map_err(|e| invalid(e.to_string()))?
                    .hash,
                card_db: job.identity.card_db_hash.clone(),
                engine: job.identity.engine_version.clone(),
                games_total: job.planned_games.0,
                games_done: job.committed_games.0,
                status: kiln_protocol::RunStatus::Complete,
                warnings: experiment.warnings.clone(),
                spec_dir: None,
            };
            let dir = store.run_directory(job.run_id);
            let stage = tempfile::Builder::new()
                .prefix("report-")
                .tempdir_in(self.workspace.root().join(".kiln"))?;
            crate::report_projection::write_records(
                self.workspace,
                store,
                registry,
                &job,
                input,
                stage.path(),
                cancel,
            )?;
            derived(
                stage.path(),
                "run.json",
                &serde_json::to_vec_pretty(&manifest)?,
            )?;
            derived(
                stage.path(),
                "spec.resolved.yaml",
                &serde_json::to_vec_pretty(&input.spec)?,
            )?;
            // Reports consume saved observations; no policy selection/replay.
            // Build privately, then publish projections without following any
            // preexisting output-file symlinks or exposing half-written JSON.
            crate::cancel::finish(
                cancel,
                crate::report_projection::write_report(
                    self.workspace,
                    stage.path(),
                    &input.spec,
                    &manifest,
                    cancel,
                ),
            )?;
            crate::cancel::check(cancel)?;
            for name in [
                "games.jsonl",
                "run.json",
                "spec.resolved.yaml",
                "report.json",
                "report.md",
            ] {
                derived_copy(self.workspace, &dir, name, &stage.path().join(name), cancel)?;
            }
            if stage.path().join("games.csv").exists() {
                derived_copy(
                    self.workspace,
                    &dir,
                    "games.csv",
                    &stage.path().join("games.csv"),
                    cancel,
                )?;
            }
            crate::cancel::check(cancel)?;
            Ok(())
        })();
        let result = crate::cancel::finish(cancel, result).and_then(|()| {
            self.change(
                job.run_id,
                JobAction::Report {
                    status: ReportStatus::Ready,
                },
                registry,
            )
        });
        if let Err(error) = &result {
            let current = registry.get(job.run_id)?;
            if current.state == JobState::Complete
                && current.report_status == ReportStatus::Building
            {
                self.change(
                    job.run_id,
                    JobAction::ReportFailure {
                        error: report_error(error),
                    },
                    registry,
                )?;
            }
        }
        result
    }
}
fn identity(experiment: &Experiment) -> EngineIdentity {
    EngineIdentity {
        engine_version: env!("CARGO_PKG_VERSION").into(),
        build_hash: BUILD_ID.into(),
        card_db_hash: experiment.card_db.clone(),
        pool_hash: format!("{:016x}", kiln_engine::replay::pool_hash(experiment.pool())),
    }
}
pub(crate) fn rewrite(policy: &mut PolicySpec, paths: &BTreeMap<String, String>) -> Result<()> {
    match policy {
        PolicySpec::Compose { chain } => {
            for p in chain {
                rewrite(p, paths)?;
            }
        }
        PolicySpec::Playbook { playbook, fallback } => {
            *playbook = paths
                .get(playbook)
                .ok_or_else(|| invalid("missing frozen playbook"))?
                .clone();
            if let Some(p) = fallback {
                rewrite(p, paths)?;
            }
        }
        PolicySpec::Search { guide: Some(p), .. } => rewrite(p, paths)?,
        PolicySpec::Llm { .. } => return Err(invalid("API execution adapter is not enabled")),
        _ => {}
    }
    Ok(())
}
fn derived(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    derived_output(dir, name, |file| {
        file.write_all(bytes)?;
        Ok(())
    })
}
fn derived_copy(
    workspace: &Workspace,
    dir: &Path,
    name: &str,
    source: &Path,
    cancel: &AtomicBool,
) -> Result<()> {
    crate::cancel::check(cancel)?;
    derived_output(dir, name, |file| {
        std::io::copy(
            &mut crate::cancel::Reader::new(
                crate::storage::ReportCopyReader::new(std::fs::File::open(source)?, workspace),
                cancel,
            ),
            file,
        )?;
        crate::cancel::check(cancel)?;
        Ok(())
    })
}
fn derived_output(
    dir: &Path,
    name: &str,
    write: impl FnOnce(&mut std::fs::File) -> Result<()>,
) -> Result<()> {
    let mut temp = tempfile::Builder::new()
        .prefix(".derived-")
        .tempfile_in(dir)?;
    write(temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    temp.persist(dir.join(name))
        .map_err(|error| crate::Error::Io(error.error))?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

/// Service-wide immutable identity; computed once from the installed library.
pub fn installed_identity(db: &CardDb, library: &Library) -> EngineIdentity {
    let (pool, _) = library.pool();
    EngineIdentity {
        engine_version: env!("CARGO_PKG_VERSION").into(),
        build_hash: BUILD_ID.into(),
        card_db_hash: db.id(),
        pool_hash: format!("{:016x}", kiln_engine::replay::pool_hash(&pool)),
    }
}

fn report_error(error: &crate::Error) -> WorkspaceError {
    if let crate::Error::Command(error) = error {
        return error.clone();
    }
    let code = match error {
        crate::Error::Database(rusqlite::Error::SqliteFailure(error, _))
            if matches!(
                error.code,
                rusqlite::ErrorCode::DiskFull | rusqlite::ErrorCode::OutOfMemory
            ) =>
        {
            ErrorCode::ResourceLimit
        }
        crate::Error::Io(error) if error.kind() == std::io::ErrorKind::StorageFull => {
            ErrorCode::ResourceLimit
        }
        _ => ErrorCode::Internal,
    };
    WorkspaceError::new(code, error.to_string())
}

fn measured_elapsed(
    base: Option<kiln_protocol::workspace::U64>,
    started: Instant,
) -> Result<Option<kiln_protocol::workspace::U64>> {
    let Some(base) = base else {
        return Ok(None);
    };
    let millis = u64::try_from(started.elapsed().as_millis())
        .ok()
        .and_then(|ms| base.0.checked_add(ms))
        .ok_or_else(|| {
            WorkspaceError::new(ErrorCode::ResourceLimit, "active time counter exceeds u64")
        })?;
    Ok(Some(kiln_protocol::workspace::U64(millis)))
}
