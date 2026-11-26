use std::str::FromStr;

use axum::extract::{Path, Query, State};
use axum::Json;
use cs_core::api::Page;
use cs_core::model::{JobRun, RunStatus};
use serde::Deserialize;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;
use crate::store::RunFilter;

use super::{resolve_pagination, PaginationQuery};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunsQuery {
    #[serde(alias = "job_id")]
    pub job_id: Option<String>,
    pub agent_id: Option<Uuid>,
    pub status: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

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
            limit,
            offset,
        })
        .await?;
    Ok(Json(page))
}

pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<JobRun>, ApiError> {
    let id =
        Uuid::parse_str(&id).map_err(|_| ApiError::bad_request(format!("invalid id `{id}`")))?;
    Ok(Json(state.store.get_run(id).await?))
}
