//! Opt-in archival history boundary. The engine owns no filesystem/network
//! writer. A host may release a prefix only after durable archive acknowledgement.
//! Existing Games remain fully buffered unless explicitly switched by a host.
use crate::{DefId, Event, Game};
use kiln_types::ObjectId;
use std::{fmt::Debug, ops::Range, sync::Arc};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HistoryError {
    #[error("event range is outside recorded history")]
    Range,
    #[error("archive acknowledgement does not cover the released prefix")]
    NotAcknowledged,
    #[error("cannot replace an archive after releasing history")]
    DifferentArchive,
    #[error("event archive: {0}")]
    Archive(String),
}
pub type HistoryResult<T> = Result<T, HistoryError>;
pub type HistoryVisitor<'a> = dyn FnMut(u64, &Event) -> HistoryResult<()> + 'a;

/// Read-only access from Game to host-owned immutable archived rows. Clone
/// shares a handle; search determinization deliberately detaches from it.
pub trait EventArchive: Debug + Send + Sync {
    /// Exclusive high-water mark; records below it have been acknowledged.
    fn acknowledged_end(&self) -> u64;
    /// Visit in ascending absolute sequence, without retaining the full corpus.
    fn visit(&self, range: Range<u64>, visitor: &mut HistoryVisitor<'_>) -> HistoryResult<()>;
    /// Most recent definition association at or before an absolute row. The
    /// default streams history with constant memory; hosts may index it.
    fn object_definition_at(&self, index: u64, object: ObjectId) -> HistoryResult<Option<DefId>> {
        let end = index.checked_add(1).ok_or(HistoryError::Range)?;
        if end > self.acknowledged_end() {
            return Err(HistoryError::Range);
        }
        let mut found = None;
        let mut expected = 0;
        self.visit(0..end, &mut |seq, event| {
            if seq != expected || seq >= end {
                return Err(HistoryError::Range);
            }
            expected += 1;
            if let Some((_, def)) = object_definitions(event).find(|(id, _)| *id == object) {
                found = Some(def);
            }
            Ok(())
        })?;
        if expected != end {
            return Err(HistoryError::NotAcknowledged);
        }
        Ok(found)
    }
    /// Latest causal row strictly before `end`. This is the judge's existing
    /// nearby-cause heuristic, not a proof of rules causality.
    fn cause_before(&self, end: u64) -> HistoryResult<Option<u64>> {
        if end > self.acknowledged_end() {
            return Err(HistoryError::Range);
        }
        let mut found = None;
        let mut expected = 0;
        self.visit(0..end, &mut |seq, event| {
            if seq != expected || seq >= end {
                return Err(HistoryError::Range);
            }
            expected += 1;
            if is_causal_event(event) {
                found = Some(seq);
            }
            Ok(())
        })?;
        if expected != end {
            return Err(HistoryError::NotAcknowledged);
        }
        Ok(found)
    }
}
/// Associations used by historical descriptions, including the old identity
/// at a zone change. Names are resolved through the game's pinned card pool.
pub fn object_definitions(event: &Event) -> impl Iterator<Item = (ObjectId, DefId)> {
    match event {
        Event::ZoneChange { old, new, def, .. } => [Some((*old, *def)), Some((*new, *def))],
        Event::TokenCreated { object, def, .. } | Event::SpellCast { object, def, .. } => {
            [Some((*object, *def)), None]
        }
        _ => [None, None],
    }
    .into_iter()
    .flatten()
}

pub fn is_causal_event(event: &Event) -> bool {
    matches!(
        event,
        Event::SpellCast { .. }
            | Event::AbilityActivated { .. }
            | Event::Triggered { .. }
            | Event::Resolved { .. }
            | Event::AttackerDeclared { .. }
            | Event::AttackedAlone { .. }
            | Event::PlayerAttacked { .. }
            | Event::AttacksDeclared { .. }
            | Event::CombatDamageBatch { .. }
            | Event::BlockerDeclared { .. }
            | Event::Unblocked { .. }
            | Event::Replaced { .. }
    )
}

impl Game {
    /// Owner-side historical definition lookup. This raw association is not a
    /// seat authorization decision; callers must project private information.
    pub fn historical_definition_at(
        &self,
        index: u64,
        object: ObjectId,
    ) -> HistoryResult<Option<DefId>> {
        if index >= self.logged_event_count() {
            return Err(HistoryError::Range);
        }
        if index >= self.event_base {
            let end =
                usize::try_from(index - self.event_base + 1).map_err(|_| HistoryError::Range)?;
            for event in self.events[..end].iter().rev() {
                if let Some((_, def)) = object_definitions(event).find(|(id, _)| *id == object) {
                    return Ok(Some(def));
                }
            }
        }
        if self.event_base > 0 {
            return self
                .event_archive
                .as_ref()
                .ok_or(HistoryError::NotAcknowledged)?
                .object_definition_at(index.min(self.event_base - 1), object);
        }
        Ok(None)
    }

    /// Absolute version of cause_of for retained and archived owner history.
    pub fn historical_cause_before(&self, end: u64) -> HistoryResult<Option<u64>> {
        if end > self.logged_event_count() {
            return Err(HistoryError::Range);
        }
        if end > self.event_base {
            let to = usize::try_from(end - self.event_base).map_err(|_| HistoryError::Range)?;
            if let Some(index) = self.events[..to].iter().rposition(is_causal_event) {
                return Ok(Some(self.event_base + index as u64));
            }
        }
        if self.event_base > 0 {
            return self
                .event_archive
                .as_ref()
                .ok_or(HistoryError::NotAcknowledged)?
                .cause_before(end.min(self.event_base));
        }
        Ok(None)
    }

    /// Absolute logged-row count, independent of archived prefix length.
    /// This is distinct from internal trigger/event counters when logging is off.
    pub fn logged_event_count(&self) -> u64 {
        self.event_base
            .checked_add(self.events.len() as u64)
            .expect("logged event sequence exhausted")
    }
    pub fn retained_event_range(&self) -> Range<u64> {
        self.event_base..self.logged_event_count()
    }
    /// Local retained suffix; consumers must use its absolute range above.
    pub fn retained_events(&self) -> &[Event] {
        &self.events
    }
    /// Fallible, streaming owner/history access. Player-view projection must
    /// happen before sending these private engine events to any viewer.
    pub fn visit_event_history(
        &self,
        range: Range<u64>,
        mut visitor: impl FnMut(u64, &Event) -> HistoryResult<()>,
    ) -> HistoryResult<()> {
        if range.start > range.end || range.end > self.logged_event_count() {
            return Err(HistoryError::Range);
        }
        if range.start < self.event_base {
            let end = range.end.min(self.event_base);
            let archive = self
                .event_archive
                .as_ref()
                .ok_or(HistoryError::NotAcknowledged)?;
            let mut expected = range.start;
            archive.visit(range.start..end, &mut |seq, event| {
                if seq != expected || seq >= end {
                    return Err(HistoryError::Range);
                }
                visitor(seq, event)?;
                expected += 1;
                Ok(())
            })?;
            if expected != end {
                return Err(HistoryError::NotAcknowledged);
            }
        }
        let start = range.start.max(self.event_base);
        if start < range.end {
            let from = usize::try_from(start - self.event_base).map_err(|_| HistoryError::Range)?;
            let to =
                usize::try_from(range.end - self.event_base).map_err(|_| HistoryError::Range)?;
            for (index, event) in self
                .events
                .get(from..to)
                .ok_or(HistoryError::Range)?
                .iter()
                .enumerate()
            {
                visitor(start + index as u64, event)?;
            }
        }
        Ok(())
    }
    /// The host must first persist/drain every dependent consumer (trace,
    /// facts, names/causes, policy history). This method never writes an archive.
    /// Buffer capacity is released with the prefix, not retained indefinitely.
    pub fn archive_events_through(
        &mut self,
        end: u64,
        archive: Arc<dyn EventArchive>,
    ) -> HistoryResult<()> {
        if end < self.event_base || end > self.logged_event_count() {
            return Err(HistoryError::Range);
        }
        if archive.acknowledged_end() < end {
            return Err(HistoryError::NotAcknowledged);
        }
        if self.event_base > 0
            && let Some(previous) = &self.event_archive
            && !Arc::ptr_eq(previous, &archive)
        {
            return Err(HistoryError::DifferentArchive);
        }
        let released = usize::try_from(end - self.event_base).map_err(|_| HistoryError::Range)?;
        let mut previous = Arc::unwrap_or_clone(std::mem::take(&mut self.events));
        let retained = previous.split_off(released);
        self.events = Arc::new(retained);
        self.event_base = end;
        self.event_archive = Some(archive);
        Ok(())
    }
}
