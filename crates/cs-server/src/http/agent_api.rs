use std::time::Duration;
use std::{collections::HashSet, sync::Arc};

use crate::run_log_streams::Ingest;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use cs_core::api::WorkspaceContact;
use cs_core::api::{
    AgentContactRequest, AgentContactResponse, AgentLogPushRequest, AgentLogPushResponse,
    AgentLogStream, AgentRegisterRequest, AgentRegisterResponse, AgentReleaseReport,
    AgentRunLogPushRequest, AgentRunLogPushResponse, HeartbeatRequest, HeartbeatResponse,
    PollRequest, PollResponse, ResultReceipt, RunLogStream, TaskResultRequest,
    WorkspaceContactResponse, AGENT_LOG_STREAM_INTERVAL_MS, AGENT_POLL_INTERVAL_HEADER,
    AGENT_PROTOCOL_VERSION, MAX_AGENT_ACTIVE_RUNS, MAX_AGENT_BATCH_RESULTS, MAX_AGENT_LOG_ENTRIES,
    MAX_AGENT_WORKSPACES, MAX_RUN_LOG_ENTRIES, RUN_LOG_STREAM_INTERVAL_MS,
};
use cs_core::model::RunStatus;
use tokio::time::Instant;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;
use crate::workspaces::{WorkspaceRegistry, Workspaces};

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
    state.store.record_agent_contact(request.agent_id).await?;
    state
        .store
        .record_workspace_agent_contact(
            request.agent_id,
            report.ready_releases.as_deref(),
            report.failed_releases.as_deref(),
            report.release_errors.as_ref(),
            // Legacy heartbeats that omit the arrays must not erase the last
            // known state; they simply do not carry a release report.
            report.ready_releases.as_ref().map(|_| true),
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
    // Reasons are displayed verbatim in the console, so bound what a node can
    // inject: a known commit, one line, at most 512 characters.
    let reasons = report.release_errors.map(|errors| {
        errors
            .into_iter()
            .filter(|(commit, _)| cs_core::release::is_hex(commit, 40))
            .map(|(commit, reason)| (commit, reason.chars().take(512).collect::<String>()))
            .take(256)
            .collect()
    });
    AgentReleaseReport {
        ready_releases: report.ready_releases.map(valid),
        failed_releases: report.failed_releases.map(valid),
        release_errors: reasons,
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
    // Capacity 0 is legitimate: a node flushing results without free slots
    // must be able to poll without leasing anything.
    let capacity = request.capacity.clamp(0, 64);
    let poll = poll_node(&state, request, capacity, None, false, false).await?;
    Ok(with_poll_interval(&state, Json(poll).into_response()))
}

async fn poll_node(
    state: &AppState,
    request: PollRequest,
    capacity: i64,
    reports: Option<bool>,
    reports_runs: bool,
    supports_execution_options: bool,
) -> Result<PollResponse, ApiError> {
    let agent = state.primary_store.get_agent(request.agent_id).await?;
    let can_take_tasks = capacity > 0 && agent.accepts_tasks;
    let legacy_reported = request.releases.ready_releases.is_some();
    let report = valid_report(request.releases);
    let supports_releases = report.ready_releases.is_some();
    // Batch contacts clearly state whether the node reports versions. Legacy
    // routes only carry the arrays when they do, and omitting them must keep
    // the last known state instead of flagging the node as unsupported.
    let reports = reports.or(legacy_reported.then_some(true));
    state.primary_store.record_agent_contact(agent.id).await?;
    let newly_failed = state
        .store
        .record_workspace_agent_contact(
            agent.id,
            report.ready_releases.as_deref(),
            report.failed_releases.as_deref(),
            report.release_errors.as_ref(),
            reports,
        )
        .await?;
    if !newly_failed.is_empty() {
        // The agent retries on its own, and nothing else on the server records a
        // failed download; without this line the cause lives only in the agent's
        // stdout, which is gone as soon as nobody watches that log at the time.
        tracing::warn!(
            agent = %agent.name,
            workspace = %state.workspace_name,
            commits = ?newly_failed,
            reasons = ?report.release_errors,
            "node failed to install a published script version; it retries automatically"
        );
        if report.release_errors.is_none() {
            tracing::warn!(
                agent = %agent.name,
                "the node did not say why: its agent build predates failure reasons, so upgrading \
                 it is the only way to see the cause of the next failure"
            );
        }
    }
    let ready = if supports_releases {
        report.ready_releases.as_deref().unwrap_or_default()
    } else {
        &[]
    };
    let (pending_release, current_release) = if supports_releases {
        // The pending release is the agent's pull hint and is reported even
        // when this poll cannot take tasks, so a paused node still learns
        // which version to fetch.
        (
            state
                .store
                .pending_release(agent.id, &agent.labels, ready)
                .await?,
            state.store.current_release_id().await?,
        )
    } else {
        (None, None)
    };
    // Runs are dispatched regardless of release readiness. The agent checks
    // its local release cache right before execution and fails the run with
    // a clear error when the version is missing, which keeps failures visible
    // (records, callbacks, retries) instead of withholding work silently.
    let tasks = if can_take_tasks {
        let runtimes = if supports_execution_options {
            state.primary_store.execution_runtimes().await?
        } else {
            Vec::new()
        };
        let mut tasks = state
            .store
            .lease_runs_with_access(
                agent.id,
                &agent.labels,
                crate::store::LeaseOptions {
                    accepts_tasks: agent.accepts_tasks,
                    capacity,
                    reports_runs,
                    supports_execution_options,
                },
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
    /// Includes workspaces created after startup.
    pub registry: WorkspaceRegistry,
}

impl BatchState {
    /// Rebuild the batch view from the live registry.
    ///
    /// The router is built once, so the captured `states`/`default_id` are the
    /// startup snapshot. Resolving per request keeps a workspace created right
    /// after an empty installation usable by agents without a restart.
    async fn live(&self) -> Result<Self, ApiError> {
        let default_id = self.registry.default_name().await.ok_or_else(|| {
            ApiError::conflict("还没有工作空间：请先在控制台创建空间，再启动或等待 Agent 上报")
        })?;
        Ok(Self {
            default_id,
            states: Arc::new(self.registry.snapshot().await),
            registry: self.registry.clone(),
        })
    }
}

struct ContactAgent {
    id: Uuid,
}

#[utoipa::path(
    get,
    path = "/api/v1/agent/workspaces",
    tag = "Agents",
    security(("AgentToken" = [])),
    responses((status = 200, description = "All configured workspace IDs", body = [String]))
)]
pub async fn workspace_ids(State(batch): State<BatchState>) -> Json<Vec<String>> {
    Json(batch.registry.keys().await)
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
    let batch = batch.live().await?;
    validate_contact(&batch, &request)?;
    ensure_supported_protocol(&batch, &request).await?;
    if !request.long_poll || request.capacity == 0 {
        return contact_once(&batch, request).await.map(Json);
    }

    const MAX_LONG_POLL_SECS: u64 = 25;
    let configured_interval = batch.states[&batch.default_id]
        .runtime_config
        .get()
        .agent_heartbeat
        .poll_interval_secs;
    let wait_secs = configured_interval.clamp(1, MAX_LONG_POLL_SECS);
    let deadline = Instant::now() + Duration::from_secs(wait_secs);
    let mut notified_by_queue = false;

    loop {
        // Register before checking the queue to avoid losing a wake-up between
        // the initial poll and entering the wait.
        let notified = batch.states[&batch.default_id].queue_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let response = contact_once(&batch, request.clone()).await?;
        if contact_has_updates(&response, &request) || notified_by_queue {
            return Ok(Json(response));
        }

        tokio::select! {
            _ = &mut notified => notified_by_queue = true,
            _ = tokio::time::sleep_until(deadline) => return Ok(Json(response)),
        }
    }
}

/// Receive lines from an agent's dedicated log stream.
///
/// The stream exists only while a console watches the node; lines are cached in
/// memory and never persisted. Replayed batches are de-duplicated by sequence.
#[utoipa::path(
    post,
    path = "/api/v1/agent/logs",
    tag = "Agents",
    security(("AgentToken" = [])),
    request_body = AgentLogPushRequest,
    responses((status = 200, description = "Lines stored", body = AgentLogPushResponse), (status = 400, description = "Invalid log batch"))
)]
pub async fn push_logs(
    State(batch): State<BatchState>,
    Json(request): Json<AgentLogPushRequest>,
) -> Result<Json<AgentLogPushResponse>, ApiError> {
    if request.entries.len() > MAX_AGENT_LOG_ENTRIES {
        return Err(ApiError::bad_request(
            "invalid agent log batch: too many lines",
        ));
    }
    let batch = batch.live().await?;
    let state = &batch.states[&batch.default_id];
    let agent = state.primary_store.get_agent(request.agent_id).await?;
    state
        .agent_logs
        .ingest(agent.id, request.session, &request.entries)
        .await;
    let (_, latest_seq) = state.agent_logs.cursor(agent.id).await;
    Ok(Json(AgentLogPushResponse { latest_seq }))
}

/// Accept a batch of live output for one running execution.
///
/// Buffers only exist while a console watches the run, so an unknown or already
/// finished run answers with `stop` and the agent closes the stream.
#[utoipa::path(
    post,
    path = "/api/v1/agent/run-logs",
    tag = "Agents",
    security(("AgentToken" = [])),
    request_body = AgentRunLogPushRequest,
    responses((status = 200, description = "Lines stored", body = AgentRunLogPushResponse), (status = 400, description = "Invalid log batch"))
)]
pub async fn push_run_logs(
    State(batch): State<BatchState>,
    Json(request): Json<AgentRunLogPushRequest>,
) -> Result<Json<AgentRunLogPushResponse>, ApiError> {
    if request.entries.len() > MAX_RUN_LOG_ENTRIES {
        return Err(ApiError::bad_request(
            "invalid run log batch: too many lines",
        ));
    }
    let batch = batch.live().await?;
    let state = &batch.states[&batch.default_id];
    let agent = state.primary_store.get_agent(request.agent_id).await?;
    let streams = &state.run_log_streams;
    let ingest = streams.ingest(
        agent.id,
        request.run_id,
        request.session,
        &request.entries,
        request.dropped,
    );
    let (latest_seq, stop) = match ingest {
        Ingest::Accepted { latest_seq } => (latest_seq, false),
        Ingest::Stop => (0, true),
    };
    // The run ended: drop the buffer right away, as agreed for live logs.
    if request.closed {
        streams.close(request.run_id);
        return Ok(Json(AgentRunLogPushResponse {
            latest_seq,
            stop: true,
        }));
    }
    Ok(Json(AgentRunLogPushResponse { latest_seq, stop }))
}

/// Refuse agents whose protocol the server can no longer serve.
///
/// Older builds silently dropped workspace replies after the response shape
/// changed, which stranded every leased run. Rejecting them keeps the failure
/// visible: the agent logs the error on each retry and the console flags the
/// node, instead of the node looking healthy while doing nothing.
async fn ensure_supported_protocol(
    batch: &BatchState,
    request: &AgentContactRequest,
) -> Result<(), ApiError> {
    if request.protocol_version >= AGENT_PROTOCOL_VERSION {
        return Ok(());
    }
    let store = &batch.states[&batch.default_id].primary_store;
    let registered = match request.agent_id {
        Some(id) => store.get_agent(id).await.ok(),
        None => {
            store
                .find_agent_by_name(request.registration.name.trim())
                .await?
        }
    };
    if let Some(agent) = registered {
        store
            .record_agent_protocol(agent.id, request.protocol_version)
            .await?;
        tracing::warn!(
            agent = %agent.name,
            hostname = %agent.hostname,
            protocol = request.protocol_version,
            required = AGENT_PROTOCOL_VERSION,
            "agent protocol is no longer supported; upgrade the agent"
        );
    }
    Err(ApiError::conflict(format!(
        "agent protocol {} is no longer supported: this server requires {} or newer, upgrade the agent",
        request.protocol_version, AGENT_PROTOCOL_VERSION
    )))
}

fn validate_contact(batch: &BatchState, request: &AgentContactRequest) -> Result<(), ApiError> {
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
    if request.logs.len() > MAX_AGENT_LOG_ENTRIES {
        return Err(ApiError::bad_request(
            "invalid agent log batch: too many lines",
        ));
    }
    let mut seen = HashSet::new();
    if request
        .workspaces
        .iter()
        .any(|entry| !seen.insert(entry.workspace_id.as_deref().unwrap_or(&batch.default_id)))
    {
        return Err(ApiError::bad_request("duplicate workspace in agent batch"));
    }
    Ok(())
}

fn contact_has_updates(response: &AgentContactResponse, request: &AgentContactRequest) -> bool {
    response
        .workspaces
        .iter()
        .zip(&request.workspaces)
        .any(|(workspace, entry)| {
            !workspace.poll.tasks.is_empty()
                || workspace.poll.pending_release.is_some()
                || workspace
                    .poll
                    .current_release
                    .as_ref()
                    .is_some_and(|current| {
                        entry
                            .releases
                            .ready_releases
                            .as_ref()
                            .is_none_or(|ready| !ready.contains(current))
                    })
                || !workspace.results.is_empty()
                || !workspace.cancelled_run_ids.is_empty()
                || workspace.error.is_some()
        })
}

async fn contact_once(
    batch: &BatchState,
    request: AgentContactRequest,
) -> Result<AgentContactResponse, ApiError> {
    let registered = if let Some(id) = request.agent_id {
        let registered = batch.states[&batch.default_id].store.get_agent(id).await?;
        // The hostname is descriptive: a recreated container reports a new one
        // but is still the same node as long as the name matches.
        if registered.name != request.registration.name.trim() {
            return Err(ApiError::conflict(
                "agent ID does not match its registered identity",
            ));
        }
        registered
    } else {
        let store = &batch.states[&batch.default_id].store;
        match store
            .find_agent_by_name(request.registration.name.trim())
            .await?
        {
            Some(agent) => agent,
            None => {
                let id = register_node(
                    &batch.states[&batch.default_id],
                    request.registration.clone(),
                )
                .await?;
                store.get_agent(id).await?
            }
        }
    };
    let agent_id = registered.id;
    batch.states[&batch.default_id]
        .primary_store
        .update_agent_registration(agent_id, &request.registration)
        .await?;
    // The request-level field is authoritative; the embedded registration is
    // only used for the node's descriptive metadata.
    if registered.protocol_version != request.protocol_version {
        batch.states[&batch.default_id]
            .primary_store
            .record_agent_protocol(agent_id, request.protocol_version)
            .await?;
    }
    // Node logs are global, so they are cached once per batch rather than per
    // workspace. Replayed long-poll iterations are de-duplicated by sequence.
    if !request.logs.is_empty() {
        batch.states[&batch.default_id]
            .agent_logs
            .ingest(agent_id, request.log_session, &request.logs)
            .await;
    }
    let agent = ContactAgent { id: agent_id };
    let base_capacity = request
        .registration
        .capacity
        .clamp(1, MAX_AGENT_ACTIVE_RUNS as i64) as usize;
    let (available, effective_capacity) = if let Some(occupied) = request.occupied_slots {
        let capacity = batch.states[&batch.default_id]
            .primary_store
            .agent_capacity_override(request.registration.name.trim())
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
            poll: PollResponse {
                tasks: Vec::new(),
                pending_release: None,
                current_release: None,
            },
            results: Vec::new(),
            cancelled_run_ids: Vec::new(),
            error: None,
        };
        if let Some(state) = batch.registry.get(&reply.workspace_id).await {
            // Batch agents are protocol v2 by this point. An absent
            // `readyReleases` means the node deliberately disabled release
            // sync, not that an older client omitted an unknown field.
            let reports = Some(entry.releases.ready_releases.is_some());
            if let Err(err) = contact_workspace(
                &state,
                &agent,
                entry,
                &mut reply,
                capacity,
                reports,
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
    // Logs ride a dedicated stream that only exists while somebody is looking
    // at the node's log panel; the directive below opens and closes it.
    let log_stream = if batch.states[&batch.default_id]
        .log_watches
        .is_active(agent_id)
    {
        let (session, after_seq) = batch.states[&batch.default_id]
            .agent_logs
            .cursor(agent_id)
            .await;
        Some(AgentLogStream {
            interval_ms: AGENT_LOG_STREAM_INTERVAL_MS,
            session,
            after_seq,
        })
    } else {
        None
    };
    // Live run output is only pushed for runs whose panel is open somewhere.
    let run_log_streams = batch.states[&batch.default_id]
        .run_log_streams
        .watched_by(agent_id)
        .into_iter()
        .map(|(run_id, session, after_seq)| RunLogStream {
            run_id,
            session,
            after_seq,
            interval_ms: RUN_LOG_STREAM_INTERVAL_MS,
        })
        .collect();
    Ok(AgentContactResponse {
        agent_id,
        poll_interval_secs: settings.agent_heartbeat.poll_interval_secs,
        log_capture: settings.log_capture,
        release_retention_count: settings.retention.agent_release_retention_count,
        effective_capacity,
        log_stream,
        run_log_streams,
        workspaces: replies,
    })
}

async fn contact_workspace(
    state: &AppState,
    agent: &ContactAgent,
    entry: WorkspaceContact,
    reply: &mut WorkspaceContactResponse,
    capacity: usize,
    reports: Option<bool>,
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
    if let Some(run_ids) = &entry.active_run_ids {
        reply.cancelled_run_ids = state.store.cancelled_run_ids(agent.id, run_ids).await?;
        state.store.renew_runs(agent.id, run_ids).await?;
    }
    for result in entry.results {
        let receipt = if result.agent_id == agent.id {
            state
                .store
                .finish_run_once(&result)
                .await
                .map_err(ApiError::from)
        } else {
            Err(ApiError::conflict("result belongs to a different node"))
        };
        if receipt.is_ok() {
            // The run is archived now; live lines are not kept.
            state.run_log_streams.close(result.run_id);
        }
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
    // Nodes that do not report script release state receive tasks like anyone
    // else; the agent fails released-script runs on its own when it cannot
    // resolve the version, so the outcome stays visible instead of withheld.
    let lease_capacity = capacity;
    reply.poll = poll_node(
        state,
        PollRequest {
            agent_id: agent.id,
            capacity: lease_capacity as i64,
            releases: entry.releases,
        },
        lease_capacity as i64,
        reports,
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
    state.run_log_streams.close(request.run_id);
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

/// State for the legacy single-workspace agent endpoints.
///
/// The router is built once, so binding those routes to the startup default
/// workspace would mean "create the first workspace, then restart the server
/// before an agent can register". Resolving the default workspace per request
/// keeps an empty installation usable as soon as the space exists.
#[derive(Clone)]
pub struct LegacyState {
    pub registry: WorkspaceRegistry,
}

impl LegacyState {
    async fn state(&self) -> Result<AppState, ApiError> {
        self.registry
            .default_state()
            .await
            .ok_or_else(|| ApiError::conflict("还没有工作空间：请先在控制台创建空间，再启动 Agent"))
    }
}

pub async fn legacy_register(
    State(legacy): State<LegacyState>,
    Json(request): Json<AgentRegisterRequest>,
) -> Result<(StatusCode, Json<AgentRegisterResponse>), ApiError> {
    register(State(legacy.state().await?), Json(request)).await
}

pub async fn legacy_heartbeat(
    State(legacy): State<LegacyState>,
    Json(request): Json<HeartbeatRequest>,
) -> Result<Response, ApiError> {
    heartbeat(State(legacy.state().await?), Json(request)).await
}

pub async fn legacy_poll(
    State(legacy): State<LegacyState>,
    Json(request): Json<PollRequest>,
) -> Result<Response, ApiError> {
    poll(State(legacy.state().await?), Json(request)).await
}

pub async fn legacy_submit_result(
    State(legacy): State<LegacyState>,
    Json(request): Json<TaskResultRequest>,
) -> Result<StatusCode, ApiError> {
    submit_result(State(legacy.state().await?), Json(request)).await
}
