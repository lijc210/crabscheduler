use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use cs_core::api::{
    AgentHeartbeatPolicy, AgentOverview, UpdateAgentRequest, MAX_AGENT_ACTIVE_RUNS,
};
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

#[utoipa::path(
    get,
    path = "/api/v1/agents",
    tag = "Agents",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Agents in this workspace", body = [AgentOverview]))
)]
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<AgentOverview>>, ApiError> {
    let mut agents = state.store.list_agents().await?;
    let overrides = state.primary_store.agent_capacity_overrides().await?;
    for entry in &mut agents {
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
    state
        .store
        .set_agent_accepts_tasks(parse_id(&id)?, input.accepts_tasks)
        .await?;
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
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    state.store.delete_retired_agent(parse_id(&id)?).await?;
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
    let agent = state.store.get_agent(parse_id(&id)?).await?;
    state
        .primary_store
        .set_agent_capacity_override(&agent, capacity)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn parse_id(id: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(id).map_err(|_| ApiError::bad_request(format!("invalid id `{id}`")))
}
