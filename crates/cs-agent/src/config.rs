use std::collections::BTreeMap;
use std::env::{self, VarError};
use std::path::PathBuf;

use anyhow::Context;
use clap::Parser;
use cs_core::api::MAX_AGENT_ACTIVE_RUNS;
use cs_core::model::Labels;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Clone, Parser)]
#[command(name = "cs-agent", version, about = "Crabscheduler executor node")]
pub struct Config {
    /// Comma-separated workspace IDs. Omit to connect to the server's default workspace.
    #[arg(long, env = "CS_AGENT_WORKSPACES", value_delimiter = ',')]
    pub workspaces: Vec<String>,

    /// Base URL of the control plane.
    #[arg(long, env = "CS_SERVER_URL", default_value = "http://127.0.0.1:8080")]
    pub server_url: String,

    /// Persistent local cache for managed script releases.
    #[arg(
        long,
        env = "CS_AGENT_RELEASE_DIR",
        default_value = "data/agent-script-releases"
    )]
    pub release_dir: PathBuf,

    /// Shared secret configured on the server.
    #[arg(
        long,
        env = "CS_AGENT_TOKEN",
        default_value = "dev-agent-token-change-me"
    )]
    pub token: String,

    /// Stable name for this node. Defaults to the hostname.
    #[arg(long, env = "CS_AGENT_NAME", default_value_t = default_agent_name())]
    pub name: String,

    /// Comma-separated scheduling labels, e.g. `env=dev,zone=local`.
    #[arg(long, env = "CS_AGENT_LABELS", default_value = "")]
    pub labels: String,

    /// Display label shown as-is in the console.
    #[arg(long, env = "CS_AGENT_LABEL", default_value = "")]
    pub label: String,

    /// Tracing filter, e.g. `info` or `debug`.
    #[arg(long, env = "CS_LOG", default_value = "info")]
    pub log: String,
}

pub fn capacity() -> anyhow::Result<usize> {
    Ok(unsigned_env("CS_AGENT_CAPACITY", 4)?.clamp(1, MAX_AGENT_ACTIVE_RUNS))
}

fn unsigned_env(name: &str, default: usize) -> anyhow::Result<usize> {
    match env::var(name) {
        Ok(raw) => raw
            .parse()
            .with_context(|| format!("{name} must be an unsigned integer")),
        Err(VarError::NotPresent) => Ok(default),
        Err(error) => Err(error).with_context(|| format!("could not read {name}")),
    }
}

fn default_agent_name() -> String {
    hostname::get()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "cs-agent".to_owned())
}

pub fn hostname() -> String {
    hostname::get()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "unknown".to_owned())
}

pub fn parse_labels(raw: &str) -> anyhow::Result<Labels> {
    let mut labels = BTreeMap::new();
    for pair in raw.split(',') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!("invalid label `{pair}`, expected key=value"))?;
        let key = key.trim();
        if key.is_empty() {
            anyhow::bail!("invalid label `{pair}`, key must not be empty");
        }
        labels.insert(key.to_owned(), value.trim().to_owned());
    }
    Ok(labels)
}

pub fn init_tracing(level: &str) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();
}
