//! Bounded local integrity checking. Digests establish internal consistency,
//! not authenticity: compare input_hash with a separately trusted job record.
use super::*;
use crate::InputSnapshot;
use std::{collections::BTreeSet, io::Read};

pub(super) const MAX_MANIFEST: usize = 16 * 1024 * 1024;
pub(super) const MAX_FILE: usize = 32 * 1024 * 1024;
pub(super) const MAX_TOTAL: usize = 128 * 1024 * 1024;
pub(super) const MAX_FROZEN_TEXT: usize = 64 * 1024 * 1024;

pub fn verify(directory: &Path) -> Result<InputExportManifest> {
    verify_controlled(directory, &crate::cancel::NEVER)
}
pub fn verify_controlled(directory: &Path, cancel: &AtomicBool) -> Result<InputExportManifest> {
    crate::cancel::finish(cancel, verify_inner(directory, cancel))
}
fn verify_inner(directory: &Path, cancel: &AtomicBool) -> Result<InputExportManifest> {
    crate::cancel::check(cancel)?;
    if !fs::symlink_metadata(directory)?.is_dir() {
        return Err(corrupt("input export must be a regular directory"));
    }
    let mut remaining = MAX_TOTAL;
    let bytes = read(directory, MANIFEST, MAX_MANIFEST, &mut remaining, cancel)?;
    let manifest: InputExportManifest = serde_json::from_slice(&bytes)
        .map_err(|_| corrupt("invalid input-export manifest JSON"))?;
    if manifest.format != FORMAT {
        return Err(WorkspaceError::new(
            ErrorCode::VersionMismatch,
            "unsupported input export format",
        )
        .into());
    }
    let mut expected = BTreeSet::from(["spec.json", "spec.source.json"]);
    let mut bindings: BTreeMap<&str, Vec<(&str, bool)>> = BTreeMap::new();
    for (map, deck) in [
        (&manifest.deck_bindings, true),
        (&manifest.playbook_bindings, false),
    ] {
        for (original, target) in map {
            crate::cancel::check(cancel)?;
            let digest = manifest
                .files
                .get(target)
                .ok_or_else(|| corrupt("input binding has no digest"))?;
            let name = if deck {
                format!("deck-{}.txt", digest.sha256)
            } else {
                format!("playbook-{}.rhai", digest.sha256)
            };
            if *target != name
                || digest.sha256.len() != 64
                || !digest
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(corrupt("input binding is not a content-addressed filename"));
            }
            expected.insert(target.as_str());
            bindings.entry(target).or_default().push((original, deck));
        }
    }
    if expected.len() != manifest.files.len()
        || manifest
            .files
            .keys()
            .any(|name| !expected.contains(name.as_str()))
    {
        return Err(corrupt(
            "input export file inventory differs from its bindings",
        ));
    }
    let mut seen = BTreeSet::new();
    for entry in fs::read_dir(directory)? {
        crate::cancel::check(cancel)?;
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| corrupt("invalid input export filename"))?;
        if name != MANIFEST && !expected.contains(name.as_str()) {
            return Err(corrupt("input export contains undeclared files"));
        }
        seen.insert(name);
    }
    if seen.len() != expected.len() + 1 {
        return Err(corrupt("input export is missing declared files"));
    }
    let mut source = None;
    let mut portable = None;
    let mut decks = BTreeMap::new();
    let mut playbooks = BTreeMap::new();
    let mut frozen_remaining = MAX_FROZEN_TEXT;
    for (name, digest) in &manifest.files {
        let bytes = read(directory, name, MAX_FILE, &mut remaining, cancel)?;
        if bytes.len() as u64 != digest.bytes.0
            || format!("{:x}", Sha256::digest(&bytes)) != digest.sha256
        {
            return Err(corrupt("input export file digest mismatch"));
        }
        match name.as_str() {
            "spec.source.json" => {
                source = Some(
                    serde_json::from_slice::<kiln_protocol::Spec>(&bytes)
                        .map_err(|_| corrupt("invalid source spec JSON"))?,
                );
            }
            "spec.json" => {
                portable = Some(
                    serde_json::from_slice::<kiln_protocol::Spec>(&bytes)
                        .map_err(|_| corrupt("invalid portable spec JSON"))?,
                );
            }
            _ => {
                let text =
                    String::from_utf8(bytes).map_err(|_| corrupt("exported input is not UTF-8"))?;
                for (original, deck) in bindings
                    .get(name.as_str())
                    .ok_or_else(|| corrupt("unbound input file"))?
                {
                    crate::cancel::check(cancel)?;
                    frozen_remaining =
                        frozen_remaining.checked_sub(text.len()).ok_or_else(limit)?;
                    if *deck {
                        decks.insert((*original).to_owned(), text.clone());
                    } else {
                        playbooks.insert((*original).to_owned(), text.clone());
                    }
                }
            }
        }
    }
    let source = source.ok_or_else(|| corrupt("missing source spec"))?;
    let portable = portable.ok_or_else(|| corrupt("missing portable spec"))?;
    let normalized =
        kiln_protocol::validate(source.clone()).map_err(|_| corrupt("invalid source spec"))?;
    if normalized.spec != source
        || normalized.hash != manifest.submitted_spec_hash
        || manifest.profile.worker_slots == 0
    {
        return Err(corrupt("input export source hash/profile mismatch"));
    }
    let input = InputSnapshot {
        spec: source,
        decks,
        playbooks,
        identity: manifest.identity.clone(),
    };
    input
        .validate()
        .map_err(|_| corrupt("input export is not a valid frozen snapshot"))?;
    let request = SubmitJob {
        name: input.spec.name.clone(),
        input,
        profile: manifest.profile.clone(),
    };
    if request.input_hash_controlled(cancel)? != manifest.input_hash {
        return Err(corrupt(
            "input export does not reconstruct its frozen input hash",
        ));
    }
    let mut expected_spec = request.input.spec;
    for deck in &mut expected_spec.decks {
        if let DeckSource::File(path) = &mut deck.source {
            *path = manifest
                .deck_bindings
                .get(path)
                .ok_or_else(|| corrupt("missing deck binding"))?
                .clone();
        }
    }
    for policy in expected_spec.policies.values_mut() {
        crate::executor::rewrite(policy, &manifest.playbook_bindings)
            .map_err(|_| corrupt("missing policy binding"))?;
    }
    expected_spec.outputs.dir = None;
    let expected_spec = kiln_protocol::validate(expected_spec)
        .map_err(|_| corrupt("invalid rewritten portable spec"))?;
    if expected_spec.spec != portable || expected_spec.hash != manifest.portable_spec_hash {
        return Err(corrupt("portable spec differs from frozen input rewrite"));
    }
    Ok(manifest)
}
fn read(
    directory: &Path,
    name: &str,
    cap: usize,
    remaining: &mut usize,
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    crate::cancel::check(cancel)?;
    // Only generated leaf names reach this helper. Reject symlinks before open;
    // O_NOFOLLOW/O_NONBLOCK also guard replacement by a symlink or FIFO on Unix.
    let path = directory.join(name);
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(corrupt("export entry is not a regular file"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(corrupt("export entry is not a regular file"));
    }
    let cap = cap.min(*remaining);
    if metadata.len() > cap as u64 {
        return Err(limit());
    }
    let mut bytes = Vec::new();
    crate::cancel::Reader::new(file, cancel)
        .take(cap as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > cap {
        return Err(limit());
    }
    *remaining -= bytes.len();
    Ok(bytes)
}
fn corrupt(message: &str) -> crate::Error {
    WorkspaceError::new(ErrorCode::ArtifactCorrupt, message).into()
}
fn limit() -> crate::Error {
    WorkspaceError::new(ErrorCode::ResourceLimit, "input verification exceeds 16 MiB manifest, 32 MiB file, 128 MiB total or 64 MiB expanded frozen-text limit").into()
}
