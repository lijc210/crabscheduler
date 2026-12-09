use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::Utc;
use cs_core::api::{
    JobSchedulePreview, SaveWorkflowRequest, SaveWorkflowStepRequest, SetWorkflowEnabledRequest,
    TriggerWorkflowResponse, WorkflowRunPage, WorkflowView,
};
use cs_core::model::{
    order_workflow_steps, JobExecutionMode, StepGraphError, TriggerKind, Workflow,
    WorkflowRunStatus, WorkflowStep,
};
use cs_core::{schedule, CsError, CsResult};
use serde::Deserialize;
use std::str::FromStr;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

use super::{resolve_pagination, PaginationQuery};

#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRunsQuery {
    pub workflow_id: Option<Uuid>,
    /// `queued` | `running` | `succeeded` | `failed` | `canceled`.
    pub status: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[utoipa::path(
    get,
    path = "/api/v1/workflows",
    tag = "Workflows",
    responses((status = 200, description = "Workflow definitions", body = [WorkflowView]))
)]
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<WorkflowView>>, ApiError> {
    let workflows = state.store.list_workflows().await?;
    Ok(Json(workflows.into_iter().map(to_view).collect()))
}

#[utoipa::path(
    post,
    path = "/api/v1/workflows",
    tag = "Workflows",
    request_body = SaveWorkflowRequest,
    responses((status = 201, description = "Workflow created", body = WorkflowView), (status = 400, description = "Invalid workflow"))
)]
pub async fn create(
    State(state): State<AppState>,
    Json(request): Json<SaveWorkflowRequest>,
) -> Result<(StatusCode, Json<WorkflowView>), ApiError> {
    validate(&request)?;
    if let Some(notification) = &request.notification {
        super::webhook_settings::validate_job_notification(&state, notification).await?;
    }
    let steps = normalize_steps(&state, request.steps).await?;
    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: request.name.trim().to_owned(),
        description: request.description.trim().to_owned(),
        schedule_kind: request.schedule_kind,
        schedule_expr: request.schedule_expr.trim().to_owned(),
        enabled: request.enabled.unwrap_or(true),
        disable_reason: None,
        notification: request.notification,
        steps,
        created_at: now,
        updated_at: now,
    };
    state.store.save_workflow(&workflow).await?;
    let workflow = state.store.get_workflow(workflow.id).await?;
    Ok((StatusCode::CREATED, Json(to_view(workflow))))
}

#[utoipa::path(
    get,
    path = "/api/v1/workflows/{id}",
    tag = "Workflows",
    params(("id" = Uuid, Path, description = "Workflow UUID")),
    responses((status = 200, description = "Workflow definition", body = WorkflowView), (status = 404, description = "Workflow not found"))
)]
pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<WorkflowView>, ApiError> {
    Ok(Json(to_view(state.store.get_workflow(id).await?)))
}

#[utoipa::path(
    get,
    path = "/api/v1/workflows/{id}/schedule-preview",
    tag = "Workflows",
    params(("id" = Uuid, Path, description = "Workflow UUID")),
    responses((status = 200, description = "Upcoming workflow schedule", body = JobSchedulePreview))
)]
pub async fn schedule_preview(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<JobSchedulePreview>, ApiError> {
    const COUNT: usize = 10;
    let workflow = state.store.get_workflow(id).await?;
    let run_times =
        if !workflow.enabled || workflow.schedule_kind == cs_core::model::ScheduleKind::Manual {
            Vec::new()
        } else {
            cs_core::schedule::upcoming(
                workflow.schedule_kind,
                &workflow.schedule_expr,
                Utc::now(),
                COUNT,
            )?
        };
    Ok(Json(JobSchedulePreview {
        enabled: workflow.enabled,
        run_times,
    }))
}

#[utoipa::path(
    put,
    path = "/api/v1/workflows/{id}",
    tag = "Workflows",
    params(("id" = Uuid, Path, description = "Workflow UUID")),
    request_body = SaveWorkflowRequest,
    responses((status = 200, description = "Updated workflow", body = WorkflowView), (status = 409, description = "Workflow is running"))
)]
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(request): Json<SaveWorkflowRequest>,
) -> Result<Json<WorkflowView>, ApiError> {
    validate(&request)?;
    if let Some(notification) = &request.notification {
        super::webhook_settings::validate_job_notification(&state, notification).await?;
    }
    let steps = normalize_steps(&state, request.steps).await?;
    let existing = state.store.get_workflow(id).await?;
    let workflow = Workflow {
        id,
        name: request.name.trim().to_owned(),
        description: request.description.trim().to_owned(),
        schedule_kind: request.schedule_kind,
        schedule_expr: request.schedule_expr.trim().to_owned(),
        enabled: request.enabled.unwrap_or(existing.enabled),
        // The store clears this whenever the workflow ends up enabled.
        disable_reason: existing.disable_reason,
        notification: request.notification,
        steps,
        created_at: existing.created_at,
        updated_at: Utc::now(),
    };
    state.store.save_workflow(&workflow).await?;
    Ok(Json(to_view(state.store.get_workflow(id).await?)))
}

#[utoipa::path(
    patch,
    path = "/api/v1/workflows/{id}/enabled",
    tag = "Workflows",
    params(("id" = Uuid, Path, description = "Workflow UUID")),
    request_body = SetWorkflowEnabledRequest,
    responses((status = 204, description = "Workflow scheduling enabled or paused"), (status = 404, description = "Workflow not found"))
)]
pub async fn set_enabled(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(request): Json<SetWorkflowEnabledRequest>,
) -> Result<StatusCode, ApiError> {
    state
        .store
        .set_workflow_enabled(id, request.enabled)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    delete,
    path = "/api/v1/workflows/{id}",
    tag = "Workflows",
    params(("id" = Uuid, Path, description = "Workflow UUID")),
    responses((status = 204, description = "Workflow deleted"), (status = 409, description = "Workflow is running"))
)]
pub async fn remove(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    state.store.delete_workflow(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/workflows/{id}/trigger",
    tag = "Workflows",
    params(("id" = Uuid, Path, description = "Workflow UUID")),
    responses((status = 202, description = "Workflow run queued", body = TriggerWorkflowResponse))
)]
pub async fn trigger(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<TriggerWorkflowResponse>), ApiError> {
    state.store.get_workflow(id).await?;
    let workflow_run_id = state
        .store
        .create_workflow_run(id, TriggerKind::Manual)
        .await?;
    state.queue_notify.notify_waiters();
    Ok((
        StatusCode::ACCEPTED,
        Json(TriggerWorkflowResponse { workflow_run_id }),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/workflow-runs",
    tag = "Workflow Runs",
    params(WorkflowRunsQuery),
    responses((status = 200, description = "Paginated workflow run history", body = WorkflowRunPage))
)]
pub async fn list_runs(
    State(state): State<AppState>,
    Query(query): Query<WorkflowRunsQuery>,
) -> Result<Json<WorkflowRunPage>, ApiError> {
    let (limit, offset) = resolve_pagination(&PaginationQuery {
        limit: query.limit,
        offset: query.offset,
    });
    let status =
        match query.status.as_deref().filter(|value| !value.is_empty()) {
            Some(raw) => Some(WorkflowRunStatus::from_str(raw).map_err(|_| {
                ApiError::bad_request(format!("invalid workflow run status `{raw}`"))
            })?),
            None => None,
        };
    let (items, total) = state
        .store
        .list_workflow_runs(query.workflow_id, status, limit, offset)
        .await?;
    Ok(Json(WorkflowRunPage {
        items,
        total,
        limit,
        offset,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/workflow-runs/{id}",
    tag = "Workflow Runs",
    params(("id" = Uuid, Path, description = "Workflow run UUID")),
    responses((status = 200, description = "Workflow run and step details"))
)]
pub async fn get_run(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<cs_core::model::WorkflowRun>, ApiError> {
    Ok(Json(state.store.get_workflow_run(id).await?))
}

#[utoipa::path(
    delete,
    path = "/api/v1/workflow-runs/{id}",
    tag = "Workflow Runs",
    security(("ConsoleSession" = [])),
    params(("id" = Uuid, Path, description = "Workflow run UUID")),
    responses((status = 204, description = "Workflow run deleted"), (status = 404, description = "Workflow run not found"), (status = 409, description = "Workflow run is still queued or running"))
)]
pub async fn remove_run(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    state.store.delete_workflow_run(id).await?;
    tracing::info!(%id, "workflow run deleted");
    Ok(StatusCode::NO_CONTENT)
}

fn validate(request: &SaveWorkflowRequest) -> CsResult<()> {
    if request.name.trim().is_empty() || request.name.trim().len() > 120 {
        return Err(CsError::validation("工作流名称必须为 1–120 个字符"));
    }
    if request.steps.is_empty() || request.steps.len() > 32 {
        return Err(CsError::validation("工作流需要 1–32 个步骤"));
    }
    let step_ids = request
        .steps
        .iter()
        .filter_map(|step| step.id)
        .collect::<std::collections::HashSet<_>>();
    if step_ids.len()
        != request
            .steps
            .iter()
            .filter(|step| step.id.is_some())
            .count()
    {
        return Err(CsError::validation("工作流步骤 ID 不能重复"));
    }
    for step in &request.steps {
        if step.name.trim().is_empty() || step.name.trim().len() > 120 {
            return Err(CsError::validation("步骤名称必须为 1–120 个字符"));
        }
        for dependency in &step.depends_on {
            if Some(*dependency) == step.id {
                return Err(CsError::validation(format!(
                    "步骤「{}」不能依赖自身",
                    step.name.trim()
                )));
            }
            if !step_ids.contains(dependency) {
                return Err(CsError::validation(format!(
                    "步骤「{}」的前置步骤不存在",
                    step.name.trim()
                )));
            }
        }
        if step.script_path.is_none() && step.command.trim().is_empty() {
            return Err(CsError::validation("每个步骤都需要脚本或命令"));
        }
        // Disabled workflows are exempt like disabled jobs: an older definition
        // without runtimes can still be parked until someone fills them in.
        if request.enabled != Some(false)
            && super::jobs::configured_runtime_id(step.execution.as_ref()).is_none()
        {
            return Err(CsError::validation(format!(
                "步骤「{}」需要选择执行运行时",
                step.name.trim()
            )));
        }
        if step
            .script_path
            .as_deref()
            .is_some_and(|path| !cs_core::release::valid_path(path))
        {
            return Err(CsError::validation("脚本路径无效"));
        }
        if step.execution_mode == JobExecutionMode::All {
            return Err(CsError::validation("工作流步骤不能选择全部节点执行"));
        }
        if step.max_concurrency < 1 {
            return Err(CsError::validation("步骤并发数必须至少为 1"));
        }
        if !(1..=cs_core::api::MAX_TASK_TIMEOUT_SECS).contains(&step.timeout_secs) {
            return Err(CsError::validation("步骤超时必须为 1–86400 秒"));
        }
        super::jobs::validate_retry_policy(step.retry_policy)?;
    }
    schedule::validate(request.schedule_kind, request.schedule_expr.trim())
}

async fn normalize_steps(
    state: &AppState,
    steps: Vec<SaveWorkflowStepRequest>,
) -> Result<Vec<WorkflowStep>, ApiError> {
    let mut normalized = Vec::with_capacity(steps.len());
    for mut step in steps {
        step.name = step.name.trim().to_owned();
        step.description = step.description.trim().to_owned();
        step.command = step.command.trim().to_owned();
        step.script_path = step
            .script_path
            .map(|path| path.trim().to_owned())
            .filter(|path| !path.is_empty());
        step.working_dir = step
            .working_dir
            .map(|path| path.trim().to_owned())
            .filter(|path| !path.is_empty());
        if step.script_path.is_some() {
            step.working_dir = None;
        }
        step.depends_on.sort_unstable();
        step.depends_on.dedup();
        step.agent_ids.sort_unstable();
        step.agent_ids.dedup();
        step.execution = super::jobs::normalized_execution(state, step.execution).await?;
        step.retry_policy = super::jobs::normalize_retry_policy(step.retry_policy);
        normalized.push(step.into_step());
    }
    // Store steps in dependency order so the saved `position` reads top-down and
    // the scheduler's tie-breaker matches what the editor showed.
    let order =
        order_workflow_steps(&normalized).map_err(|error| graph_error(&normalized, error))?;
    let mut by_id = normalized
        .into_iter()
        .map(|step| (step.id, step))
        .collect::<std::collections::HashMap<_, _>>();
    Ok(order
        .into_iter()
        .filter_map(|id| by_id.remove(&id))
        .collect())
}

fn graph_error(steps: &[WorkflowStep], error: StepGraphError) -> ApiError {
    let message = match error {
        StepGraphError::UnknownDependency(id) => format!("前置步骤 `{id}` 不在工作流中"),
        StepGraphError::Cycle(id) => {
            let name = steps
                .iter()
                .find(|step| step.id == id)
                .map(|step| step.name.as_str())
                .unwrap_or("未知步骤");
            format!("步骤「{name}」的前置依赖形成了循环")
        }
    };
    ApiError::from(CsError::validation(message))
}

fn to_view(workflow: Workflow) -> WorkflowView {
    let next_run_at = workflow
        .enabled
        .then(|| schedule::next_after(workflow.schedule_kind, &workflow.schedule_expr, Utc::now()))
        .transpose()
        .ok()
        .flatten()
        .flatten();
    WorkflowView {
        workflow,
        next_run_at,
    }
}
