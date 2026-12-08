use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use cs_core::api::{
    ScriptDetail, ScriptFilters, ScriptListResponse, ScriptPath, UpdateScriptRequest,
};

use crate::error::ApiError;
use crate::script_filters::HideRules;
use crate::script_guard;
use crate::state::AppState;

/// Apply the global hide rules before rendering the tree.
fn apply_filters(listing: &mut ScriptListResponse, filters: &ScriptFilters) -> i64 {
    HideRules::parse(&filters.hide_patterns).apply(listing)
}

#[utoipa::path(
    get,
    path = "/api/v1/scripts",
    tag = "Scripts",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Script tree and publication metadata; `hiddenCount` counts files hidden by the global rules", body = ScriptListResponse))
)]
pub async fn list(State(state): State<AppState>) -> Result<Json<ScriptListResponse>, ApiError> {
    let mut listing = state.scripts()?.list().await?;
    listing.release_enabled = true;
    listing.version_source = Some(state.script_source);
    if let Some(manifest) = state.store.active_release().await? {
        listing.released_version = Some(manifest.version);
        listing.released_files = manifest.files.iter().map(|f| f.path.clone()).collect();
        listing.released_scripts = manifest
            .files
            .into_iter()
            .filter(|f| f.executable)
            .map(|f| f.path)
            .collect();
    }
    // The rules are shared by every workspace, so each listing looks the same.
    listing.hidden_count = apply_filters(&mut listing, &state.runtime_config.script_filters());
    Ok(Json(listing))
}

#[utoipa::path(
    post,
    path = "/api/v1/scripts",
    tag = "Scripts",
    security(("ConsoleSession" = [])),
    request_body = ScriptPath,
    responses((status = 201, description = "Created empty script", body = ScriptDetail))
)]
pub async fn create(
    State(state): State<AppState>,
    Json(request): Json<ScriptPath>,
) -> Result<(StatusCode, Json<ScriptDetail>), ApiError> {
    let saved = state.scripts()?.create(&request.name).await?;
    Ok((StatusCode::CREATED, Json(saved)))
}

#[utoipa::path(
    post,
    path = "/api/v1/script-directories",
    tag = "Scripts",
    security(("ConsoleSession" = [])),
    request_body = ScriptPath,
    responses((status = 201, description = "Created script directory", body = ScriptPath))
)]
pub async fn create_directory(
    State(state): State<AppState>,
    Json(request): Json<ScriptPath>,
) -> Result<(StatusCode, Json<ScriptPath>), ApiError> {
    let name = state.scripts()?.create_directory(&request.name).await?;
    Ok((StatusCode::CREATED, Json(ScriptPath { name })))
}

/// Rename or move one script or directory; directories move with their contents.
#[derive(serde::Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RenameScriptRequest {
    pub from: String,
    pub to: String,
}

#[utoipa::path(
    post,
    path = "/api/v1/script-renames",
    tag = "Scripts",
    security(("ConsoleSession" = [])),
    request_body = RenameScriptRequest,
    responses(
        (status = 200, description = "Renamed entry", body = ScriptPath),
        (status = 400, description = "Invalid name, or the target is inside the moved directory"),
        (status = 404, description = "Source not found"),
        (status = 409, description = "The target already exists")
    )
)]
pub async fn rename(
    State(state): State<AppState>,
    Json(request): Json<RenameScriptRequest>,
) -> Result<Json<ScriptPath>, ApiError> {
    let name = state.scripts()?.rename(&request.from, &request.to).await?;
    Ok(Json(ScriptPath { name }))
}

#[utoipa::path(
    get,
    path = "/api/v1/scripts/{name}",
    tag = "Scripts",
    security(("ConsoleSession" = [])),
    params(("name" = String, Path, description = "Script path relative to the scripts directory")),
    responses((status = 200, description = "Script content", body = ScriptDetail))
)]
pub async fn get_one(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<ScriptDetail>, ApiError> {
    Ok(Json(state.scripts()?.read(&name).await?))
}

#[utoipa::path(
    put,
    path = "/api/v1/scripts/{name}",
    tag = "Scripts",
    security(("ConsoleSession" = [])),
    params(("name" = String, Path, description = "Script path relative to the scripts directory")),
    request_body = UpdateScriptRequest,
    responses((status = 200, description = "Updated script", body = ScriptDetail), (status = 400, description = "The content backgrounds its work (`nohup`, `setsid`, `disown`, `&`, `docker run -d`)"))
)]
pub async fn update(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(request): Json<UpdateScriptRequest>,
) -> Result<Json<ScriptDetail>, ApiError> {
    script_guard::check_content(&name, &request.content)?;
    let saved = state.scripts()?.write(&name, &request.content).await?;
    tracing::info!(script = %saved.name, size = saved.size, "script saved");
    Ok(Json(saved))
}

#[utoipa::path(
    delete,
    path = "/api/v1/scripts/{name}",
    tag = "Scripts",
    security(("ConsoleSession" = [])),
    params(("name" = String, Path, description = "Script path relative to the scripts directory")),
    responses((status = 204, description = "Script deleted"), (status = 404, description = "Script not found"))
)]
pub async fn remove(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    state.scripts()?.delete(&name).await?;
    tracing::info!(script = %name, "script deleted");
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    delete,
    path = "/api/v1/script-directories/{name}",
    tag = "Scripts",
    security(("ConsoleSession" = [])),
    params(("name" = String, Path, description = "Directory path relative to the scripts directory")),
    responses((status = 204, description = "Directory and its contents deleted"), (status = 404, description = "Directory not found"))
)]
pub async fn remove_directory(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    state.scripts()?.delete_directory(&name).await?;
    tracing::info!(directory = %name, "script directory deleted");
    Ok(StatusCode::NO_CONTENT)
}
