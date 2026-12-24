use std::{
    fs::{self, File},
    io::Read,
    path::{Component, Path},
    sync::{Arc, atomic::AtomicBool},
};

use kiln_engine::{
    CardPool, Game,
    decision::{Choice, DecisionId},
    replay::{REPLAY_FORMAT, pool_hash},
};
use kiln_protocol::{
    GameRecord,
    workspace::{
        EngineIdentity, ErrorCode, Id, Retention, U64, WorkspaceError,
        artifacts::{BundleManifest, FailureKind},
    },
};
use kiln_sim::experiment::capture::{DecisionLog, EventLog};

use super::{
    ArtifactStore, COMMIT, SEGMENT_BYTES, VerifiedBundle, configuration_id, corrupt, digest,
    digest_controlled, read_json, require_directory, safe_file,
};
use crate::Result;

impl ArtifactStore<'_> {
    /// Verify checksums and the complete inventory before trusting a bundle.
    /// This never invokes a policy or attempts to regenerate missing files.
    pub fn verify_directory(&self, directory: &Path) -> Result<VerifiedBundle> {
        self.verify_directory_controlled(directory, &crate::cancel::NEVER)
    }

    pub fn verify_directory_controlled(
        &self,
        directory: &Path,
        cancel: &AtomicBool,
    ) -> Result<VerifiedBundle> {
        crate::cancel::finish(cancel, self.verify_directory_inner(directory, cancel))
    }

    fn verify_directory_inner(
        &self,
        directory: &Path,
        cancel: &AtomicBool,
    ) -> Result<VerifiedBundle> {
        crate::cancel::check(cancel)?;
        let run_root = self.workspace.root().join("runs");
        let relative = directory
            .strip_prefix(&run_root)
            .map_err(|_| corrupt("bundle is outside workspace runs"))?;
        let mut parent = run_root;
        require_directory(&parent)?;
        for component in relative.components() {
            if !matches!(component, Component::Normal(_)) {
                return Err(corrupt("noncanonical bundle location"));
            }
            parent.push(component);
            require_directory(&parent)?;
        }
        let manifest: BundleManifest = read_json_controlled(&directory.join(COMMIT), cancel)?;
        if manifest.workspace_id != self.workspace.id()
            || manifest.key.config_id
                != configuration_id(manifest.key.run_id, &manifest.config_name)
        {
            return Err(corrupt("bundle workspace/configuration identity differs"));
        }
        let expected = if manifest.failure.is_some() {
            self.run_directory(manifest.key.run_id)
                .join("failures")
                .join(manifest.key.config_id.to_string())
                .join(manifest.key.game_index.to_string())
                .join(manifest.attempt_id.to_string())
        } else {
            self.game_directory(&manifest.key)
        };
        if expected != directory {
            return Err(corrupt("bundle key does not match its published path"));
        }
        for name in ["record.json", "decisions.jsonl.zst", "events.index.json"] {
            if !manifest.files.contains_key(name) {
                return Err(corrupt(format!("bundle is missing {name}")));
            }
        }
        if !manifest
            .failure
            .as_ref()
            .is_some_and(|f| f.kind == FailureKind::Setup)
            && !manifest.files.contains_key("replay.json")
        {
            return Err(corrupt("original replay missing"));
        }
        let actual = inventory(directory, "", &manifest, cancel)?;
        if actual
            != manifest
                .files
                .len()
                .checked_add(1)
                .ok_or_else(|| corrupt("inventory size overflow"))?
        {
            return Err(corrupt("bundle contains missing or unexpected files"));
        }
        for (name, hash) in &manifest.files {
            crate::cancel::check(cancel)?;
            if !safe_file(name) {
                return Err(corrupt("unsafe or unknown bundle filename"));
            }
            if digest_controlled(&directory.join(name), cancel)? != *hash {
                return Err(corrupt(format!("checksum differs: {name}")));
            }
        }
        let record: GameRecord = read_json_controlled(&directory.join("record.json"), cancel)?;
        if record.config != manifest.config_name
            || record.index != manifest.key.game_index.0
            || record.outcome != manifest.outcome
            || record.decisions != manifest.choices.0
        {
            return Err(corrupt("record identity/count/outcome differs from commit"));
        }
        let counts = super::event_index::visit_controlled(
            &directory.join("events.index.json"),
            cancel,
            |segment| {
                crate::cancel::check(cancel)?;
                if !manifest.files.contains_key(&segment.file) {
                    return Err(corrupt("unlisted event segment"));
                }
                Ok(())
            },
        )?;
        let listed_segments = manifest
            .files
            .keys()
            .filter(|name| name.starts_with("events/"))
            .count() as u64;
        if (manifest.retention == Retention::Compact && counts.events != 0)
            || (manifest.retention == Retention::Detailed
                && counts.events != manifest.event_count.0)
            || listed_segments != counts.segments
        {
            return Err(corrupt("event index/retention inventory differs"));
        }
        Ok(VerifiedBundle {
            manifest,
            directory: directory.to_path_buf(),
            record,
            commit_hash: digest_controlled(&directory.join(COMMIT), cancel)?.sha256,
        })
    }

    /// Ignores unfinished attempts, but never ignores malformed committed
    /// evidence. Failures are returned separately via manifest.failure.
    pub fn scan_run(&self, run_id: Id) -> Result<Vec<VerifiedBundle>> {
        let mut bundles = Vec::new();
        self.visit_run(run_id, |bundle| {
            bundles.push(bundle);
            Ok(())
        })?;
        bundles.sort_by(|a, b| {
            (&a.manifest.key, a.manifest.attempt_id).cmp(&(&b.manifest.key, b.manifest.attempt_id))
        });
        Ok(bundles)
    }

    /// Visit published originals one at a time in filesystem order. No sorted
    /// corpus or directory listing is retained. Consumers must discard partial
    /// derived work on error and hold the publication lock for a stable audit.
    pub fn visit_run(
        &self,
        run_id: Id,
        visit: impl FnMut(VerifiedBundle) -> Result<()>,
    ) -> Result<()> {
        self.visit_run_controlled(run_id, &crate::cancel::NEVER, visit)
    }

    pub fn visit_run_controlled(
        &self,
        run_id: Id,
        cancel: &AtomicBool,
        visit: impl FnMut(VerifiedBundle) -> Result<()>,
    ) -> Result<()> {
        crate::cancel::finish(cancel, self.visit_run_inner(run_id, cancel, visit))
    }

    fn visit_run_inner(
        &self,
        run_id: Id,
        cancel: &AtomicBool,
        mut visit: impl FnMut(VerifiedBundle) -> Result<()>,
    ) -> Result<()> {
        crate::cancel::check(cancel)?;
        for kind in ["games", "failures"] {
            let base = self.run_directory(run_id).join(kind);
            if !base.try_exists()? {
                continue;
            }
            require_directory(&base)?;
            for entry in fs::read_dir(&base)? {
                crate::cancel::check(cancel)?;
                let config = entry?.path();
                require_directory(&config)?;
                name(&config)?
                    .parse::<Id>()
                    .map_err(|_| corrupt("invalid configuration directory"))?;
                for entry in fs::read_dir(&config)? {
                    crate::cancel::check(cancel)?;
                    let game = entry?.path();
                    if partial(&game)? {
                        continue;
                    }
                    require_directory(&game)?;
                    let number = name(&game)?
                        .parse::<u64>()
                        .map_err(|_| corrupt("invalid game index directory"))?;
                    if name(&game)? != number.to_string() {
                        return Err(corrupt("noncanonical game index"));
                    }
                    if kind == "games" {
                        visit(self.verify_directory_controlled(&game, cancel)?)?;
                    } else {
                        for entry in fs::read_dir(&game)? {
                            crate::cancel::check(cancel)?;
                            let attempt = entry?.path();
                            if partial(&attempt)? {
                                continue;
                            }
                            visit(self.verify_directory_controlled(&attempt, cancel)?)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn record(&self, bundle: &VerifiedBundle) -> Result<GameRecord> {
        let verified = self.verify_directory(bundle.directory())?;
        if verified.commit_hash != bundle.commit_hash {
            return Err(corrupt("bundle changed after verification"));
        }
        read_json(&bundle.directory.join("record.json"))
    }

    pub fn decisions(&self, bundle: &VerifiedBundle) -> Result<Vec<DecisionLog>> {
        let mut rows = Vec::new();
        self.visit_decisions(bundle, |row| {
            rows.push(row);
            Ok(())
        })?;
        Ok(rows)
    }

    /// Validate and visit original decisions one bounded JSONL row at a time.
    /// Consumers must discard partial derived results if this returns an error.
    pub fn visit_decisions(
        &self,
        bundle: &VerifiedBundle,
        mut visit: impl FnMut(DecisionLog) -> Result<()>,
    ) -> Result<()> {
        let path = bundle.directory.join("decisions.jsonl.zst");
        if digest(&path)? != bundle.manifest.files["decisions.jsonl.zst"] {
            return Err(corrupt("decision file checksum differs"));
        }
        let mut count = 0u64;
        let mut previous_end = U64(0);
        for row in super::decision_rows::open(&path)? {
            let row = row?;
            if row.format != "kiln-decision/1"
                || row.choice_offset.0 != count
                || row.event_start > row.event_end
                || row.event_end > bundle.manifest.event_count
                || previous_end > row.event_start
                || row.player as usize >= bundle.record.seats.len()
                || row.controller as usize >= bundle.record.seats.len()
            {
                return Err(corrupt("decision metadata sequence differs"));
            }
            previous_end = row.event_end;
            count = count
                .checked_add(1)
                .ok_or_else(|| corrupt("decision count overflow"))?;
            visit(row)?;
        }
        if count != bundle.manifest.choices.0 {
            return Err(corrupt("original decision count differs"));
        }
        Ok(())
    }

    /// Owner-only detailed rows. Compact runs reconstruct through replay()
    /// and Game::events(), never through an Experiment/policy factory.
    pub fn events(&self, bundle: &VerifiedBundle) -> Result<Vec<EventLog>> {
        let mut rows = Vec::new();
        self.visit_events(bundle, |row| {
            rows.push(row);
            Ok(())
        })?;
        Ok(rows)
    }
    /// Decode one bounded event segment at a time for derived indexing.
    pub fn visit_events(
        &self,
        bundle: &VerifiedBundle,
        visit: impl FnMut(EventLog) -> Result<()>,
    ) -> Result<()> {
        self.visit_events_controlled(bundle, &crate::cancel::NEVER, visit)
    }
    pub fn visit_events_controlled(
        &self,
        bundle: &VerifiedBundle,
        cancel: &AtomicBool,
        visit: impl FnMut(EventLog) -> Result<()>,
    ) -> Result<()> {
        crate::cancel::finish(cancel, self.visit_events_inner(bundle, cancel, visit))
    }
    fn visit_events_inner(
        &self,
        bundle: &VerifiedBundle,
        cancel: &AtomicBool,
        mut visit: impl FnMut(EventLog) -> Result<()>,
    ) -> Result<()> {
        crate::cancel::check(cancel)?;
        if bundle.manifest.retention == Retention::Compact {
            return Err(crate::invalid(
                "compact retention: reconstruct original events with replay, not a policy rerun",
            ));
        }
        if digest_controlled(&bundle.directory.join("events.index.json"), cancel)?
            != bundle.manifest.files["events.index.json"]
        {
            return Err(corrupt("event index checksum differs"));
        }
        let mut count = 0u64;
        super::event_index::visit_controlled(
            &bundle.directory.join("events.index.json"),
            cancel,
            |segment| {
                let path = bundle.directory.join(&segment.file);
                let expected = bundle
                    .manifest
                    .files
                    .get(&segment.file)
                    .ok_or_else(|| corrupt("unlisted event segment"))?;
                if digest_controlled(&path, cancel)? != *expected {
                    return Err(corrupt("event checksum differs"));
                }
                let mut bytes = Vec::new();
                zstd::stream::read::Decoder::new(crate::cancel::Reader::new(
                    File::open(path)?,
                    cancel,
                ))?
                .take(SEGMENT_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
                if bytes.len() != segment.decoded_bytes as usize {
                    return Err(corrupt("decoded event segment size differs"));
                }
                let start = count;
                for (i, offset) in segment.decoded_offsets.iter().enumerate() {
                    crate::cancel::check(cancel)?;
                    let end = segment
                        .decoded_offsets
                        .get(i + 1)
                        .copied()
                        .unwrap_or(segment.decoded_bytes) as usize;
                    let line = bytes
                        .get(*offset as usize..end)
                        .ok_or_else(|| corrupt("event offset out of bounds"))?;
                    let row: EventLog = serde_json::from_slice(line)?;
                    if row.seq.0 != count
                        || row.engine_event_index != row.seq
                        || row.choice_offset > bundle.manifest.choices
                        || row.format != "kiln-log/1"
                        || row.visibility != "host_private"
                    {
                        return Err(corrupt("event sequence differs"));
                    }
                    visit(row)?;
                    count += 1;
                }
                if count - start != u64::from(segment.rows) {
                    return Err(corrupt("decoded event row count differs"));
                }
                Ok(())
            },
        )?;
        if count != bundle.manifest.event_count.0 {
            return Err(corrupt("detailed event count differs"));
        }
        Ok(())
    }

    pub fn replay(
        &self,
        bundle: &VerifiedBundle,
        current: &EngineIdentity,
        pool: Arc<CardPool>,
    ) -> Result<Game> {
        self.replay_boundary(bundle, current, pool, None)
    }
    /// Validate the complete original replay, returning the selected recorded
    /// boundary. Concessions scheduled at that boundary are included.
    pub fn replay_boundary(
        &self,
        bundle: &VerifiedBundle,
        current: &EngineIdentity,
        pool: Arc<CardPool>,
        choice_offset: Option<u64>,
    ) -> Result<Game> {
        self.replay_boundary_controlled(bundle, current, pool, choice_offset, &crate::cancel::NEVER)
    }

    pub fn replay_boundary_controlled(
        &self,
        bundle: &VerifiedBundle,
        current: &EngineIdentity,
        pool: Arc<CardPool>,
        choice_offset: Option<u64>,
        cancel: &AtomicBool,
    ) -> Result<Game> {
        crate::cancel::finish(
            cancel,
            self.replay_boundary_inner(bundle, current, pool, choice_offset, cancel),
        )
    }

    fn replay_boundary_inner(
        &self,
        bundle: &VerifiedBundle,
        current: &EngineIdentity,
        pool: Arc<CardPool>,
        choice_offset: Option<u64>,
        cancel: &AtomicBool,
    ) -> Result<Game> {
        let verified = self.verify_directory_controlled(bundle.directory(), cancel)?;
        if verified.commit_hash != bundle.commit_hash {
            return Err(corrupt("bundle changed after verification"));
        }
        if *current != bundle.manifest.identity
            || current.pool_hash != format!("{:016x}", pool_hash(&pool))
        {
            return Err(WorkspaceError::new(
                ErrorCode::VersionMismatch,
                "matching recorded engine build and card pool are required",
            )
            .into());
        }
        if !bundle.manifest.files.contains_key("replay.json") {
            return Err(crate::invalid(
                "setup failed before a game existed; no replay is available",
            ));
        }
        let path = bundle.directory.join("replay.json");
        let replay = super::replay_input::ReplayInput::open(
            self.workspace,
            &path,
            bundle.manifest.choices.0,
            cancel,
        )?;
        if digest_controlled(&path, cancel)? != bundle.manifest.files["replay.json"] {
            return Err(corrupt("original replay changed during input validation"));
        }
        let record = &bundle.record;
        let metadata = &replay.metadata;
        if metadata.format != REPLAY_FORMAT
            || metadata.engine != current.engine_version
            || metadata.pool_hash != pool_hash(&pool)
            || metadata.setup.seed != record.seed
            || metadata.setup.decks.len() != record.seats.len()
            || !metadata.setup.rules.log_events
        {
            return Err(corrupt("replay format/identity/count/setup differs"));
        }
        if choice_offset.is_some_and(|offset| offset > replay.choices) {
            return Err(crate::invalid("choice offset exceeds the original replay"));
        }
        let path = bundle.directory.join("decisions.jsonl.zst");
        if digest_controlled(&path, cancel)? != bundle.manifest.files["decisions.jsonl.zst"] {
            return Err(corrupt("original decision file checksum differs"));
        }
        let mut decisions = super::decision_rows::open_controlled(&path, cancel)?;
        crate::cancel::check(cancel)?;
        let mut game = Game::new(pool, &metadata.setup).map_err(|e| corrupt(e.to_string()))?;
        let mut selected = None;
        let mut previous_end = U64(0);
        replay.visit_choices(|index, id, option| {
            crate::cancel::check(cancel)?;
            replay.concede_at(&mut game, index, cancel)?;
            let row = decisions
                .next()
                .ok_or_else(|| corrupt("original decision row missing"))??;
            if row.format != "kiln-decision/1"
                || row.choice_offset.0 != index
                || row.decision_id.0 != id
                || row.option != option
                || row.event_start < previous_end
                || row.event_start > row.event_end
                || row.event_end > bundle.manifest.event_count
                || row.player as usize >= record.seats.len()
                || row.controller as usize >= record.seats.len()
                || row.event_start.0 != game.logged_event_count()
                || game.pending().map(|d| d.id.0) != Some(id)
            {
                return Err(corrupt("original replay decision/boundary differs"));
            }
            if choice_offset == Some(index) {
                selected = Some(game.clone());
            }
            game.apply(Choice {
                decision: DecisionId(id),
                option,
            })
            .map_err(|e| corrupt(e.to_string()))?;
            crate::cancel::check(cancel)?;
            if row.event_end.0 != game.logged_event_count() {
                return Err(corrupt("original post-choice event boundary differs"));
            }
            previous_end = row.event_end;
            Ok(())
        })?;
        if decisions.next().transpose()?.is_some() {
            return Err(corrupt("extra original decision rows"));
        }
        replay.concede_at(&mut game, replay.choices, cancel)?;
        crate::cancel::check(cancel)?;
        if game.state_hash() != metadata.final_hash
            || game.result().copied() != metadata.result
            || game.logged_event_count() != bundle.manifest.event_count.0
            || game.turn().number != record.turns
        {
            return Err(corrupt(
                "recorded final hash/result/event count/turn differs from original choices",
            ));
        }
        if choice_offset.is_none_or(|offset| offset == replay.choices) {
            Ok(game)
        } else {
            selected.ok_or_else(|| corrupt("recorded boundary was not visited"))
        }
    }
}

fn read_json_controlled<T: serde::de::DeserializeOwned>(
    path: &Path,
    cancel: &AtomicBool,
) -> Result<T> {
    crate::cancel::check(cancel)?;
    super::require_file(path)?;
    let reader = std::io::BufReader::new(crate::cancel::Reader::new(File::open(path)?, cancel));
    Ok(serde_json::from_reader(reader)?)
}

fn inventory(
    directory: &Path,
    prefix: &str,
    manifest: &BundleManifest,
    cancel: &AtomicBool,
) -> Result<usize> {
    let mut count = 0usize;
    for entry in fs::read_dir(directory)? {
        crate::cancel::check(cancel)?;
        let child = entry?.path();
        let filename = name(&child)?;
        let relative = format!("{prefix}{filename}");
        let kind = fs::symlink_metadata(&child)?.file_type();
        let added = if kind.is_dir() && relative == "events" {
            inventory(&child, "events/", manifest, cancel)?
        } else if kind.is_file() && (relative == COMMIT || manifest.files.contains_key(&relative)) {
            1
        } else {
            return Err(corrupt(
                "unexpected entry, directory, symlink or special file in bundle",
            ));
        };
        count = count
            .checked_add(added)
            .ok_or_else(|| corrupt("inventory size overflow"))?;
    }
    Ok(count)
}

fn name(path: &Path) -> Result<String> {
    path.file_name()
        .and_then(|s| s.to_str())
        .map(str::to_owned)
        .ok_or_else(|| corrupt("invalid artifact filename"))
}

fn partial(path: &Path) -> Result<bool> {
    let name = name(path)?;
    if let Some(id) = name.strip_prefix(".partial-") {
        id.parse::<Id>()
            .map_err(|_| corrupt("malformed partial attempt name"))?;
        require_directory(path)?;
        return Ok(true);
    }
    Ok(false)
}
