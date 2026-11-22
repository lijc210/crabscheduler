use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use cs_agent::{client, config, executor};
use cs_core::api::{AgentRegisterRequest, TaskResultRequest};
use tokio::sync::Semaphore;
use tracing::{error, info, warn};
use uuid::Uuid;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let config = config::Config::parse();
    config::init_tracing(&config.log);

    let labels = config::parse_labels(&config.labels)?;
    let http = client::build(&config.token)?;

    let registration = AgentRegisterRequest {
        name: config.name.clone(),
        hostname: config::hostname(),
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        labels: labels.clone(),
        capacity: config.capacity.max(1) as i64,
    };

    let mut agent_id = register_with_retry(&http, &config, &registration).await?;
    info!(
        %agent_id,
        name = %config.name,
        hostname = %registration.hostname,
        os = %registration.os,
        arch = %registration.arch,
        capacity = config.capacity,
        "agent registered"
    );

    let semaphore = Arc::new(Semaphore::new(config.capacity.max(1)));
    let poll_interval = Duration::from_millis(config.poll_interval_ms.clamp(250, 60_000));
    let mut ticker = tokio::time::interval(poll_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("shutdown signal received, waiting for in-flight tasks");
                break;
            }
            _ = ticker.tick() => {}
        }

        let available = semaphore.available_permits();
        if available == 0 {
            // All slots are busy with long-running tasks; keep the node online.
            if let Err(err) = client::heartbeat(&http, &config.server_url, agent_id).await {
                warn!(error = %err, "heartbeat failed");
            }
            continue;
        }

        match client::poll(&http, &config.server_url, agent_id, available as i64).await {
            Ok(tasks) => {
                if tasks.is_empty() {
                    continue;
                }
                info!(count = tasks.len(), "received assignments");

                for task in tasks {
                    let permit = match semaphore.clone().try_acquire_owned() {
                        Ok(permit) => permit,
                        Err(_) => break,
                    };

                    let http = http.clone();
                    let server_url = config.server_url.clone();
                    tokio::spawn(async move {
                        let result = executor::execute(agent_id, &task).await;
                        if let Err(err) = report_result(&http, &server_url, &result).await {
                            error!(
                                run = %task.run_id,
                                error = %err,
                                "failed to report run result"
                            );
                        }
                        drop(permit);
                    });
                }
            }
            Err(err) => {
                warn!(error = %err, "poll failed, retrying shortly");
                // The server may have lost this agent (e.g. database reset).
                match client::register(&http, &config.server_url, &registration).await {
                    Ok(new_id) => agent_id = new_id,
                    Err(register_err) => {
                        warn!(error = %register_err, "re-registration failed");
                    }
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }

    Ok(())
}

async fn report_result(
    http: &reqwest::Client,
    server_url: &str,
    result: &TaskResultRequest,
) -> anyhow::Result<()> {
    let mut last_error = None;

    for attempt in 1..=3 {
        match client::submit_result(http, server_url, result).await {
            Ok(()) => return Ok(()),
            Err(err) => {
                warn!(
                    run = %result.run_id,
                    attempt,
                    error = %err,
                    "result submission failed"
                );
                last_error = Some(err);
                if attempt < 3 {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    Err(last_error.expect("at least one attempt was made"))
}

async fn register_with_retry(
    http: &reqwest::Client,
    config: &config::Config,
    registration: &AgentRegisterRequest,
) -> anyhow::Result<Uuid> {
    let mut delay = Duration::from_secs(1);

    loop {
        match client::register(http, &config.server_url, registration).await {
            Ok(agent_id) => return Ok(agent_id),
            Err(err) => {
                warn!(error = %err, retry_in = ?delay, "registration failed");
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {
                        anyhow::bail!("shutdown requested while registering");
                    }
                    _ = tokio::time::sleep(delay) => {}
                }
                delay = (delay * 2).min(Duration::from_secs(30));
            }
        }
    }
}
