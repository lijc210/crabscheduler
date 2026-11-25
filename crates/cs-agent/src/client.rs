use std::time::Duration;

use cs_core::api::{
    AgentRegisterRequest, AgentRegisterResponse, HeartbeatRequest, PollRequest, PollResponse,
    TaskResultRequest,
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
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(Into::into)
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

pub async fn heartbeat(client: &Client, server_url: &str, agent_id: Uuid) -> anyhow::Result<()> {
    let response = client
        .post(endpoint(server_url, "/api/v1/agent/heartbeat"))
        .json(&HeartbeatRequest { agent_id })
        .send()
        .await?;
    ensure_success(response).await?;
    Ok(())
}

pub async fn poll(
    client: &Client,
    server_url: &str,
    agent_id: Uuid,
    capacity: i64,
    ready_releases: Option<Vec<String>>,
) -> anyhow::Result<PollResponse> {
    let response = client
        .post(endpoint(server_url, "/api/v1/agent/poll"))
        .json(&PollRequest {
            agent_id,
            capacity,
            ready_releases,
        })
        .send()
        .await?;
    Ok(ensure_success(response).await?.json().await?)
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
