//! Bounded owner tools; commands are domain operations, never shell text.
use super::U64;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToolParams {
    Card {
        name: String,
    },
    Scenario {
        text: String,
        commands: Vec<String>,
    },
    Policy {
        name: String,
        text: String,
        publish: bool,
    },
    Reference {
        label: String,
        source: String,
        population: String,
        wins: U64,
        observations: U64,
    },
    Data,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolResult {
    Card {
        name: Option<String>,
        oracle_id: Option<String>,
        faces: Vec<CardFaceView>,
        coverage: String,
        provenance: String,
        reasons: Vec<String>,
        suggestions: Vec<String>,
    },
    Scenario {
        name: String,
        expectations_held: bool,
        output: Vec<String>,
        error: Option<String>,
        explanation_scope: String,
    },
    Policy {
        name: String,
        compiled: bool,
        hooks: Vec<String>,
        error: Option<String>,
        line: Option<U64>,
        column: Option<U64>,
        sha256: String,
        artifact: Option<String>,
        validation_scope: String,
    },
    Reference {
        label: String,
        source: String,
        population: String,
        wins: U64,
        observations: U64,
        estimate: Option<f64>,
        ci95: Option<Vec<f64>>,
        method: String,
    },
    Data {
        card_db_hash: String,
        pool_hash: String,
        engine_build: String,
        cards: U64,
        verified: U64,
        parsed: U64,
        unsupported: U64,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CardFaceView {
    pub name: String,
    pub cost: Option<String>,
    pub type_line: String,
    pub oracle_text: String,
}
