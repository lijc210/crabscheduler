use std::collections::BTreeMap;

use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::Json;
use chrono::Utc;
use cs_core::api::{ScriptChangeKind, ScriptChanges, ScriptCommitRequest, ScriptVersionSource};
use cs_core::release::{
    is_hex, sha256, valid_path, GitVersion, Publication, ReleaseManifest, MAX_FILE_BYTES,
};
use serde::{Deserialize, Serialize};
use utoipa::IntoParams;
use uuid::Uuid;

use crate::error::ApiError;
use crate::script_guard;
use crate::script_releases;
use crate::script_snapshots;
use crate::state::AppState;

#[derive(Deserialize, IntoParams)]
pub struct HistoryQuery {
    path: Option<String>,
    before: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseOverview {
    source: ScriptVersionSource,
    branch: Option<String>,
    versions: Vec<GitVersion>,
    publications: Vec<Publication>,
    path_changes: BTreeMap<String, ScriptChangeKind>,
    next_version: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/script-releases",
    tag = "Scripts",
    security(("ConsoleSession" = [])),
    params(HistoryQuery),
    responses((status = 200, description = "Commit and publication history", body = ReleaseOverview))
)]
pub async fn history(
    State(state): State<AppState>,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<ReleaseOverview>, ApiError> {
    let source = state.script_source;
    let mut path_changes = BTreeMap::new();
    let mut next_version = None;
    let (branch, versions) = match source {
        ScriptVersionSource::Git => {
            let root = state.scripts_root()?.to_path_buf();
            tokio::task::spawn_blocking(move || {
                script_releases::history(&root, query.path.as_deref())
            })
            .await
            .map_err(|err| ApiError::internal(err.to_string()))??
        }
        ScriptVersionSource::Snapshot => {
            if query.path.as_deref().is_some_and(|path| !valid_path(path)) {
                return Err(ApiError::bad_request("无效的脚本路径"));
            }
            if query.before.as_deref().is_some_and(|id| !is_hex(id, 40)) {
                return Err(ApiError::bad_request("无效的版本分页标识"));
            }
            let mut history = state
                .store
                .snapshot_history(query.path.as_deref(), query.before.as_deref())
                .await?;
            if history.len() > 100 {
                history.pop();
                next_version = history.last().map(|(version, _)| version.id.clone());
            }
            let versions = history
                .into_iter()
                .map(|(version, kind)| {
                    if let Some(kind) = kind {
                        path_changes.insert(version.id.clone(), kind);
                    }
                    version
                })
                .collect();
            (None, versions)
        }
    };
    Ok(Json(ReleaseOverview {
        source,
        branch,
        versions,
        publications: state.store.publications().await?,
        path_changes,
        next_version,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/script-commits",
    tag = "Scripts",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Uncommitted script changes", body = ScriptChanges))
)]
pub async fn changes(State(state): State<AppState>) -> Result<Json<ScriptChanges>, ApiError> {
    let root = state.scripts_root()?.to_path_buf();
    let result = match state.script_source {
        ScriptVersionSource::Git => {
            tokio::task::spawn_blocking(move || script_releases::preview(&root))
                .await
                .map_err(|err| ApiError::internal(err.to_string()))??
        }
        ScriptVersionSource::Snapshot => {
            let _guard = state.snapshot_scan.clone().lock_owned().await;
            let previous = state.store.snapshot(None).await?;
            tokio::task::spawn_blocking(move || {
                let _guard = _guard;
                let files = script_snapshots::scan(&root, None)?;
                let (parent, previous_files) = baseline(&previous);
                let changes = script_snapshots::diff(previous_files, &files);
                Ok::<_, cs_core::CsError>(ScriptChanges {
                    paths: changes.iter().map(|change| change.path.clone()).collect(),
                    changes: Some(changes),
                    revision: Some(script_snapshots::revision(&root, parent, &files)?),
                })
            })
            .await
            .map_err(|err| ApiError::internal(err.to_string()))??
        }
    };
    Ok(Json(result))
}

#[utoipa::path(
    post,
    path = "/api/v1/script-commits",
    tag = "Scripts",
    security(("ConsoleSession" = [])),
    request_body = ScriptCommitRequest,
    responses((status = 201, description = "Created version", body = GitVersion), (status = 409, description = "Change list is stale or empty"))
)]
pub async fn commit(
    State(state): State<AppState>,
    Json(request): Json<ScriptCommitRequest>,
) -> Result<(StatusCode, Json<GitVersion>), ApiError> {
    let root = state.scripts_root()?.to_path_buf();
    let version = match state.script_source {
        ScriptVersionSource::Git => {
            tokio::task::spawn_blocking(move || script_releases::commit_changes(&root, &request))
                .await
                .map_err(|err| ApiError::internal(err.to_string()))??
        }
        ScriptVersionSource::Snapshot => commit_snapshot(&state, request).await?,
    };
    tracing::info!(commit = %version.id, "script committed");
    Ok((StatusCode::CREATED, Json(version)))
}

fn baseline(
    previous: &Option<ReleaseManifest>,
) -> (Option<&str>, &[cs_core::release::ReleaseFile]) {
    previous
        .as_ref()
        .map_or((None, &[]), |m| (Some(m.version.id.as_str()), &m.files))
}

async fn commit_snapshot(
    state: &AppState,
    request: ScriptCommitRequest,
) -> Result<GitVersion, ApiError> {
    let message = script_releases::checked_message(&request.message)?.to_owned();
    let summary = message
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(500)
        .collect();
    let guard = state.snapshot_scan.clone().lock_owned().await;
    let release_guard = state.release_files.clone().read_owned().await;
    let previous = state.store.snapshot(None).await?;
    let root = state.scripts_root()?.to_path_buf();
    let blobs = state.config.script_release_dir();
    let (guard, _files, parent, manifest, changes) = tokio::task::spawn_blocking(move || {
        use cs_core::CsError;
        let stale = || CsError::conflict("待提交内容已变化，请重新检查清单");
        let (parent, previous_files) = baseline(&previous);
        let files = script_snapshots::scan(&root, None)?;
        let changes = script_snapshots::diff(previous_files, &files);
        let revision = script_snapshots::revision(&root, parent, &files)?;
        if request.revision.as_deref() != Some(&revision)
            || !changes.iter().map(|change| &change.path).eq(&request.paths)
        {
            return Err(stale());
        }
        if changes.is_empty() {
            return Err(CsError::conflict("没有可提交的改动"));
        }
        let saved = script_snapshots::scan(&root, Some(&blobs))?;
        if saved != files {
            return Err(stale());
        }
        // Persist directory entries as well as blob contents before indexing the snapshot.
        #[cfg(unix)]
        std::fs::File::open(&blobs)
            .and_then(|dir| dir.sync_all())
            .map_err(CsError::internal)?;
        let version = GitVersion {
            // Keep the existing 40-hex wire identifier so older release-capable agents work.
            id: sha256(format!("directory-snapshot:{}", Uuid::new_v4()).as_bytes())[..40]
                .to_owned(),
            summary,
            author: "".to_owned(),
            committed_at: Utc::now(),
        };
        Ok((
            guard,
            release_guard,
            parent.map(str::to_owned),
            ReleaseManifest {
                version,
                files: saved,
            },
            changes,
        ))
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))??;
    let _guard = guard;
    state
        .store
        .save_snapshot(&manifest, parent.as_deref(), &message, &changes)
        .await?;
    Ok(manifest.version)
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct PublishRequest {
    commit: String,
}

#[utoipa::path(
    post,
    path = "/api/v1/script-releases",
    tag = "Scripts",
    security(("ConsoleSession" = [])),
    request_body = PublishRequest,
    responses((status = 201, description = "Published release", body = Publication), (status = 400, description = "A file in this version backgrounds its work (`nohup`, `setsid`, `disown`, `&`, `docker run -d`)"), (status = 404, description = "Version not found"))
)]
pub async fn publish(
    State(state): State<AppState>,
    Json(request): Json<PublishRequest>,
) -> Result<(StatusCode, Json<Publication>), ApiError> {
    if !is_hex(&request.commit, 40) {
        return Err(ApiError::bad_request("需要完整的版本 ID"));
    }
    let files = state.release_files.clone().read_owned().await;
    let (manifest, _files) = match state.script_source {
        ScriptVersionSource::Snapshot => (
            state
                .store
                .snapshot(Some(&request.commit))
                .await?
                .ok_or_else(|| ApiError::not_found("当前目录中找不到此快照"))?,
            files,
        ),
        ScriptVersionSource::Git if state.store.published_here(&request.commit).await? => (
            state
                .store
                .release(&request.commit)
                .await?
                .ok_or_else(|| ApiError::not_found("找不到发布版本"))?,
            files,
        ),
        ScriptVersionSource::Git => {
            let root = state.scripts_root()?.to_path_buf();
            let blobs = state.config.script_release_dir();
            tokio::task::spawn_blocking(move || -> cs_core::CsResult<_> {
                Ok((
                    script_releases::snapshot(&root, &blobs, &request.commit)?,
                    files,
                ))
            })
            .await
            .map_err(|err| ApiError::internal(err.to_string()))??
        }
    };
    // Nothing is published before the whole version passes the guard: a script
    // that predates it cannot be shipped either.
    let blobs = state.config.script_release_dir();
    let scanned = manifest.clone();
    tokio::task::spawn_blocking(move || script_guard::check_release(&scanned.files, &blobs))
        .await
        .map_err(|err| ApiError::internal(err.to_string()))??;
    let publication = state.store.publish(&manifest).await?;
    state.queue_notify.notify_waiters();
    tracing::info!(commit = %publication.commit, "script version published");
    Ok((StatusCode::CREATED, Json(publication)))
}

#[utoipa::path(
    get,
    path = "/api/v1/agent/script-releases/{commit}",
    tag = "Agents",
    security(("AgentToken" = [])),
    params(("commit" = String, Path, description = "Full release commit ID")),
    responses((status = 200, description = "Published release manifest", body = ReleaseManifest), (status = 404, description = "Release not found"))
)]
pub async fn manifest(
    State(state): State<AppState>,
    Path(commit): Path<String>,
) -> Result<Json<ReleaseManifest>, ApiError> {
    Ok(Json(load_manifest(&state, &commit).await?))
}

#[utoipa::path(
    get,
    path = "/api/v1/agent/script-releases/{commit}/blobs/{hash}",
    tag = "Agents",
    security(("AgentToken" = [])),
    params(("commit" = String, Path, description = "Full release commit ID"), ("hash" = String, Path, description = "SHA-256 of the requested file")),
    responses((status = 200, description = "Published file bytes", content_type = "application/octet-stream", body = Vec<u8>), (status = 404, description = "Release or file not found"))
)]
pub async fn blob(
    State(state): State<AppState>,
    Path((commit, hash)): Path<(String, String)>,
) -> Result<([(header::HeaderName, &'static str); 1], Vec<u8>), ApiError> {
    if !is_hex(&hash, 64) {
        return Err(ApiError::not_found("找不到发布文件"));
    }
    let _files = state.release_files.read().await;
    let manifest = load_manifest(&state, &commit).await?;
    let size = manifest
        .files
        .iter()
        .find(|entry| entry.sha256 == hash)
        .map(|entry| entry.size)
        .ok_or_else(|| ApiError::not_found("找不到发布文件"))?;
    let path = state.config.script_release_dir().join(hash);
    let metadata = tokio::fs::metadata(&path)
        .await
        .map_err(|_| ApiError::internal("发布文件不可用"))?;
    if size != metadata.len() || size > MAX_FILE_BYTES as u64 {
        return Err(ApiError::internal("发布文件大小不匹配"));
    }
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|_| ApiError::internal("发布文件不可用"))?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], bytes))
}

async fn load_manifest(state: &AppState, commit: &str) -> Result<ReleaseManifest, ApiError> {
    if !is_hex(commit, 40) {
        return Err(ApiError::not_found("找不到发布版本"));
    }
    state
        .store
        .release(commit)
        .await?
        .ok_or_else(|| ApiError::not_found("找不到发布版本"))
}
