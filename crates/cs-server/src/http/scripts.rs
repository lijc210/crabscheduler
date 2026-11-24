use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use cs_core::api::{ScriptDetail, ScriptListResponse, ScriptPath, UpdateScriptRequest};

use crate::error::ApiError;
use crate::state::AppState;

pub async fn list(State(state): State<AppState>) -> Result<Json<ScriptListResponse>, ApiError> {
    Ok(Json(state.scripts.list().await?))
}

pub async fn create(
    State(state): State<AppState>,
    Json(request): Json<ScriptPath>,
) -> Result<(StatusCode, Json<ScriptDetail>), ApiError> {
    let saved = state.scripts.create(&request.name).await?;
    Ok((StatusCode::CREATED, Json(saved)))
}

pub async fn create_directory(
    State(state): State<AppState>,
    Json(request): Json<ScriptPath>,
) -> Result<(StatusCode, Json<ScriptPath>), ApiError> {
    let name = state.scripts.create_directory(&request.name).await?;
    Ok((StatusCode::CREATED, Json(ScriptPath { name })))
}

pub async fn get_one(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<ScriptDetail>, ApiError> {
    Ok(Json(state.scripts.read(&name).await?))
}

pub async fn update(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(request): Json<UpdateScriptRequest>,
) -> Result<Json<ScriptDetail>, ApiError> {
    let saved = state.scripts.write(&name, &request.content).await?;
    tracing::info!(script = %saved.name, size = saved.size, "script saved");
    Ok(Json(saved))
}
