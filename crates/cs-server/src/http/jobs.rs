use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::Utc;
use cs_core::api::{
    CloneJobRequest, CreateJobRequest, JobSchedulePreview, JobView, TriggerJobResponse,
    UpdateJobRequest,
};
use cs_core::model::{
    Job, JobExecution, JobExecutionMode, JobRetryPolicy, ScheduleKind, TriggerKind,
    MAX_RETRY_ATTEMPTS, MAX_RETRY_DELAY_SECS,
};
use cs_core::{schedule, CsError, CsResult};
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;
use crate::store::RunFilter;

use super::{resolve_pagination, PaginationQuery};

#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct JobsQuery {
    pub enabled: Option<bool>,
    pub agent_id: Option<Uuid>,
    /// Filter by group name; an empty value selects ungrouped jobs.
    pub group: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct RemoveJobQuery {
    /// Delete the job's runs and log files too instead of keeping history.
    #[serde(default)]
    pub purge: bool,
}

#[utoipa::path(
    get,
    path = "/api/v1/jobs",
    tag = "Jobs",
    params(JobsQuery),
    responses((status = 200, description = "Jobs visible in the current workspace", body = [JobView]))
)]
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<JobsQuery>,
) -> Result<Json<Vec<JobView>>, ApiError> {
    let agent = match query.agent_id {
        Some(id) => Some(state.primary_store.get_agent(id).await?),
        None => None,
    };
    let jobs = state.store.list_jobs(query.enabled, agent.as_ref()).await?;
    let group_names = state.store.job_group_names().await?;
    let mut views = jobs
        .into_iter()
        .map(|job| {
            let group_name = job.group_id.and_then(|id| group_names.get(&id).cloned());
            to_view(job, group_name)
        })
        .collect::<Vec<_>>();
    if let Some(group) = query.group {
        if group.trim().is_empty() {
            views.retain(|view| view.job.group_id.is_none());
        } else {
            let group = group.trim();
            views.retain(|view| {
                view.group_name
                    .as_deref()
                    .is_some_and(|name| name.eq_ignore_ascii_case(group))
            });
        }
    }
    Ok(Json(views))
}

#[utoipa::path(
    post,
    path = "/api/v1/jobs",
    tag = "Jobs",
    request_body = CreateJobRequest,
    responses((status = 201, description = "Job created", body = JobView), (status = 400, description = "Invalid job configuration"), (status = 409, description = "Job name already in use"))
)]
pub async fn create(
    State(state): State<AppState>,
    Json(request): Json<CreateJobRequest>,
) -> Result<(StatusCode, Json<JobView>), ApiError> {
    let now = Utc::now();
    if let Some(notification) = &request.notification {
        super::webhook_settings::validate_job_notification(&state, notification).await?;
    }
    validate_retry_policy(request.retry_policy)?;
    let group_id = resolve_group(&state, request.group_id, request.group_name).await?;
    let job = Job {
        id: Uuid::new_v4(),
        name: request.name.trim().to_owned(),
        description: request.description.trim().to_owned(),
        command: request.command,
        group_id,
        execution: normalized_execution(&state, request.execution).await?,
        notification: request.notification,
        script_path: request.script_path,
        working_dir: normalize_optional(request.working_dir),
        agent_ids: request
            .agent_ids
            .unwrap_or_else(|| request.agent_id.into_iter().collect()),
        execution_mode: request.execution_mode.unwrap_or_default(),
        schedule_kind: request.schedule_kind,
        schedule_expr: request.schedule_expr.trim().to_owned(),
        enabled: request.enabled.unwrap_or(true),
        disable_reason: None,
        resident: request.resident,
        resident_stopped: false,
        retry_policy: normalize_retry_policy(request.retry_policy),
        max_concurrency: request.max_concurrency.unwrap_or(1),
        timeout_secs: request.timeout_secs.unwrap_or(300),
        labels: request.labels,
        created_at: now,
        updated_at: now,
    };

    validate_job(&job)?;
    ensure_name_available(&state, &job.name, None).await?;
    state.store.insert_job(&job).await?;
    tracing::info!(job = %job.name, id = %job.id, "job created");

    let group_name = state.store.job_group_name(job.group_id).await?;
    Ok((StatusCode::CREATED, Json(to_view(job, group_name))))
}

#[utoipa::path(
    get,
    path = "/api/v1/jobs/{id}",
    tag = "Jobs",
    params(("id" = String, Path, description = "Job UUID")),
    responses((status = 200, description = "Job", body = JobView), (status = 404, description = "Job not found"))
)]
pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<JobView>, ApiError> {
    let job = state.store.get_job(parse_id(&id)?).await?;
    let group_name = state.store.job_group_name(job.group_id).await?;
    Ok(Json(to_view(job, group_name)))
}

#[utoipa::path(
    patch,
    path = "/api/v1/jobs/{id}",
    tag = "Jobs",
    params(("id" = String, Path, description = "Job UUID")),
    request_body = UpdateJobRequest,
    responses((status = 200, description = "Updated job", body = JobView), (status = 400, description = "Invalid job configuration"), (status = 409, description = "Job name already in use"))
)]
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateJobRequest>,
) -> Result<Json<JobView>, ApiError> {
    let mut job = state.store.get_job(parse_id(&id)?).await?;

    if let Some(name) = request.name {
        job.name = name.trim().to_owned();
    }
    if let Some(description) = request.description {
        job.description = description.trim().to_owned();
    }
    if let Some(command) = request.command {
        job.command = command;
    }
    if let Some(execution) = request.execution {
        job.execution = normalized_execution(&state, execution).await?;
    }
    if let Some(notification) = request.notification {
        if let Some(notification) = &notification {
            if job.notification.as_ref() != Some(notification) {
                super::webhook_settings::validate_job_notification(&state, notification).await?;
            }
        }
        job.notification = notification;
    }
    if let Some(group_id) = request.group_id {
        if let Some(id) = group_id {
            state.store.get_job_group(id).await?;
        }
        job.group_id = group_id;
    } else if let Some(name) = request.group_name {
        job.group_id = if name.trim().is_empty() {
            None
        } else {
            let name = super::job_groups::normalize_group_name(&name)?;
            Some(state.store.find_or_create_job_group(&name).await?.id)
        };
    }
    if let Some(path) = request.script_path {
        job.script_path = path;
    }
    if let Some(working_dir) = request.working_dir {
        job.working_dir = normalize_optional(Some(working_dir));
    }
    if let Some(agent_ids) = request
        .agent_ids
        .or_else(|| request.agent_id.map(|id| id.into_iter().collect()))
    {
        job.agent_ids = agent_ids;
    }
    if let Some(mode) = request.execution_mode {
        job.execution_mode = mode;
    }
    if let Some(schedule_kind) = request.schedule_kind {
        job.schedule_kind = schedule_kind;
    }
    if let Some(schedule_expr) = request.schedule_expr {
        job.schedule_expr = schedule_expr.trim().to_owned();
    }
    if let Some(enabled) = request.enabled {
        job.enabled = enabled;
        if enabled {
            job.resident_stopped = false;
        }
    }
    if let Some(resident) = request.resident {
        job.resident = resident;
        if resident {
            job.resident_stopped = false;
        }
    }
    if let Some(retry_policy) = request.retry_policy {
        validate_retry_policy(retry_policy)?;
        job.retry_policy = normalize_retry_policy(retry_policy);
    }
    if let Some(max_concurrency) = request.max_concurrency {
        job.max_concurrency = max_concurrency;
    }
    if let Some(timeout_secs) = request.timeout_secs {
        job.timeout_secs = timeout_secs;
    }
    if let Some(labels) = request.labels {
        job.labels = labels;
    }

    validate_job(&job)?;
    ensure_name_available(&state, &job.name, Some(job.id)).await?;
    job.updated_at = Utc::now();
    state.store.save_job(&job).await?;
    // The store drops the marker whenever the task ends up enabled; mirror that
    // so the response matches what was persisted.
    if job.enabled {
        job.disable_reason = None;
    }
    tracing::info!(job = %job.name, id = %job.id, "job updated");

    let group_name = state.store.job_group_name(job.group_id).await?;
    Ok(Json(to_view(job, group_name)))
}

#[utoipa::path(
    delete,
    path = "/api/v1/jobs/{id}",
    tag = "Jobs",
    params(
        ("id" = String, Path, description = "Job UUID"),
        ("purge" = Option<bool>, Query, description = "Also delete the execution history and log files"),
    ),
    responses(
        (status = 204, description = "Job deleted"),
        (status = 404, description = "Job not found"),
    )
)]
pub async fn remove(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(options): Query<RemoveJobQuery>,
) -> Result<StatusCode, ApiError> {
    let id = parse_id(&id)?;
    if options.purge {
        let runs = state.store.count_job_runs(id).await?;
        state.store.purge_job(id).await?;
        tracing::info!(%id, runs, "job purged");
    } else {
        state.store.delete_job(id).await?;
        tracing::info!(%id, "job deleted");
    }
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/jobs/{id}/trigger",
    tag = "Jobs",
    params(("id" = String, Path, description = "Job UUID")),
    responses((status = 200, description = "Queued run IDs", body = TriggerJobResponse), (status = 409, description = "Concurrency limit reached"))
)]
pub async fn trigger(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<TriggerJobResponse>, ApiError> {
    let mut job = state.store.get_job(parse_id(&id)?).await?;
    if state.store.is_workflow_job(job.id).await? {
        return Err(CsError::conflict("此任务属于工作流，请从工作流管理中触发整个流程").into());
    }
    if job.resident && job.resident_stopped {
        job.resident_stopped = false;
        job.updated_at = Utc::now();
        state.store.save_job(&job).await?;
    }
    if configured_runtime_id(job.execution.as_ref()).is_none() {
        return Err(CsError::conflict("任务未配置执行运行时，请编辑任务并选择运行时").into());
    }
    let agents = state
        .store
        .list_agents()
        .await?
        .into_iter()
        .map(|overview| overview.agent)
        .collect::<Vec<_>>();
    let run_ids = state
        .store
        .create_runs(job.id, TriggerKind::Manual, &agents)
        .await?;
    let run_id = run_ids.first().copied().ok_or_else(|| {
        ApiError::conflict(format!(
            "任务「{}」已达到并发批次上限（{}）",
            job.name, job.max_concurrency
        ))
    })?;
    state.queue_notify.notify_waiters();

    tracing::info!(job = %job.name, runs = run_ids.len(), "manual runs queued");
    Ok(Json(TriggerJobResponse { run_id, run_ids }))
}

#[utoipa::path(
    post,
    path = "/api/v1/jobs/{id}/clone",
    tag = "Jobs",
    params(("id" = String, Path, description = "Job UUID")),
    request_body = CloneJobRequest,
    responses(
        (status = 201, description = "Cloned job (disabled by default)", body = JobView),
        (status = 404, description = "Job not found"),
        (status = 409, description = "The job belongs to a workflow, or the requested name is already in use"),
    )
)]
pub async fn clone_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Option<Json<CloneJobRequest>>,
) -> Result<(StatusCode, Json<JobView>), ApiError> {
    let job = state.store.get_job(parse_id(&id)?).await?;
    if state.store.is_workflow_job(job.id).await? {
        return Err(CsError::conflict("此任务属于工作流，请在工作流管理中复制整个流程").into());
    }
    let request = request.map(|Json(request)| request).unwrap_or_default();
    let name = match request.name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => {
            ensure_name_available(&state, name, None).await?;
            name.to_owned()
        }
        // Names are unique, so keep suffixing until the default clone name is free.
        _ => {
            let base = format!("{} 副本", job.name);
            let mut name = base.clone();
            let mut counter = 1;
            while state.store.job_name_taken(&name, None).await? {
                counter += 1;
                name = format!("{base} {counter}");
            }
            name
        }
    };
    let now = Utc::now();
    let new_job = Job {
        id: Uuid::new_v4(),
        name,
        description: job.description.clone(),
        command: job.command.clone(),
        group_id: job.group_id,
        execution: job.execution.clone(),
        notification: job.notification.clone(),
        script_path: job.script_path.clone(),
        working_dir: job.working_dir.clone(),
        agent_ids: job.agent_ids.clone(),
        execution_mode: job.execution_mode,
        schedule_kind: job.schedule_kind,
        schedule_expr: job.schedule_expr.clone(),
        // Clones start disabled so a cron job does not fire before review.
        enabled: false,
        disable_reason: None,
        resident: job.resident,
        resident_stopped: false,
        retry_policy: job.retry_policy,
        max_concurrency: job.max_concurrency,
        timeout_secs: job.timeout_secs,
        labels: job.labels.clone(),
        created_at: now,
        updated_at: now,
    };

    if let Some(notification) = &new_job.notification {
        super::webhook_settings::validate_job_notification(&state, notification).await?;
    }
    validate_job(&new_job)?;
    state.store.insert_job(&new_job).await?;
    tracing::info!(source = %job.name, job = %new_job.name, id = %new_job.id, "job cloned");

    let group_name = state.store.job_group_name(new_job.group_id).await?;
    Ok((StatusCode::CREATED, Json(to_view(new_job, group_name))))
}

#[utoipa::path(
    get,
    path = "/api/v1/jobs/{id}/schedule-preview",
    tag = "Jobs",
    params(("id" = String, Path, description = "Job UUID")),
    responses((status = 200, description = "Upcoming schedule", body = JobSchedulePreview))
)]
pub async fn schedule_preview(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<JobSchedulePreview>, ApiError> {
    const COUNT: usize = 10;
    let job = state.store.get_job(parse_id(&id)?).await?;
    let now = Utc::now();
    let run_times = if !job.enabled {
        Vec::new()
    } else {
        let first_interval_due = if job.schedule_kind == ScheduleKind::Interval {
            state
                .planned_runs
                .read()
                .await
                .get(&job.id)
                .filter(|plan| plan.job_updated_at == job.updated_at && plan.due_at > now)
                .map(|plan| plan.due_at)
        } else {
            None
        };
        let (after, count) = first_interval_due.map_or((now, COUNT), |due| (due, COUNT - 1));
        let rest = schedule::upcoming(job.schedule_kind, &job.schedule_expr, after, count)?;
        first_interval_due.into_iter().chain(rest).collect()
    };
    Ok(Json(JobSchedulePreview {
        enabled: job.enabled,
        run_times,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/jobs/{id}/runs",
    tag = "Jobs",
    params(("id" = String, Path, description = "Job UUID"), PaginationQuery),
    responses((status = 200, description = "Paginated job runs", body = cs_core::api::Page<cs_core::model::JobRun>))
)]
pub async fn runs(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(pagination): Query<PaginationQuery>,
) -> Result<Json<cs_core::api::Page<cs_core::model::JobRun>>, ApiError> {
    let job_id = parse_id(&id)?;
    // Ensure the job exists so a typo yields 404 rather than an empty page.
    state.store.get_job(job_id).await?;

    let (limit, offset) = resolve_pagination(&pagination);
    let page = state
        .store
        .list_runs(&RunFilter {
            agent_id: None,
            job_id: Some(job_id),
            status: None,
            queued_after: None,
            resident: None,
            limit,
            offset,
        })
        .await?;
    Ok(Json(page))
}

// ── Helpers ─────────────────────────────────────────────────────────────────

fn to_view(job: Job, group_name: Option<String>) -> JobView {
    let next_run_at = if job.enabled {
        schedule::next_after(job.schedule_kind, &job.schedule_expr, Utc::now())
            .ok()
            .flatten()
    } else {
        None
    };
    JobView {
        job,
        group_name,
        next_run_at,
    }
}

/// Resolve the group a new job should join. `groupId` wins when both are set;
/// a non-empty `groupName` creates the group on demand.
async fn resolve_group(
    state: &AppState,
    group_id: Option<Uuid>,
    group_name: Option<String>,
) -> CsResult<Option<Uuid>> {
    if let Some(id) = group_id {
        state.store.get_job_group(id).await?;
        return Ok(Some(id));
    }
    let Some(raw) = group_name else {
        return Ok(None);
    };
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let name = super::job_groups::normalize_group_name(&raw)?;
    Ok(Some(state.store.find_or_create_job_group(&name).await?.id))
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// 任务名称按存活任务唯一（忽略大小写）；`exclude` 传入当前任务 id 以允许保留原名。
async fn ensure_name_available(
    state: &AppState,
    name: &str,
    exclude: Option<Uuid>,
) -> Result<(), ApiError> {
    if state.store.job_name_taken(name, exclude).await? {
        return Err(CsError::conflict(format!("任务名称「{name}」已被其他任务使用")).into());
    }
    Ok(())
}

/// The runtime a job was saved with, if any. Every runnable job and workflow
/// step needs one; rows saved before runtimes became mandatory have none and
/// must be edited before they can run again.
pub(crate) fn configured_runtime_id(execution: Option<&JobExecution>) -> Option<&str> {
    execution
        .and_then(|options| options.runtime_id.as_deref())
        .filter(|id| !id.trim().is_empty())
}

pub(crate) fn validate_job(job: &Job) -> CsResult<()> {
    if job.name.trim().is_empty() {
        return Err(CsError::validation("job name must not be empty"));
    }
    if let Some(path) = &job.script_path {
        if !cs_core::release::valid_path(path) || job.working_dir.is_some() {
            return Err(CsError::validation(
                "发布脚本需要有效的相对路径，工作目录固定为版本根目录",
            ));
        }
    } else if job.command.trim().is_empty() {
        return Err(CsError::validation("job command must not be empty"));
    }
    // A run is always started by a runtime; there is no implicit shell or
    // direct-execution fallback left. Disabled rows are exempt so a job saved
    // by an older version can still be turned off (and deleted) before its
    // runtime is filled in.
    if job.enabled && configured_runtime_id(job.execution.as_ref()).is_none() {
        return Err(CsError::validation(
            "任务需要选择执行运行时（运行时决定用哪个程序加载脚本或命令）",
        ));
    }
    if job.max_concurrency < 1 {
        return Err(CsError::validation("maxConcurrency must be at least 1"));
    }
    if job.execution_mode == JobExecutionMode::All
        && job.agent_ids.is_empty()
        && job.labels.is_empty()
    {
        return Err(CsError::validation("全部执行时至少选择一个节点或标签"));
    }
    if job.resident && job.execution_mode == JobExecutionMode::All {
        return Err(CsError::validation("常驻任务只能选择一个执行节点"));
    }
    if job.timeout_secs < 1 {
        return Err(CsError::validation("timeoutSecs must be at least 1"));
    }
    if job.resident && job.max_concurrency != 1 {
        return Err(CsError::validation("常驻任务的最大并发批次必须为 1"));
    }
    // The retry policy now drives resident restarts as well: an empty
    // maxAttempts (0) keeps restarting forever, no policy stops on failure.
    validate_retry_policy(job.retry_policy)?;
    schedule::validate(job.schedule_kind, &job.schedule_expr)
}

pub(crate) fn validate_retry_policy(policy: Option<JobRetryPolicy>) -> CsResult<()> {
    let Some(policy) = policy else {
        return Ok(());
    };
    if !(policy.max_attempts == 0 || (2..=MAX_RETRY_ATTEMPTS).contains(&policy.max_attempts)) {
        return Err(CsError::validation(format!(
            "retryPolicy.maxAttempts must be 0 (unlimited) or between 2 and {MAX_RETRY_ATTEMPTS}"
        )));
    }
    if !(0..=MAX_RETRY_DELAY_SECS).contains(&policy.delay_secs) {
        return Err(CsError::validation(format!(
            "retryPolicy.delaySecs must be between 0 and {MAX_RETRY_DELAY_SECS}"
        )));
    }
    Ok(())
}

pub(crate) fn normalize_retry_policy(policy: Option<JobRetryPolicy>) -> Option<JobRetryPolicy> {
    // `0` means unlimited attempts and is kept; a single attempt disables retries.
    policy.filter(|policy| policy.max_attempts == 0 || policy.max_attempts > 1)
}

pub(crate) async fn normalized_execution(
    state: &AppState,
    execution: Option<JobExecution>,
) -> CsResult<Option<JobExecution>> {
    let Some(options) = execution else {
        return Err(CsError::validation("任务需要选择执行运行时"));
    };
    super::execution_runtimes::validate_process_options(&options.args, &options.env)?;
    let Some(id) = options
        .runtime_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
    else {
        return Err(CsError::validation("任务需要选择执行运行时"));
    };
    if !state
        .primary_store
        .execution_runtimes()
        .await?
        .iter()
        .any(|runtime| runtime.id == id)
    {
        return Err(CsError::validation("所选运行时不存在"));
    }
    Ok(Some(options))
}

fn parse_id(raw: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| ApiError::bad_request(format!("invalid id `{raw}`")))
}
