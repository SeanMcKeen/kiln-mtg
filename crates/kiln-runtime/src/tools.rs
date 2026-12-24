//! Owner domain tooling, isolated from the command dispatcher on its worker.
use crate::{Result, Workspace, executor::installed_identity, invalid};
use kiln_data::{CardDb, NameMatch};
use kiln_protocol::workspace::*;
use kiln_sim::library::Library;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    sync::Arc,
};
pub fn inspect(
    workspace: &Workspace,
    db: &CardDb,
    library: &Library,
    p: ToolParams,
) -> Result<ToolResult> {
    match p {
        ToolParams::Data => {
            let identity = installed_identity(db, library);
            let counts = library.counts(db, |_| true);
            Ok(ToolResult::Data {
                card_db_hash: identity.card_db_hash,
                pool_hash: identity.pool_hash,
                engine_build: identity.build_hash,
                cards: (db.cards().len() as u64).into(),
                verified: counts.verified.into(),
                parsed: counts.parsed.into(),
                unsupported: counts.unsupported.into(),
            })
        }
        ToolParams::Card { name } => {
            if name.is_empty() || name.len() > 512 {
                return Err(invalid("card name must be 1–512 bytes"));
            }
            let index = match db.resolve(&name, "commander") {
                NameMatch::Exact(index) | NameMatch::Loose(index) => index,
                other => {
                    let suggestions = match other {
                        NameMatch::Ambiguous(indices) => indices
                            .iter()
                            .take(20)
                            .map(|i| db.cards()[*i].name.clone())
                            .collect(),
                        NameMatch::NotFound { suggestions } => {
                            suggestions.into_iter().take(20).collect()
                        }
                        _ => Vec::new(),
                    };
                    return Ok(ToolResult::Card {
                        name: None,
                        oracle_id: None,
                        faces: Vec::new(),
                        coverage: "unresolved".into(),
                        provenance: "none".into(),
                        reasons: Vec::new(),
                        suggestions,
                    });
                }
            };
            let card = &db.cards()[index];
            let coverage = serde_json::to_value(library.coverage(card.oracle_id))?;
            let reasons = coverage["reasons"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|reason| reason["reason"].as_str().map(str::to_owned))
                .collect();
            Ok(ToolResult::Card {
                name: Some(card.name.clone()),
                oracle_id: Some(card.oracle_id.to_string()),
                faces: card
                    .faces
                    .iter()
                    .map(|face| CardFaceView {
                        name: face.name.clone(),
                        cost: face.mana_cost.as_ref().map(ToString::to_string),
                        type_line: face.type_line.to_string(),
                        oracle_text: face.oracle_text.clone(),
                    })
                    .collect(),
                coverage: coverage["status"].as_str().unwrap_or("unsupported").into(),
                provenance: library
                    .get(card.oracle_id)
                    .map(|entry| serde_json::to_string(&entry.definition.provenance))
                    .transpose()?
                    .unwrap_or_else(|| "none".into()),
                reasons,
                suggestions: Vec::new(),
            })
        }
        ToolParams::Policy {
            name,
            text,
            publish,
        } => {
            if name.is_empty() || name.len() > 256 || text.len() > 1024 * 1024 {
                return Err(invalid(
                    "policy name exceeds 256 bytes or source exceeds 1 MiB",
                ));
            }
            let sha256 = format!("{:x}", Sha256::digest(text.as_bytes()));
            match kiln_playbook::Playbook::compile(&name, &text) {
                Err(e) => Ok(ToolResult::Policy {
                    name,
                    compiled: false,
                    hooks: Vec::new(),
                    error: Some(e.message),
                    line: Some((e.line as u64).into()),
                    column: Some((e.column as u64).into()),
                    sha256,
                    artifact: None,
                    validation_scope: "Compilation failed; no games ran".into(),
                }),
                Ok(book) => {
                    let artifact = if publish {
                        Some(publish_policy(workspace, &sha256, &text)?)
                    } else {
                        None
                    };
                    Ok(ToolResult::Policy{name,compiled:true,hooks:book.hooks().iter().cloned().collect(),error:None,line:None,column:None,sha256,artifact,validation_scope:"Compiled in the Rhai sandbox. Runtime correctness and decision coverage require a dry-run experiment; compilation alone is not validation.".into()})
                }
            }
        }
        ToolParams::Reference {
            label,
            source,
            population,
            wins,
            observations,
        } => {
            if label.is_empty()
                || source.is_empty()
                || population.is_empty()
                || label.len() > 256
                || source.len() > 4096
                || population.len() > 4096
                || wins.0 > observations.0
            {
                return Err(invalid(
                    "reference needs a label, provenance, population and wins ≤ observations",
                ));
            }
            let estimate = (observations.0 > 0).then(|| wins.0 as f64 / observations.0 as f64);
            let ci95 = (observations.0 > 0).then(|| {
                let (low, high) = kiln_sim::experiment::stats::wilson(wins.0, observations.0);
                vec![low, high]
            });
            Ok(ToolResult::Reference{label,source,population,wins,observations,estimate,ci95,method:"Descriptive binomial Wilson 95% interval from supplied counts. No inferred denominator, paired comparison, significance claim or population adjustment.".into()})
        }
        ToolParams::Scenario { text, commands } => {
            if text.len() > 256 * 1024
                || commands.len() > 128
                || commands.iter().any(|line| line.len() > 4096)
            {
                return Err(invalid(
                    "scenario is limited to 256 KiB, 128 commands and 4096 bytes per command",
                ));
            }
            let scenario = kiln_testkit::scenario::parse(&text, "workbench")
                .map_err(|e| invalid(e.to_string()))?;
            if scenario.script.len()>2048||scenario.script.iter().any(|step|matches!(step,kiln_testkit::scenario::ScriptStep::Pass{pass} if *pass>2048))||scenario.players.len()>8||scenario.players.iter().map(|p|p.hand.len()+p.battlefield.len()+p.graveyard.len()+p.library.as_ref().map_or(20,Vec::len)).sum::<usize>()>4096{return Err(invalid("scenario exceeds script, seat or object bounds"));}
            let (pool, _) = library.pool();
            let mut pool = pool;
            // Synthetic judge fixtures remain available in addition to installed cards.
            for (_, definition) in kiln_engine::CardPool::m3_test_set().iter() {
                pool.try_add(definition.clone())
                    .map_err(|e| invalid(e.to_string()))?;
            }
            let mut output = Vec::new();
            let mut error = None;
            match kiln_testkit::judge::Judge::load(&scenario,&Arc::new(pool)){
    Err(e)=>Ok(ToolResult::Scenario{name:scenario.name,expectations_held:false,output,error:Some(e),explanation_scope:"Engine CR citations and nearby-action explanations; not a complete causal proof".into()}),
    Ok(mut judge)=>{
     for line in commands {
      // Judge prompt formats every option; guard before entering legacy helper.
      if judge.game().pending().is_some_and(|d|d.option_count()>4096){error=Some("Decision exceeds the 4096-option judge limit; use paged play options".into());break;}
      match judge.command(&line){Ok(value)=>{if value.len()>64*1024{error=Some("Judge output exceeds 64 KiB per command or 2 MiB total; narrow the request".into());break;}output.push(value);},Err(e)=>{error=Some(e);break;}}
     }
     if output.is_empty()&&error.is_none()&&judge.game().pending().is_none_or(|d|d.option_count()<=4096){output.push(judge.prompt());}
     Ok(ToolResult::Scenario{name:scenario.name,expectations_held:true,output,error,explanation_scope:"Engine CR citations and nearby-action explanations; branch/back affect this isolated scenario only".into()})
    }
   }
        }
    }
}
fn publish_policy(workspace: &Workspace, digest: &str, text: &str) -> Result<String> {
    if let Some(reason) = workspace.storage_policy().pause_reason(workspace.root()) {
        return Err(WorkspaceError::new(ErrorCode::ResourceLimit, reason).into());
    }
    let directory = workspace.root().join(".kiln/policies");
    match fs::create_dir(&directory) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if !fs::symlink_metadata(&directory)?.is_dir() {
                return Err(invalid("policy store must be a regular directory"));
            }
        }
        Err(e) => return Err(e.into()),
    }
    let path = directory.join(format!("{digest}.rhai"));
    if path.exists() {
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() || meta.len() != text.len() as u64 {
            return Err(invalid("policy artifact differs from its content identity"));
        }
        let mut value = String::new();
        fs::File::open(&path)?
            .take(1024 * 1024 + 1)
            .read_to_string(&mut value)?;
        if value != text {
            return Err(invalid("policy artifact hash collision or corruption"));
        }
    } else {
        let mut file = tempfile::NamedTempFile::new_in(&directory)?;
        file.write_all(text.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&path).map_err(|e| e.error)?;
        #[cfg(unix)]
        fs::File::open(&directory)?.sync_all()?;
    }
    Ok(format!(".kiln/policies/{digest}.rhai"))
}
