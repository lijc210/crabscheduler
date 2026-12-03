use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use clap::Parser;
use cs_core::api::MAX_AGENT_ACTIVE_RUNS;
use cs_core::model::Labels;
use serde::Deserialize;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

use crate::logs::{CaptureLayer, LogBuffer};

/// Default configuration file, looked up in the working directory.
pub const CONFIG_FILE: &str = "cs-agent.toml";

/// Concurrency used when neither the file nor a flag sets it.
pub const DEFAULT_CAPACITY: usize = 8;

/// Everything the executor needs before it can register.
///
/// Values come from, in order of precedence: command-line flags, the TOML
/// configuration file, then built-in defaults. Environment variables are never
/// read, so the file is the single source of truth for every setting.
#[derive(Debug, Clone)]
pub struct Config {
    /// Base URL of the control plane.
    pub server_url: String,

    /// Root directory for persistent agent data, including the release cache.
    pub data_dir: PathBuf,

    /// Shared secret configured on the server.
    pub token: String,

    /// Stable name for this node. Defaults to the hostname.
    pub name: String,

    /// Scheduling labels, e.g. `["env=dev", "zone=local"]`.
    pub labels: Labels,

    /// Concurrency this node starts with; the server may adjust it later.
    pub capacity: usize,

    /// Hosts trusted to serve script releases over plaintext HTTP, e.g.
    /// `["crabscheduler-server"]`. `"*"` trusts every host. This is added to the
    /// default rule: HTTPS anywhere, plaintext only on loopback.
    pub allow_plaintext_release_hosts: Vec<String>,

    /// Tracing filter, e.g. `info` or `debug`.
    pub log: String,
}

impl Config {
    /// Resolve the configuration from the process arguments, then overlay the
    /// TOML file they point at.
    pub fn load() -> anyhow::Result<Self> {
        Self::resolve(Args::parse())
    }

    /// Same as [`Config::load`], from an explicit argument list.
    ///
    /// Tests and embedders use this to stay independent of the process
    /// environment; it panics on invalid input, like `clap` does.
    pub fn from_argv<I, T>(args: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        Self::resolve(Args::parse_from(args)).expect("invalid configuration")
    }

    fn resolve(args: Args) -> anyhow::Result<Self> {
        let explicit = args.config.is_some();
        let path = args.config.unwrap_or_else(|| PathBuf::from(CONFIG_FILE));
        let file = FileConfig::read(&path, explicit)?;

        // A JSON array from the flag wins over the TOML list.
        let labels = match args.labels {
            Some(raw) => parse_labels(&raw)?,
            None => match file.labels {
                Some(labels) => labels_from_list(labels)?,
                None => labels_from_list(default_labels())?,
            },
        };
        let capacity = args
            .capacity
            .or(file.capacity)
            .unwrap_or(DEFAULT_CAPACITY)
            .clamp(1, MAX_AGENT_ACTIVE_RUNS);

        Ok(Self {
            server_url: args
                .server_url
                .or(file.server_url)
                .unwrap_or_else(|| "http://127.0.0.1:8080".into()),
            data_dir: args
                .data_dir
                .or(file.data_dir)
                .unwrap_or_else(|| PathBuf::from("/data/crabscheduler-agent")),
            token: args
                .token
                .or(file.token)
                .unwrap_or_else(|| "dev-agent-token-change-me".into()),
            name: args.name.or(file.name).unwrap_or_else(default_agent_name),
            labels,
            capacity,
            allow_plaintext_release_hosts: match args.allow_plaintext_release_hosts {
                Some(raw) => parse_host_list(&raw)?,
                None => match file.allow_plaintext_release_hosts {
                    Some(hosts) => normalize_hosts(hosts),
                    None => default_plaintext_release_hosts(),
                },
            },
            log: args.log.or(file.log).unwrap_or_else(|| "info".into()),
        })
    }

    /// Persistent local cache for managed script releases.
    pub fn release_dir(&self) -> PathBuf {
        self.data_dir.join("script-releases")
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "crabscheduler-agent",
    version,
    about = "Crabscheduler executor node"
)]
struct Args {
    /// Path to the TOML configuration file.
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Base URL of the control plane.
    #[arg(long)]
    server_url: Option<String>,

    /// Root directory for persistent agent data.
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Shared secret configured on the server.
    #[arg(long)]
    token: Option<String>,

    /// Stable name for this node.
    #[arg(long)]
    name: Option<String>,

    /// JSON array of scheduling labels.
    #[arg(long)]
    labels: Option<String>,

    /// Concurrency capacity, 1–256.
    #[arg(long)]
    capacity: Option<usize>,

    /// JSON array of hosts trusted to serve script releases over plaintext HTTP.
    #[arg(long = "allow-plaintext-release-hosts", value_name = "JSON")]
    allow_plaintext_release_hosts: Option<String>,

    /// Tracing filter.
    #[arg(long)]
    log: Option<String>,
}

/// Shape of `cs-agent.toml`. Every key is optional so the file can carry only
/// what differs from the defaults.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    server_url: Option<String>,
    data_dir: Option<PathBuf>,
    token: Option<String>,
    name: Option<String>,
    labels: Option<Vec<String>>,
    capacity: Option<usize>,
    allow_plaintext_release_hosts: Option<Vec<String>>,
    log: Option<String>,
}

impl FileConfig {
    /// Read the file; a missing default is fine, a missing explicit path is not.
    fn read(path: &Path, explicit: bool) -> anyhow::Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound && !explicit => {
                return Ok(Self::default())
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                anyhow::bail!("configuration file {} not found", path.display())
            }
            Err(error) => {
                return Err(error).with_context(|| format!("could not read {}", path.display()));
            }
        };
        toml::from_str(&text).with_context(|| format!("invalid TOML in {}", path.display()))
    }
}

fn default_labels() -> Vec<String> {
    vec!["env=dev".to_owned(), "zone=local".to_owned()]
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

/// Hosts trusted for plaintext release sync when neither the file nor a flag
/// overrides it. Matches the server service name in `docker-compose.yml`.
pub fn default_plaintext_release_hosts() -> Vec<String> {
    vec!["crabscheduler-server".to_owned()]
}

/// Parse the JSON array form used by `--allow-plaintext-release-hosts`.
pub fn parse_host_list(raw: &str) -> anyhow::Result<Vec<String>> {
    let entries: Vec<String> = serde_json::from_str(raw).context(
        "--allow-plaintext-release-hosts must be a JSON array of strings, \
         e.g. [\"crabscheduler-server\"]",
    )?;
    Ok(normalize_hosts(entries))
}

/// Trim, lower-case and drop empty hosts so comparisons stay simple.
pub fn normalize_hosts(entries: Vec<String>) -> Vec<String> {
    entries
        .into_iter()
        .map(|host| host.trim().to_ascii_lowercase())
        .filter(|host| !host.is_empty())
        .collect()
}

pub fn parse_labels(raw: &str) -> anyhow::Result<Labels> {
    let entries: Vec<String> = serde_json::from_str(raw)
        .context("--labels must be a JSON array of strings, e.g. [\"env=dev\",\"zone=local\"]")?;
    labels_from_list(entries)
}

/// Turn `["env=dev", "zone=local"]` into a label map.
pub fn labels_from_list(entries: Vec<String>) -> anyhow::Result<Labels> {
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
    let filter = EnvFilter::new(level);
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
    use super::*;

    fn argv(dir: &Path, body: &str) -> Vec<String> {
        let path = dir.join("cs-agent.toml");
        fs::write(&path, body).unwrap();
        vec![
            "cs-agent".to_string(),
            "--config".to_string(),
            path.display().to_string(),
        ]
    }

    fn resolve(values: Vec<String>) -> anyhow::Result<Config> {
        Config::resolve(Args::parse_from(values))
    }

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

    #[test]
    fn data_dir_defaults_to_the_dedicated_data_volume() {
        let dir = tempfile::tempdir().unwrap();
        let config = resolve(argv(dir.path(), "token = \"t\"\n")).unwrap();
        assert_eq!(config.data_dir, PathBuf::from("/data/crabscheduler-agent"));
    }

    #[test]
    fn toml_supplies_values_and_labels() {
        let dir = tempfile::tempdir().unwrap();
        let config = resolve(argv(
            dir.path(),
            r#"
server_url = "https://scheduler.example.com"
token = "from-file-token"
name = "node-a"
capacity = 8
log = "debug"
labels = ["env=prod", "zone=cn-north"]
"#,
        ))
        .unwrap();
        assert_eq!(config.server_url, "https://scheduler.example.com");
        assert_eq!(config.token, "from-file-token");
        assert_eq!(config.name, "node-a");
        assert_eq!(config.capacity, 8);
        assert_eq!(config.log, "debug");
        assert_eq!(config.labels.get("env").map(String::as_str), Some("prod"));
        assert_eq!(
            config.labels.get("zone").map(String::as_str),
            Some("cn-north")
        );
    }

    #[test]
    fn flags_win_over_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut values = argv(dir.path(), "token = \"file\"\ncapacity = 8\n");
        values.extend(["--capacity".into(), "2".into()]);
        let config = resolve(values).unwrap();
        assert_eq!(config.capacity, 2);
        assert_eq!(config.token, "file");
    }

    #[test]
    fn capacity_defaults_to_eight() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            resolve(argv(dir.path(), "")).unwrap().capacity,
            DEFAULT_CAPACITY
        );
    }

    #[test]
    fn capacity_is_clamped() {
        let dir = tempfile::tempdir().unwrap();
        let mut values = argv(dir.path(), "");
        values.extend(["--capacity".into(), "9999".into()]);
        assert_eq!(resolve(values).unwrap().capacity, MAX_AGENT_ACTIVE_RUNS);
    }

    #[test]
    fn plaintext_release_hosts_default_to_the_compose_service_name() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            resolve(argv(dir.path(), ""))
                .unwrap()
                .allow_plaintext_release_hosts,
            vec!["crabscheduler-server"]
        );
    }

    #[test]
    fn plaintext_release_hosts_are_normalised_and_flags_win() {
        let dir = tempfile::tempdir().unwrap();
        let config = resolve(argv(
            dir.path(),
            "allow_plaintext_release_hosts = [\" Host.Docker.Internal \", \"\"]\n",
        ))
        .unwrap();
        assert_eq!(
            config.allow_plaintext_release_hosts,
            vec!["host.docker.internal"]
        );

        let mut values = argv(dir.path(), "allow_plaintext_release_hosts = [\"file\"]\n");
        values.extend([
            "--allow-plaintext-release-hosts".into(),
            r#"["a.example","b.example"]"#.into(),
        ]);
        assert_eq!(
            resolve(values).unwrap().allow_plaintext_release_hosts,
            vec!["a.example", "b.example"]
        );
    }

    #[test]
    fn plaintext_release_hosts_must_be_a_json_array() {
        let dir = tempfile::tempdir().unwrap();
        let mut values = argv(dir.path(), "");
        values.extend([
            "--allow-plaintext-release-hosts".into(),
            "crabscheduler-server".into(),
        ]);
        let error = format!("{:#}", resolve(values).unwrap_err());
        assert!(error.contains("JSON array"), "{error}");
    }

    #[test]
    fn environment_variables_are_not_read() {
        std::env::set_var("CS_SERVER_URL", "http://example.invalid:9999");
        std::env::set_var("CS_AGENT_CAPACITY", "200");
        std::env::set_var("CS_LOG", "trace");
        std::env::set_var("CS_AGENT_LABELS", r#"["env=prod"]"#);
        let dir = tempfile::tempdir().unwrap();
        let config = resolve(argv(dir.path(), "")).unwrap();
        std::env::remove_var("CS_SERVER_URL");
        std::env::remove_var("CS_AGENT_CAPACITY");
        std::env::remove_var("CS_LOG");
        std::env::remove_var("CS_AGENT_LABELS");
        assert_eq!(config.server_url, "http://127.0.0.1:8080");
        assert_eq!(config.capacity, DEFAULT_CAPACITY);
        assert_eq!(config.log, "info");
        assert_eq!(config.labels.get("env").map(String::as_str), Some("dev"));
    }

    #[test]
    fn missing_default_file_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("absent.toml");
        assert!(FileConfig::read(&missing, false).unwrap().token.is_none());
        let error = FileConfig::read(&missing, true).unwrap_err().to_string();
        assert!(error.contains("not found"), "{error}");
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let error = format!(
            "{:#}",
            resolve(argv(dir.path(), "tokn = \"typo\"\n")).unwrap_err()
        );
        assert!(error.contains("tokn"), "{error}");
    }
}
