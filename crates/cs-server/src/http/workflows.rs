use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::Utc;
use cs_core::api::{SaveWorkflowRequest, TriggerWorkflowResponse, WorkflowRunPage, WorkflowView};
use cs_core::model::{TriggerKind, Workflow};
use cs_core::{schedule, CsError, CsResult};
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

use super::{resolve_pagination, PaginationQuery};

#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRunsQuery {
    pub workflow_id: Option<Uuid>,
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
    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: request.name.trim().to_owned(),
        description: request.description.trim().to_owned(),
        schedule_kind: request.schedule_kind,
        schedule_expr: request.schedule_expr.trim().to_owned(),
        enabled: request.enabled.unwrap_or(true),
        step_job_ids: request.step_job_ids,
        step_job_names: Vec::new(),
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
    let existing = state.store.get_workflow(id).await?;
    let workflow = Workflow {
        id,
        name: request.name.trim().to_owned(),
        description: request.description.trim().to_owned(),
        schedule_kind: request.schedule_kind,
        schedule_expr: request.schedule_expr.trim().to_owned(),
        enabled: request.enabled.unwrap_or(existing.enabled),
        step_job_ids: request.step_job_ids,
        step_job_names: Vec::new(),
        created_at: existing.created_at,
        updated_at: Utc::now(),
    };
    state.store.save_workflow(&workflow).await?;
    Ok(Json(to_view(state.store.get_workflow(id).await?)))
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
    let (items, total) = state
        .store
        .list_workflow_runs(query.workflow_id, limit, offset)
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

fn validate(request: &SaveWorkflowRequest) -> CsResult<()> {
    if request.name.trim().is_empty() || request.name.trim().len() > 120 {
        return Err(CsError::validation("工作流名称必须为 1–120 个字符"));
    }
    if request.step_job_ids.is_empty() || request.step_job_ids.len() > 32 {
        return Err(CsError::validation("工作流需要 1–32 个步骤"));
    }
    if request
        .step_job_ids
        .iter()
        .collect::<std::collections::HashSet<_>>()
        .len()
        != request.step_job_ids.len()
    {
        return Err(CsError::validation("工作流中不能重复添加同一个任务"));
    }
    schedule::validate(request.schedule_kind, request.schedule_expr.trim())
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
