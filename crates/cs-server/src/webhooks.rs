use std::collections::BTreeMap;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::time::{Duration, Instant};

use anyhow::{ensure, Context};
use chrono::{DateTime, SecondsFormat, Utc};
use cs_core::api::Page;
use cs_core::model::{WebhookDeliveryDetail, WebhookDeliveryOutcome, WebhookDeliverySummary};
use cs_core::{CsError, CsResult};
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue},
    redirect::Policy,
    Url,
};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite};
use uuid::Uuid;

use crate::{AppState, Store};

/// How a destination wants the notification encoded.
///
/// `Json` is also the historical format: without a custom template the built-in
/// payload keeps its original shape byte for byte.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum BodyFormat {
    #[default]
    Json,
    Form,
    Text,
}

impl BodyFormat {
    fn content_type(self) -> &'static str {
        match self {
            Self::Json => "application/json",
            Self::Form => "application/x-www-form-urlencoded",
            Self::Text => "text/plain; charset=utf-8",
        }
    }

    /// Make a value safe to splice into a template. JSON needs the value
    /// quoted-safe (so `"body":"{message}"` stays valid when the message
    /// contains a quote or a newline), form needs percent-encoding, and plain
    /// text takes the value verbatim.
    fn escape(self, value: &str) -> String {
        match self {
            Self::Json => serde_json::to_string(value)
                .ok()
                .and_then(|quoted| {
                    quoted
                        .strip_prefix('"')
                        .and_then(|rest| rest.strip_suffix('"'))
                        .map(str::to_owned)
                })
                .unwrap_or_default(),
            Self::Form => url::form_urlencoded::byte_serialize(value.as_bytes()).collect(),
            Self::Text => value.to_owned(),
        }
    }
}

#[derive(Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct Webhook {
    pub id: Uuid,
    pub name: String,
    pub url: String,
    /// Header values may use the same `{placeholder}` syntax as the body.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Request body template. `None` keeps the built-in notification JSON, so
    /// destinations configured before templates existed see no change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Encoding for [`Webhook::body`]; ignored (treated as JSON) without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<BodyFormat>,
    /// Paused destinations keep their queued deliveries but send nothing.
    /// Absent on older records means enabled.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

impl Webhook {
    fn format(&self) -> BodyFormat {
        if self.body.is_none() {
            return BodyFormat::Json;
        }
        self.content_type.unwrap_or_default()
    }
}

/// Resolves placeholders against the notification payload.
///
/// A placeholder must name its source: `{body.message}` reads `message` from
/// the event payload, and `{body.run.id}` walks nested objects. A name without
/// the `body.` prefix is not a placeholder at all, so it stays verbatim — that
/// keeps a receiver's own `{braces}` intact and makes a typo visible.
/// Fields added to the payload later are reachable without touching this file.
struct TemplateContext<'a> {
    payload: &'a serde_json::Value,
}

impl<'a> TemplateContext<'a> {
    fn new(payload: &'a serde_json::Value) -> Self {
        Self { payload }
    }

    fn field(&self, name: &str) -> Option<String> {
        let path = name.strip_prefix("body.")?;
        let mut value = self.payload;
        for segment in path.split('.') {
            if segment.is_empty() {
                return None;
            }
            value = value.get(segment)?;
        }
        Some(match value {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Null => String::new(),
            other => other.to_string(),
        })
    }
}

/// Replace `{identifier}` placeholders. Only `{` followed by a name and `}`
/// counts, so the braces of a JSON body (`{"body":"{message}"}`) stay literal
/// instead of being parsed as one giant placeholder. Dots are allowed inside a
/// name for paths such as `{body.run.id}`.
fn render(template: &str, context: &TemplateContext<'_>, format: BodyFormat) -> String {
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'{' {
            let start = index + 1;
            let mut end = start;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'.')
            {
                end += 1;
            }
            if end > start && end < bytes.len() && bytes[end] == b'}' {
                let name = &template[start..end];
                match context.field(name) {
                    Some(value) => out.push_str(&format.escape(&value)),
                    // Unknown names stay verbatim: a receiver may want its own
                    // brace syntax, and silently dropping it would corrupt it.
                    None => out.push_str(&template[index..=end]),
                }
                index = end + 1;
                continue;
            }
        }
        let ch = template[index..]
            .chars()
            .next()
            .expect("index is on a character boundary");
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

/// Render a header value. Header values cannot contain line breaks, so any
/// CR/LF a message brings along is folded to a space instead of failing the
/// delivery at send time.
fn render_header(template: &str, context: &TemplateContext<'_>) -> String {
    render(template, context, BodyFormat::Text).replace(['\r', '\n'], " ")
}

/// Render headers and body for one delivery.
fn prepare(
    hook: &Webhook,
    payload: &serde_json::Value,
) -> (BTreeMap<String, String>, String, BodyFormat) {
    let context = TemplateContext::new(payload);
    let headers = hook
        .headers
        .iter()
        .map(|(name, value)| (name.clone(), render_header(value, &context)))
        .collect();
    let format = hook.format();
    let body = match &hook.body {
        Some(template) => render(template, &context, format),
        None => serde_json::to_string(payload).unwrap_or_default(),
    };
    (headers, body, format)
}

pub(crate) fn default_enabled() -> bool {
    true
}

pub(crate) async fn list(store: &Store) -> anyhow::Result<Vec<Webhook>> {
    let raw: String = sqlx::query_scalar("SELECT webhooks FROM runtime_settings WHERE id = 1")
        .fetch_one(&store.pool)
        .await?;
    Ok(serde_json::from_str(&raw)?)
}

pub(crate) fn validate_url(raw: &str) -> anyhow::Result<Url> {
    let url = Url::parse(raw)?;
    ensure!(matches!(url.scheme(), "http" | "https"));
    ensure!(url.username().is_empty() && url.password().is_none() && url.fragment().is_none());
    match url.host().context("missing host")? {
        url::Host::Ipv4(ip) => ensure!(public_ip(ip.into())),
        url::Host::Ipv6(ip) => ensure!(public_ip(ip.into())),
        url::Host::Domain(host) => {
            let host = host.trim_end_matches('.');
            ensure!(
                host.contains('.') && !host.ends_with(".localhost") && !host.ends_with(".local")
            );
        }
    }
    Ok(url)
}

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && a != 0
                && a < 224
                && !(a == 100 && (64..128).contains(&b))
                && !(a == 192 && b == 0 && c <= 2)
                && !(a == 192 && b == 88 && c == 99)
                && !(a == 198 && (18..=19).contains(&b))
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..0x4000).contains(&a)
                && !(a == 0x2001 && (b < 0x0200 || b == 0x0db8))
                && a != 0x2002
                && a != 0x3fff
        }
    }
}

/// How many attempts the outbox makes before giving up.
const MAX_ATTEMPTS: i64 = 3;
/// Response bytes kept for the console. Enough to read a receiver's error
/// message, small enough that a large HTML error page is not stored per try.
const RESPONSE_EXCERPT_BYTES: usize = 1024;
/// Request bodies are documented to be at most 8 KiB; the cap only guards
/// against a template plus a long message growing the history unexpectedly.
const MAX_STORED_BODY_BYTES: usize = 16 * 1024;
/// Same cap for the streams inside the payload copy a history row keeps. The
/// request itself carries the full text; only the stored copy is shortened,
/// otherwise a chatty script would grow the table to hundreds of MB.
const MAX_STORED_FIELD_BYTES: usize = 16 * 1024;
/// Lines of the relevant stream that make up `message`. A chat receiver shows
/// the end of a log anyway, and the end is where a failure explains itself.
const MESSAGE_LINES: usize = 50;
/// One of those lines can still be huge (minified JSON, a base64 blob), so the
/// line window gets a byte cap as well.
const MAX_MESSAGE_BYTES: usize = 4 * 1024;
/// Rows kept per workspace. The oldest rows are trimmed on every insert so an
/// operator who never opens the page still cannot grow the database forever.
const MAX_DELIVERIES_PER_WORKSPACE: i64 = 1000;

/// Outcome of one delivery attempt, including what the receiver answered.
///
/// A non-2xx response is a failed attempt rather than a transport error: the
/// status code and body excerpt are exactly what the console needs to explain
/// a rejected callback.
#[derive(Debug, Default)]
pub(crate) struct SendAttempt {
    status: Option<u16>,
    error: Option<String>,
    response: Option<String>,
}

impl SendAttempt {
    fn succeeded(status: u16, response: Option<String>) -> Self {
        Self {
            status: Some(status),
            error: None,
            response,
        }
    }

    fn failed(error: impl Into<String>) -> Self {
        Self {
            status: None,
            error: Some(error.into()),
            response: None,
        }
    }

    fn is_success(&self) -> bool {
        self.error.is_none()
    }
}

async fn send(
    url: String,
    headers: BTreeMap<String, String>,
    body: String,
    format: BodyFormat,
) -> SendAttempt {
    match try_send(&url, &headers, &body, format).await {
        Ok(attempt) => attempt,
        Err(err) => SendAttempt::failed(format!("{err:#}")),
    }
}

async fn try_send(
    url: &str,
    headers: &BTreeMap<String, String>,
    body: &str,
    format: BodyFormat,
) -> anyhow::Result<SendAttempt> {
    let url = validate_url(url).map_err(|_| anyhow::anyhow!("invalid destination"))?;
    let timeout = Duration::from_secs(10);
    let mut builder = reqwest::Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .timeout(timeout);
    if let Some(url::Host::Domain(host)) = url.host() {
        let addresses: Vec<SocketAddr> = tokio::time::timeout(
            timeout,
            tokio::net::lookup_host((host, url.port_or_known_default().context("missing port")?)),
        )
        .await
        .context("DNS timeout")?
        .map_err(|_| anyhow::anyhow!("DNS lookup failed"))?
        .collect();
        ensure!(
            !addresses.is_empty() && addresses.iter().all(|addr| public_ip(addr.ip())),
            "destination resolves to a non-public address"
        );
        builder = builder.resolve_to_addrs(host, &addresses);
    }
    let mut header_map = HeaderMap::new();
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes()).context("invalid header name")?;
        let value = HeaderValue::from_str(value).context("invalid header value")?;
        header_map.insert(name, value);
    }
    // The body encoding owns this header; a stored duplicate would be ambiguous.
    header_map.remove(reqwest::header::CONTENT_TYPE);
    let response = builder
        .build()?
        .post(url)
        .headers(header_map)
        .header(reqwest::header::CONTENT_TYPE, format.content_type())
        .body(body.to_owned())
        .send()
        .await
        .map_err(|err| err.without_url())?;
    let status = response.status().as_u16();
    let excerpt = read_excerpt(response, RESPONSE_EXCERPT_BYTES).await;
    let excerpt = (!excerpt.is_empty()).then_some(excerpt);
    if (200..300).contains(&status) {
        Ok(SendAttempt::succeeded(status, excerpt))
    } else {
        Ok(SendAttempt {
            status: Some(status),
            error: Some(format!("receiver returned HTTP {status}")),
            response: excerpt,
        })
    }
}

/// Read at most `limit` bytes of the response body. The whole body is never
/// buffered: a destination could otherwise hand a large page on every retry.
async fn read_excerpt(mut response: reqwest::Response, limit: usize) -> String {
    let mut buffer = Vec::new();
    while buffer.len() < limit {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = limit - buffer.len();
                buffer.extend_from_slice(&chunk[..remaining.min(chunk.len())]);
                if chunk.len() >= remaining {
                    break;
                }
            }
            _ => break,
        }
    }
    String::from_utf8_lossy(&buffer).trim().to_owned()
}

/// One-off delivery from the console: sends a synthetic "test" event so the
/// operator can verify a destination before saving it. Validation errors keep
/// their real message (unlike queued deliveries) so the reason is actionable.
pub(crate) async fn test_send(
    url: String,
    headers: BTreeMap<String, String>,
    body: Option<String>,
    content_type: Option<BodyFormat>,
) -> anyhow::Result<()> {
    validate_url(&url)?;
    let now = chrono::Utc::now();
    let payload = serde_json::json!({
        "eventId": format!("test:{}", Uuid::new_v4()),
        "workspaceId": serde_json::Value::Null,
        "runId": serde_json::Value::Null,
        "event": "test",
        "status": serde_json::Value::Null,
        "title": "CrabScheduler 测试通知",
        "message": "这是一条测试通知：地址、请求头与模板都能正常渲染。",
        "output": "",
        "stderr": "",
        "error": "",
        "scriptPath": "demo.sh",
        // 合成事件也给出示例时间，模板里的 {body.startedAt} / {body.finishedAt}
        // 在「测试发送」时才有东西可渲染。
        "startedAt": (now - chrono::Duration::seconds(1)).to_rfc3339(),
        "finishedAt": now.to_rfc3339(),
        "sentAt": now.to_rfc3339(),
    });
    let hook = Webhook {
        id: Uuid::nil(),
        name: String::new(),
        url,
        headers,
        body,
        content_type,
        enabled: true,
    };
    let (headers, body, format) = prepare(&hook, &payload);
    let attempt = send(hook.url, headers, body, format).await;
    if let Some(err) = attempt.error {
        anyhow::bail!(err);
    }
    Ok(())
}

/// Run one delivery worker per workspace. A timed lease also recovers claims after a restart.
///
/// The handle is returned so an edited workspace can retire the worker that
/// still carries the previous name and script root.
pub fn spawn(state: AppState, workspace: String) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match deliver_next(&state.store, &state.primary_store, &workspace, send).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(err) => tracing::warn!(%workspace, %err, "webhook queue unavailable"),
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
}

async fn deliver_next<F>(
    store: &Store,
    primary: &Store,
    workspace: &str,
    send: impl FnOnce(String, BTreeMap<String, String>, String, BodyFormat) -> F,
) -> anyhow::Result<bool>
where
    F: Future<Output = SendAttempt>,
{
    let pool = &store.pool;
    let ws = store.ws()?;
    let ready: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM webhook_outbox WHERE workspace_id = ? AND available_at <= strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
    )
    .bind(ws)
    .fetch_one(pool).await?;
    if !ready {
        return Ok(false);
    }
    sqlx::query("DELETE FROM webhook_outbox WHERE workspace_id = ? AND attempts >= 3 AND available_at <= strftime('%Y-%m-%dT%H:%M:%fZ', 'now')")
        .bind(ws)
        .execute(pool).await?;
    let item: Option<(i64, String, String, i64)> = sqlx::query_as(
        "UPDATE webhook_outbox SET attempts = attempts + 1,
            available_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '+60 seconds')
         WHERE id = (SELECT id FROM webhook_outbox
                     WHERE workspace_id = ? AND available_at <= strftime('%Y-%m-%dT%H:%M:%fZ', 'now') AND attempts < 3
                     ORDER BY available_at, id LIMIT 1)
         RETURNING id, webhook_id, payload, attempts",
    )
    .bind(ws)
    .fetch_optional(pool)
    .await?;
    let Some((id, hook_id, raw, attempts)) = item else {
        return Ok(false);
    };
    let mut payload: serde_json::Value = serde_json::from_str(&raw)?;
    payload["workspaceId"] = workspace.into();
    payload["eventId"] = format!(
        "{}:{}",
        payload["runId"].as_str().unwrap_or_default(),
        payload["event"].as_str().unwrap_or_default()
    )
    .into();
    let event = payload["event"].as_str().unwrap_or_default().to_owned();
    // 工作流通知的事件参数里是 `workflowRunId`；两种都当作执行记录 id。
    let run_id = payload["runId"]
        .as_str()
        .or_else(|| payload["workflowRunId"].as_str())
        .map(str::to_owned);

    // 事件参数只有机器字段，没有正文：`title` 与 `message` 由服务端在投递前
    // 现拼，自定义模板写 `{"title":"{body.title}","body":"{body.message}"}` 就是
    // 一条完整通知。output / stderr / error 保留脚本原文，供只想取某一路的模板用。
    // 开始事件还没有结果，正文保持空串（而不是"查不到就不注入"）：既让占位符
    // 渲染为空、不漏出字面量，也避免重试时才补上执行结果、把开始通知变成完成通知。
    let detail = match (event.as_str(), run_id.as_deref()) {
        ("started", _) | (_, None) => RunDetail::default(),
        (_, Some(id)) => RunDetail::load(store, id).await,
    };
    payload["title"] = summary(&payload).into();
    payload["message"] = notification_body(&payload, &detail).into();
    payload["output"] = detail.output.clone().into();
    payload["stderr"] = detail.stderr.clone().into();
    payload["error"] = detail.error.clone().into();
    // 脚本路径在排队时就写进执行记录了，所以开始事件也能给——它说的是
    // "这次跑的是哪个脚本"，不是执行结果。工作流事件没有脚本，留空串。
    payload["scriptPath"] = script_path(store, run_id.as_deref()).await.into();

    let hook: anyhow::Result<Option<Webhook>> = async {
        let catalog = list(primary).await?;
        let webhook_id = Uuid::parse_str(&hook_id)?;
        Ok(catalog.into_iter().find(|hook| hook.id == webhook_id))
    }
    .await;
    let attempt = match hook {
        // A paused destination holds its queued deliveries: the retry budget
        // is untouched and the item backs off, so re-enabling delivers the
        // original payload instead of dropping it. Nothing was sent, so no
        // history row is written.
        Ok(Some(hook)) if !hook.enabled => {
            tracing::info!(%workspace, webhook = %hook_id, delivery = id, "webhook paused; delivery held");
            sqlx::query(
                "UPDATE webhook_outbox SET attempts = attempts - 1,
                    available_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '+60 seconds')
                 WHERE id = ? AND attempts = ?",
            )
            .bind(id)
            .bind(attempts)
            .execute(pool)
            .await?;
            return Ok(false);
        }
        Ok(Some(hook)) => {
            let (headers, body, format) = prepare(&hook, &payload);
            let started = Instant::now();
            let attempt = send(hook.url.clone(), headers.clone(), body.clone(), format).await;
            let outcome = if attempt.is_success() {
                WebhookDeliveryOutcome::Succeeded
            } else if attempts >= MAX_ATTEMPTS {
                WebhookDeliveryOutcome::Exhausted
            } else {
                WebhookDeliveryOutcome::Failed
            };
            let record = DeliveryRecord {
                workspace_id: ws,
                webhook_id: hook.id,
                webhook_name: &hook.name,
                url: &hook.url,
                event: &event,
                run_id: run_id.as_deref(),
                outcome,
                status_code: attempt.status,
                error: attempt.error.as_deref(),
                response: attempt.response.as_deref(),
                attempts,
                duration_ms: elapsed_ms(started),
                content_type: format.content_type(),
                headers: &headers,
                body: &body,
                payload: &payload,
            };
            if let Err(err) = record_delivery(pool, &record).await {
                tracing::warn!(%workspace, delivery = id, %err, "webhook delivery history unavailable");
            }
            attempt
        }
        // Deleting a destination also stops its pending deliveries. The row is
        // still recorded so "why did no notification arrive" has an answer.
        Ok(None) => {
            tracing::info!(%workspace, webhook = %hook_id, delivery = id, "webhook deleted; delivery skipped");
            let record = DeliveryRecord {
                workspace_id: ws,
                webhook_id: Uuid::parse_str(&hook_id).unwrap_or_default(),
                webhook_name: "（已删除的回调）",
                url: "",
                event: &event,
                run_id: run_id.as_deref(),
                outcome: WebhookDeliveryOutcome::Skipped,
                status_code: None,
                error: Some("回调在投递前被删除"),
                response: None,
                attempts,
                duration_ms: 0,
                content_type: BodyFormat::Json.content_type(),
                headers: &BTreeMap::new(),
                body: "",
                payload: &payload,
            };
            if let Err(err) = record_delivery(pool, &record).await {
                tracing::warn!(%workspace, delivery = id, %err, "webhook delivery history unavailable");
            }
            // Treated as handled so the queue item is dropped.
            SendAttempt::default()
        }
        Err(err) => SendAttempt::failed(format!("{err:#}")),
    };
    if let Some(err) = &attempt.error {
        tracing::warn!(%workspace, %hook_id, delivery = id, attempts, error = %err, "webhook delivery failed");
    }
    if attempt.is_success() || attempts >= MAX_ATTEMPTS {
        sqlx::query("DELETE FROM webhook_outbox WHERE id = ? AND attempts = ?")
            .bind(id)
            .bind(attempts)
            .execute(pool)
            .await?;
    } else {
        sqlx::query("UPDATE webhook_outbox SET available_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?) WHERE id = ? AND attempts = ?")
            .bind(if attempts == 1 { "+5 seconds" } else { "+30 seconds" })
            .bind(id).bind(attempts).execute(pool).await?;
    }
    Ok(true)
}

/// One row of 回调记录. References keep the insert allocation-free on the hot
/// path; the values are copied into SQLite immediately.
struct DeliveryRecord<'a> {
    workspace_id: i64,
    webhook_id: Uuid,
    webhook_name: &'a str,
    url: &'a str,
    event: &'a str,
    run_id: Option<&'a str>,
    outcome: WebhookDeliveryOutcome,
    status_code: Option<u16>,
    error: Option<&'a str>,
    response: Option<&'a str>,
    attempts: i64,
    duration_ms: i64,
    content_type: &'a str,
    headers: &'a BTreeMap<String, String>,
    body: &'a str,
    payload: &'a serde_json::Value,
}

async fn record_delivery(pool: &sqlx::SqlitePool, record: &DeliveryRecord<'_>) -> sqlx::Result<()> {
    let headers = serde_json::to_string(record.headers).unwrap_or_else(|_| "{}".to_owned());
    sqlx::query(
        "INSERT INTO webhook_deliveries (
            workspace_id, webhook_id, webhook_name, url, event, run_id, outcome,
            status_code, error, response, attempts, duration_ms, content_type,
            headers, body, payload, created_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(record.workspace_id)
    .bind(record.webhook_id.to_string())
    .bind(record.webhook_name)
    .bind(record.url)
    .bind(record.event)
    .bind(record.run_id)
    .bind(record.outcome.as_str())
    .bind(record.status_code.map(i64::from))
    .bind(record.error)
    .bind(record.response)
    .bind(record.attempts)
    .bind(record.duration_ms)
    .bind(record.content_type)
    .bind(headers)
    .bind(truncate(record.body, MAX_STORED_BODY_BYTES))
    .bind(stored_payload(record.payload))
    .bind(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true))
    .execute(pool)
    .await?;
    sqlx::query(
        "DELETE FROM webhook_deliveries
         WHERE workspace_id = ? AND id NOT IN (
             SELECT id FROM webhook_deliveries WHERE workspace_id = ? ORDER BY id DESC LIMIT ?
         )",
    )
    .bind(record.workspace_id)
    .bind(record.workspace_id)
    .bind(MAX_DELIVERIES_PER_WORKSPACE)
    .execute(pool)
    .await?;
    Ok(())
}

fn elapsed_ms(started: Instant) -> i64 {
    started.elapsed().as_millis().min(i64::MAX as u128) as i64
}

/// Cut a value at a byte limit without splitting a multi-byte character.
fn truncate(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Keep the **end** of a value. Failures explain themselves at the bottom of
/// the log, so the tail is more useful than the head when space is limited.
fn truncate_tail(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut start = text.len() - limit;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// The notification title: one readable line for the event.
///
/// The event payload carries machine fields only; without this a chat receiver
/// shows an empty title.
fn summary(payload: &serde_json::Value) -> String {
    let kind = if payload.get("workflowRunId").is_some() {
        "工作流"
    } else {
        "任务"
    };
    let name = payload["jobName"]
        .as_str()
        .or_else(|| payload["workflowName"].as_str())
        .unwrap_or_default();
    let state = match (
        payload["event"].as_str().unwrap_or_default(),
        payload["status"].as_str().unwrap_or_default(),
    ) {
        ("started", _) => "开始执行",
        (_, "succeeded") => "执行成功",
        (_, "timeout") => "执行超时",
        (_, "canceled") => "已取消",
        _ => "执行失败",
    };
    let mut message = if name.is_empty() {
        format!("{kind}{state}")
    } else {
        format!("{kind}「{name}」{state}")
    };
    if state != "开始执行" && state != "执行成功" {
        if let Some(code) = payload["exitCode"].as_i64() {
            message.push_str(&format!("（退出码 {code}）"));
        }
    }
    message
}

/// The notification body: the last [`MESSAGE_LINES`] lines of the stream that
/// explains this event — standard output when the run succeeded, standard error
/// when it failed.
///
/// A script may report a failure on stdout (or log progress on stderr), so an
/// empty preferred stream falls back to the other one, then to the failure
/// reason, instead of sending an empty body.
fn notification_body(payload: &serde_json::Value, detail: &RunDetail) -> String {
    let succeeded = payload["status"].as_str() == Some("succeeded");
    let (preferred, fallback) = if succeeded {
        (&detail.output, &detail.stderr)
    } else {
        (&detail.stderr, &detail.output)
    };
    for stream in [preferred, fallback, &detail.error] {
        let text = stream.trim();
        if !text.is_empty() {
            return truncate_tail(tail_lines(text, MESSAGE_LINES), MAX_MESSAGE_BYTES).to_owned();
        }
    }
    String::new()
}

/// Keep the last `limit` lines of a value.
fn tail_lines(text: &str, limit: usize) -> &str {
    let text = text.trim_end();
    let mut start = 0;
    let mut seen = 0;
    for (index, byte) in text.as_bytes().iter().enumerate().rev() {
        if *byte == b'\n' {
            seen += 1;
            if seen == limit {
                start = index + 1;
                break;
            }
        }
    }
    &text[start..]
}

/// The run's captured streams, read through [`Store::get_run`] — never from the
/// `job_runs` columns, which `finish_run` clears once the log file exists.
#[derive(Default)]
struct RunDetail {
    output: String,
    stderr: String,
    error: String,
}

impl RunDetail {
    /// A missing run (already pruned, or a workflow run id) simply means no
    /// detail; the payload still gets empty keys so a template renders nothing
    /// instead of leaking its own `{body.output}` into the message.
    async fn load(store: &Store, run_id: &str) -> Self {
        let parsed = Uuid::parse_str(run_id).ok();
        let run = match parsed {
            Some(id) => store.get_run(id).await.ok(),
            None => None,
        };
        let Some(run) = run else {
            return Self::default();
        };
        // 原文保留：`message` 只做截取，字段本身不裁剪。
        Self {
            output: run.output.unwrap_or_default(),
            stderr: run.stderr.unwrap_or_default(),
            error: run.error.unwrap_or_default(),
        }
    }
}

/// The script this run executed, as recorded on the run itself (a task's script
/// can be repointed later, and the notification should describe the run that
/// actually happened). Empty for workflow events, which have no script of their
/// own, and for runs already pruned.
async fn script_path(store: &Store, run_id: Option<&str>) -> String {
    let Some(run_id) = run_id else {
        return String::new();
    };
    let Ok(workspace_id) = store.ws() else {
        return String::new();
    };
    sqlx::query_scalar::<_, String>(
        "SELECT COALESCE(script_path, '') FROM job_runs WHERE workspace_id = ? AND id = ?",
    )
    .bind(workspace_id)
    .bind(run_id)
    .fetch_optional(&store.pool)
    .await
    .ok()
    .flatten()
    .unwrap_or_default()
}

/// The payload copy a history row keeps: still valid JSON, but every long
/// stream shortened to its tail. The request itself is sent in full.
fn stored_payload(payload: &serde_json::Value) -> String {
    let mut copy = payload.clone();
    for field in ["message", "output", "stderr", "error"] {
        let text = copy
            .get(field)
            .and_then(|value| value.as_str())
            .map(str::to_owned);
        let Some(text) = text else { continue };
        if text.len() > MAX_STORED_FIELD_BYTES {
            copy[field] = format!(
                "…（记录里只保留尾部 {MAX_STORED_FIELD_BYTES} 字节）\n{}",
                truncate_tail(&text, MAX_STORED_FIELD_BYTES)
            )
            .into();
        }
    }
    copy.to_string()
}

/// Filter for the 回调记录 list.
pub(crate) struct DeliveryFilter {
    pub outcome: Option<WebhookDeliveryOutcome>,
    pub webhook_id: Option<Uuid>,
    pub run_id: Option<String>,
    pub job_id: Option<Uuid>,
    pub limit: i64,
    pub offset: i64,
}

const DELIVERY_COLUMNS: &str = "webhook_deliveries.id, webhook_id, webhook_name, url, event, run_id, outcome, \
     status_code, webhook_deliveries.error AS error, attempts, webhook_deliveries.duration_ms AS duration_ms, \
     webhook_deliveries.created_at AS created_at";

/// The job name comes from the run this delivery belongs to, so history keeps
/// working after renames and workflow / test deliveries (no job run) show
/// nothing instead of being filtered out.
const DELIVERY_FROM: &str = "webhook_deliveries \
     LEFT JOIN job_runs ON job_runs.id = webhook_deliveries.run_id \
     LEFT JOIN jobs ON jobs.id = job_runs.job_id";

fn push_delivery_filters(qb: &mut QueryBuilder<'_, Sqlite>, filter: &DeliveryFilter) {
    if let Some(outcome) = filter.outcome {
        qb.push(" AND webhook_deliveries.outcome = ")
            .push_bind(outcome.as_str());
    }
    if let Some(webhook_id) = filter.webhook_id {
        qb.push(" AND webhook_deliveries.webhook_id = ")
            .push_bind(webhook_id.to_string());
    }
    if let Some(run_id) = &filter.run_id {
        // The console shows the 8-character prefix, so allow filtering by a
        // prefix; a full UUID still matches itself exactly.
        let escaped = run_id
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        qb.push(" AND webhook_deliveries.run_id LIKE ")
            .push_bind(format!("{escaped}%"))
            .push(" ESCAPE '\\'");
    }
    if let Some(job_id) = filter.job_id {
        qb.push(" AND run_id IN (SELECT id FROM job_runs WHERE job_id = ")
            .push_bind(job_id.to_string())
            .push(")");
    }
}

pub(crate) async fn list_deliveries(
    store: &Store,
    filter: &DeliveryFilter,
) -> CsResult<Page<WebhookDeliverySummary>> {
    let ws = store.ws()?;
    let mut count = QueryBuilder::<Sqlite>::new(
        "SELECT COUNT(*) FROM webhook_deliveries WHERE workspace_id = ",
    );
    count.push_bind(ws);
    push_delivery_filters(&mut count, filter);
    let total: i64 = count
        .build_query_scalar()
        .fetch_one(&store.pool)
        .await
        .map_err(db_err)?;

    let mut query = QueryBuilder::<Sqlite>::new(format!(
        "SELECT {DELIVERY_COLUMNS}, jobs.name AS job_name FROM {DELIVERY_FROM} WHERE webhook_deliveries.workspace_id = "
    ));
    query.push_bind(ws);
    push_delivery_filters(&mut query, filter);
    query
        .push(" ORDER BY webhook_deliveries.id DESC LIMIT ")
        .push_bind(filter.limit)
        .push(" OFFSET ")
        .push_bind(filter.offset);
    let rows = query.build().fetch_all(&store.pool).await.map_err(db_err)?;
    let items = rows
        .iter()
        .map(row_to_delivery_summary)
        .collect::<CsResult<Vec<_>>>()?;
    Ok(Page::new(items, total, filter.limit, filter.offset))
}

pub(crate) async fn get_delivery(store: &Store, id: i64) -> CsResult<WebhookDeliveryDetail> {
    let ws = store.ws()?;
    let row = sqlx::query(
        "SELECT webhook_deliveries.id, webhook_id, webhook_name, url, event, run_id, outcome,
                status_code, error, response, attempts, duration_ms, content_type, headers, body,
                payload, created_at, jobs.name AS job_name
         FROM webhook_deliveries
         LEFT JOIN job_runs ON job_runs.id = webhook_deliveries.run_id
         LEFT JOIN jobs ON jobs.id = job_runs.job_id
         WHERE webhook_deliveries.workspace_id = ? AND webhook_deliveries.id = ?",
    )
    .bind(ws)
    .bind(id)
    .fetch_optional(&store.pool)
    .await
    .map_err(db_err)?
    .ok_or_else(|| CsError::not_found("回调记录不存在"))?;
    let summary = row_to_delivery_summary(&row)?;
    let content_type: String = row.try_get("content_type").map_err(db_err)?;
    let headers: String = row.try_get("headers").map_err(db_err)?;
    let body: String = row.try_get("body").map_err(db_err)?;
    let payload: String = row.try_get("payload").map_err(db_err)?;
    Ok(WebhookDeliveryDetail {
        summary,
        content_type,
        headers: serde_json::from_str(&headers).unwrap_or_default(),
        body,
        payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null),
        response: row.try_get("response").map_err(db_err)?,
    })
}

fn row_to_delivery_summary(row: &SqliteRow) -> CsResult<WebhookDeliverySummary> {
    let webhook_id: String = row.try_get("webhook_id").map_err(db_err)?;
    let outcome: String = row.try_get("outcome").map_err(db_err)?;
    let status_code: Option<i64> = row.try_get("status_code").map_err(db_err)?;
    let created_at: String = row.try_get("created_at").map_err(db_err)?;
    Ok(WebhookDeliverySummary {
        id: row.try_get("id").map_err(db_err)?,
        webhook_id: Uuid::parse_str(&webhook_id).map_err(CsError::internal)?,
        webhook_name: row.try_get("webhook_name").map_err(db_err)?,
        url: row.try_get("url").map_err(db_err)?,
        event: row.try_get("event").map_err(db_err)?,
        run_id: row.try_get("run_id").map_err(db_err)?,
        job_name: row.try_get("job_name").map_err(db_err)?,
        outcome: WebhookDeliveryOutcome::from_str(&outcome).map_err(CsError::internal)?,
        status_code: status_code.map(|code| code as i32),
        error: row.try_get("error").map_err(db_err)?,
        attempts: row.try_get("attempts").map_err(db_err)?,
        duration_ms: row.try_get("duration_ms").map_err(db_err)?,
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|err| CsError::internal(err.to_string()))?
            .with_timezone(&Utc),
    })
}

fn db_err(err: sqlx::Error) -> CsError {
    CsError::internal(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unsuccessful_delivery_retries_with_the_same_event_id() {
        let primary = Store::connect("sqlite::memory:").await.unwrap();
        let scoped = Store::connect("sqlite::memory:")
            .await
            .unwrap()
            .with_workspace(1);
        let hook = Webhook {
            id: Uuid::new_v4(),
            name: "Alerts".into(),
            url: "https://example.com/hook".into(),
            headers: BTreeMap::from([
                ("Authorization".into(), "Bearer webhook-token".into()),
                ("X-Receiver-Key".into(), "receiver-secret".into()),
            ]),
            body: None,
            content_type: None,
            enabled: true,
        };
        sqlx::query("UPDATE runtime_settings SET webhooks = ? WHERE id = 1")
            .bind(serde_json::to_string(&[&hook]).unwrap())
            .execute(&primary.pool)
            .await
            .unwrap();
        let enqueue = || {
            sqlx::query("INSERT INTO webhook_outbox (workspace_id, webhook_id, payload, available_at) VALUES (1, ?, ?, '2000-01-01T00:00:00.000Z')")
            .bind(hook.id.to_string()).bind(r#"{"runId":"run-1","event":"failed","status":"timeout"}"#)
        };
        enqueue().execute(&scoped.pool).await.unwrap();
        let fail = |url: String,
                    headers: BTreeMap<String, String>,
                    body: String,
                    format: BodyFormat| async move {
            assert_eq!(url, "https://example.com/hook");
            assert_eq!(format, BodyFormat::Json);
            assert_eq!(
                headers.get("Authorization").map(String::as_str),
                Some("Bearer webhook-token")
            );
            assert_eq!(
                headers.get("X-Receiver-Key").map(String::as_str),
                Some("receiver-secret")
            );
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&body).unwrap(),
                serde_json::json!({
                    "eventId":"run-1:failed","workspaceId":"ops","runId":"run-1","event":"failed",
                    "status":"timeout","title":"任务执行超时","message":"","output":"","stderr":"",
                    "error":"","scriptPath":""
                })
            );
            SendAttempt {
                status: Some(500),
                error: Some("receiver returned HTTP 500".to_owned()),
                response: Some("boom".to_owned()),
            }
        };
        for attempt in 1..=3 {
            assert!(deliver_next(&scoped, &primary, "ops", fail).await.unwrap());
            assert!(!deliver_next(&scoped, &primary, "ops", fail).await.unwrap());
            let rows = sqlx::query("UPDATE webhook_outbox SET available_at = '2000-01-01T00:00:00.000Z' WHERE attempts = ?")
                .bind(attempt).execute(&scoped.pool).await.unwrap().rows_affected();
            assert_eq!(rows, u64::from(attempt < 3));
        }
        // 每次尝试都留一条记录：前两次还能重试，第三次已放弃。
        let history: Vec<(String, i64)> = sqlx::query_as(
            "SELECT outcome, attempts FROM webhook_deliveries WHERE workspace_id = 1 ORDER BY id",
        )
        .fetch_all(&scoped.pool)
        .await
        .unwrap();
        assert_eq!(
            history,
            vec![
                ("failed".to_owned(), 1),
                ("failed".to_owned(), 2),
                ("exhausted".to_owned(), 3)
            ]
        );
        // 事件参数里补了可读标题，模板的 {body.title} 才有内容。
        let stored: String =
            sqlx::query_scalar("SELECT payload FROM webhook_deliveries ORDER BY id LIMIT 1")
                .fetch_one(&scoped.pool)
                .await
                .unwrap();
        let stored: serde_json::Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(stored["title"], "任务执行超时");
        enqueue().execute(&scoped.pool).await.unwrap();
        assert!(deliver_next(&scoped, &primary, "ops", |_, _, _, _| async {
            SendAttempt {
                status: Some(200),
                error: None,
                response: Some("ok".to_owned()),
            }
        })
        .await
        .unwrap());
        assert!(!deliver_next(&scoped, &primary, "ops", fail).await.unwrap());
        let last: (String, Option<i64>, Option<String>) = sqlx::query_as(
            "SELECT outcome, status_code, response FROM webhook_deliveries ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&scoped.pool)
        .await
        .unwrap();
        assert_eq!(
            last,
            ("succeeded".to_owned(), Some(200), Some("ok".to_owned()))
        );
    }

    #[tokio::test]
    async fn paused_destinations_hold_deliveries_until_re_enabled() {
        let primary = Store::connect("sqlite::memory:").await.unwrap();
        let scoped = Store::connect("sqlite::memory:")
            .await
            .unwrap()
            .with_workspace(1);
        let hook = Webhook {
            id: Uuid::new_v4(),
            name: "Alerts".into(),
            url: "https://example.com/hook".into(),
            headers: BTreeMap::new(),
            body: None,
            content_type: None,
            enabled: false,
        };
        sqlx::query("UPDATE runtime_settings SET webhooks = ? WHERE id = 1")
            .bind(serde_json::to_string(&[&hook]).unwrap())
            .execute(&primary.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO webhook_outbox (workspace_id, webhook_id, payload, available_at) VALUES (1, ?, ?, '2000-01-01T00:00:00.000Z')")
            .bind(hook.id.to_string())
            .bind(r#"{"runId":"run-1","event":"failed"}"#)
            .execute(&scoped.pool)
            .await
            .unwrap();

        // While paused, nothing is sent and the item keeps its retry budget.
        assert!(!deliver_next(&scoped, &primary, "ops", |_, _, _, _| async {
            panic!("paused destinations must not receive deliveries");
        })
        .await
        .unwrap());
        let (attempts, available): (i64, String) = sqlx::query_as(
            "SELECT attempts, available_at FROM webhook_outbox WHERE webhook_id = ?",
        )
        .bind(hook.id.to_string())
        .fetch_one(&scoped.pool)
        .await
        .unwrap();
        assert_eq!(attempts, 0);
        assert!(available.as_str() > "2000-01-01T00:00:00.000Z");

        // Re-enabling resumes the held delivery with its original payload.
        sqlx::query("UPDATE runtime_settings SET webhooks = ? WHERE id = 1")
            .bind(
                serde_json::to_string(&[Webhook {
                    enabled: true,
                    ..hook.clone()
                }])
                .unwrap(),
            )
            .execute(&primary.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE webhook_outbox SET available_at = '2000-01-01T00:00:00.000Z'")
            .execute(&scoped.pool)
            .await
            .unwrap();
        assert!(deliver_next(&scoped, &primary, "ops", |_, _, _, _| async {
            SendAttempt::default()
        })
        .await
        .unwrap());
        // 暂停期间没有发送，因此不该留下历史记录；恢复后正常投递一条。
        let delivered: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM webhook_deliveries")
            .fetch_one(&scoped.pool)
            .await
            .unwrap();
        assert_eq!(delivered, 1);
        let remaining: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM webhook_outbox WHERE webhook_id = ?")
                .bind(hook.id.to_string())
                .fetch_one(&scoped.pool)
                .await
                .unwrap();
        assert_eq!(remaining, 0);
    }

    #[test]
    fn legacy_records_without_the_enabled_field_stay_enabled() {
        let hook: Webhook = serde_json::from_str(
            r#"{"id":"00000000-0000-0000-0000-000000000001","name":"legacy","url":"https://example.com/hook"}"#,
        )
        .unwrap();
        assert!(hook.enabled);
    }

    #[test]
    fn rejects_non_public_or_ambiguous_destinations() {
        for url in [
            "file:///tmp/config",
            "http://localhost",
            "http://127.1",
            "http://0xa9fea9fe",
            "http://10.0.0.1",
            "http://100.100.100.200",
            "http://[::ffff:127.0.0.1]",
            "http://[fd00::1]",
            "https://user@www.example.com/",
            "https://www.example.com/#fragment",
        ] {
            assert!(validate_url(url).is_err(), "{url}");
        }
        assert!(validate_url("https://hooks.example.com/receiver?key=value").is_ok());
    }

    fn sample(message: &str) -> serde_json::Value {
        serde_json::json!({
            "message": message,
            "event": "failed",
            "status": "timeout",
            "runId": "run-1",
            "workspaceId": "ops",
            "eventId": "run-1:failed",
            "sentAt": "2026-01-01T00:00:00Z",
        })
    }

    #[test]
    fn templates_escape_values_for_the_chosen_format() {
        let payload = sample("line1\nline2 \"quoted\"");
        let context = TemplateContext::new(&payload);
        let json = render(
            r#"{"body":"{body.message}","event":"{body.event}"}"#,
            &context,
            BodyFormat::Json,
        );
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert_eq!(parsed["body"], "line1\nline2 \"quoted\"");
        assert_eq!(parsed["event"], "failed");

        assert_eq!(
            render("body={body.message}&tag=all", &context, BodyFormat::Form),
            "body=line1%0Aline2+%22quoted%22&tag=all"
        );
        assert_eq!(
            render("{body.message}", &context, BodyFormat::Text),
            "line1\nline2 \"quoted\""
        );
    }

    #[test]
    fn paths_reach_any_payload_field_through_the_body_prefix() {
        let payload = serde_json::json!({
            "message": "boom",
            "run": { "id": "run-9", "attempt": 2 },
            "retried": false,
            "note": serde_json::Value::Null,
        });
        let context = TemplateContext::new(&payload);
        assert_eq!(render("{body.message}", &context, BodyFormat::Text), "boom");
        assert_eq!(render("{body.run.id}", &context, BodyFormat::Text), "run-9");
        assert_eq!(
            render("{body.run.attempt}", &context, BodyFormat::Text),
            "2"
        );
        assert_eq!(
            render("{body.retried}", &context, BodyFormat::Text),
            "false"
        );
        assert_eq!(render("[{body.note}]", &context, BodyFormat::Text), "[]");
    }

    #[test]
    fn unknown_placeholders_stay_literal() {
        let payload = serde_json::json!({});
        let context = TemplateContext::new(&payload);
        assert_eq!(
            render(r#"{"a":"{unknown}"}"#, &context, BodyFormat::Json),
            r#"{"a":"{unknown}"}"#
        );
        assert_eq!(
            render("{body.missing}", &context, BodyFormat::Text),
            "{body.missing}"
        );
        // 不带 body. 前缀的旧短名不再是占位符，按原文保留。
        assert_eq!(render("{message}", &context, BodyFormat::Text), "{message}");
        assert_eq!(
            render("{{double}}", &context, BodyFormat::Text),
            "{{double}}"
        );
    }

    #[test]
    fn title_summarizes_each_event() {
        let started =
            serde_json::json!({"event":"started","status":"running","jobName":"error.sh"});
        assert_eq!(summary(&started), "任务「error.sh」开始执行");
        let succeeded = serde_json::json!({"event":"succeeded","status":"succeeded","jobName":"test.sh","exitCode":0});
        assert_eq!(summary(&succeeded), "任务「test.sh」执行成功");
        let failed = serde_json::json!({"event":"failed","status":"failed","jobName":"error.sh","exitCode":1});
        assert_eq!(summary(&failed), "任务「error.sh」执行失败（退出码 1）");
        let timeout = serde_json::json!({"event":"failed","status":"timeout","jobName":"backup"});
        assert_eq!(summary(&timeout), "任务「backup」执行超时");
        let workflow = serde_json::json!({
            "event":"failed","status":"failed","workflowName":"发布","workflowRunId":"w-1"
        });
        assert_eq!(summary(&workflow), "工作流「发布」执行失败");
    }

    #[test]
    fn body_takes_the_tail_of_the_stream_that_explains_the_event() {
        let detail = RunDetail {
            output: "step 1\nstep 2\n".into(),
            stderr: "division by zero".into(),
            error: "exit status 1".into(),
        };
        let failed = serde_json::json!({"event":"failed","status":"failed","jobName":"error.sh"});
        // 失败取标准错误：这才是失败原因所在。
        assert_eq!(notification_body(&failed, &detail), "division by zero");
        let succeeded =
            serde_json::json!({"event":"succeeded","status":"succeeded","jobName":"demo"});
        // 成功取标准输出，末尾空行不算内容。
        assert_eq!(notification_body(&succeeded, &detail), "step 1\nstep 2");
        // 脚本把错误只打到 stdout（或只字未打）时不能发出空正文。
        let only_stdout = RunDetail {
            output: "boom on stdout".into(),
            ..RunDetail::default()
        };
        assert_eq!(notification_body(&failed, &only_stdout), "boom on stdout");
        let only_reason = RunDetail {
            error: "任务执行超时".into(),
            ..RunDetail::default()
        };
        assert_eq!(notification_body(&failed, &only_reason), "任务执行超时");
        assert_eq!(notification_body(&failed, &RunDetail::default()), "");
    }

    #[test]
    fn body_keeps_the_last_lines_of_a_long_log() {
        let lines: Vec<String> = (1..=120).map(|line| format!("line {line}")).collect();
        let detail = RunDetail {
            output: lines.join("\n") + "\n",
            ..RunDetail::default()
        };
        let succeeded =
            serde_json::json!({"event":"succeeded","status":"succeeded","jobName":"demo"});
        let body = notification_body(&succeeded, &detail);
        let kept: Vec<&str> = body.lines().collect();
        assert_eq!(kept.len(), MESSAGE_LINES);
        assert_eq!(kept.first().copied(), Some("line 71"));
        assert_eq!(kept.last().copied(), Some("line 120"));
        // 行数不是唯一的上限：单行极长时再按字节截尾。
        let wide = RunDetail {
            output: "x".repeat(MAX_MESSAGE_BYTES * 2),
            ..RunDetail::default()
        };
        assert_eq!(
            notification_body(&succeeded, &wide).len(),
            MAX_MESSAGE_BYTES
        );
    }

    #[test]
    fn stored_payload_keeps_the_tail_of_a_long_stream() {
        let payload = serde_json::json!({
            "title": "任务「demo」执行失败",
            "message": "short",
            "output": "y".repeat(MAX_STORED_FIELD_BYTES + 10),
            "stderr": "",
        });
        let stored: serde_json::Value =
            serde_json::from_str(&stored_payload(&payload)).expect("valid JSON");
        // 记录副本仍可解析，短字段不动，长字段留尾部并标明已截断。
        assert_eq!(stored["message"], "short");
        assert_eq!(stored["stderr"], "");
        let output = stored["output"].as_str().unwrap();
        assert!(output.starts_with("…（记录里只保留尾部"));
        assert!(output.len() < MAX_STORED_FIELD_BYTES + 100);
        assert!(output.ends_with(&"y".repeat(64)));
    }

    #[tokio::test]
    async fn notification_body_carries_the_run_output() {
        use std::cell::RefCell;
        use std::rc::Rc;

        let primary = Store::connect("sqlite::memory:").await.unwrap();
        let scoped = Store::connect("sqlite::memory:")
            .await
            .unwrap()
            .with_workspace(1);
        let hook = Webhook {
            id: Uuid::new_v4(),
            name: "Chat".into(),
            url: "https://example.com/hook".into(),
            headers: BTreeMap::new(),
            // 两个占位符：标题 + 正文，Apprise 这类接收端只认这两个字段。
            body: Some(r#"{"title":"{body.title}","body":"{body.message}"}"#.into()),
            content_type: Some(BodyFormat::Json),
            enabled: true,
        };
        sqlx::query("UPDATE runtime_settings SET webhooks = ? WHERE id = 1")
            .bind(serde_json::to_string(&[&hook]).unwrap())
            .execute(&primary.pool)
            .await
            .unwrap();
        let job_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO jobs (workspace_id, id, name, command, schedule_kind, created_at, updated_at, notification) \
             VALUES (1, ?, 'demo', './demo.sh', 'cron', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', ?)",
        )
        .bind(job_id.to_string())
        .bind(serde_json::json!({
            "webhooks": [{"webhookId": hook.id.to_string(), "events": ["failed"]}]
        }).to_string())
        .execute(&scoped.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO job_runs (workspace_id, id, job_id, status, trigger, queued_at, started_at, script_path) \
             VALUES (1, ?, ?, 'running', 'schedule', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', 'demo.sh')",
        )
        .bind(run_id.to_string())
        .bind(job_id.to_string())
        .execute(&scoped.pool)
        .await
        .unwrap();
        // 结束后的执行记录把日志搬进了文件，`job_runs.output` 是 NULL：
        // 正文必须从日志文件读，读列只会拿到空串。
        scoped
            .seed_run_log(
                run_id,
                Some("stdout line"),
                Some("exit status 1"),
                Some("division by zero"),
            )
            .await
            .unwrap();
        // 走真实的 `queue_run_webhook` 触发器入队：事件参数由 SQL 拼，服务端只补正文。
        sqlx::query(
            "UPDATE job_runs SET status = 'failed', exit_code = 1, \
             finished_at = '2026-01-01T00:00:09.000Z' WHERE id = ?",
        )
        .bind(run_id.to_string())
        .execute(&scoped.pool)
        .await
        .unwrap();
        let queued: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM webhook_outbox")
            .fetch_one(&scoped.pool)
            .await
            .unwrap();
        assert_eq!(queued, 1, "触发器应把这次状态变化入队");
        let sent = Rc::new(RefCell::new(String::new()));
        let captured = Rc::clone(&sent);
        assert!(
            deliver_next(&scoped, &primary, "ops", move |_, _, body, _| {
                let captured = Rc::clone(&captured);
                async move {
                    *captured.borrow_mut() = body;
                    SendAttempt::succeeded(200, None)
                }
            })
            .await
            .unwrap()
        );
        let body: serde_json::Value = serde_json::from_str(&sent.borrow()).unwrap();
        assert_eq!(body["title"], "任务「demo」执行失败（退出码 1）");
        // 失败取标准错误的末 50 行；原文仍完整地留在 output / stderr 字段里。
        assert_eq!(body["body"], "division by zero");
        let stored: String =
            sqlx::query_scalar("SELECT payload FROM webhook_deliveries ORDER BY id DESC LIMIT 1")
                .fetch_one(&scoped.pool)
                .await
                .unwrap();
        let stored: serde_json::Value = serde_json::from_str(&stored).unwrap();
        assert_eq!(stored["scriptPath"], "demo.sh");
        // 开始/结束时间来自事件参数（触发器写入），服务端不改写。
        assert_eq!(stored["startedAt"], "2026-01-01T00:00:00.000Z");
        assert_eq!(stored["finishedAt"], "2026-01-01T00:00:09.000Z");
        assert_eq!(stored["status"], "failed");
        assert_eq!(stored["exitCode"], 1);
        assert_eq!(stored["output"], "stdout line");
        assert_eq!(stored["stderr"], "division by zero");
        assert_eq!(stored["error"], "exit status 1");
    }

    #[test]
    fn output_keeps_the_tail_on_a_char_boundary() {
        assert_eq!(truncate_tail("0123456789", 4), "6789");
        assert_eq!(truncate_tail("short", 10), "short");
        // `ab中文` 共 8 字节，切在第 4 字节会落在「中」中间，必须退到「文」。
        assert_eq!(truncate_tail("ab中文", 4), "文");
    }

    #[test]
    fn header_templates_fold_line_breaks() {
        let payload = sample("a\nb");
        let context = TemplateContext::new(&payload);
        assert_eq!(render_header("x-{body.message}", &context), "x-a b");
    }

    #[test]
    fn no_template_keeps_the_builtin_payload() {
        let hook = Webhook {
            id: Uuid::nil(),
            name: "legacy".into(),
            url: "https://example.com/hook".into(),
            headers: BTreeMap::from([("X-Trace".into(), "{body.eventId}".into())]),
            body: None,
            content_type: Some(BodyFormat::Form),
            enabled: true,
        };
        let payload = serde_json::json!({"eventId":"e","message":"m"});
        let (headers, body, format) = prepare(&hook, &payload);
        assert_eq!(format, BodyFormat::Json, "正文为空时编码必须回落到 JSON");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            payload
        );
        assert_eq!(headers.get("X-Trace").map(String::as_str), Some("e"));
    }

    #[tokio::test]
    async fn delivery_filter_matches_a_run_id_prefix() {
        let store = Store::connect("sqlite::memory:")
            .await
            .unwrap()
            .with_workspace(1);
        let full_id = "0123abcd-1111-2222-3333-444444444444";
        let headers = BTreeMap::new();
        let payload = serde_json::json!({});
        for (event, run_id) in [("succeeded", Some(full_id)), ("started", None)] {
            record_delivery(
                &store.pool,
                &DeliveryRecord {
                    workspace_id: 1,
                    webhook_id: Uuid::nil(),
                    webhook_name: "hook",
                    url: "https://example.com/hook",
                    event,
                    run_id,
                    outcome: WebhookDeliveryOutcome::Succeeded,
                    status_code: Some(200),
                    error: None,
                    response: None,
                    attempts: 1,
                    duration_ms: 1,
                    content_type: "application/json",
                    headers: &headers,
                    body: "{}",
                    payload: &payload,
                },
            )
            .await
            .unwrap();
        }

        let page = list_deliveries(
            &store,
            &DeliveryFilter {
                outcome: None,
                webhook_id: None,
                run_id: Some("0123ABCD".into()),
                job_id: None,
                limit: 25,
                offset: 0,
            },
        )
        .await
        .unwrap();
        assert_eq!(page.total, 1, "prefix match must be case-insensitive");
        assert_eq!(page.items[0].run_id.as_deref(), Some(full_id));

        let page = list_deliveries(
            &store,
            &DeliveryFilter {
                outcome: None,
                webhook_id: None,
                run_id: Some("%".into()),
                job_id: None,
                limit: 25,
                offset: 0,
            },
        )
        .await
        .unwrap();
        assert_eq!(page.total, 0, "a literal % must not become a wildcard");
    }

    #[tokio::test]
    async fn deliveries_show_and_filter_the_job_name() {
        let store = Store::connect("sqlite::memory:")
            .await
            .unwrap()
            .with_workspace(1);
        let job = Uuid::new_v4();
        let other = Uuid::new_v4();
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        for (id, name) in [(job, "backup"), (other, "deploy")] {
            sqlx::query("INSERT INTO jobs (id, name, command, schedule_kind, created_at, updated_at) VALUES (?, ?, '', 'cron', ?, ?)")
                .bind(id.to_string())
                .bind(name)
                .bind(&now)
                .bind(&now)
                .execute(&store.pool)
                .await
                .unwrap();
        }
        let headers = BTreeMap::new();
        let payload = serde_json::json!({});
        for (job_id, name) in [(job, "backup-run"), (other, "deploy-run")] {
            sqlx::query(
                "INSERT INTO job_runs (id, job_id, status, trigger, queued_at) VALUES (?, ?, 'succeeded', 'cron', ?)",
            )
            .bind(name)
            .bind(job_id.to_string())
            .bind(&now)
            .execute(&store.pool)
            .await
            .unwrap();
            record_delivery(
                &store.pool,
                &DeliveryRecord {
                    workspace_id: 1,
                    webhook_id: Uuid::nil(),
                    webhook_name: "hook",
                    url: "https://example.com/hook",
                    event: "succeeded",
                    run_id: Some(name),
                    outcome: WebhookDeliveryOutcome::Succeeded,
                    status_code: Some(200),
                    error: None,
                    response: None,
                    attempts: 1,
                    duration_ms: 1,
                    content_type: "application/json",
                    headers: &headers,
                    body: "{}",
                    payload: &payload,
                },
            )
            .await
            .unwrap();
        }
        // 测试发送没有 run，任务名留空。
        record_delivery(
            &store.pool,
            &DeliveryRecord {
                workspace_id: 1,
                webhook_id: Uuid::nil(),
                webhook_name: "hook",
                url: "https://example.com/hook",
                event: "test",
                run_id: None,
                outcome: WebhookDeliveryOutcome::Succeeded,
                status_code: Some(200),
                error: None,
                response: None,
                attempts: 1,
                duration_ms: 1,
                content_type: "application/json",
                headers: &headers,
                body: "{}",
                payload: &payload,
            },
        )
        .await
        .unwrap();

        let page = list_deliveries(
            &store,
            &DeliveryFilter {
                outcome: None,
                webhook_id: None,
                run_id: None,
                job_id: None,
                limit: 25,
                offset: 0,
            },
        )
        .await
        .unwrap();
        assert_eq!(page.total, 3);
        let names: Vec<_> = page
            .items
            .iter()
            .map(|item| item.job_name.clone())
            .collect();
        assert_eq!(
            names,
            vec![None, Some("deploy".into()), Some("backup".into())]
        );

        let filter = |job_id: Option<Uuid>| DeliveryFilter {
            outcome: None,
            webhook_id: None,
            run_id: None,
            job_id,
            limit: 25,
            offset: 0,
        };
        let page = list_deliveries(&store, &filter(Some(job))).await.unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].job_name.as_deref(), Some("backup"));
        // 已删除的任务不再匹配，但记录里的任务名仍显示当时查到的快照。
        sqlx::query("DELETE FROM jobs WHERE id = ?")
            .bind(other.to_string())
            .execute(&store.pool)
            .await
            .unwrap();
        let page = list_deliveries(&store, &filter(Some(other))).await.unwrap();
        assert_eq!(page.total, 0);
    }
}
