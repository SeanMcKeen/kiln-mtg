//! Explicit seat/public projection. Never converts an owner SessionView.
use super::{FriendPrincipal, FriendRole, Sessions, denied};
use crate::sessions::presentation;
use crate::{Result, invalid};
use kiln_engine::{
    DecisionKind, Game, GameResult, VisibleObject,
    state::{Target, ZoneId},
};
use kiln_protocol::workspace::*;
use kiln_types::{ObjectId, PlayerId};
use ring::hmac;
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeMap;

const MAX_OBJECTS: usize = 4096;
fn limited() -> crate::Error {
    WorkspaceError::new(
        ErrorCode::ResourceLimit,
        "friend board exceeds the bounded 4096-object projection; paged zones are required",
    )
    .into()
}
fn can_reference(game: &Game, viewer: Option<PlayerId>, id: ObjectId) -> bool {
    if game
        .object(id)
        .is_none_or(|object| matches!(object.zone, ZoneId::Library(_)))
    {
        return false;
    }
    match viewer {
        Some(player) => game.view(player).can_see(id),
        None => game.is_object_public(id),
    }
}
fn visible(game: &Game, viewer: Option<PlayerId>, id: ObjectId) -> Option<VisibleObject> {
    if matches!(game.object(id)?.zone, ZoneId::Library(_)) {
        return None;
    }
    match viewer {
        Some(player) => game.view(player).object(id),
        None => game.public_object(id),
    }
}
/// All mappings contain only currently authorized identities. The independent
/// secret never leaves the host and is unrelated to reconnect credentials.
struct References {
    objects: BTreeMap<String, String>,
    object_inputs: BTreeMap<String, String>,
    stack: BTreeMap<String, String>,
    stack_inputs: BTreeMap<String, String>,
    revision: U64,
}
impl References {
    fn new(
        game: &Game,
        viewer: Option<PlayerId>,
        session: Id,
        revision: U64,
        secret: &[u8; 32],
    ) -> Result<Self> {
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
        let handle = |kind: &str, native: &str| {
            use std::fmt::Write;
            let mut context = hmac::Context::with_key(&key);
            context.update(b"kiln-friend-view-ref/1\0");
            context.update(session.to_string().as_bytes());
            context.update(&[0]);
            context.update(kind.as_bytes());
            context.update(&[0]);
            context.update(native.as_bytes());
            let mut out = format!("{kind}-");
            for byte in context.sign().as_ref() {
                write!(out, "{byte:02x}").expect("String write");
            }
            out
        };
        let mut refs = Self {
            objects: BTreeMap::new(),
            object_inputs: BTreeMap::new(),
            stack: BTreeMap::new(),
            stack_inputs: BTreeMap::new(),
            revision,
        };
        let zones = game.view(PlayerId(0)); // ONLY borrowed public-zone lists, not visibility authority.
        let base = zones
            .battlefield()
            .len()
            .saturating_add(zones.exile().len())
            .saturating_add(zones.command().len())
            .saturating_add(game.stack_items().len());
        let count = (0..game.player_count()).fold(base, |sum, seat| {
            sum.saturating_add(zones.graveyard(PlayerId(seat as u8)).len())
                .saturating_add(
                    viewer
                        .and_then(|p| game.view(p).visible_hand(PlayerId(seat as u8)))
                        .map_or(0, <[ObjectId]>::len),
                )
        });
        if count > MAX_OBJECTS {
            return Err(limited());
        }
        let mut insert = |id: ObjectId| -> Result<()> {
            if can_reference(game, viewer, id) {
                let native = id.to_string();
                let opaque = handle("obj", &native);
                refs.object_inputs.insert(opaque.clone(), native.clone());
                refs.objects.insert(native, opaque);
                if refs.objects.len() > MAX_OBJECTS {
                    return Err(limited());
                }
            }
            Ok(())
        };
        for id in zones
            .battlefield()
            .iter()
            .chain(zones.exile())
            .chain(zones.command())
        {
            insert(*id)?;
        }
        for seat in 0..game.player_count() {
            let p = PlayerId(seat as u8);
            for id in zones.graveyard(p) {
                insert(*id)?;
            }
            if let Some(hand) = viewer.and_then(|v| game.view(v).visible_hand(p)) {
                for id in hand {
                    insert(*id)?;
                }
            }
        }
        if let Some(pending) = viewer.and_then(|p| game.view(p).pending())
            && let DecisionKind::ChooseCard { cards, .. } = &pending.kind
        {
            // A private look/search can offer part of another hand/exile. No
            // unrelated whole hand is granted. Library identities stay absent.
            for id in cards.iter().flatten() {
                insert(*id)?;
            }
        }
        for entry in game.stack_items() {
            insert(entry.object)?;
        }
        for top in 0..game.stack_items().len() {
            let native = format!("stack-{revision}-{top}");
            let opaque = handle("stk", &native);
            refs.stack_inputs.insert(opaque.clone(), native.clone());
            refs.stack.insert(native, opaque);
        }
        Ok(refs)
    }
    fn object(&self, id: ObjectId) -> Option<String> {
        self.objects.get(&id.to_string()).cloned()
    }
    fn stack_bottom(&self, game: &Game, bottom: usize) -> Option<String> {
        let top = game.stack_items().len().checked_sub(bottom + 1)?;
        self.stack
            .get(&format!("stack-{}-{top}", self.revision))
            .cloned()
    }
    fn target(&self, game: &Game, target: Target) -> FriendTarget {
        match target {
            Target::Player(p) if usize::from(p.0) < game.player_count() => FriendTarget::Player {
                seat: u32::from(p.0),
            },
            Target::Player(_) => FriendTarget::Unavailable {},
            Target::Object(id) => {
                if let Some(bottom) = game
                    .stack_items()
                    .iter()
                    .position(|e| e.object == id && e.ability.is_none())
                {
                    self.stack_bottom(game, bottom)
                        .map(|stack_ref| FriendTarget::Stack { stack_ref })
                        .unwrap_or(FriendTarget::Unavailable {})
                } else {
                    self.object(id)
                        .map(|object_ref| FriendTarget::Object { object_ref })
                        .unwrap_or(FriendTarget::Unavailable {})
                }
            }
            Target::StackAbility {
                source,
                ability,
                nth,
            } => presentation::ability_index(
                game.stack_items().iter().map(|e| (e.object, e.ability)),
                source,
                ability,
                nth,
            )
            .and_then(|index| self.stack_bottom(game, index))
            .map(|stack_ref| FriendTarget::Stack { stack_ref })
            .unwrap_or(FriendTarget::Unavailable {}),
        }
    }
    fn output_reference(&self, reference: &mut PlayReference) -> bool {
        match &mut reference.id {
            PlayReferenceId::Object { object_ref } => match self.objects.get(object_ref) {
                Some(id) => {
                    *object_ref = id.clone();
                    true
                }
                None => false,
            },
            PlayReferenceId::Stack { stack_ref } => match self.stack.get(stack_ref) {
                Some(id) => {
                    *stack_ref = id.clone();
                    true
                }
                None => false,
            },
            PlayReferenceId::Player { .. } => true,
        }
    }
    fn optional_reference(&self, value: &mut Option<PlayReference>) {
        if value.as_mut().is_some_and(|r| !self.output_reference(r)) {
            *value = None;
        }
    }
    fn context(&self, context: &mut PlayDecisionContext) {
        self.optional_reference(&mut context.source);
        self.optional_reference(&mut context.current_target);
    }
    fn option(&self, option: &mut LegalOption) {
        if let Some(meta) = &mut option.presentation {
            self.optional_reference(&mut meta.source);
            meta.references.retain_mut(|r| self.output_reference(r));
            if let Some(plan) = &mut meta.payment {
                for activation in &mut plan.activations {
                    self.optional_reference(&mut activation.source);
                }
            }
        }
    }
    fn input(&self, reference: &PlayReferenceId, players: usize) -> Result<PlayReferenceId> {
        match reference {
            PlayReferenceId::Object { object_ref } if object_ref.len() <= 128 => self
                .object_inputs
                .get(object_ref)
                .map(|native| PlayReferenceId::Object {
                    object_ref: native.clone(),
                }),
            PlayReferenceId::Stack { stack_ref } if stack_ref.len() <= 128 => self
                .stack_inputs
                .get(stack_ref)
                .map(|native| PlayReferenceId::Stack {
                    stack_ref: native.clone(),
                }),
            PlayReferenceId::Player { seat } if (*seat as usize) < players => {
                Some(reference.clone())
            }
            _ => None,
        }
        .ok_or_else(|| invalid("reference is not available in this friend view"))
    }
    fn board_object(
        &self,
        game: &Game,
        viewer: Option<PlayerId>,
        id: ObjectId,
    ) -> Option<FriendObject> {
        let v = visible(game, viewer, id)?;
        let object_ref = self.object(id)?;
        let zone = match v.zone {
            ZoneId::Library(_) => return None,
            ZoneId::Hand(p) => FriendZone::Hand {
                seat: u32::from(p.0),
            },
            ZoneId::Graveyard(p) => FriendZone::Graveyard {
                seat: u32::from(p.0),
            },
            ZoneId::Battlefield => FriendZone::Battlefield {},
            ZoneId::Exile => FriendZone::Exile {},
            ZoneId::Command => FriendZone::Command {},
            ZoneId::Stack => FriendZone::Stack {},
        };
        let attached_to = game
            .view(viewer.unwrap_or(PlayerId(0)))
            .attached_to(id)
            .map(|target| self.target(game, target));
        Some(FriendObject {
            object_ref,
            name: v.name,
            owner: u32::from(v.owner.0),
            controller: u32::from(v.controller.0),
            zone,
            tapped: v.tapped,
            damage: v.damage,
            power: v.power,
            toughness: v.toughness,
            attacking: v.attacking.map(|p| u32::from(p.0)),
            blocking: v.blocking.and_then(|id| self.object(id)),
            attached_to,
            counters: v
                .counters
                .into_iter()
                .map(|(kind, count)| BoardCounter {
                    kind: format!("{kind:?}"),
                    count,
                })
                .collect(),
            token: v.token,
            commander: v.commander,
        })
    }
}
fn viewer(role: FriendRole) -> Option<PlayerId> {
    match role {
        FriendRole::Seat { seat, .. } => Some(PlayerId(seat as u8)),
        FriendRole::Spectator => None,
    }
}
fn project(
    game: &Game,
    session: &PlaySession,
    role: FriendRole,
    secret: &[u8; 32],
) -> Result<FriendView> {
    let me = viewer(role);
    let refs = References::new(game, me, session.session_id, session.revision, secret)?;
    let zones = game.view(PlayerId(0));
    let objects = |ids: &[ObjectId]| {
        ids.iter()
            .filter_map(|id| refs.board_object(game, me, *id))
            .collect::<Vec<_>>()
    };
    let players = (0..game.player_count())
        .map(|seat| {
            let p = PlayerId(seat as u8);
            let public = zones.player(p);
            FriendPlayer {
                seat: seat as u32,
                in_game: public.in_game,
                life: public.life.into(),
                poison: public.poison,
                hand_count: (public.hand_count as u64).into(),
                library_count: (public.library_count as u64).into(),
                mana_pool: public.mana_pool,
                hand: me
                    .and_then(|viewer| game.view(viewer).visible_hand(p))
                    .map_or_else(Vec::new, objects),
                known_library_top: me
                    .and_then(|v| game.view(v).visible_library_top(p))
                    .map(|o| o.name),
            }
        })
        .collect();
    let decision = me
        .filter(|_| session.state == SessionState::Running)
        .and_then(|p| game.view(p).pending())
        .map(|d| {
            let mut context = me.and_then(|p| presentation::context(game, p, session.revision));
            if let Some(context) = &mut context {
                refs.context(context);
            }
            PlayDecision {
                decision_id: d.id.0.into(),
                kind: d.kind.name().into(),
                rule: d.cr.to_string(),
                deciding_seat: u32::from(d.player.0),
                controlling_seat: u32::from(game.decider_for(d.player).0),
                option_count: (d.option_count() as u64).into(),
                number_range: match d.kind {
                    DecisionKind::ChooseNumber { min, max, .. } => Some(NumberRange {
                        min: min.into(),
                        max: max.into(),
                    }),
                    _ => None,
                },
                context: context.map(Box::new),
            }
        });
    let stack = game
        .stack_items()
        .iter()
        .enumerate()
        .rev()
        .map(|(bottom, entry)| FriendStackEntry {
            stack_ref: refs
                .stack_bottom(game, bottom)
                .expect("current stack occurrence"),
            name: zones.definition(entry.source_def).name.clone(),
            controller: u32::from(entry.controller.0),
            ability: entry.ability.map(u32::from),
            source: refs.object(entry.object),
            targets: entry
                .targets
                .iter()
                .map(|t| refs.target(game, *t))
                .collect(),
        })
        .collect();
    let exile = objects(zones.exile());
    let outcome = if session.state == SessionState::Abandoned {
        Some(FriendOutcome::Abandoned {})
    } else {
        game.result().map(|r| match *r {
            GameResult::Win { player, turn } => FriendOutcome::Win {
                seat: u32::from(player.0),
                turn,
            },
            GameResult::Draw { turn } => FriendOutcome::Draw { turn },
            GameResult::Aborted {
                turn,
                reason: kiln_engine::AbortReason::TurnLimit,
            } => FriendOutcome::Aborted {
                turn,
                reason: "turn_limit".into(),
            },
        })
    };
    Ok(FriendView {
        session_id: session.session_id,
        revision: session.revision,
        state: session.state.clone(),
        viewer: match role {
            FriendRole::Seat {
                seat,
                assignment_revision,
            } => FriendViewer::Seat {
                seat,
                assignment_revision,
            },
            FriendRole::Spectator => FriendViewer::Spectator {},
        },
        turn: game.turn().number,
        step: format!("{:?}", game.turn().step),
        active_seat: u32::from(game.turn().active.0),
        priority_seat: game
            .pending()
            .filter(|_| session.state == SessionState::Running)
            .filter(|d| matches!(d.kind, DecisionKind::Priority { .. }))
            .map(|d| u32::from(d.player.0)),
        waiting_for_seat: (session.state == SessionState::Running)
            .then(|| game.decider().map(|p| u32::from(p.0)))
            .flatten(),
        decision,
        players,
        battlefield: objects(zones.battlefield()),
        stack,
        graveyards: (0..game.player_count())
            .map(|seat| objects(zones.graveyard(PlayerId(seat as u8))))
            .collect(),
        hidden_exile_count: (zones.exile().len().saturating_sub(exile.len()) as u64).into(),
        exile,
        command: objects(zones.command()),
        outcome,
    })
}
impl Sessions<'_> {
    pub(super) fn projection_key(&mut self, principal: &FriendPrincipal) -> Result<[u8; 32]> {
        let existing: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT key FROM friend_projection_keys WHERE member=?1",
                params![principal.participant_id.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(existing) = existing {
            return existing.try_into().map_err(|_| {
                WorkspaceError::new(ErrorCode::ArtifactCorrupt, "invalid friend projection key")
                    .into()
            });
        }
        let mut key = [0; 32];
        getrandom::fill(&mut key)
            .map_err(|_| std::io::Error::other("friend view randomness unavailable"))?;
        self.connection.execute(
            "INSERT OR IGNORE INTO friend_projection_keys(member,key) VALUES(?1,?2)",
            params![principal.participant_id.to_string(), key.as_slice()],
        )?;
        let saved: Vec<u8> = self.connection.query_row(
            "SELECT key FROM friend_projection_keys WHERE member=?1",
            params![principal.participant_id.to_string()],
            |r| r.get(0),
        )?;
        saved.try_into().map_err(|_| {
            WorkspaceError::new(ErrorCode::ArtifactCorrupt, "invalid friend projection key").into()
        })
    }
    pub fn view_friend(
        &mut self,
        principal: &FriendPrincipal,
        p: &FriendViewParams,
    ) -> Result<FriendView> {
        let role = self.authorize_friend(principal, p.session_id)?;
        self.require_friend_started(p.session_id)?;
        let key = self.projection_key(principal)?;
        let actor = &self.actors[&p.session_id];
        project(&actor.game, &actor.session, role, &key)
    }
    pub fn options_friend(
        &mut self,
        principal: &FriendPrincipal,
        p: &FriendOptionsParams,
    ) -> Result<FriendOptions> {
        let role = self.authorize_friend(principal, p.session_id)?;
        self.require_friend_started(p.session_id)?;
        let FriendRole::Seat {
            seat,
            assignment_revision,
        } = role
        else {
            return Err(denied());
        };
        let actor = &self.actors[&p.session_id];
        if actor.session.revision != p.expected_revision {
            return Err(WorkspaceError::new(
                ErrorCode::RevisionConflict,
                "session changed; refresh friend options",
            )
            .into());
        }
        Self::decision(actor, seat, assignment_revision, p.decision_id)?;
        let key = self.projection_key(principal)?;
        let actor = &self.actors[&p.session_id];
        let refs = References::new(
            &actor.game,
            viewer(role),
            p.session_id,
            p.expected_revision,
            &key,
        )?;
        let reference = p
            .reference
            .as_ref()
            .map(|r| refs.input(r, actor.game.player_count()))
            .transpose()?;
        let mut page = self.options(&SessionOptionsParams {
            session_id: p.session_id,
            seat,
            assignment_revision,
            expected_revision: p.expected_revision,
            decision_id: p.decision_id,
            offset: p.offset,
            page_size: p.page_size,
            search: p.search.clone(),
            number: p.number,
            group: p.group,
            reference,
        })?;
        for option in &mut page.options {
            refs.option(option);
        }
        Ok(FriendOptions {
            session_id: page.session_id,
            revision: page.revision,
            decision_id: page.decision_id,
            options: page.options,
            next_offset: page.next_offset,
            total: page.total,
        })
    }
}

#[cfg(test)]
mod tests;
