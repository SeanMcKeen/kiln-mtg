//! Write the unchanged replay object from original accepted decision rows.
//! No Game/Policy execution occurs here; only bounded metadata/rows are read.
use super::{decision_rows, new_file, stream::line};
use kiln_engine::replay::{REPLAY_FORMAT, ReplayMetadata};
use sha2::{Digest, Sha256};
use std::{
    io::{self, BufWriter, Write},
    path::Path,
};

pub(super) fn write(
    directory: &Path,
    metadata: &ReplayMetadata,
    choices: u64,
    events: u64,
    expected_digest: &str,
) -> io::Result<()> {
    if metadata.format != REPLAY_FORMAT || !metadata.setup.rules.log_events {
        return Err(io::Error::other("invalid original replay metadata"));
    }
    let path = directory.join("decisions.jsonl.zst");
    let file = new_file(&directory.join("replay.json")).map_err(io::Error::other)?;
    let mut out = BufWriter::new(file);
    out.write_all(b"{\"format\":")?;
    serde_json::to_writer(&mut out, &metadata.format)?;
    field(&mut out, b",\"engine\":", &metadata.engine)?;
    field(&mut out, b",\"pool_hash\":", &metadata.pool_hash)?;
    field(&mut out, b",\"setup\":", &metadata.setup)?;
    out.write_all(b",\"choices\":[")?;
    let mut count = 0u64;
    let mut previous_end = 0;
    let mut hash = Sha256::new();
    let mut annotations = 0u64;
    for row in decision_rows::open(&path)? {
        let row = row?;
        if row.format != "kiln-decision/1"
            || row.choice_offset.0 != count
            || row.event_start.0 < previous_end
            || row.event_start > row.event_end
            || row.event_end.0 > events
            || row.player as usize >= metadata.setup.decks.len()
            || row.controller as usize >= metadata.setup.decks.len()
        {
            return Err(io::Error::other(
                "invalid original decision sequence/boundary",
            ));
        }
        if count > 0 {
            out.write_all(b",")?;
        }
        serde_json::to_writer(&mut out, &(row.decision_id.0, row.option))?;
        annotations += u64::from(row.rationale.is_some());
        hash.update(line(&row)?);
        previous_end = row.event_end.0;
        count = count
            .checked_add(1)
            .ok_or_else(|| io::Error::other("choice count overflow"))?;
    }
    if count != choices || format!("{:x}", hash.finalize()) != expected_digest {
        return Err(io::Error::other(
            "saved decisions differ from original capture",
        ));
    }
    out.write_all(b"]")?;
    // Batch simulation has no concessions. Preserve the legacy omission of
    // empty concessions/annotations instead of introducing a new replay shape.
    field(&mut out, b",\"final_hash\":", &metadata.final_hash)?;
    field(&mut out, b",\"result\":", &metadata.result)?;
    if annotations > 0 {
        out.write_all(b",\"annotations\":[")?;
        let mut seen = 0;
        let mut annotation_hash = Sha256::new();
        for row in decision_rows::open(&path)? {
            let row = row?;
            annotation_hash.update(line(&row)?);
            if let Some(reason) = row.rationale {
                if seen > 0 {
                    out.write_all(b",")?;
                }
                serde_json::to_writer(&mut out, &(row.choice_offset.0, reason))?;
                seen += 1;
            }
        }
        if seen != annotations || format!("{:x}", annotation_hash.finalize()) != expected_digest {
            return Err(io::Error::other(
                "original annotations changed while writing replay",
            ));
        }
        out.write_all(b"]")?;
    }
    out.write_all(b"}\n")?;
    out.flush()?;
    out.get_ref().sync_all()?;
    Ok(())
}
fn field(out: &mut impl Write, name: &[u8], value: &impl serde::Serialize) -> io::Result<()> {
    out.write_all(name)?;
    serde_json::to_writer(out, value).map_err(Into::into)
}
