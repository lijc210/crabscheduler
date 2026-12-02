use std::time::Duration;

use cs_core::api::{
    AgentContactRequest, AgentContactResponse, AgentLogPushRequest, AgentLogPushResponse,
    AgentRegisterRequest, AgentRegisterResponse, AgentReleaseReport, AgentRunLogPushRequest,
    AgentRunLogPushResponse, HeartbeatRequest, HeartbeatResponse, PollRequest, PollResponse,
    TaskResultRequest, AGENT_POLL_INTERVAL_HEADER, MAX_AGENT_POLL_INTERVAL_SECS,
};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::{Client, Response};
use uuid::Uuid;

pub fn build(token: &str) -> anyhow::Result<Client> {
    let mut headers = HeaderMap::new();
    headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| anyhow::anyhow!("agent token contains invalid header characters"))?,
    );

    Client::builder()
        .default_headers(headers)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("cs-agent/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(Into::into)
}

pub async fn workspace_ids(client: &Client, server_url: &str) -> anyhow::Result<Vec<String>> {
    let response = client
        .get(endpoint(server_url, "/api/v1/agent/workspaces"))
        .send()
        .await?;
    Ok(ensure_success(response).await?.json().await?)
}

pub async fn contact(
    client: &Client,
    server_url: &str,
    request: &AgentContactRequest,
) -> anyhow::Result<AgentContactResponse> {
    let response = client
        .post(endpoint(server_url, "/api/v1/agent/contact"))
        .json(request)
        .send()
        .await?;
    Ok(ensure_success(response).await?.json().await?)
}

/// Push one batch from the dedicated log stream that a console opened.
pub async fn push_logs(
    client: &Client,
    server_url: &str,
    request: &AgentLogPushRequest,
) -> anyhow::Result<AgentLogPushResponse> {
    let response = client
        .post(endpoint(server_url, "/api/v1/agent/logs"))
        .json(request)
        .send()
        .await?;
    Ok(ensure_success(response).await?.json().await?)
}

/// Push the live output of one running execution.
pub async fn push_run_logs(
    client: &Client,
    server_url: &str,
    request: &AgentRunLogPushRequest,
) -> anyhow::Result<AgentRunLogPushResponse> {
    let response = client
        .post(endpoint(server_url, "/api/v1/agent/run-logs"))
        .json(request)
        .send()
        .await?;
    Ok(ensure_success(response).await?.json().await?)
}

pub async fn register(
    client: &Client,
    server_url: &str,
    request: &AgentRegisterRequest,
) -> anyhow::Result<Uuid> {
    let response = client
        .post(endpoint(server_url, "/api/v1/agent/register"))
        .json(request)
        .send()
        .await?;
    let body: AgentRegisterResponse = ensure_success(response).await?.json().await?;
    Ok(body.agent_id)
}

pub async fn heartbeat(
    client: &Client,
    server_url: &str,
    agent_id: Uuid,
    releases: AgentReleaseReport,
) -> anyhow::Result<(PollResponse, Option<Duration>)> {
    let response = client
        .post(endpoint(server_url, "/api/v1/agent/heartbeat"))
        .json(&HeartbeatRequest { agent_id, releases })
        .send()
        .await?;
    let response = ensure_success(response).await?;
    let interval = poll_interval(&response);
    let current_release = if response.status() == reqwest::StatusCode::NO_CONTENT {
        None
    } else {
        Some(response.json::<HeartbeatResponse>().await?.pending_release)
    };
    Ok((
        PollResponse {
            tasks: Vec::new(),
            pending_release: None,
            current_release,
        },
        interval,
    ))
}

pub async fn poll(
    client: &Client,
    server_url: &str,
    agent_id: Uuid,
    capacity: i64,
    releases: AgentReleaseReport,
) -> anyhow::Result<(PollResponse, Option<Duration>)> {
    let response = client
        .post(endpoint(server_url, "/api/v1/agent/poll"))
        .json(&PollRequest {
            agent_id,
            capacity,
            releases,
        })
        .send()
        .await?;
    let response = ensure_success(response).await?;
    let interval = poll_interval(&response);
    Ok((response.json().await?, interval))
}

fn poll_interval(response: &Response) -> Option<Duration> {
    let secs = response
        .headers()
        .get(AGENT_POLL_INTERVAL_HEADER)?
        .to_str()
        .ok()?
        .parse()
        .ok()?;
    (1..=MAX_AGENT_POLL_INTERVAL_SECS)
        .contains(&secs)
        .then(|| Duration::from_secs(secs))
}

pub(crate) async fn download(
    client: &Client,
    server_url: &str,
    path: &str,
    limit: usize,
) -> anyhow::Result<Vec<u8>> {
    let mut response = ensure_success(client.get(endpoint(server_url, path)).send().await?).await?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(
            chunk.len() <= limit - bytes.len(),
            "release response exceeds size limit"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub async fn submit_result(
    client: &Client,
    server_url: &str,
    result: &TaskResultRequest,
) -> anyhow::Result<()> {
    let response = client
        .post(endpoint(server_url, "/api/v1/agent/runs/result"))
        .json(result)
        .send()
        .await?;
    ensure_success(response).await?;
    Ok(())
}

fn endpoint(server_url: &str, path: &str) -> String {
    format!("{}{}", server_url.trim_end_matches('/'), path)
}

async fn ensure_success(response: Response) -> anyhow::Result<Response> {
    if response.status().is_success() {
        return Ok(response);
    }

    let status = response.status();
    let body = response
        .text()
        .await
        .unwrap_or_else(|_| "<unreadable body>".to_owned());
    anyhow::bail!("server returned {status}: {body}")
}
