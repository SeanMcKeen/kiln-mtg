//! Original-choice reconstruction and owner-only presentation projection.
use crate::{Result, Workspace, artifacts::ArtifactStore, invalid};
use kiln_engine::{CardPool, VisibleObject};
use kiln_protocol::workspace::*;
use kiln_types::PlayerId;
use std::sync::{Arc, atomic::AtomicBool};
pub(crate) fn object(v: VisibleObject) -> BoardObject {
    BoardObject {
        object_ref: v.id.to_string(),
        name: v.name,
        owner: u32::from(v.owner.0),
        controller: u32::from(v.controller.0),
        zone: format!("{:?}", v.zone),
        tapped: v.tapped,
        damage: v.damage,
        power: v.power,
        toughness: v.toughness,
        attacking: v.attacking.map(|p| u32::from(p.0)),
        blocking: v.blocking.map(|o| o.to_string()),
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
    }
}
pub fn seek(
    workspace: &Workspace,
    params: &ReplaySeekParams,
    identity: &EngineIdentity,
    pool: Arc<CardPool>,
) -> Result<ReplaySeekView> {
    seek_controlled(workspace, params, identity, pool, &crate::cancel::NEVER)
}

pub fn seek_controlled(
    workspace: &Workspace,
    params: &ReplaySeekParams,
    identity: &EngineIdentity,
    pool: Arc<CardPool>,
    cancel: &AtomicBool,
) -> Result<ReplaySeekView> {
    crate::cancel::finish(
        cancel,
        seek_inner(workspace, params, identity, pool, cancel),
    )
}

fn seek_inner(
    workspace: &Workspace,
    params: &ReplaySeekParams,
    identity: &EngineIdentity,
    pool: Arc<CardPool>,
    cancel: &AtomicBool,
) -> Result<ReplaySeekView> {
    crate::cancel::check(cancel)?;
    let registry = workspace.registry()?;
    let job = registry.get(params.game.run_id)?;
    let evidence = registry.committed_game(&params.game)?.ok_or_else(|| {
        WorkspaceError::new(
            ErrorCode::NotFound,
            "original game is not yet committed; recover artifacts first",
        )
    })?;
    if job.identity != *identity {
        return Err(WorkspaceError::new(
            ErrorCode::VersionMismatch,
            "a matching installed engine/data build is required for board reconstruction",
        )
        .into());
    }
    let store = ArtifactStore::new(workspace);
    let bundle = store.verify_directory_controlled(&store.game_directory(&params.game), cancel)?;
    if bundle.commit_hash() != evidence.1
        || bundle
            .directory()
            .strip_prefix(workspace.root())
            .ok()
            .and_then(|p| p.to_str())
            != Some(evidence.0.as_str())
        || bundle.manifest().identity != job.identity
        || bundle.manifest().input_hash != job.input_hash
    {
        return Err(WorkspaceError::new(
            ErrorCode::ArtifactCorrupt,
            "game evidence differs from frozen job",
        )
        .into());
    }
    let game = store.replay_boundary_controlled(
        &bundle,
        identity,
        pool,
        Some(params.choice_offset.0),
        cancel,
    )?;
    crate::cancel::check(cancel)?;
    let public = game.view(PlayerId(0));
    let count = public.battlefield().len()
        + public.exile().len()
        + public.command().len()
        + game.stack_items().len()
        + (0..game.player_count())
            .map(|seat| {
                let seat = PlayerId(u8::try_from(seat).unwrap_or(u8::MAX));
                public.graveyard(seat).len() + game.view(seat).hand().len()
            })
            .sum::<usize>();
    if count > 4096 {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "board exceeds the initial 4096-object snapshot limit; paged zones are required",
        )
        .into());
    }
    let snapshot = public.snapshot();
    crate::cancel::check(cancel)?;
    let mut players = Vec::new();
    let mut object_count = snapshot.battlefield.len()
        + snapshot.stack.len()
        + snapshot.exile.len()
        + snapshot.command.len()
        + snapshot.graveyards.iter().map(Vec::len).sum::<usize>();
    for seat in 0..game.player_count() {
        crate::cancel::check(cancel)?;
        let index =
            u8::try_from(seat).map_err(|_| invalid("player index exceeds supported seat range"))?;
        let view = game.view(PlayerId(index));
        let player = view.player(PlayerId(index));
        let hand: Vec<_> = view
            .hand()
            .iter()
            .filter_map(|id| view.object(*id))
            .collect();
        object_count = object_count
            .checked_add(hand.len())
            .ok_or_else(|| invalid("board object count overflow"))?;
        if object_count > 4096 {
            return Err(WorkspaceError::new(
                ErrorCode::ResourceLimit,
                "board exceeds the initial 4096-object snapshot limit; paged zones are required",
            )
            .into());
        }
        players.push(BoardPlayer {
            seat: u32::from(index),
            deck: bundle
                .recorded_game()
                .seats
                .get(seat)
                .cloned()
                .ok_or_else(|| invalid("recorded seats differ"))?,
            in_game: player.in_game,
            life: player.life.into(),
            poison: player.poison,
            hand_count: U64(player.hand_count as u64),
            library_count: U64(player.library_count as u64),
            mana_pool: player.mana_pool,
            hand: hand.into_iter().map(object).collect(),
        });
    }
    Ok(ReplaySeekView {
        game: params.game.clone(),
        viewer: params.viewer,
        commit_hash: bundle.commit_hash().into(),
        choice_offset: params.choice_offset,
        total_choices: bundle.manifest().choices,
        boundary_label: format!(
            "After {} original choices, including recorded concessions at this boundary",
            params.choice_offset
        ),
        state_hash: format!("{:016x}", game.state_hash()),
        turn: snapshot.turn,
        step: format!("{:?}", snapshot.step),
        active_seat: u32::from(snapshot.active.0),
        players,
        battlefield: snapshot.battlefield.into_iter().map(object).collect(),
        stack: snapshot
            .stack
            .into_iter()
            .map(|entry| BoardStackEntry {
                object_ref: entry.object.to_string(),
                name: entry.name,
                controller: u32::from(entry.controller.0),
                ability: entry.ability.map(u32::from),
                targets: entry
                    .targets
                    .iter()
                    .map(|target| format!("{target:?}"))
                    .collect(),
            })
            .collect(),
        graveyards: snapshot
            .graveyards
            .into_iter()
            .map(|zone| zone.into_iter().map(object).collect())
            .collect(),
        exile: snapshot.exile.into_iter().map(object).collect(),
        command: snapshot.command.into_iter().map(object).collect(),
    })
}
