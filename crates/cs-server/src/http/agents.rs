use std::sync::Arc;

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::Json;
use cs_core::api::{
    AgentHeartbeatPolicy, AgentOverview, UpdateAgentRequest, MAX_AGENT_ACTIVE_RUNS,
};
use uuid::Uuid;

use super::console::Access;
use crate::error::ApiError;
use crate::state::AppState;
use crate::workspaces::Workspaces;

#[utoipa::path(
    get,
    path = "/api/v1/agents",
    tag = "Agents",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Global agents with release state for the current workspace", body = [AgentOverview]))
)]
pub(super) async fn list(
    State(state): State<AppState>,
    Extension(access): Extension<Access>,
) -> Result<Json<Vec<AgentOverview>>, ApiError> {
    let mut agents = state.primary_store.list_agents().await?;
    let releases = state.store.workspace_agent_release_overviews().await?;
    let running = state.store.running_agent_counts().await?;
    let overrides = state.primary_store.agent_capacity_overrides().await?;
    agents.retain(|entry| access.allows_agent(&entry.agent));
    for entry in &mut agents {
        entry.running_count = running.get(&entry.agent.id).copied().unwrap_or_default();
        if let Some((script_release, local_script_release)) = releases.get(&entry.agent.id) {
            entry.script_release.clone_from(script_release);
            entry.local_script_release.clone_from(local_script_release);
        } else {
            entry.script_release = None;
            entry.local_script_release = None;
        }
        entry.capacity_override = overrides
            .get(&(entry.agent.name.clone(), entry.agent.hostname.clone()))
            .copied();
    }
    Ok(Json(agents))
}

#[utoipa::path(
    get,
    path = "/api/v1/agents/heartbeat-policy",
    tag = "Agents",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Agent heartbeat policy", body = AgentHeartbeatPolicy))
)]
pub async fn heartbeat_policy(State(state): State<AppState>) -> Json<AgentHeartbeatPolicy> {
    Json(state.runtime_config.get().agent_heartbeat)
}

#[utoipa::path(
    patch,
    path = "/api/v1/agents/{id}",
    tag = "Agents",
    security(("ConsoleSession" = [])),
    params(("id" = String, Path, description = "Agent UUID")),
    request_body = UpdateAgentRequest,
    responses((status = 204, description = "Agent acceptance setting updated"))
)]
pub(super) async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<UpdateAgentRequest>,
) -> Result<StatusCode, ApiError> {
    let id = parse_id(&id)?;
    state
        .primary_store
        .set_agent_accepts_tasks(id, input.accepts_tasks)
        .await?;
    state.queue_notify.notify_waiters();
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    delete,
    path = "/api/v1/agents/{id}",
    tag = "Agents",
    security(("ConsoleSession" = [])),
    params(("id" = String, Path, description = "Agent UUID")),
    responses((status = 204, description = "Retired agent deleted"), (status = 409, description = "Agent cannot be retired"))
)]
pub(super) async fn retire(
    State(state): State<AppState>,
    Extension(states): Extension<Arc<Workspaces>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse_id(&id)?;
    state.primary_store.check_agent_offline(id).await?;
    for workspace in states.values() {
        workspace.store.check_agent_retirement(id).await?;
    }
    for workspace in states.values() {
        workspace.store.delete_workspace_agent_release(id).await?;
    }
    state.primary_store.delete_retired_agent(id).await?;
    state.queue_notify.notify_waiters();
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    put,
    path = "/api/v1/agents/{id}/capacity",
    tag = "Agents",
    security(("ConsoleSession" = [])),
    params(("id" = String, Path, description = "Agent UUID")),
    request_body = Option<u32>,
    responses((status = 204, description = "Capacity override updated"), (status = 400, description = "Capacity must be between 1 and 256"))
)]
pub(super) async fn update_capacity(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(capacity): Json<Option<u32>>,
) -> Result<StatusCode, ApiError> {
    if capacity.is_some_and(|capacity| !(1..=MAX_AGENT_ACTIVE_RUNS as u32).contains(&capacity)) {
        return Err(ApiError::bad_request(format!(
            "并发容量须为 1 到 {MAX_AGENT_ACTIVE_RUNS} 之间的整数"
        )));
    }
    let agent = state.primary_store.get_agent(parse_id(&id)?).await?;
    state
        .primary_store
        .set_agent_capacity_override(&agent, capacity)
        .await?;
    state.queue_notify.notify_waiters();
    Ok(StatusCode::NO_CONTENT)
}

fn parse_id(id: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(id).map_err(|_| ApiError::bad_request(format!("invalid id `{id}`")))
}
