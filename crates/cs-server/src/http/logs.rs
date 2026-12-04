use axum::extract::{Extension, Query, State};
use axum::Json;
use chrono::Utc;
use cs_core::api::{ServerLogPage, ServerLogQuery, ServerNodeOverview, MAX_SERVER_LOG_PAGE};

use crate::error::ApiError;
use crate::state::AppState;
use crate::workspaces::WorkspaceRegistry;

/// Buffered runtime log of this control-plane process.
///
/// The lines live in memory only and are cleared on restart; stdout stays the
/// durable record. Administrator-only because the log can mention paths, hosts
/// and other operational detail.
#[utoipa::path(
    get,
    path = "/api/v1/logs",
    tag = "Logs",
    security(("ConsoleSession" = [])),
    params(
        ("after" = Option<u64>, Query, description = "Only return lines with a higher sequence"),
        ("limit" = Option<usize>, Query, description = "Maximum lines to return (1-1000)")
    ),
    responses((status = 200, description = "Buffered server log lines", body = ServerLogPage), (status = 403, description = "Administrator role required"))
)]
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<ServerLogQuery>,
) -> Json<ServerLogPage> {
    let limit = query.limit.unwrap_or(200).clamp(1, MAX_SERVER_LOG_PAGE);
    let (entries, latest_seq, oldest_seq) = crate::server_logs::page(query.after, limit);
    Json(ServerLogPage {
        entries,
        latest_seq,
        oldest_seq,
        started_at: state.started_at,
        bind: state.config.bind.clone(),
    })
}

/// The control-plane process, described like an execution node.
///
/// There is no clustering yet, so a deployment has exactly one entry; the
/// listener address still matters when several instances share one database.
#[utoipa::path(
    get,
    path = "/api/v1/server-node",
    tag = "Logs",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "This control-plane instance", body = ServerNodeOverview), (status = 403, description = "Administrator role required"))
)]
pub async fn node(
    State(state): State<AppState>,
    Extension(registry): Extension<WorkspaceRegistry>,
) -> Result<Json<ServerNodeOverview>, ApiError> {
    let counts = state.primary_store.server_node_counts().await?;
    let name = hostname::get()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "server".to_owned());
    Ok(Json(ServerNodeOverview {
        name,
        bind: state.config.bind.clone(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        started_at: state.started_at,
        uptime_secs: (Utc::now() - state.started_at).num_seconds().max(0),
        workspace_count: registry.len().await,
        online_agents: counts.online_agents,
        total_agents: counts.total_agents,
        running_runs: counts.running_runs,
        queued_runs: counts.queued_runs,
    }))
}
