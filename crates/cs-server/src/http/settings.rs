use axum::{extract::State, Json};
use cs_core::api::{AgentHeartbeatPolicy, RetentionPolicy, RuntimeSettings};
use serde::Deserialize;

use crate::{error::ApiError, state::AppState};

#[utoipa::path(
    get,
    path = "/api/v1/settings/agent-heartbeat",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Runtime settings", body = RuntimeSettings))
)]
pub async fn get(State(state): State<AppState>) -> Json<RuntimeSettings> {
    Json(state.runtime_config.get())
}

#[utoipa::path(
    put,
    path = "/api/v1/settings/agent-heartbeat",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    request_body = AgentHeartbeatPolicy,
    responses((status = 200, description = "Updated runtime settings", body = RuntimeSettings))
)]
pub async fn update(
    State(state): State<AppState>,
    Json(policy): Json<AgentHeartbeatPolicy>,
) -> Result<Json<RuntimeSettings>, ApiError> {
    Ok(Json(state.runtime_config.update(policy).await?))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LogCaptureUpdate {
    head_lines: u32,
    tail_lines: u32,
    #[serde(rename = "maxStreamKiB")]
    max_stream_kib: Option<u32>,
}

#[utoipa::path(
    put,
    path = "/api/v1/settings/log-capture",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    request_body = LogCaptureUpdate,
    responses((status = 200, description = "Updated runtime settings", body = RuntimeSettings))
)]
pub async fn update_log_capture(
    State(state): State<AppState>,
    Json(update): Json<LogCaptureUpdate>,
) -> Result<Json<RuntimeSettings>, ApiError> {
    Ok(Json(
        state
            .runtime_config
            .update_log_capture(update.head_lines, update.tail_lines, update.max_stream_kib)
            .await?,
    ))
}

#[utoipa::path(
    put,
    path = "/api/v1/settings/retention",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    request_body = RetentionPolicy,
    responses((status = 200, description = "Updated runtime settings", body = RuntimeSettings))
)]
pub async fn update_retention(
    State(state): State<AppState>,
    Json(policy): Json<RetentionPolicy>,
) -> Result<Json<RuntimeSettings>, ApiError> {
    Ok(Json(state.runtime_config.update_retention(policy).await?))
}
