use std::{collections::HashSet, sync::Arc};

use axum::extract::State;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use cs_core::api::{
    AgentContactRequest, AgentContactResponse, AgentRegisterRequest, AgentRegisterResponse,
    AgentReleaseReport, HeartbeatRequest, HeartbeatResponse, PollRequest, PollResponse,
    ResultReceipt, TaskResultRequest, WorkspaceContactResponse, AGENT_POLL_INTERVAL_HEADER,
    MAX_AGENT_ACTIVE_RUNS, MAX_AGENT_BATCH_RESULTS, MAX_AGENT_WORKSPACES,
};
use cs_core::model::RunStatus;
use cs_core::{api::WorkspaceContact, CsError};
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;
use crate::workspaces::Workspaces;

/// Register (or re-register) an executor node.
#[utoipa::path(
    post,
    path = "/api/v1/agent/register",
    tag = "Agents",
    security(("AgentToken" = [])),
    request_body = AgentRegisterRequest,
    responses((status = 200, description = "Registered agent", body = AgentRegisterResponse), (status = 401, description = "Invalid agent token"))
)]
pub async fn register(
    State(state): State<AppState>,
    Json(request): Json<AgentRegisterRequest>,
) -> Result<(StatusCode, Json<AgentRegisterResponse>), ApiError> {
    let agent_id = register_node(&state, request).await?;
    Ok((StatusCode::OK, Json(AgentRegisterResponse { agent_id })))
}

async fn register_node(
    state: &AppState,
    mut request: AgentRegisterRequest,
) -> Result<Uuid, ApiError> {
    if request.name.trim().is_empty() {
        return Err(ApiError::bad_request("agent name must not be empty"));
    }
    if request.hostname.trim().is_empty() {
        return Err(ApiError::bad_request("agent hostname must not be empty"));
    }
    request.name = request.name.trim().to_owned();
    request.hostname = request.hostname.trim().to_owned();
    request.capacity = request.capacity.clamp(1, MAX_AGENT_ACTIVE_RUNS as i64);

    let agent_id = state.store.register_agent(&request).await?;
    tracing::info!(agent = %request.name, hostname = %request.hostname, %agent_id, "agent registered");

    Ok(agent_id)
}

/// Explicit heartbeat for long-running agents.
#[utoipa::path(
    post,
    path = "/api/v1/agent/heartbeat",
    tag = "Agents",
    security(("AgentToken" = [])),
    request_body = HeartbeatRequest,
    responses((status = 204, description = "Heartbeat accepted; poll interval is returned in a response header"), (status = 200, description = "Heartbeat accepted with a pending release", body = HeartbeatResponse))
)]
pub async fn heartbeat(
    State(state): State<AppState>,
    Json(request): Json<HeartbeatRequest>,
) -> Result<Response, ApiError> {
    let report = valid_report(request.releases);
    state
        .store
        .record_agent_contact(
            request.agent_id,
            false,
            report.ready_releases.as_deref(),
            report.failed_releases.as_deref(),
        )
        .await?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    if let Some(ready) = report.ready_releases {
        if let Some(pending_release) = state
            .store
            .current_release_id()
            .await?
            .filter(|id| !ready.contains(id))
        {
            response = Json(HeartbeatResponse { pending_release }).into_response();
        }
    }
    Ok(with_poll_interval(&state, response))
}

fn with_poll_interval(state: &AppState, mut response: Response) -> Response {
    response.headers_mut().insert(
        AGENT_POLL_INTERVAL_HEADER,
        HeaderValue::from(
            state
                .runtime_config
                .get()
                .agent_heartbeat
                .poll_interval_secs,
        ),
    );
    response
}

fn valid_report(report: AgentReleaseReport) -> AgentReleaseReport {
    let valid = |ids: Vec<String>| {
        ids.into_iter()
            .filter(|id| cs_core::release::is_hex(id, 40))
            .take(256)
            .collect()
    };
    AgentReleaseReport {
        ready_releases: report.ready_releases.map(valid),
        failed_releases: report.failed_releases.map(valid),
    }
}

/// Heartbeat and lease work in one round trip.
#[utoipa::path(
    post,
    path = "/api/v1/agent/poll",
    tag = "Agents",
    security(("AgentToken" = [])),
    request_body = PollRequest,
    responses((status = 200, description = "Leased tasks and release state", body = PollResponse), (status = 401, description = "Invalid agent token"))
)]
pub async fn poll(
    State(state): State<AppState>,
    Json(request): Json<PollRequest>,
) -> Result<Response, ApiError> {
    let capacity = request.capacity.clamp(1, 64);
    let poll = poll_node(&state, request, capacity, false, false).await?;
    Ok(with_poll_interval(&state, Json(poll).into_response()))
}

async fn poll_node(
    state: &AppState,
    request: PollRequest,
    capacity: i64,
    reports_runs: bool,
    supports_execution_options: bool,
) -> Result<PollResponse, ApiError> {
    let agent = state.store.get_agent(request.agent_id).await?;
    let can_take_tasks = capacity > 0 && agent.accepts_tasks;
    let report = valid_report(request.releases);
    let supports_releases = report.ready_releases.is_some();
    state
        .store
        .record_agent_contact(
            agent.id,
            capacity > 0,
            report.ready_releases.as_deref(),
            report.failed_releases.as_deref(),
        )
        .await?;
    let ready = if supports_releases {
        report.ready_releases.as_deref().unwrap_or_default()
    } else {
        &[]
    };
    let (pending_release, current_release) = if supports_releases {
        (
            if can_take_tasks {
                state
                    .store
                    .pending_release(agent.id, &agent.labels, ready)
                    .await?
            } else {
                None
            },
            state.store.current_release_id().await?,
        )
    } else {
        (None, None)
    };
    let tasks = if can_take_tasks {
        let runtimes = if supports_execution_options {
            state.primary_store.execution_runtimes().await?
        } else {
            Vec::new()
        };
        let mut tasks = state
            .store
            .lease_runs(
                agent.id,
                &agent.labels,
                capacity,
                reports_runs,
                ready,
                supports_execution_options,
            )
            .await?;
        for task in &mut tasks {
            if let Some(id) = task
                .execution
                .as_ref()
                .and_then(|execution| execution.runtime_id.as_ref())
            {
                task.runtime = runtimes.iter().find(|runtime| runtime.id == *id).cloned();
            }
        }
        tasks
    } else {
        Vec::new()
    };

    if !tasks.is_empty() {
        tracing::info!(
            agent = %agent.name,
            count = tasks.len(),
            "leased runs to agent"
        );
    }

    Ok(PollResponse {
        tasks,
        pending_release,
        current_release,
    })
}

#[derive(Clone)]
pub struct BatchState {
    pub default_id: String,
    pub states: Arc<Workspaces>,
}

#[utoipa::path(
    post,
    path = "/api/v1/agent/contact",
    tag = "Agents",
    security(("AgentToken" = [])),
    request_body = AgentContactRequest,
    responses((status = 200, description = "Workspace-specific poll results and receipts", body = AgentContactResponse), (status = 400, description = "Invalid batch request"))
)]
pub async fn contact(
    State(batch): State<BatchState>,
    Json(request): Json<AgentContactRequest>,
) -> Result<Json<AgentContactResponse>, ApiError> {
    if !(1..=MAX_AGENT_WORKSPACES).contains(&request.workspaces.len())
        || request
            .workspaces
            .iter()
            .map(|entry| entry.results.len())
            .sum::<usize>()
            > MAX_AGENT_BATCH_RESULTS
    {
        return Err(ApiError::bad_request("invalid agent batch size"));
    }
    let mut seen = HashSet::new();
    if request
        .workspaces
        .iter()
        .any(|entry| !seen.insert(entry.workspace_id.as_deref().unwrap_or(&batch.default_id)))
    {
        return Err(ApiError::bad_request("duplicate workspace in agent batch"));
    }

    let base_capacity = request
        .registration
        .capacity
        .clamp(1, MAX_AGENT_ACTIVE_RUNS as i64) as usize;
    let (available, effective_capacity) = if let Some(occupied) = request.occupied_slots {
        let capacity = batch.states[&batch.default_id]
            .primary_store
            .agent_capacity_override(
                request.registration.name.trim(),
                request.registration.hostname.trim(),
            )
            .await?
            .map_or(base_capacity, |capacity| capacity as usize);
        (capacity.saturating_sub(occupied), Some(capacity))
    } else {
        (base_capacity, None)
    };
    let mut capacity = request.capacity.min(64).min(available);
    let mut replies = Vec::with_capacity(request.workspaces.len());
    for entry in request.workspaces {
        let workspace_id = entry
            .workspace_id
            .clone()
            .unwrap_or_else(|| batch.default_id.clone());
        let mut reply = WorkspaceContactResponse {
            workspace_id,
            agent_id: None,
            poll: PollResponse {
                tasks: Vec::new(),
                pending_release: None,
                current_release: None,
            },
            results: Vec::new(),
            cancelled_run_ids: Vec::new(),
            error: None,
        };
        if let Some(state) = batch.states.get(&reply.workspace_id) {
            if let Err(err) = contact_workspace(
                state,
                &request.registration,
                entry,
                &mut reply,
                capacity,
                request.supports_execution_options,
            )
            .await
            {
                reply.error = Some(err.message().to_owned());
            }
        } else {
            reply.error = Some("workspace not found".into());
            reply.results = entry
                .results
                .into_iter()
                .map(|result| ResultReceipt {
                    run_id: result.run_id,
                    final_receipt: true,
                    error: reply.error.clone(),
                })
                .collect();
        }
        capacity -= reply.poll.tasks.len();
        replies.push(reply);
    }
    let settings = batch.states[&batch.default_id].runtime_config.get();
    Ok(Json(AgentContactResponse {
        poll_interval_secs: settings.agent_heartbeat.poll_interval_secs,
        log_capture: settings.log_capture,
        release_retention_count: settings.retention.agent_release_retention_count,
        effective_capacity,
        workspaces: replies,
    }))
}

async fn contact_workspace(
    state: &AppState,
    registration: &AgentRegisterRequest,
    entry: WorkspaceContact,
    reply: &mut WorkspaceContactResponse,
    capacity: usize,
    supports_execution_options: bool,
) -> Result<(), ApiError> {
    if entry
        .active_run_ids
        .as_ref()
        .is_some_and(|ids| ids.len() > cs_core::api::MAX_AGENT_ACTIVE_RUNS)
    {
        return Err(ApiError::bad_request(
            "too many active runs in agent report",
        ));
    }
    let agent_id = if let Some(id) = entry.agent_id {
        match state.store.get_agent(id).await {
            Ok(agent)
                if agent.name == registration.name.trim()
                    && agent.hostname == registration.hostname.trim() =>
            {
                id
            }
            Ok(_) => {
                return Err(ApiError::bad_request(
                    "agent identity does not match workspace registration",
                ))
            }
            Err(CsError::NotFound(_)) => register_node(state, registration.clone()).await?,
            Err(err) => return Err(err.into()),
        }
    } else {
        register_node(state, registration.clone()).await?
    };
    reply.agent_id = Some(agent_id);
    if let Some(run_ids) = &entry.active_run_ids {
        reply.cancelled_run_ids = state.store.cancelled_run_ids(agent_id, run_ids).await?;
        state.store.renew_runs(agent_id, run_ids).await?;
    }
    for result in entry.results {
        let receipt = if result.agent_id == agent_id {
            state
                .store
                .finish_run_once(&result)
                .await
                .map_err(ApiError::from)
        } else {
            Err(ApiError::conflict("result belongs to a different node"))
        };
        reply.results.push(match receipt {
            Ok(()) => ResultReceipt {
                run_id: result.run_id,
                final_receipt: true,
                error: None,
            },
            Err(err) => ResultReceipt {
                run_id: result.run_id,
                final_receipt: !err.status().is_server_error(),
                error: Some(err.message().to_owned()),
            },
        });
    }
    reply.poll = poll_node(
        state,
        PollRequest {
            agent_id,
            capacity: capacity as i64,
            releases: entry.releases,
        },
        capacity as i64,
        entry.active_run_ids.is_some(),
        supports_execution_options,
    )
    .await?;
    Ok(())
}

/// Store the outcome of a leased run.
#[utoipa::path(
    post,
    path = "/api/v1/agent/runs/result",
    tag = "Agents",
    security(("AgentToken" = [])),
    request_body = TaskResultRequest,
    responses((status = 204, description = "Run result accepted"), (status = 400, description = "Invalid result status"))
)]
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
