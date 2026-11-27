use std::collections::HashSet;

use axum::{extract::State, Json};
use cs_core::api::{valid_workspace_id, ExecutionRuntime, ExecutionRuntimeOption};
use cs_core::model::Labels;
use cs_core::{CsError, CsResult};

use crate::{error::ApiError, state::AppState};

#[utoipa::path(
    get,
    path = "/api/v1/settings/execution-runtimes",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Configured execution runtimes", body = [ExecutionRuntime]))
)]
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<ExecutionRuntime>>, ApiError> {
    Ok(Json(state.primary_store.execution_runtimes().await?))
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
    responses((status = 200, description = "Saved execution runtimes", body = [ExecutionRuntime]))
)]
pub async fn save(
    State(state): State<AppState>,
    Json(mut runtimes): Json<Vec<ExecutionRuntime>>,
) -> Result<Json<Vec<ExecutionRuntime>>, ApiError> {
    let mut ids = HashSet::new();
    for runtime in &mut runtimes {
        runtime.name = runtime.name.trim().into();
        runtime.program = runtime.program.trim().into();
        if !valid_workspace_id(&runtime.id) || !ids.insert(runtime.id.clone()) {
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
    state
        .primary_store
        .save_execution_runtimes(&runtimes)
        .await?;
    Ok(Json(runtimes))
}

pub(super) fn validate_process_options(args: &[String], env: &Labels) -> CsResult<()> {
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
