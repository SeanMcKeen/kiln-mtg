//! Thin managed-mode MCP adapter. This process owns no jobs or card library;
//! stopping stdio only disconnects it from the independent workspace service.
use kiln_protocol::workspace::{Request, ResultPayload};
use rmcp::{
    ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManagedCall {
    /// A strict kiln-workspace/1 command. Client handshake is automatic;
    /// hello, event streams and service.stop are unavailable through this tool.
    pub request: Request,
}
#[derive(Clone)]
struct ManagedServer {
    workspace: PathBuf,
    tool_router: ToolRouter<Self>,
}
impl std::fmt::Debug for ManagedServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManagedServer")
            .field("workspace", &self.workspace)
            .finish_non_exhaustive()
    }
}
#[tool_router]
impl ManagedServer {
    fn new(workspace: PathBuf) -> Self {
        Self {
            workspace,
            tool_router: Self::tool_router(),
        }
    }
    #[tool(
        description = "Call the selected Kiln workspace service. Use specs.validate with spec_text, absolute source_directory and profile first; poll operations.get for its validation token/hash, then jobs.submit with a durable idempotency_key. Poll jobs.get/list. Pause/cancel/resume require the last observed expected_revision and a durable idempotency_key. Runs and original logs survive this MCP connection. Only local Rust/playbook/search policies are enabled: nested paid llm policies are rejected. No hidden API fallback."
    )]
    async fn kiln_workspace_call(
        &self,
        Parameters(params): Parameters<ManagedCall>,
    ) -> Result<String, String> {
        if matches!(
            params.request,
            Request::Hello { .. }
                | Request::ServiceStop { .. }
                | Request::EventsSubscribe { .. }
                | Request::EventsUnsubscribe { .. }
        ) {
            return Err(
                "handshake is automatic; service lifecycle uses kiln service; MCP job observers use jobs.get/list polling".into(),
            );
        }
        let path = self.workspace.clone();
        let response = tokio::task::spawn_blocking(move || -> Result<ResultPayload, String> {
            let mut client =
                kiln_client::Client::connect(&path, "kiln-mcp").map_err(|e| e.to_string())?;
            client.request(&params.request).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("managed adapter worker: {e}"))??;
        serde_json::to_string(&response).map_err(|e| e.to_string())
    }
}
#[tool_handler(router=self.tool_router)]
impl ServerHandler for ManagedServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("kiln-managed",env!("CARGO_PKG_VERSION")))
            .with_instructions(concat!(
                "Use kiln_workspace_call to control the selected shared workspace. ",
                "The terminal agent supplies reasoning through its own configured subscription or API account; Kiln does not inspect that account or its quota. ",
                "Kiln's managed engine rejects API LLM policies and invokes no model itself. ",
                "Validate, poll the preparation operation, submit once with a stable key, then poll job status. ",
                "Reuse the exact mutation body/key after an uncertain response. Never invent API/subscription quota percentages. ",
                "jobs.progress pages immutable operational active-time/count checkpoints; use returned cursors for a fixed history snapshot. Unknown legacy/crash timing stays unknown, and this is not a win-rate statistic. ",
                "Owner artifacts.export streams selected committed originals and optional frozen inputs/ready reports to a new absolute directory with durable idempotency. Poll operations.get; operations.cancel requests cancellation. Exports contain owner-only hidden information and never rerun policies. Owner analysis supports indexes.ensure, games.list, games.get, logs.page, reports.get, reports.cards, reports.decks and advertised outcome/turn/deck-rate/seat-rate and saved mulligan/opening-feature/paired-delta/loss-destination charts. ",
                "If logs.page:step_filter is advertised, logs.page accepts an exact recorded step name (for example Upkeep) combined with turn/category/search filters. Omit step on older services. ",
                "Saved-report chart revisions are job/report revisions; unsupported game filters are rejected, and summary-only charts have no game-list drilldown. ",
                "games.get reads one committed original GameKey without scanning pages. games.list supports participant_deck and one-based participant_seat filters. Rate chart drilldowns show contributing denominator games; zero-denominator points have no estimate or drilldown. ",
                "reports.cards pages saved per-card statistics with a configuration ID and optional deck/name filters. ",
                "reports.decks pages saved policy counters/provenance, interaction and mana statistics. ",
                "reports.cancel uses run ID, expected_revision and idempotency_key for a building report; poll jobs.get until report_cancel_requested clears. It preserves completed games. ",
                "reports.retry requires a completed job with a pending/failed report, expected_revision and idempotency_key; poll jobs.get for its current report status. It never reruns games and requires the frozen engine/data build. ",
                "replays.seek starts an original-choice seek operation; poll operations.get for its result without rerunning a policy. ",
                "Use operations.cancel for an obsolete replay-seek or spec-preparation operation ID; its worker remains running until cleanup and then reports OPERATION_CANCELLED. Cancelled preparation publishes no validation token. ",
                "Live notification streams use the CLI or dedicated typed client, not this MCP tool. ",
                "If sessions.lobby.host:local_owner is advertised, sessions.lobby.host configures an untouched frozen session with Open, marks local human assignments Ready and explicitly starts only when all seats are ready. sessions.lobby.view returns small lobby metadata; this does not start a LAN listener. Hosted matches reject external-agent seat assignments. Never expose owner lobby commands to friends. ",
                "If sessions.host:tls_websocket_v1 is advertised, sessions.host.start explicitly binds one configured room to a numeric LAN/loopback address; use sessions.host.status/stop with its hosting ID. Never expose the owner workspace socket on LAN. The initial transport advertises sessions.host:ephemeral_identity_v1: private keys stay in memory and restarting hosting requires renewed fingerprint approval. sessions.invite returns a one-time role-bound secret; never log it, put it in a URL or persist it in ordinary files. Sharing is an explicit user action. The Play host panel uses these APIs; OS credential storage and the native guest Join/play GUI are still pending. ",
                "If sessions.admission:nonblocking_fifo_v1 is advertised, a retryable play RESOURCE_LIMIT means CPU admission is busy before actor dispatch. Keep the exact request/key and retry with bounded backoff; do not invent another move or switch to an API provider. ",
                "Local owner play uses sessions.create from a frozen run, sessions.list/view/options, and revision/idempotency guarded sessions.mutate. It is unrestricted local analysis, not a remote seat or fair-agent sandbox. Each automate action records one Rust pilot choice; external agents choose original option indices through their existing account. Never expose these owner tools to remote participants. Closing this adapter does not stop jobs or sessions."
            ))
    }
}
pub async fn serve_managed_stdio(workspace: PathBuf) -> anyhow::Result<()> {
    // Fail before claiming readiness when the selected service is unavailable.
    kiln_client::Client::connect(&workspace, "kiln-mcp")?;
    let service = ManagedServer::new(workspace)
        .serve(rmcp::transport::stdio())
        .await?;
    service.waiting().await?;
    Ok(())
}
