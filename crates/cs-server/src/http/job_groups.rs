use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::Utc;
use cs_core::api::{CreateJobGroupRequest, JobGroupView, UpdateJobGroupRequest};
use cs_core::model::JobGroup;
use cs_core::{CsError, CsResult};
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

/// Maximum group name length in characters, not bytes.
pub(crate) const MAX_GROUP_NAME_CHARS: usize = 50;

#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
pub struct RemoveGroupQuery {
    /// Move the group's jobs to "ungrouped" instead of rejecting the delete.
    #[serde(default)]
    pub ungroup: bool,
}

#[utoipa::path(
    get,
    path = "/api/v1/job-groups",
    tag = "Jobs",
    responses((status = 200, description = "Groups in the current workspace with job counts", body = [JobGroupView]))
)]
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<JobGroupView>>, ApiError> {
    Ok(Json(state.store.list_job_groups().await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/job-groups",
    tag = "Jobs",
    request_body = CreateJobGroupRequest,
    responses(
        (status = 201, description = "Group created", body = JobGroupView),
        (status = 409, description = "A group with the same name already exists")
    )
)]
pub async fn create(
    State(state): State<AppState>,
    Json(request): Json<CreateJobGroupRequest>,
) -> Result<(StatusCode, Json<JobGroupView>), ApiError> {
    let name = normalize_group_name(&request.name)?;
    if state.store.find_job_group_by_name(&name).await?.is_some() {
        return Err(CsError::conflict("同名分组已存在").into());
    }
    let now = Utc::now();
    let group = JobGroup {
        id: Uuid::new_v4(),
        name,
        sort_order: match request.sort_order {
            Some(value) => value,
            None => state.store.next_job_group_sort_order().await?,
        },
        created_at: now,
        updated_at: now,
    };
    state.store.insert_job_group(&group).await?;
    tracing::info!(group = %group.name, id = %group.id, "job group created");
    Ok((
        StatusCode::CREATED,
        Json(JobGroupView {
            group,
            job_count: 0,
        }),
    ))
}

#[utoipa::path(
    patch,
    path = "/api/v1/job-groups/{id}",
    tag = "Jobs",
    params(("id" = String, Path, description = "Job group UUID")),
    request_body = UpdateJobGroupRequest,
    responses(
        (status = 200, description = "Updated group", body = JobGroupView),
        (status = 404, description = "Group not found"),
        (status = 409, description = "A group with the same name already exists")
    )
)]
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateJobGroupRequest>,
) -> Result<Json<JobGroupView>, ApiError> {
    let mut group = state.store.get_job_group(parse_id(&id)?).await?;
    if let Some(name) = request.name {
        let name = normalize_group_name(&name)?;
        if !name.eq_ignore_ascii_case(&group.name) {
            if let Some(existing) = state.store.find_job_group_by_name(&name).await? {
                if existing.id != group.id {
                    return Err(CsError::conflict("同名分组已存在").into());
                }
            }
        }
        group.name = name;
    }
    if let Some(sort_order) = request.sort_order {
        group.sort_order = sort_order;
    }
    group.updated_at = Utc::now();
    state.store.save_job_group(&group).await?;
    let job_count = state.store.count_job_group_jobs(group.id).await?;
    Ok(Json(JobGroupView { group, job_count }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/job-groups/{id}",
    tag = "Jobs",
    params(
        ("id" = String, Path, description = "Job group UUID"),
        ("ungroup" = Option<bool>, Query, description = "Move the group's jobs to ungrouped instead of returning 409")
    ),
    responses(
        (status = 204, description = "Group deleted"),
        (status = 404, description = "Group not found"),
        (status = 409, description = "The group still contains jobs")
    )
)]
pub async fn remove(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(options): Query<RemoveGroupQuery>,
) -> Result<StatusCode, ApiError> {
    let id = parse_id(&id)?;
    state.store.delete_job_group(id, options.ungroup).await?;
    tracing::info!(%id, ungroup = options.ungroup, "job group deleted");
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn normalize_group_name(raw: &str) -> CsResult<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(CsError::validation("分组名称不能为空"));
    }
    if name.chars().count() > MAX_GROUP_NAME_CHARS {
        return Err(CsError::validation(format!(
            "分组名称不能超过 {MAX_GROUP_NAME_CHARS} 个字符"
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(CsError::validation("分组名称不能包含换行或控制字符"));
    }
    Ok(name.to_owned())
}

fn parse_id(raw: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| ApiError::bad_request(format!("invalid id `{raw}`")))
}
