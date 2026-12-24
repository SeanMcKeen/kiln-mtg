//! Opt-in event-time projections for host journals. These batches contain ALL
//! seats' private text and must never be forwarded as a network response.
use crate::{DecisionKind, Event, Game, PendingDecision, state::ZoneId};
use kiln_types::{CrRef, ObjectId, PlayerId};
use std::collections::{BTreeMap, BTreeSet};

const MAX_ROWS: usize = 16_384;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_NAMES: usize = 4096;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemporalEvent {
    pub index: u64,
    pub turn: u32,
    pub step: String,
    pub cr: CrRef,
    pub public_text: String,
    pub seat_text: Vec<String>,
}
impl TemporalEvent {
    /// Select a single audience before constructing a transport DTO. Invalid
    /// seats fail instead of falling back to another viewer's private text.
    pub fn text_for(&self, viewer: Option<PlayerId>) -> Option<&str> {
        match viewer {
            None => Some(&self.public_text),
            Some(player) => self
                .seat_text
                .get(usize::from(player.0))
                .map(String::as_str),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemporalBatch {
    pub start_index: u64,
    pub end_index: u64,
    pub events: Vec<TemporalEvent>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TemporalError {
    #[error("event-time capture is disabled")]
    Disabled,
    #[error("event-time capture exceeded its bounds; incomplete batches cannot be delivered")]
    ResourceLimit,
}
#[derive(Debug, Default)]
pub(crate) struct TemporalCapture {
    enabled: bool,
    failed: bool,
    start: u64,
    bytes: usize,
    name_bytes: usize,
    rows: Vec<TemporalEvent>,
    public_names: BTreeMap<ObjectId, String>,
    selected: BTreeMap<ObjectId, (PlayerId, PlayerId)>,
}
// Search/playbook/determinization clones cannot emit into or duplicate the
// authoritative capture. A clone starts disabled without copying private rows.
impl Clone for TemporalCapture {
    fn clone(&self) -> Self {
        Self::default()
    }
}
impl TemporalCapture {
    pub(crate) fn enabled(&self) -> bool {
        self.enabled && !self.failed
    }
    pub(crate) fn new(start: u64) -> Self {
        Self {
            enabled: true,
            start,
            ..Self::default()
        }
    }
    fn fail(&mut self) {
        self.failed = true;
        self.rows.clear();
        self.public_names.clear();
        self.selected.clear();
        self.bytes = 0;
        self.name_bytes = 0;
    }
}
impl Game {
    /// Starts a new capture interval at the next event. Repeated enabling does
    /// not discard unread rows. Does not alter rules, RNG or the game hash.
    pub fn enable_temporal_capture(&mut self) -> u64 {
        if !self.temporal.enabled {
            self.temporal = TemporalCapture::new(self.event_count);
        }
        self.temporal.start
    }
    pub fn disable_temporal_capture(&mut self) {
        self.temporal = TemporalCapture::default();
    }
    pub fn drain_temporal_capture(&mut self) -> Result<TemporalBatch, TemporalError> {
        if !self.temporal.enabled {
            return Err(TemporalError::Disabled);
        }
        if self.temporal.failed {
            return Err(TemporalError::ResourceLimit);
        }
        let active: BTreeSet<_> = self
            .stack
            .iter()
            .map(|s| s.object)
            .chain(self.tasks.iter().filter_map(|t| match t {
                crate::engine::Task::Effect(t) => Some(t.ctx.source),
                crate::engine::Task::FinishAbility { source, .. } => Some(*source),
                _ => None,
            }))
            .collect();
        self.temporal
            .public_names
            .retain(|id, _| active.contains(id));
        self.temporal.name_bytes = self.temporal.public_names.values().map(String::len).sum();
        self.temporal
            .selected
            .retain(|id, _| self.objects.get(*id).is_some());
        let batch = TemporalBatch {
            start_index: self.temporal.start,
            end_index: self.event_count,
            events: std::mem::take(&mut self.temporal.rows),
        };
        self.temporal.start = self.event_count;
        self.temporal.bytes = 0;
        Ok(batch)
    }
    pub(crate) fn temporal_selection(&mut self, decision: &PendingDecision, option: usize) {
        if !self.temporal.enabled() {
            return;
        }
        if let DecisionKind::ChooseCard { cards, .. } = &decision.kind
            && let Some(Some(id)) = cards.get(option)
        {
            self.temporal
                .selected
                .insert(*id, (self.decider_for(decision.player), decision.player));
            if self.temporal.selected.len() > MAX_NAMES {
                self.temporal.fail();
            }
        }
    }
    pub(crate) fn temporal_visibility(&self, id: ObjectId) -> u16 {
        if !self.temporal.enabled() {
            return 0;
        }
        let mut mask = u16::from(self.is_object_public(id));
        for seat in 0..self.players.len() {
            let viewer = PlayerId(seat as u8);
            if self.view(viewer).can_see(id) {
                mask |= 1 << (seat + 1);
            }
        }
        if let Some((viewer, player)) = self.temporal.selected.get(&id)
            && self.decider_for(*player) == *viewer
        {
            mask |= 1 << (usize::from(viewer.0) + 1);
        }
        mask
    }
    pub(crate) fn capture_temporal(&mut self, event: &Event, old_visibility: Option<u16>) {
        if !self.temporal.enabled() {
            return;
        }
        // All definitions here were made public by the represented event, or
        // were already public immediately before leaving their old generation.
        let association = match event {
            Event::SpellCast { object, def, .. }
            | Event::TokenCreated { object, def, .. }
            | Event::Resolved { object, def }
            | Event::DidNotResolve { object, def } => Some((*object, *def)),
            Event::AbilityActivated { source, def, .. }
            | Event::Triggered { source, def, .. }
            | Event::Replaced { source, def, .. }
            | Event::TriggerRemoved { source, def, .. } => Some((*source, *def)),
            Event::ZoneChange { old, def, .. }
                if old_visibility.is_some_and(|mask| mask & 1 != 0) =>
            {
                Some((*old, *def))
            }
            _ => None,
        };
        if let Some((id, def)) = association {
            let name = &self.def(def).name;
            let old = self.temporal.public_names.get(&id).map_or(0, String::len);
            let retained = self
                .temporal
                .name_bytes
                .saturating_sub(old)
                .saturating_add(name.len());
            if retained.saturating_add(self.temporal.bytes) > MAX_BYTES {
                self.temporal.fail();
                return;
            }
            let name = name.clone();
            self.temporal.public_names.insert(id, name);
            self.temporal.name_bytes = retained;
        }
        if self.temporal.public_names.len() > MAX_NAMES || self.temporal.rows.len() >= MAX_ROWS {
            self.temporal.fail();
            return;
        }
        let render = |viewer: Option<PlayerId>| {
            let bit = viewer.map_or(1, |p| 1u16 << (usize::from(p.0) + 1));
            if let Event::ZoneChange {
                def, from, to, new, ..
            } = event
            {
                let known = old_visibility.unwrap_or(0) | self.temporal_visibility(*new);
                let name = if known & bit != 0 {
                    self.def(*def).name.as_str()
                } else {
                    "a card"
                };
                return format!(
                    "{name} moves from {} to {}",
                    crate::describe::zone(*from),
                    crate::describe::zone(*to)
                );
            }
            if let Event::Drew { player, object, .. } = event {
                if self.temporal_visibility(*object) & bit != 0 {
                    return format!(
                        "{player} draws {}",
                        self.object_name(*object).unwrap_or("a card")
                    );
                }
                return format!("{player} draws a card");
            }
            let explicit_reveal = matches!(event, Event::Revealed { .. });
            self.describe_event(event, viewer, |id| {
                if explicit_reveal || self.temporal_visibility(*id) & bit != 0 {
                    return Ok(self.object_name(*id).unwrap_or("a card").to_owned());
                }
                // Only public last-known sources can name dead identities. A
                // still-hidden live target never gains identity from this cache.
                if self.object(*id).is_none()
                    && let Some(name) = self.temporal.public_names.get(id)
                {
                    return Ok(name.clone());
                }
                Ok("a hidden card".into())
            })
            .expect("event-time formatting performs no archive I/O")
        };
        let row = TemporalEvent {
            index: self.event_count,
            turn: self.turn.number,
            step: format!("{:?}", self.turn.step),
            cr: event.cr(),
            public_text: render(None),
            seat_text: (0..self.players.len())
                .map(|seat| render(Some(PlayerId(seat as u8))))
                .collect(),
        };
        let size = row
            .public_text
            .len()
            .saturating_add(row.seat_text.iter().map(String::len).sum::<usize>())
            .saturating_add(row.step.len())
            .saturating_add(128);
        if self
            .temporal
            .bytes
            .saturating_add(self.temporal.name_bytes)
            .saturating_add(size)
            > MAX_BYTES
        {
            self.temporal.fail();
            return;
        }
        self.temporal.bytes += size;
        self.temporal.rows.push(row);
        if let Event::ZoneChange { old, .. } = event {
            self.temporal.selected.remove(old);
        }
        if let Event::Shuffled { player } = event {
            self.temporal.selected.retain(|id, _| {
                !self
                    .objects
                    .get(*id)
                    .is_some_and(|o| o.zone == ZoneId::Library(*player))
            });
        }
    }
}

#[cfg(test)]
mod tests;
