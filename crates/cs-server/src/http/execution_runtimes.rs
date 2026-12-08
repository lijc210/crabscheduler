use std::collections::HashSet;

use axum::{extract::State, Extension, Json};
use cs_core::api::{ExecutionRuntime, ExecutionRuntimeOption};
use cs_core::model::Labels;
use cs_core::{CsError, CsResult};
use serde::Serialize;
use utoipa::ToSchema;

use crate::{
    error::ApiError,
    state::AppState,
    workspaces::{WorkspaceRegistry, Workspaces},
};

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct RuntimeSettingsEntry {
    id: String,
    name: String,
    program: String,
    args: Vec<String>,
    env: Labels,
    in_use: bool,
}

impl RuntimeSettingsEntry {
    fn new(runtime: ExecutionRuntime, in_use: bool) -> Self {
        Self {
            id: runtime.id,
            name: runtime.name,
            program: runtime.program,
            args: runtime.args,
            env: runtime.env,
            in_use,
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/settings/execution-runtimes",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Configured execution runtimes and usage", body = [RuntimeSettingsEntry]))
)]
pub(super) async fn list(
    State(state): State<AppState>,
    Extension(registry): Extension<WorkspaceRegistry>,
) -> Result<Json<Vec<RuntimeSettingsEntry>>, ApiError> {
    let in_use = runtime_usage(&registry.snapshot().await).await?;
    let runtimes = state.primary_store.execution_runtimes().await?;
    Ok(Json(
        runtimes
            .into_iter()
            .map(|runtime| {
                let used = in_use.contains(&runtime.id);
                RuntimeSettingsEntry::new(runtime, used)
            })
            .collect(),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/execution-runtimes",
    tag = "Jobs",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Available runtime choices", body = [ExecutionRuntimeOption]))
)]
pub async fn options(
    State(state): State<AppState>,
) -> Result<Json<Vec<ExecutionRuntimeOption>>, ApiError> {
    Ok(Json(
        state
            .primary_store
            .execution_runtimes()
            .await?
            .into_iter()
            .map(|runtime| ExecutionRuntimeOption {
                id: runtime.id,
                name: runtime.name,
            })
            .collect(),
    ))
}

#[utoipa::path(
    put,
    path = "/api/v1/settings/execution-runtimes",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    request_body = [ExecutionRuntime],
    responses((status = 200, description = "Saved execution runtimes and usage", body = [RuntimeSettingsEntry]))
)]
pub(super) async fn save(
    State(state): State<AppState>,
    Extension(registry): Extension<WorkspaceRegistry>,
    Json(mut runtimes): Json<Vec<ExecutionRuntime>>,
) -> Result<Json<Vec<RuntimeSettingsEntry>>, ApiError> {
    let mut ids = HashSet::new();
    for runtime in &mut runtimes {
        runtime.name = runtime.name.trim().into();
        runtime.program = runtime.program.trim().into();
        if !valid_runtime_id(&runtime.id) || !ids.insert(runtime.id.clone()) {
            return Err(CsError::validation(
                "运行时标识须唯一，以小写字母开头，最多 48 个小写字母、数字、连字符或下划线",
            )
            .into());
        }
        if runtime.name.is_empty() || runtime.program.is_empty() || runtime.program.contains('\0') {
            return Err(CsError::validation("请填写运行时名称和有效的可执行文件").into());
        }
        validate_process_options(&runtime.args, &runtime.env)?;
    }
    let existing = state.primary_store.execution_runtimes().await?;
    let in_use = runtime_usage(&registry.snapshot().await).await?;
    if let Some(removed) = existing
        .iter()
        .find(|runtime| !ids.contains(&runtime.id) && in_use.contains(&runtime.id))
    {
        return Err(ApiError::bad_request(format!(
            "运行时“{}”正在被任务或工作流使用，不能移除",
            removed.name
        )));
    }
    state
        .primary_store
        .save_execution_runtimes(&runtimes)
        .await?;
    Ok(Json(
        runtimes
            .into_iter()
            .map(|runtime| {
                let used = in_use.contains(&runtime.id);
                RuntimeSettingsEntry::new(runtime, used)
            })
            .collect(),
    ))
}

async fn runtime_usage(workspaces: &Workspaces) -> CsResult<HashSet<String>> {
    let mut used = HashSet::new();
    for state in workspaces.values() {
        for job in state.store.list_jobs(None, None).await? {
            if let Some(runtime_id) = job.execution.and_then(|execution| execution.runtime_id) {
                used.insert(runtime_id);
            }
        }
        for workflow in state.store.list_workflows().await? {
            for step in workflow.steps {
                if let Some(runtime_id) = step.execution.and_then(|execution| execution.runtime_id)
                {
                    used.insert(runtime_id);
                }
            }
        }
    }
    Ok(used)
}

/// Runtime identifiers keep the strict slug rules: they appear in stored
/// settings and agent payloads, unlike workspace names which may be
/// human-friendly.
pub(crate) fn valid_runtime_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id.as_bytes()[0].is_ascii_lowercase()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

pub(crate) fn validate_process_options(args: &[String], env: &Labels) -> CsResult<()> {
    if args.len() > 128
        || args
            .iter()
            .any(|arg| arg.len() > 4096 || arg.contains('\0'))
    {
        return Err(CsError::validation(
            "参数最多 128 项，每项最多 4096 字节且不能包含 NUL",
        ));
    }
    let mut seen = HashSet::new();
    if env.len() > 128
        || env.iter().any(|(name, value)| {
            let upper = name.to_ascii_uppercase();
            let mut bytes = name.bytes();
            !bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || !seen.insert(upper.clone())
                || matches!(
                    upper.as_str(),
                    "CS_AGENT_TOKEN"
                        | "CS_ADMIN_USERNAME"
                        | "CS_ADMIN_PASSWORD"
                        | "CS_SCRIPT_PUBLISH_TOKEN"
                )
                || value.len() > 4096
                || value.contains('\0')
        })
    {
        return Err(CsError::validation(
            "环境变量名称须有效、不重复且不能使用系统凭据变量；最多 128 项，每项值最多 4096 字节",
        ));
    }
    Ok(())
}
