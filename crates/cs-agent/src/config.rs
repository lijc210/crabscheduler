use std::collections::BTreeMap;
use std::env::{self, VarError};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use clap::Parser;
use cs_core::api::MAX_AGENT_ACTIVE_RUNS;
use cs_core::model::Labels;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

use crate::logs::{CaptureLayer, LogBuffer};

#[derive(Debug, Clone, Parser)]
#[command(
    name = "crabscheduler-agent",
    version,
    about = "Crabscheduler executor node"
)]
pub struct Config {
    /// Base URL of the control plane.
    #[arg(long, env = "CS_SERVER_URL", default_value = "http://127.0.0.1:8080")]
    pub server_url: String,

    /// Root directory for persistent agent data, including the release cache.
    #[arg(long, env = "CS_AGENT_DATA_DIR", default_value = "data/agent")]
    pub data_dir: PathBuf,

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

    /// JSON array of scheduling labels, e.g. `["env=dev","zone=local"]`.
    #[arg(
        long,
        env = "CS_AGENT_LABELS",
        default_value = r#"["env=dev","zone=local"]"#
    )]
    pub labels: String,

    /// Tracing filter, e.g. `info` or `debug`.
    #[arg(long, env = "CS_LOG", default_value = "info")]
    pub log: String,
}

impl Config {
    /// Persistent local cache for managed script releases.
    pub fn release_dir(&self) -> PathBuf {
        self.data_dir.join("script-releases")
    }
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
        .unwrap_or_else(|_| "crabscheduler-agent".to_owned())
}

pub fn hostname() -> String {
    hostname::get()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "unknown".to_owned())
}

pub fn parse_labels(raw: &str) -> anyhow::Result<Labels> {
    let entries: Vec<String> = serde_json::from_str(raw).context(
        "CS_AGENT_LABELS must be a JSON array of strings, e.g. [\"env=dev\",\"zone=local\"]",
    )?;
    let mut labels = BTreeMap::new();
    for pair in entries {
        let pair = pair.trim();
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

/// Install the console + stdout subscriber and return the buffer that mirrors
/// every captured line for the control console.
pub fn init_tracing(level: &str) -> Arc<LogBuffer> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level));
    let buffer = Arc::new(LogBuffer::new());
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .with(CaptureLayer::new(Arc::clone(&buffer)))
        .init();
    buffer
}

#[cfg(test)]
mod tests {
    use super::parse_labels;

    #[test]
    fn parses_json_label_array() {
        let labels = parse_labels(r#"["env=dev","zone=local"]"#).unwrap();
        assert_eq!(labels.get("env").map(String::as_str), Some("dev"));
        assert_eq!(labels.get("zone").map(String::as_str), Some("local"));
    }

    #[test]
    fn rejects_non_json_label_format() {
        assert!(parse_labels("env=dev,zone=local").is_err());
    }
}
