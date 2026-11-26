use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use cs_core::api::{AgentHeartbeatPolicy, AgentOverview, UpdateAgentRequest};
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<AgentOverview>>, ApiError> {
    Ok(Json(state.store.list_agents().await?))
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

fn parse_id(id: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(id).map_err(|_| ApiError::bad_request(format!("invalid id `{id}`")))
}
