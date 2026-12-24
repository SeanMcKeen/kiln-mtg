//! Original-choice evidence for managed runs. Full host payloads are private;
//! player-view projection/search belongs to the workbench query boundary.

use kiln_engine::{Event, Game};
use kiln_protocol::workspace::{Retention, U64, artifacts::ExecutionFailure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionLog {
    pub format: String,
    /// Zero-based original choice index; post-choice boundary is offset + 1.
    pub choice_offset: U64,
    pub decision_id: U64,
    pub option: u32,
    pub label: String,
    pub kind: String,
    pub rule_refs: Vec<String>,
    pub player: u32,
    pub controller: u32,
    pub turn: u32,
    pub step: String,
    pub active_seat: u32,
    pub event_start: U64,
    pub event_end: U64,
    /// Policy recipe, or single_option. Composite/fallback component identity
    /// is only available where the policy itself records it in its rationale;
    /// do not label a whole recipe as a proven individual component.
    pub policy: String,
    pub rationale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventLog {
    pub format: String,
    pub seq: U64,
    pub choice_offset: U64,
    pub engine_event_index: U64,
    pub turn: u32,
    pub step: String,
    pub active_seat: u32,
    pub category: String,
    pub kind: String,
    pub rule_refs: Vec<String>,
    pub payload: Event,
    pub visibility: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureTrace {
    pub retention: Retention,
    /// Empty on the streamed path; original rows are owned by its sink.
    pub decisions: Vec<DecisionLog>,
    /// Empty in compact retention and on the streamed path. The engine still logs during original play
    /// so its setup/hash and observation semantics match detailed retention.
    pub events: Vec<EventLog>,
    pub event_count: U64,
    pub failure: Option<ExecutionFailure>,
}

/// Host-owned original evidence writer. Calls are synchronous and ordered:
/// setup events, then each accepted decision followed by its events. Compact
/// retention sends decisions only. An I/O failure aborts the attempt; it must
/// never become an ordinary capped result or trigger a second policy call.
/// Implementations may buffer a bounded segment, but must finish/sync it before
/// publishing evidence. These private payloads are not seat-safe projections.
pub trait CaptureSink {
    fn decision(&mut self, row: &DecisionLog) -> std::io::Result<()>;
    fn event(&mut self, row: &EventLog) -> std::io::Result<()>;
    /// All original rows through this engine boundary have been delivered.
    /// A host may persist dependent consumers and release an acknowledged
    /// history prefix here. The default retains full library history.
    fn checkpoint(&mut self, _game: &mut Game) -> std::io::Result<()> {
        Ok(())
    }
    /// End of successful setup/execution, including classified engine failure.
    /// Choices/annotations come from accepted decision rows. Batch play never
    /// concedes; live sessions need their separate durable concession journal.
    fn finish_replay(
        &mut self,
        _metadata: &kiln_engine::replay::ReplayMetadata,
    ) -> std::io::Result<()> {
        Ok(())
    }
    /// Optional host storage for historical metric associations. The default
    /// preserves buffered-library behavior; runtime hosts may use disk scratch.
    fn fact_objects(&mut self) -> std::io::Result<Box<dyn super::facts::ObjectFactStore>> {
        Ok(Box::new(super::facts::MemoryObjectFacts::default()))
    }
}

/// Separate position survives draining the event output buffer.
pub(crate) struct EventCursor {
    turn: u32,
    step: String,
    active: u32,
    pub(crate) choices: u64,
}
impl EventCursor {
    pub(crate) fn new(game: &Game) -> Self {
        Self {
            choices: 0,
            turn: 0,
            step: "setup".into(),
            active: u32::from(game.starting_player().0),
        }
    }
}

impl CaptureTrace {
    pub(crate) fn new(retention: Retention) -> Self {
        Self {
            retention,
            decisions: Vec::new(),
            events: Vec::new(),
            event_count: U64(0),
            failure: None,
        }
    }

    pub(crate) fn events_since(
        &mut self,
        game: &Game,
        cursor: &mut EventCursor,
        sink: &mut Option<&mut dyn CaptureSink>,
    ) -> std::io::Result<()> {
        let retained = game.retained_event_range();
        let end = retained.end;
        if self.event_count.0 < retained.start || self.event_count.0 > end {
            return Err(std::io::Error::other(
                "capture cursor lies outside retained engine history",
            ));
        }
        let start = usize::try_from(self.event_count.0 - retained.start)
            .map_err(|_| std::io::Error::other("capture cursor exceeds addressable history"))?;
        if self.retention == Retention::Compact {
            self.event_count = U64(end);
            return Ok(());
        }
        for (index, payload) in game.retained_events().iter().enumerate().skip(start) {
            match payload {
                Event::TurnBegan { number, active } => {
                    cursor.turn = *number;
                    cursor.active = u32::from(active.0);
                }
                Event::StepBegan { step } => cursor.step = format!("{step:?}"),
                _ => {}
            }
            let row = EventLog {
                format: "kiln-log/1".into(),
                seq: U64(retained.start + index as u64),
                engine_event_index: U64(retained.start + index as u64),
                choice_offset: U64(cursor.choices),
                turn: cursor.turn,
                step: cursor.step.clone(),
                active_seat: cursor.active,
                category: "engine".into(),
                kind: variant_name(payload),
                rule_refs: vec![payload.cr().to_string()],
                payload: payload.clone(),
                visibility: "host_private".into(),
            };
            if let Some(writer) = sink.as_deref_mut() {
                writer.event(&row)?;
            } else {
                self.events.push(row);
            }
        }
        self.event_count = U64(end);
        Ok(())
    }
}

pub(crate) fn variant_name(value: &impl std::fmt::Debug) -> String {
    let debug = format!("{value:?}");
    debug.split([' ', '{', '(']).next().unwrap_or("").to_owned()
}
