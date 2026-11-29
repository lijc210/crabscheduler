use std::str::FromStr;

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use cs_core::api::Page;
use cs_core::model::{JobRun, RunStatus};
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;
use crate::store::RunFilter;

use super::{resolve_pagination, PaginationQuery};

#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct RunsQuery {
    #[serde(alias = "job_id")]
    pub job_id: Option<String>,
    pub agent_id: Option<Uuid>,
    pub status: Option<String>,
    pub queued_after: Option<String>,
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
