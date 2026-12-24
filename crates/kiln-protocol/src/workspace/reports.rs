//! Initial report projections, with exact counts and missing estimates.
use super::{AnalysisViewer, EngineIdentity, Id, ReportStatus, U64, WorkspaceError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportGetParams {
    pub run_id: Id,
    pub viewer: AnalysisViewer,
    pub config_id: Option<Id>,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportCardsParams {
    pub run_id: Id,
    pub config_id: Id,
    pub viewer: AnalysisViewer,
    pub deck: Option<String>,
    pub search: Option<String>,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportDecksParams {
    pub run_id: Id,
    pub config_id: Id,
    pub viewer: AnalysisViewer,
    pub deck: Option<String>,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum DeckReportPageKind {
    #[serde(rename = "per_deck")]
    PerDeck,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PolicyStatsView {
    pub recipe: String,
    pub counters: BTreeMap<String, U64>,
    pub playbook_share: Option<f64>,
    pub errors: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InteractionStatsView {
    pub counterspells_cast_per_game: f64,
    pub spells_countered_per_game: f64,
    pub removal_targets_per_game: f64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ManaStatsView {
    pub lands_played_per_game: f64,
    pub mana_produced_per_game: f64,
    pub missed_land_drops: RateView,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DeckStatsView {
    pub deck: String,
    pub policy: Option<PolicyStatsView>,
    pub interaction: Option<InteractionStatsView>,
    pub mana: Option<ManaStatsView>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DeckReportPage {
    pub kind: DeckReportPageKind,
    pub run_id: Id,
    pub config_id: Id,
    pub viewer: AnalysisViewer,
    pub revision: U64,
    pub report_status: ReportStatus,
    pub report_error: Option<WorkspaceError>,
    #[serde(default)]
    pub report_cancel_requested: bool,
    pub availability: ReportSectionAvailability,
    pub matching_decks: U64,
    pub policies_recorded: bool,
    pub interaction_recorded: bool,
    pub mana_recorded: bool,
    pub decks: Vec<DeckStatsView>,
    pub next_cursor: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReportSectionAvailability {
    Pending,
    Failed,
    Available,
    NotRecorded,
    NotApplicable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum CardReportPageKind {
    #[serde(rename = "per_card")]
    PerCard,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CardStatsView {
    pub deck: String,
    pub name: String,
    pub games: U64,
    pub seen: RateView,
    pub cast: RateView,
    pub gih_wr: Option<RateView>,
    pub oh_wr: Option<RateView>,
    pub iwd: Option<f64>,
    pub iwd_q: Option<f64>,
    pub cast_wr: Option<RateView>,
    pub first_cast_turn: Option<DistributionView>,
    pub dead: RateView,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CardReportPage {
    pub kind: CardReportPageKind,
    pub run_id: Id,
    pub config_id: Id,
    pub viewer: AnalysisViewer,
    pub revision: U64,
    pub report_status: ReportStatus,
    pub report_error: Option<WorkspaceError>,
    #[serde(default)]
    pub report_cancel_requested: bool,
    pub availability: ReportSectionAvailability,
    pub matching_cards: U64,
    pub note: Option<String>,
    pub cards: Vec<CardStatsView>,
    pub next_cursor: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RateView {
    pub k: U64,
    pub n: U64,
    pub value: Option<f64>,
    pub ci95: Option<[f64; 2]>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DistributionView {
    pub n: U64,
    pub mean: Option<f64>,
    pub median: Option<u32>,
    pub median_ci95: Option<[u32; 2]>,
    pub p10: Option<u32>,
    pub p90: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DeckRateView {
    pub deck: String,
    pub win: RateView,
    pub by_seat: Vec<RateView>,
    pub vs_baseline: Option<f64>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DeckShapeView {
    pub deck: String,
    pub win_turn: Option<DistributionView>,
    pub loss_turn: Option<DistributionView>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MulligansView {
    pub deck: String,
    pub hand_sizes: Vec<u32>,
    pub kept_at: Vec<RateView>,
    pub win_rate_by_mulligans: Vec<RateView>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ConfigReportView {
    pub config_id: Id,
    pub config_name: String,
    pub games: U64,
    pub capped: RateView,
    pub draws: RateView,
    pub deck_win_rates: Option<Vec<DeckRateView>>,
    pub seat_win_rates: Option<Vec<RateView>>,
    pub loss_destinations: Option<BTreeMap<String, BTreeMap<String, U64>>>,
    pub turns: Option<DistributionView>,
    pub deck_shape: Option<Vec<DeckShapeView>>,
    pub mulligans: Vec<MulligansView>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OpeningHandsView {
    pub config_id: Id,
    pub deck: String,
    pub hands: U64,
    pub hand_sizes: Vec<u32>,
    pub kept_at: Vec<RateView>,
    pub features: BTreeMap<String, RateView>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PairedComparisonView {
    pub variant: String,
    pub base_deck: String,
    pub paired_games: U64,
    pub excluded_pairs: U64,
    pub base: RateView,
    pub variant_rate: RateView,
    pub difference: Option<f64>,
    pub difference_ci95: Option<[f64; 2]>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReportPage {
    pub run_id: Id,
    pub viewer: AnalysisViewer,
    pub revision: U64,
    pub report_status: ReportStatus,
    pub report_error: Option<WorkspaceError>,
    #[serde(default)]
    pub report_cancel_requested: bool,
    pub mode: String,
    pub identity: EngineIdentity,
    pub committed_games: U64,
    pub planned_games: U64,
    pub failed_attempts: U64,
    pub warnings: Vec<String>,
    pub configs: Vec<ConfigReportView>,
    pub opening_hands: Vec<OpeningHandsView>,
    pub paired: Vec<PairedComparisonView>,
    pub next_cursor: Option<String>,
    pub supported_sections: Vec<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChartId {
    OutcomeCounts,
    WinTurnHistogram,
    DeckWinRate,
    SeatWinRate,
    Mulligans,
    OpeningFeatures,
    PairedDelta,
    LossDestinations,
}
impl ChartId {
    pub fn uses_saved_report(self) -> bool {
        matches!(
            self,
            Self::Mulligans | Self::OpeningFeatures | Self::PairedDelta | Self::LossDestinations
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChartQueryParams {
    pub chart_id: ChartId,
    pub filters: super::GamesListParams,
    pub revision: Option<U64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChartAvailability {
    Available,
    Building,
    Failed,
    NotRecorded,
    NotApplicable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChartCompleteness {
    Preliminary,
    Final,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ChartPoint {
    pub label: String,
    pub series: String,
    pub count: U64,
    pub fraction: Option<f64>,
    pub denominator: Option<U64>,
    pub excluded: Option<U64>,
    pub ci95: Option<[f64; 2]>,
    pub games_filter: Option<super::GamesListParams>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ChartView {
    pub chart_id: ChartId,
    pub run_id: Id,
    pub config_id: Id,
    pub viewer: AnalysisViewer,
    pub revision: U64,
    pub availability: ChartAvailability,
    pub report_error: Option<WorkspaceError>,
    #[serde(default)]
    pub report_cancel_requested: bool,
    pub completeness: ChartCompleteness,
    pub unit: String,
    pub method: String,
    pub run_committed_games: U64,
    pub run_planned_games: U64,
    pub failed_attempts_run: U64,
    pub sample_count: U64,
    pub points: Vec<ChartPoint>,
    pub warnings: Vec<String>,
}
