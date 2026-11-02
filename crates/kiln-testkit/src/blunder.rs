//! The blunder suite (`docs/14 Players & Policies/Play Quality Audit.md`):
//! single decisions where strong players agree on what not to do (or what
//! to do), so a policy that gets one wrong has made a blunder, not a
//! judgment call.
//!
//! A blunder file (`kiln-blunder/1`) is a scenario board whose script stops
//! at the decision under test, plus the labels a policy must avoid
//! (`avoid`) or must pick one of (`pick`). Each entry says why and cites
//! its source.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiln_engine::CardPool;
use kiln_policy::Policy;
use kiln_types::PlayerId;
use serde::{Deserialize, Serialize};

use crate::scenario::{self, Scenario};

pub const BLUNDER_FORMAT: &str = "kiln-blunder/1";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blunder {
    pub blunder: String,
    pub name: String,
    /// Why the avoided options are blunders, with the rule or source.
    pub why: String,
    /// Labels the policy must not pick. A label ending in `*` matches by prefix.
    #[serde(default)]
    pub avoid: Vec<String>,
    /// If given, the policy must pick one of these (`*` as for `avoid`).
    #[serde(default)]
    pub pick: Vec<String>,
    pub board: Scenario,
}

/// One blunder check's result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Checked {
    pub file: String,
    pub name: String,
    pub passed: bool,
    /// The label the policy picked.
    pub picked: String,
    /// What the policy said about it ([`Policy::rationale`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
}

/// Results for a whole directory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub policy: String,
    pub passed: u32,
    pub total: u32,
    pub results: Vec<Checked>,
    pub errors: Vec<String>,
}

pub fn load(path: &Path) -> Result<Blunder, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let b: Blunder = yaml_serde::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if b.blunder != BLUNDER_FORMAT {
        return Err(format!(
            "{}: expected `blunder: {BLUNDER_FORMAT}`",
            path.display()
        ));
    }
    if b.avoid.is_empty() && b.pick.is_empty() {
        return Err(format!("{}: needs `avoid` or `pick`", path.display()));
    }
    Ok(b)
}

fn matches(pattern: &str, label: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => label.starts_with(prefix),
        None => label == pattern,
    }
}

/// Sets the position up and asks `policy` for the pending decision.
pub fn check(
    b: &Blunder,
    file: &str,
    pool: &Arc<CardPool>,
    policy: &mut dyn Policy,
) -> Result<Checked, String> {
    let game = scenario::run(&b.board, pool).map_err(|e| format!("set-up: {e}"))?;
    let d = game
        .pending()
        .cloned()
        .ok_or("the script leaves no decision pending")?;
    let labels = scenario::labels(&game);
    for p in b.avoid.iter().chain(&b.pick) {
        if !labels.iter().any(|l| matches(p, l)) {
            return Err(format!("no option matches {p:?}; options: {labels:?}"));
        }
    }
    let who: PlayerId = game.decider_for(d.player);
    policy.begin_game(who, 1);
    let i = policy.decide(&game.view(who), &d) as usize;
    let picked = labels.get(i).cloned().unwrap_or_default();
    let avoided = !b.avoid.iter().any(|p| matches(p, &picked));
    let picked_ok = b.pick.is_empty() || b.pick.iter().any(|p| matches(p, &picked));
    Ok(Checked {
        file: file.to_owned(),
        name: b.name.clone(),
        passed: avoided && picked_ok,
        picked,
        rationale: policy.rationale(),
    })
}

/// The blunder files in `dir`, sorted.
pub fn files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    crate::puzzle::files(dir)
}

/// Checks every file in `dir` with fresh policies from `make`.
pub fn run_suite(
    dir: &Path,
    pool: &Arc<CardPool>,
    make: &dyn Fn() -> Box<dyn Policy>,
) -> Result<Summary, String> {
    let mut s = Summary {
        policy: make().name(),
        ..Summary::default()
    };
    for f in files(dir)? {
        let label = f
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match load(&f).and_then(|b| check(&b, &label, pool, make().as_mut())) {
            Ok(r) => {
                s.passed += u32::from(r.passed);
                s.total += 1;
                s.results.push(r);
            }
            Err(e) => s.errors.push(format!("{label}: {e}")),
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn patterns() {
        assert!(matches("Choose 40", "Choose 40"));
        assert!(!matches("Choose 4", "Choose 40"));
        assert!(matches("Cast *", "Cast Sol Ring"));
    }
}
