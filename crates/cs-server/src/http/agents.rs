use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use cs_core::api::{
    AgentHeartbeatPolicy, AgentOverview, UpdateAgentRequest, MAX_AGENT_ACTIVE_RUNS,
};
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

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

pub async fn heartbeat_policy(State(state): State<AppState>) -> Json<AgentHeartbeatPolicy> {
    Json(state.runtime_config.get().agent_heartbeat)
}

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

pub(super) async fn retire(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    state.store.delete_retired_agent(parse_id(&id)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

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
