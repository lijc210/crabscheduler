use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use cs_core::api::{
    AgentRegisterRequest, AgentRegisterResponse, HeartbeatRequest, PollRequest, PollResponse,
    TaskResultRequest,
};
use cs_core::model::RunStatus;

use crate::error::ApiError;
use crate::state::AppState;

/// Register (or re-register) an executor node.
pub async fn register(
    State(state): State<AppState>,
    Json(mut request): Json<AgentRegisterRequest>,
) -> Result<(StatusCode, Json<AgentRegisterResponse>), ApiError> {
    if request.name.trim().is_empty() {
        return Err(ApiError::bad_request("agent name must not be empty"));
    }
    if request.hostname.trim().is_empty() {
        return Err(ApiError::bad_request("agent hostname must not be empty"));
    }
    request.name = request.name.trim().to_owned();
    request.hostname = request.hostname.trim().to_owned();
    request.capacity = request.capacity.clamp(1, 256);

    let agent_id = state.store.register_agent(&request).await?;
    tracing::info!(agent = %request.name, hostname = %request.hostname, %agent_id, "agent registered");

    Ok((StatusCode::OK, Json(AgentRegisterResponse { agent_id })))
}

/// Explicit heartbeat for long-running agents.
pub async fn heartbeat(
    State(state): State<AppState>,
    Json(request): Json<HeartbeatRequest>,
) -> Result<StatusCode, ApiError> {
    state.store.heartbeat_agent(request.agent_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Heartbeat and lease work in one round trip.
pub async fn poll(
    State(state): State<AppState>,
    Json(request): Json<PollRequest>,
) -> Result<Json<PollResponse>, ApiError> {
    let agent = state.store.get_agent(request.agent_id).await?;
    state.store.heartbeat_agent(request.agent_id).await?;

    let capacity = request.capacity.clamp(1, 64);
    let supports_releases = state.config.script_release_enabled && request.ready_releases.is_some();
    let ready = request
        .ready_releases
        .unwrap_or_default()
        .into_iter()
        .filter(|id| cs_core::release::is_hex(id, 40))
        .take(256)
        .collect::<Vec<_>>();
    let ready = if supports_releases {
        ready.as_slice()
    } else {
        &[]
    };
    let pending_release = if supports_releases {
        state
            .store
            .pending_release(agent.id, &agent.labels, ready)
            .await?
    } else {
        None
    };
    let tasks = state
        .store
        .lease_runs(
            agent.id,
            &agent.labels,
            capacity,
            state.config.agent_lease_secs,
            ready,
        )
        .await?;

    if !tasks.is_empty() {
        tracing::info!(
            agent = %agent.name,
            count = tasks.len(),
            "leased runs to agent"
        );
    }

    Ok(Json(PollResponse {
        tasks,
        pending_release,
    }))
}

/// Store the outcome of a leased run.
pub async fn submit_result(
    State(state): State<AppState>,
    Json(request): Json<TaskResultRequest>,
) -> Result<StatusCode, ApiError> {
    if !matches!(
        request.status,
        RunStatus::Succeeded | RunStatus::Failed | RunStatus::Timeout | RunStatus::Canceled
    ) {
        return Err(ApiError::bad_request(
            "result status must be one of succeeded, failed, timeout, canceled",
        ));
    }

    state.store.finish_run(&request).await?;
    tracing::info!(
        run = %request.run_id,
        agent = %request.agent_id,
        status = %request.status,
        exit_code = ?request.exit_code,
        duration_ms = ?request.duration_ms,
        "run finished"
    );

    Ok(StatusCode::NO_CONTENT)
}
