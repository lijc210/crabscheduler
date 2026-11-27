use std::collections::BTreeMap;
use std::collections::HashSet;

use axum::{extract::State, Json};
use cs_core::{model::JobNotification, CsError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    error::ApiError,
    webhooks::{self, Webhook},
    AppState,
};

#[derive(Deserialize, utoipa::ToSchema)]
pub(super) struct WebhookInput {
    id: Option<Uuid>,
    name: String,
    url: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(super) struct WebhookOption {
    id: Uuid,
    name: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/settings/webhooks",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Configured webhooks, including header values", body = [Webhook]))
)]
pub(super) async fn list(State(state): State<AppState>) -> Result<Json<Vec<Webhook>>, ApiError> {
    Ok(Json(
        webhooks::list(&state.primary_store)
            .await
            .map_err(CsError::internal)?,
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/webhooks",
    tag = "Jobs",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Webhook choices available to jobs", body = [WebhookOption]))
)]
pub(super) async fn options(
    State(state): State<AppState>,
) -> Result<Json<Vec<WebhookOption>>, ApiError> {
    Ok(Json(
        webhooks::list(&state.primary_store)
            .await
            .map_err(CsError::internal)?
            .into_iter()
            .map(|hook| WebhookOption {
                id: hook.id,
                name: hook.name,
            })
            .collect(),
    ))
}

#[utoipa::path(
    put,
    path = "/api/v1/settings/webhooks",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    request_body = [WebhookInput],
    responses((status = 200, description = "Saved webhook configuration", body = [Webhook]), (status = 400, description = "Invalid webhook configuration"))
)]
pub(super) async fn save(
    State(state): State<AppState>,
    Json(input): Json<Vec<WebhookInput>>,
) -> Result<Json<Vec<Webhook>>, ApiError> {
    if input.len() > 50 {
        return Err(ApiError::bad_request("最多配置 50 个 Webhook"));
    }
    let existing: HashSet<_> = webhooks::list(&state.primary_store)
        .await
        .map_err(CsError::internal)?
        .into_iter()
        .map(|hook| hook.id)
        .collect();
    let mut used = HashSet::new();
    let mut hooks = Vec::with_capacity(input.len());
    for entry in input {
        let name = entry.name.trim().to_owned();
        let url = entry.url.trim().to_owned();
        if name.is_empty()
            || name.chars().count() > 100
            || url.len() > 4096
            || webhooks::validate_url(&url).is_err()
        {
            return Err(ApiError::bad_request(
                "请输入 1–100 字符的名称和有效的公网 HTTP(S) 地址（不能包含登录凭据或片段）",
            ));
        }
        let headers = validate_headers(&entry.headers)?;
        if entry
            .id
            .is_some_and(|id| !existing.contains(&id) || !used.insert(id))
        {
            return Err(ApiError::bad_request(
                "Webhook 标识不存在或重复，请重新加载后再保存",
            ));
        }
        hooks.push(Webhook {
            id: entry.id.unwrap_or_else(Uuid::new_v4),
            name,
            url,
            headers,
        });
    }
    sqlx::query("UPDATE runtime_settings SET webhooks = ? WHERE id = 1")
        .bind(serde_json::to_string(&hooks).map_err(CsError::internal)?)
        .execute(&state.primary_store.pool)
        .await
        .map_err(CsError::internal)?;
    Ok(Json(hooks))
}

fn validate_headers(
    headers: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, ApiError> {
    use reqwest::header::HeaderName;

    if headers.len() > 50
        || headers
            .iter()
            .map(|(name, value)| name.len() + value.len())
            .sum::<usize>()
            > 32 * 1024
    {
        return Err(ApiError::bad_request(
            "每个 Webhook 最多配置 50 个请求头，总大小不能超过 32 KiB",
        ));
    }
    let mut seen = HashSet::new();
    let mut normalized_headers = BTreeMap::new();
    for (name, value) in headers {
        let parsed = HeaderName::from_bytes(name.trim().as_bytes())
            .map_err(|_| ApiError::bad_request("请求头名称不符合 HTTP 规范"))?;
        let normalized_name = parsed.as_str();
        if !seen.insert(normalized_name.to_owned()) {
            return Err(ApiError::bad_request("请求头名称不能重复（忽略大小写）"));
        }
        if matches!(
            normalized_name,
            "host"
                | "content-length"
                | "transfer-encoding"
                | "connection"
                | "keep-alive"
                | "proxy-authenticate"
                | "proxy-authorization"
                | "te"
                | "trailer"
                | "upgrade"
                | "content-type"
        ) {
            return Err(ApiError::bad_request(format!(
                "请求头 {normalized_name} 由 HTTP 客户端管理或不允许自定义"
            )));
        }
        reqwest::header::HeaderValue::from_str(value)
            .map_err(|_| ApiError::bad_request(format!("请求头 {normalized_name} 的值无效")))?;
        normalized_headers.insert(normalized_name.to_owned(), value.clone());
    }
    Ok(normalized_headers)
}

pub(crate) async fn validate_job_notification(
    state: &AppState,
    notification: &JobNotification,
) -> Result<(), ApiError> {
    let events: HashSet<_> = notification.events.iter().collect();
    if events.is_empty() || events.len() != notification.events.len() {
        return Err(ApiError::bad_request(
            "请选择至少一个回调事件，且不要重复选择",
        ));
    }
    if !webhooks::list(&state.primary_store)
        .await
        .map_err(CsError::internal)?
        .iter()
        .any(|hook| hook.id == notification.webhook_id)
    {
        return Err(ApiError::bad_request("所选 Webhook 不存在"));
    }
    Ok(())
}
