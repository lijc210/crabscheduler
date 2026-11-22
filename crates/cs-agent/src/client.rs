use std::time::Duration;

use cs_core::api::{
    AgentRegisterRequest, AgentRegisterResponse, HeartbeatRequest, PollRequest, PollResponse,
    TaskAssignment, TaskResultRequest,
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
) -> anyhow::Result<Vec<TaskAssignment>> {
    let response = client
        .post(endpoint(server_url, "/api/v1/agent/poll"))
        .json(&PollRequest { agent_id, capacity })
        .send()
        .await?;
    let body: PollResponse = ensure_success(response).await?.json().await?;
    Ok(body.tasks)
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
