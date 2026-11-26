use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::Utc;
use cs_core::api::{
    CreateJobRequest, JobSchedulePreview, JobView, TriggerJobResponse, UpdateJobRequest,
};
use cs_core::model::{Job, JobExecutionMode, ScheduleKind, TriggerKind};
use cs_core::{schedule, CsError, CsResult};
use serde::Deserialize;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;
use crate::store::RunFilter;

use super::{resolve_pagination, PaginationQuery};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobsQuery {
    pub enabled: Option<bool>,
    pub agent_id: Option<Uuid>,
}

pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<JobsQuery>,
) -> Result<Json<Vec<JobView>>, ApiError> {
    let agent = match query.agent_id {
        Some(id) => Some(state.store.get_agent(id).await?),
        None => None,
    };
    let jobs = state.store.list_jobs(query.enabled, agent.as_ref()).await?;
    Ok(Json(jobs.into_iter().map(to_view).collect()))
}

pub async fn create(
    State(state): State<AppState>,
    Json(request): Json<CreateJobRequest>,
) -> Result<(StatusCode, Json<JobView>), ApiError> {
    let now = Utc::now();
    let job = Job {
        id: Uuid::new_v4(),
        name: request.name.trim().to_owned(),
        description: request.description.trim().to_owned(),
        command: request.command,
        script_path: request.script_path,
        working_dir: normalize_optional(request.working_dir),
        agent_ids: request
            .agent_ids
            .unwrap_or_else(|| request.agent_id.into_iter().collect()),
        execution_mode: request.execution_mode.unwrap_or_default(),
        schedule_kind: request.schedule_kind,
        schedule_expr: request.schedule_expr.trim().to_owned(),
        enabled: request.enabled.unwrap_or(true),
        max_concurrency: request.max_concurrency.unwrap_or(1),
        timeout_secs: request.timeout_secs.unwrap_or(300),
        labels: request.labels,
        created_at: now,
        updated_at: now,
    };

    validate_job(&job)?;
    state.store.insert_job(&job).await?;
    tracing::info!(job = %job.name, id = %job.id, "job created");

    Ok((StatusCode::CREATED, Json(to_view(job))))
}

pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<JobView>, ApiError> {
    let job = state.store.get_job(parse_id(&id)?).await?;
    Ok(Json(to_view(job)))
}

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
    job.updated_at = Utc::now();
    state.store.save_job(&job).await?;
    tracing::info!(job = %job.name, id = %job.id, "job updated");

    Ok(Json(to_view(job)))
}

pub async fn remove(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse_id(&id)?;
    state.store.delete_job(id).await?;
    tracing::info!(%id, "job deleted");
    Ok(StatusCode::NO_CONTENT)
}

pub async fn trigger(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<TriggerJobResponse>, ApiError> {
    let job = state.store.get_job(parse_id(&id)?).await?;
    let run_ids = state.store.create_runs(job.id, TriggerKind::Manual).await?;
    let run_id = run_ids.first().copied().ok_or_else(|| {
        ApiError::conflict(format!(
            "任务「{}」已达到并发批次上限（{}）",
            job.name, job.max_concurrency
        ))
    })?;

    tracing::info!(job = %job.name, runs = run_ids.len(), "manual runs queued");
    Ok(Json(TriggerJobResponse { run_id, run_ids }))
}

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
            limit,
            offset,
        })
        .await?;
    Ok(Json(page))
}

// ── Helpers ─────────────────────────────────────────────────────────────────

fn to_view(job: Job) -> JobView {
    let next_run_at = if job.enabled {
        schedule::next_after(job.schedule_kind, &job.schedule_expr, Utc::now())
            .ok()
            .flatten()
    } else {
        None
    };
    JobView { job, next_run_at }
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn validate_job(job: &Job) -> CsResult<()> {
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
    if job.max_concurrency < 1 {
        return Err(CsError::validation("maxConcurrency must be at least 1"));
    }
    if job.execution_mode == JobExecutionMode::All
        && job.agent_ids.is_empty()
        && job.labels.is_empty()
    {
        return Err(CsError::validation("全部执行时至少选择一个节点或标签"));
    }
    if job.timeout_secs < 1 {
        return Err(CsError::validation("timeoutSecs must be at least 1"));
    }
    schedule::validate(job.schedule_kind, &job.schedule_expr)
}

fn parse_id(raw: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| ApiError::bad_request(format!("invalid id `{raw}`")))
}
