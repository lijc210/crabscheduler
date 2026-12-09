use std::collections::BTreeMap;
use std::collections::HashSet;

use axum::{extract::State, Extension, Json};
use cs_core::{
    model::{JobNotification, WebhookDefaults},
    CsError,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    error::ApiError,
    webhooks::{self, BodyFormat, Webhook},
    workspaces::{WorkspaceRegistry, Workspaces},
    AppState,
};

/// Upper bound for a custom body template. Notifications are short; this keeps
/// a runaway template from being stored and re-sent on every event.
const MAX_WEBHOOK_BODY_BYTES: usize = 8 * 1024;

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct WebhookInput {
    id: Option<Uuid>,
    name: String,
    url: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    /// Request body template; omit or send `null` to keep the built-in JSON.
    #[serde(default)]
    body: Option<String>,
    /// Encoding for [`WebhookInput::body`]; ignored when the body is empty.
    #[serde(default)]
    content_type: Option<BodyFormat>,
    #[serde(default = "crate::webhooks::default_enabled")]
    enabled: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(super) struct WebhookOption {
    id: Uuid,
    name: String,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct WebhookSettingsEntry {
    id: Uuid,
    name: String,
    url: String,
    headers: BTreeMap<String, String>,
    body: Option<String>,
    content_type: Option<BodyFormat>,
    in_use: bool,
    enabled: bool,
}

impl WebhookSettingsEntry {
    fn new(hook: Webhook, in_use: bool) -> Self {
        // A body always has an effective encoding; reporting it keeps the
        // console from showing "no format" for records saved before templates.
        let content_type = hook
            .content_type
            .or_else(|| hook.body.as_ref().map(|_| BodyFormat::Json));
        Self {
            id: hook.id,
            name: hook.name,
            url: hook.url,
            headers: hook.headers,
            body: hook.body,
            content_type,
            in_use,
            enabled: hook.enabled,
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/webhooks/defaults",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Default notification settings for new jobs and workflows", body = WebhookDefaults))
)]
pub(super) async fn get_defaults(
    State(state): State<AppState>,
) -> Result<Json<WebhookDefaults>, ApiError> {
    let raw: String =
        sqlx::query_scalar("SELECT webhook_defaults FROM runtime_settings WHERE id = 1")
            .fetch_one(&state.primary_store.pool)
            .await
            .map_err(CsError::internal)?;
    let defaults = serde_json::from_str(&raw).map_err(CsError::internal)?;
    Ok(Json(defaults))
}

#[utoipa::path(
    put,
    path = "/api/v1/settings/webhook-defaults",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    request_body = WebhookDefaults,
    responses((status = 200, description = "Updated default notification settings", body = WebhookDefaults), (status = 400, description = "Invalid default notification settings"))
)]
pub(super) async fn save_defaults(
    State(state): State<AppState>,
    Json(defaults): Json<WebhookDefaults>,
) -> Result<Json<WebhookDefaults>, ApiError> {
    validate_defaults(&state, &defaults).await?;
    sqlx::query("UPDATE runtime_settings SET webhook_defaults = ? WHERE id = 1")
        .bind(serde_json::to_string(&defaults).map_err(CsError::internal)?)
        .execute(&state.primary_store.pool)
        .await
        .map_err(CsError::internal)?;
    Ok(Json(defaults))
}

async fn validate_defaults(state: &AppState, defaults: &WebhookDefaults) -> Result<(), ApiError> {
    let hooks = webhooks::list(&state.primary_store)
        .await
        .map_err(CsError::internal)?;
    let mut seen = HashSet::new();
    for target in &defaults.webhooks {
        let events: HashSet<_> = target.events.iter().collect();
        if events.is_empty() || events.len() != target.events.len() {
            return Err(ApiError::bad_request(
                "每个默认通知须至少选择一个事件，且事件不能重复选择",
            ));
        }
        if !seen.insert(target.webhook_id) {
            return Err(ApiError::bad_request("同一个回调不能重复添加"));
        }
        if !hooks.iter().any(|hook| hook.id == target.webhook_id) {
            return Err(ApiError::bad_request("默认通知渠道不存在"));
        }
    }
    Ok(())
}

#[utoipa::path(
    get,
    path = "/api/v1/settings/webhooks",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Configured webhooks and usage, including header values", body = [WebhookSettingsEntry]))
)]
pub(super) async fn list(
    State(state): State<AppState>,
    Extension(registry): Extension<WorkspaceRegistry>,
) -> Result<Json<Vec<WebhookSettingsEntry>>, ApiError> {
    let in_use = webhook_usage(&state, &registry.snapshot().await).await?;
    let hooks = webhooks::list(&state.primary_store)
        .await
        .map_err(CsError::internal)?;
    Ok(Json(
        hooks
            .into_iter()
            .map(|hook| {
                let used = in_use.contains(&hook.id);
                WebhookSettingsEntry::new(hook, used)
            })
            .collect(),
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
    responses((status = 200, description = "Saved webhook configuration and usage", body = [WebhookSettingsEntry]), (status = 400, description = "Invalid webhook configuration"))
)]
pub(super) async fn save(
    State(state): State<AppState>,
    Extension(registry): Extension<WorkspaceRegistry>,
    Json(input): Json<Vec<WebhookInput>>,
) -> Result<Json<Vec<WebhookSettingsEntry>>, ApiError> {
    if input.len() > 50 {
        return Err(ApiError::bad_request("最多配置 50 个 Webhook"));
    }
    let existing_hooks = webhooks::list(&state.primary_store)
        .await
        .map_err(CsError::internal)?;
    let existing: HashSet<_> = existing_hooks.iter().map(|hook| hook.id).collect();
    let retained: HashSet<_> = input.iter().filter_map(|entry| entry.id).collect();
    let in_use = webhook_usage(&state, &registry.snapshot().await).await?;
    if let Some(removed) = existing_hooks
        .iter()
        .find(|hook| !retained.contains(&hook.id) && in_use.contains(&hook.id))
    {
        return Err(ApiError::bad_request(format!(
            "回调“{}”正在被任务、工作流或默认通知使用，不能移除",
            removed.name
        )));
    }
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
        let body = normalize_body(entry.body, entry.content_type)?;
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
            body,
            content_type: entry.content_type,
            enabled: entry.enabled,
        });
    }
    let mut tx = state
        .primary_store
        .pool
        .begin()
        .await
        .map_err(CsError::internal)?;
    let defaults_raw: String =
        sqlx::query_scalar("SELECT webhook_defaults FROM runtime_settings WHERE id = 1")
            .fetch_one(&mut *tx)
            .await
            .map_err(CsError::internal)?;
    let mut defaults: WebhookDefaults =
        serde_json::from_str(&defaults_raw).map_err(CsError::internal)?;
    let retained_ids: HashSet<_> = hooks.iter().map(|hook| hook.id).collect();
    let defaults_before = defaults.webhooks.len();
    defaults
        .webhooks
        .retain(|target| retained_ids.contains(&target.webhook_id));
    if defaults.webhooks.len() != defaults_before {
        sqlx::query("UPDATE runtime_settings SET webhook_defaults = ? WHERE id = 1")
            .bind(serde_json::to_string(&defaults).map_err(CsError::internal)?)
            .execute(&mut *tx)
            .await
            .map_err(CsError::internal)?;
    }
    sqlx::query("UPDATE runtime_settings SET webhooks = ? WHERE id = 1")
        .bind(serde_json::to_string(&hooks).map_err(CsError::internal)?)
        .execute(&mut *tx)
        .await
        .map_err(CsError::internal)?;
    tx.commit().await.map_err(CsError::internal)?;
    Ok(Json(
        hooks
            .into_iter()
            .map(|hook| {
                let used = in_use.contains(&hook.id);
                WebhookSettingsEntry::new(hook, used)
            })
            .collect(),
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct WebhookTestRequest {
    url: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    content_type: Option<BodyFormat>,
}

#[utoipa::path(
    post,
    path = "/api/v1/settings/webhooks/test",
    tag = "Settings",
    security(("ConsoleSession" = [])),
    request_body = WebhookTestRequest,
    responses(
        (status = 200, description = "Test notification delivered to the destination"),
        (status = 400, description = "Invalid destination or headers, or the receiver rejected the delivery")
    )
)]
pub(super) async fn test(
    Json(request): Json<WebhookTestRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let url = request.url.trim().to_owned();
    if url.len() > 4096 || webhooks::validate_url(&url).is_err() {
        return Err(ApiError::bad_request(
            "请输入有效的公网 HTTP(S) 地址（不能包含登录凭据或片段）",
        ));
    }
    let headers = validate_headers(&request.headers)?;
    let body = normalize_body(request.body, request.content_type)?;
    webhooks::test_send(url, headers, body, request.content_type)
        .await
        .map_err(|err| ApiError::bad_request(format!("测试发送失败：{err}")))?;
    Ok(Json(serde_json::json!({ "delivered": true })))
}

/// Trim a blank template down to `None` so "开关关掉" and "填了空字符串"
/// behave the same, then enforce the limits the delivery path relies on.
pub(crate) fn normalize_body(
    body: Option<String>,
    content_type: Option<BodyFormat>,
) -> Result<Option<String>, ApiError> {
    let body = body
        .map(|body| body.trim().to_owned())
        .filter(|body| !body.is_empty());
    if body
        .as_ref()
        .is_some_and(|body| body.len() > MAX_WEBHOOK_BODY_BYTES)
    {
        return Err(ApiError::bad_request(format!(
            "自定义请求体不能超过 {} KiB",
            MAX_WEBHOOK_BODY_BYTES / 1024
        )));
    }
    if body.is_none() && content_type.is_some_and(|format| format != BodyFormat::Json) {
        return Err(ApiError::bad_request(
            "填写自定义请求体后才能选择 JSON 之外的内容类型",
        ));
    }
    Ok(body)
}

async fn webhook_usage(
    state: &AppState,
    workspaces: &Workspaces,
) -> Result<HashSet<Uuid>, ApiError> {
    let mut used = HashSet::new();
    for workspace in workspaces.values() {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT json_extract(h.value, '$.webhookId') FROM jobs j, json_each(j.notification, '$.webhooks') h
             WHERE j.deleted_at IS NULL AND j.notification IS NOT NULL
             UNION SELECT json_extract(h.value, '$.webhookId') FROM workflows w, json_each(w.notification, '$.webhooks') h
             WHERE w.notification IS NOT NULL
             UNION SELECT json_extract(h.value, '$.webhookId') FROM workflow_runs r, json_each(r.notification, '$.webhooks') h
             WHERE r.status IN ('queued', 'running') AND r.notification IS NOT NULL
             UNION SELECT webhook_id FROM webhook_outbox",
        )
        .fetch_all(&workspace.store.pool)
        .await
        .map_err(CsError::internal)?;
        used.extend(
            ids.into_iter()
                .filter_map(|id| Uuid::parse_str(id.as_str()).ok()),
        );
    }
    let defaults_raw: String =
        sqlx::query_scalar("SELECT webhook_defaults FROM runtime_settings WHERE id = 1")
            .fetch_one(&state.primary_store.pool)
            .await
            .map_err(CsError::internal)?;
    let defaults: WebhookDefaults =
        serde_json::from_str(&defaults_raw).map_err(CsError::internal)?;
    used.extend(defaults.webhooks.iter().map(|target| target.webhook_id));
    Ok(used)
}

pub(crate) fn validate_headers(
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
    if notification.webhooks.is_empty() {
        return Err(ApiError::bad_request("请至少添加一个回调通知"));
    }
    let hooks = webhooks::list(&state.primary_store)
        .await
        .map_err(CsError::internal)?;
    let mut seen = HashSet::new();
    for target in &notification.webhooks {
        let events: HashSet<_> = target.events.iter().collect();
        if events.is_empty() || events.len() != target.events.len() {
            return Err(ApiError::bad_request(
                "每个回调通知须至少选择一个事件，且事件不能重复选择",
            ));
        }
        if !seen.insert(target.webhook_id) {
            return Err(ApiError::bad_request("同一个回调不能重复添加"));
        }
        if !hooks.iter().any(|hook| hook.id == target.webhook_id) {
            return Err(ApiError::bad_request("所选 Webhook 不存在"));
        }
    }
    Ok(())
}
