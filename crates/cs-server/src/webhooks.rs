use std::collections::BTreeMap;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use anyhow::{ensure, Context};
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue},
    redirect::Policy,
    Url,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{AppState, Store};

#[derive(Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub(crate) struct Webhook {
    pub id: Uuid,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Paused destinations keep their queued deliveries but send nothing.
    /// Absent on older records means enabled.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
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

async fn send(
    url: String,
    headers: BTreeMap<String, String>,
    payload: serde_json::Value,
) -> anyhow::Result<()> {
    let url = validate_url(&url).map_err(|_| anyhow::anyhow!("invalid destination"))?;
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
        let value = HeaderValue::from_str(&value).context("invalid header value")?;
        header_map.insert(name, value);
    }
    let status = builder
        .build()?
        .post(url)
        .headers(header_map)
        .json(&payload)
        .send()
        .await
        .map_err(|err| err.without_url())?
        .status();
    ensure!(status.is_success(), "receiver returned HTTP {status}");
    Ok(())
}

/// One-off delivery from the console: sends a synthetic "test" event so the
/// operator can verify a destination before saving it. Validation errors keep
/// their real message (unlike queued deliveries) so the reason is actionable.
pub(crate) async fn test_send(
    url: String,
    headers: BTreeMap<String, String>,
) -> anyhow::Result<()> {
    validate_url(&url)?;
    let payload = serde_json::json!({
        "eventId": format!("test:{}", Uuid::new_v4()),
        "workspaceId": serde_json::Value::Null,
        "runId": serde_json::Value::Null,
        "event": "test",
        "status": serde_json::Value::Null,
        "message": "CrabScheduler Webhook 测试通知",
        "sentAt": chrono::Utc::now().to_rfc3339(),
    });
    send(url, headers, payload).await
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
    send: impl FnOnce(String, BTreeMap<String, String>, serde_json::Value) -> F,
) -> anyhow::Result<bool>
where
    F: Future<Output = anyhow::Result<()>>,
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
    let hook = async {
        let catalog = list(primary).await?;
        let webhook_id = Uuid::parse_str(&hook_id)?;
        Ok(catalog.into_iter().find(|hook| hook.id == webhook_id))
    }
    .await;
    let result = match hook {
        // A paused destination holds its queued deliveries: the retry budget
        // is untouched and the item backs off, so re-enabling delivers the
        // original payload instead of dropping it.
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
            async move {
                let mut payload: serde_json::Value = serde_json::from_str(&raw)?;
                payload["workspaceId"] = workspace.into();
                payload["eventId"] = format!(
                    "{}:{}",
                    payload["runId"].as_str().unwrap_or_default(),
                    payload["event"].as_str().unwrap_or_default()
                )
                .into();
                send(hook.url, hook.headers, payload).await
            }
            .await
        }
        // Deleting a destination also stops its pending deliveries.
        Ok(None) => Ok(()),
        Err(err) => Err(err),
    };
    if let Err(err) = &result {
        tracing::warn!(%workspace, %hook_id, delivery = id, attempts, %err, "webhook delivery failed");
    }
    if result.is_ok() || attempts >= 3 {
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
        let fail = |url: String, headers: BTreeMap<String, String>, body: serde_json::Value| async move {
            assert_eq!(url, "https://example.com/hook");
            assert_eq!(
                headers.get("Authorization").map(String::as_str),
                Some("Bearer webhook-token")
            );
            assert_eq!(
                headers.get("X-Receiver-Key").map(String::as_str),
                Some("receiver-secret")
            );
            assert_eq!(
                body,
                serde_json::json!({"eventId":"run-1:failed","workspaceId":"ops","runId":"run-1","event":"failed","status":"timeout"})
            );
            anyhow::bail!("mock receiver failed");
        };
        for attempt in 1..=3 {
            assert!(deliver_next(&scoped, &primary, "ops", fail).await.unwrap());
            assert!(!deliver_next(&scoped, &primary, "ops", fail).await.unwrap());
            let rows = sqlx::query("UPDATE webhook_outbox SET available_at = '2000-01-01T00:00:00.000Z' WHERE attempts = ?")
                .bind(attempt).execute(&scoped.pool).await.unwrap().rows_affected();
            assert_eq!(rows, u64::from(attempt < 3));
        }
        enqueue().execute(&scoped.pool).await.unwrap();
        assert!(
            deliver_next(&scoped, &primary, "ops", |_, _, _| async { Ok(()) })
                .await
                .unwrap()
        );
        assert!(!deliver_next(&scoped, &primary, "ops", fail).await.unwrap());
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
        assert!(!deliver_next(&scoped, &primary, "ops", |_, _, _| async {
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
        assert!(
            deliver_next(&scoped, &primary, "ops", |_, _, _| async { Ok(()) })
                .await
                .unwrap()
        );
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
}
