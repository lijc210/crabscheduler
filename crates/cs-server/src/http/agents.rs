use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use cs_core::model::Agent;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<Agent>>, ApiError> {
    Ok(Json(state.store.list_agents().await?))
}

pub async fn remove(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id =
        Uuid::parse_str(&id).map_err(|_| ApiError::bad_request(format!("invalid id `{id}`")))?;
    state.store.delete_agent(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
