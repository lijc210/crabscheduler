use std::str::FromStr;

use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use cs_core::api::{
    DeleteRunsRequest, DeleteRunsResult, Page, RunLogPage, RunLogQuery, MAX_BULK_RUN_DELETES,
    MAX_RUN_LOG_ENTRIES,
};
use cs_core::model::{JobRun, RunStatus};
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;
use crate::store::RunFilter;

use super::console::Access;
use super::{resolve_pagination, PaginationQuery};

#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct RunsQuery {
    #[serde(alias = "job_id")]
    pub job_id: Option<String>,
    pub agent_id: Option<Uuid>,
    pub status: Option<String>,
    pub queued_after: Option<String>,
    /// Filter by job kind: `true` for resident (daemon) jobs, `false` for scheduled jobs.
    pub resident: Option<bool>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[utoipa::path(
    get,
    path = "/api/v1/runs",
    tag = "Jobs",
    params(RunsQuery),
    responses((status = 200, description = "Paginated runs", body = Page<cs_core::model::JobRun>))
)]
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<RunsQuery>,
) -> Result<Json<Page<JobRun>>, ApiError> {
    let job_id = query
        .job_id
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(|raw| {
            Uuid::parse_str(raw)
                .map_err(|_| ApiError::bad_request(format!("invalid jobId `{raw}`")))
        })
        .transpose()?;

    let status = match query.status.as_deref().filter(|value| !value.is_empty()) {
        Some(raw) => Some(
            RunStatus::from_str(raw)
                .map_err(|_| ApiError::bad_request(format!("invalid status `{raw}`")))?,
        ),
        None => None,
    };
    let queued_after = query
        .queued_after
        .as_deref()
        .map(|raw| {
            DateTime::parse_from_rfc3339(raw)
                .map(|value| value.with_timezone(&Utc))
                .map_err(|_| ApiError::bad_request(format!("invalid queuedAfter `{raw}`")))
        })
        .transpose()?;

    let (limit, offset) = resolve_pagination(&PaginationQuery {
        limit: query.limit,
        offset: query.offset,
    });
    let page = state
        .store
        .list_runs(&RunFilter {
            job_id,
            agent_id: query.agent_id,
            status,
            queued_after,
            resident: query.resident,
            limit,
            offset,
        })
        .await?;
    Ok(Json(page))
}

#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}",
    tag = "Jobs",
    params(("id" = String, Path, description = "Run UUID")),
    responses((status = 200, description = "Run details", body = cs_core::model::JobRun), (status = 404, description = "Run not found"))
)]
pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<JobRun>, ApiError> {
    let id =
        Uuid::parse_str(&id).map_err(|_| ApiError::bad_request(format!("invalid id `{id}`")))?;
    Ok(Json(state.store.get_run(id).await?))
}

#[utoipa::path(
    delete,
    path = "/api/v1/runs/{id}",
    tag = "Jobs",
    security(("ConsoleSession" = [])),
    params(("id" = String, Path, description = "Run UUID")),
    responses((status = 204, description = "Run deleted"), (status = 404, description = "Run not found"), (status = 409, description = "Run is still queued or running"))
)]
pub async fn remove(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id =
        Uuid::parse_str(&id).map_err(|_| ApiError::bad_request(format!("invalid id `{id}`")))?;
    state.store.delete_run(id).await?;
    tracing::info!(%id, "run deleted");
    Ok(StatusCode::NO_CONTENT)
}

/// Delete up to [`MAX_BULK_RUN_DELETES`] runs in one request.
///
/// Runs that are still queued or running are reported instead of failing the
/// request, so clearing a page never leaves the operator with nothing deleted.
#[utoipa::path(
    post,
    path = "/api/v1/runs/delete",
    tag = "Jobs",
    security(("ConsoleSession" = [])),
    request_body = DeleteRunsRequest,
    responses(
        (status = 200, description = "Bulk deletion summary", body = DeleteRunsResult),
        (status = 400, description = "No ids, too many ids, or a malformed id"),
    )
)]
pub async fn remove_many(
    State(state): State<AppState>,
    Json(request): Json<DeleteRunsRequest>,
) -> Result<Json<DeleteRunsResult>, ApiError> {
    let mut ids = request.ids;
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Err(ApiError::bad_request("请选择要删除的执行记录"));
    }
    if ids.len() > MAX_BULK_RUN_DELETES {
        return Err(ApiError::bad_request(format!(
            "一次最多删除 {MAX_BULK_RUN_DELETES} 条执行记录"
        )));
    }
    let result = state.store.delete_runs(&ids).await?;
    tracing::info!(
        deleted = result.deleted,
        skipped_active = result.skipped_active,
        missing = result.missing,
        "runs deleted"
    );
    Ok(Json(result))
}

/// Live output of a running execution.
///
/// Reading this endpoint is what opens the run's stream: the node is told to
/// push lines on its next contact, and every poll renews the subscription.
/// Nothing is stored anywhere, so a finished run answers with `running: false`
/// and no lines — its archived output is on the run detail instead.
#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}/logs",
    tag = "Jobs",
    params(
        ("id" = String, Path, description = "Run UUID"),
        ("after" = Option<u64>, Query, description = "Only return lines with a higher sequence"),
        ("limit" = Option<usize>, Query, description = "Maximum lines to return (1-500)")
    ),
    responses((status = 200, description = "Live output of the run", body = RunLogPage), (status = 404, description = "Run not found"))
)]
pub(super) async fn logs(
    State(state): State<AppState>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Query(query): Query<RunLogQuery>,
) -> Result<Json<RunLogPage>, ApiError> {
    let id =
        Uuid::parse_str(&id).map_err(|_| ApiError::bad_request(format!("invalid id `{id}`")))?;
    let run = state.store.get_run(id).await?;
    let limit = query
        .limit
        .unwrap_or(MAX_RUN_LOG_ENTRIES)
        .clamp(1, MAX_RUN_LOG_ENTRIES);
    if run.status != RunStatus::Running {
        return Ok(Json(RunLogPage {
            entries: Vec::new(),
            latest_seq: 0,
            oldest_seq: 0,
            running: false,
            dropped: 0,
        }));
    }
    // Log output can name paths, hosts and tokens, so only users who can see
    // the executing node may follow a run. Unknown and forbidden look alike.
    if let Some(agent_id) = run.agent_id {
        let agent = state.primary_store.get_agent(agent_id).await?;
        if !access.allows_agent(&agent) {
            return Err(ApiError::not_found(format!("run `{id}` is not found")));
        }
    }
    if state.run_log_streams.subscribe(id, run.agent_id) {
        // Wake idle long polls so the node starts pushing right away.
        state.queue_notify.notify_waiters();
    }
    Ok(Json(state.run_log_streams.page(id, query.after, limit)))
}
