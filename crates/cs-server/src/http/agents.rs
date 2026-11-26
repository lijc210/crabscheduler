use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use cs_core::api::{AgentHeartbeatPolicy, AgentOverview, UpdateAgentRequest};
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

use super::console::{self, Access};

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

pub(super) async fn remove(
    State(state): State<AppState>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse_id(&id)?;
    if !state.store.delete_agent(id, access.is_admin()).await? {
        state.store.get_agent(id).await?;
        return Err(console::forbidden());
    }
    Ok(StatusCode::NO_CONTENT)
}

fn parse_id(id: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(id).map_err(|_| ApiError::bad_request(format!("invalid id `{id}`")))
}
