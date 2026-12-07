use std::collections::BTreeMap;
use std::io::Read;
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

/// Environment file read at startup when the binary runs from a directory that
/// contains one. It only sets `CS_*` variables; exported values still win.
const ENV_FILE: &str = ".env";

/// Concurrency used when neither the environment nor a flag sets it.
pub const DEFAULT_CAPACITY: usize = 8;

/// Everything the executor needs before it can register.
///
/// Values come from, in order of precedence: command-line flags, exported `CS_*`
/// variables, `CS_*` entries in the current directory's `.env`, then built-in
/// defaults. There is no schema-based config file: container, Helm and
/// bare-metal deployments all use the same environment variables.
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
    /// Resolve the configuration from the process arguments and environment.
    ///
    /// A `.env` in the current directory is read as a fallback for variables
    /// that are not exported. A missing file is fine; a malformed one is a
    /// startup error so a typo cannot silently change the deployment.
    pub fn load() -> anyhow::Result<Self> {
        let vars = EnvVars::from_process()?;
        Self::resolve(Args::parse(), vars)
    }

    /// Same as [`Config::load`], from an explicit argument list.
    ///
    /// Tests and embedders use this to stay independent of the process
    /// environment and `.env`; it panics on invalid input, like `clap` does.
    pub fn from_argv<I, T>(args: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        Self::resolve(Args::parse_from(args), EnvVars::default()).expect("invalid configuration")
    }

    fn resolve(args: Args, vars: EnvVars) -> anyhow::Result<Self> {
        // 两个来源都是 JSON 数组，与 `--labels` 同形；命令行优先。
        let labels = if let Some(raw) = args.labels.or(vars.labels) {
            parse_labels(&raw)?
        } else {
            labels_from_list(default_labels())?
        };
        let capacity = match (args.capacity, vars.capacity.as_deref()) {
            (Some(value), _) => value,
            (None, Some(raw)) => raw
                .trim()
                .parse::<usize>()
                .with_context(|| format!("CS_AGENT_CAPACITY must be an integer, got `{raw}`"))?,
            (None, None) => DEFAULT_CAPACITY,
        }
        .clamp(1, MAX_AGENT_ACTIVE_RUNS);
        let allow_plaintext_release_hosts = match args
            .allow_plaintext_release_hosts
            .or(vars.allow_plaintext_release_hosts)
        {
            Some(raw) => parse_host_list(&raw)?,
            None => default_plaintext_release_hosts(),
        };

        Ok(Self {
            server_url: args
                .server_url
                .or(vars.server_url)
                .unwrap_or_else(|| "http://127.0.0.1:8080".into()),
            data_dir: args
                .data_dir
                .or(vars.data_dir)
                .unwrap_or_else(|| PathBuf::from("/data/crabscheduler-agent")),
            token: args
                .token
                .or(vars.token)
                .unwrap_or_else(|| "dev-agent-token-change-me".into()),
            name: args.name.or(vars.name).unwrap_or_else(default_agent_name),
            labels,
            capacity,
            allow_plaintext_release_hosts,
            log: args.log.or(vars.log).unwrap_or_else(|| "info".into()),
        })
    }

    /// Persistent local cache for managed script releases.
    pub fn release_dir(&self) -> PathBuf {
        self.data_dir.join("script-releases")
    }
}

/// Settings read from `CS_*` variables, including entries from `.env`.
///
/// This is the only configuration source for container and Helm deployments.
/// Only [`Config::load`] reads the process environment and `.env`;
/// [`Config::from_argv`] passes an empty set, so tests and embedders stay
/// independent of the caller's setup.
#[derive(Debug, Default)]
struct EnvVars {
    server_url: Option<String>,
    data_dir: Option<PathBuf>,
    token: Option<String>,
    name: Option<String>,
    /// JSON array, the same shape as `--labels`.
    labels: Option<String>,
    /// Raw integer; parsed and clamped with the flag values.
    capacity: Option<String>,
    /// JSON array, the same shape as `--allow-plaintext-release-hosts`.
    allow_plaintext_release_hosts: Option<String>,
    log: Option<String>,
}

impl EnvVars {
    fn from_process() -> anyhow::Result<Self> {
        Ok(Self::from_dotenv(&read_dotenv()?))
    }

    fn from_dotenv(dotenv: &BTreeMap<String, String>) -> Self {
        Self {
            server_url: var("CS_SERVER_URL", dotenv),
            data_dir: var("CS_DATA_DIR", dotenv).map(PathBuf::from),
            token: var("CS_AGENT_TOKEN", dotenv),
            name: var("CS_AGENT_NAME", dotenv),
            labels: var("CS_AGENT_LABELS", dotenv),
            capacity: var("CS_AGENT_CAPACITY", dotenv),
            allow_plaintext_release_hosts: var("CS_AGENT_ALLOW_PLAINTEXT_RELEASE_HOSTS", dotenv),
            log: var("CS_AGENT_LOG", dotenv),
        }
    }
}

/// Parse a `.env` file without mutating the process environment. Exported
/// variables stay authoritative, so Compose/Kubernetes values cannot be
/// replaced by a file left in the working directory.
fn read_dotenv() -> anyhow::Result<BTreeMap<String, String>> {
    let file = match std::fs::File::open(ENV_FILE) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(BTreeMap::new());
        }
        Err(err) => {
            return Err(anyhow::Error::new(err)
                .context(format!("cannot read `{ENV_FILE}` in the current directory")));
        }
    };
    parse_dotenv(file)
}

/// dotenvy's iterator also supports `export`, quotes, comments and `$OTHER_VAR`
/// substitution. The first assignment of a key wins, matching `dotenvy::from_path`.
fn parse_dotenv(reader: impl Read) -> anyhow::Result<BTreeMap<String, String>> {
    let mut values = BTreeMap::new();
    for entry in dotenvy::from_read_iter(reader) {
        let (key, value) =
            entry.with_context(|| format!("cannot parse `{ENV_FILE}` in the current directory"))?;
        values.entry(key).or_insert(value);
    }
    Ok(values)
}

/// Read one variable, treating an empty value as unset: compose interpolations
/// such as `${CS_AGENT_LOG:-}` easily produce empty strings, and an empty `server_url`
/// would be worse than falling back to the default.
fn var(name: &str, dotenv: &BTreeMap<String, String>) -> Option<String> {
    std::env::var(name)
        .ok()
        .or_else(|| dotenv.get(name).cloned())
        .filter(|value| !value.trim().is_empty())
}

#[derive(Debug, Parser)]
#[command(
    name = "crabscheduler-agent",
    version,
    about = "Crabscheduler executor node"
)]
struct Args {
    /// Base URL of the control plane (`CS_SERVER_URL`).
    #[arg(long)]
    server_url: Option<String>,

    /// Root directory for persistent agent data (`CS_DATA_DIR`).
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Shared secret configured on the server (`CS_AGENT_TOKEN`).
    #[arg(long)]
    token: Option<String>,

    /// Stable name for this node (`CS_AGENT_NAME`).
    #[arg(long)]
    name: Option<String>,

    /// JSON array of scheduling labels (`CS_AGENT_LABELS`).
    #[arg(long)]
    labels: Option<String>,

    /// Concurrency capacity, 1–256 (`CS_AGENT_CAPACITY`).
    #[arg(long)]
    capacity: Option<usize>,

    /// JSON array of hosts trusted to serve script releases over plaintext HTTP
    /// (`CS_AGENT_ALLOW_PLAINTEXT_RELEASE_HOSTS`).
    #[arg(long = "allow-plaintext-release-hosts", value_name = "JSON")]
    allow_plaintext_release_hosts: Option<String>,

    /// Tracing filter (`CS_AGENT_LOG`).
    #[arg(long)]
    log: Option<String>,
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

/// Hosts trusted for plaintext release sync when neither the environment nor a
/// flag overrides it. Matches the server service name in `docker-compose.yml`.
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

    // Several tests touch `CS_*` process variables; keep them from racing.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn resolve(values: &[&str]) -> anyhow::Result<Config> {
        let mut argv = vec!["cs-agent".to_string()];
        argv.extend(values.iter().map(|value| value.to_string()));
        Config::resolve(Args::parse_from(argv), EnvVars::default())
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
    fn flags_supply_values() {
        let config = resolve(&[
            "--server-url",
            "https://scheduler.example.com",
            "--token",
            "from-flag-token",
            "--name",
            "node-a",
            "--capacity",
            "8",
            "--log",
            "debug",
            "--labels",
            r#"["env=prod","zone=cn-north"]"#,
        ])
        .unwrap();
        assert_eq!(config.server_url, "https://scheduler.example.com");
        assert_eq!(config.token, "from-flag-token");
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
    fn defaults_apply_when_nothing_is_set() {
        let config = resolve(&[]).unwrap();
        assert_eq!(config.server_url, "http://127.0.0.1:8080");
        assert_eq!(config.data_dir, PathBuf::from("/data/crabscheduler-agent"));
        assert_eq!(config.capacity, DEFAULT_CAPACITY);
        assert_eq!(config.log, "info");
        assert_eq!(config.labels.get("env").map(String::as_str), Some("dev"));
        assert_eq!(
            config.allow_plaintext_release_hosts,
            vec!["crabscheduler-server"]
        );
    }

    #[test]
    fn environment_supplies_values() {
        let vars = EnvVars {
            server_url: Some("http://crabscheduler-server:8080".into()),
            token: Some("env-token-0123456789".into()),
            name: Some("agent-a".into()),
            capacity: Some("9999".into()),
            labels: Some(r#"["env=prod"]"#.into()),
            allow_plaintext_release_hosts: Some(r#"[" Control.Plane "]"#.into()),
            log: Some("debug".into()),
            ..Default::default()
        };
        let config = Config::resolve(Args::parse_from(["cs-agent".to_string()]), vars).unwrap();
        assert_eq!(config.server_url, "http://crabscheduler-server:8080");
        assert_eq!(config.token, "env-token-0123456789");
        assert_eq!(config.name, "agent-a");
        assert_eq!(config.log, "debug");
        // 越界容量与命令行一样被夹到上限。
        assert_eq!(config.capacity, MAX_AGENT_ACTIVE_RUNS);
        assert_eq!(config.labels.get("env").map(String::as_str), Some("prod"));
        assert_eq!(config.allow_plaintext_release_hosts, vec!["control.plane"]);
    }

    #[test]
    fn flags_win_over_the_environment() {
        let vars = EnvVars {
            server_url: Some("http://example.invalid:9999".into()),
            capacity: Some("2".into()),
            log: Some("trace".into()),
            ..Default::default()
        };
        let config = Config::resolve(
            Args::parse_from([
                "cs-agent".to_string(),
                "--server-url".into(),
                "http://flag.invalid:8080".into(),
            ]),
            vars,
        )
        .unwrap();
        assert_eq!(config.server_url, "http://flag.invalid:8080");
        assert_eq!(config.capacity, 2);
        assert_eq!(config.log, "trace");
    }

    #[test]
    fn dotenv_supplies_values() {
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let file = parse_dotenv(std::io::Cursor::new(
            "CS_SERVER_URL=http://dotenv.invalid:8080\n\
             CS_AGENT_TOKEN=file-token\n\
             CS_AGENT_CAPACITY=4\n\
             CS_AGENT_LOG=debug\n",
        ))
        .unwrap();
        let config = Config::resolve(
            Args::parse_from(["cs-agent".to_string()]),
            EnvVars::from_dotenv(&file),
        )
        .unwrap();
        assert_eq!(config.server_url, "http://dotenv.invalid:8080");
        assert_eq!(config.token, "file-token");
        assert_eq!(config.capacity, 4);
        assert_eq!(config.log, "debug");
    }

    #[test]
    fn exported_environment_wins_over_dotenv() {
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let file = parse_dotenv(std::io::Cursor::new(
            "CS_SERVER_URL=http://dotenv.invalid:8080\nCS_AGENT_TOKEN=file-token\n",
        ))
        .unwrap();
        std::env::set_var("CS_SERVER_URL", "http://exported.invalid:9090");
        let vars = EnvVars::from_dotenv(&file);
        std::env::remove_var("CS_SERVER_URL");
        let config = Config::resolve(Args::parse_from(["cs-agent".to_string()]), vars).unwrap();
        assert_eq!(config.server_url, "http://exported.invalid:9090");
        assert_eq!(config.token, "file-token");
    }

    #[test]
    fn malformed_dotenv_is_rejected() {
        let error = format!(
            "{:#}",
            parse_dotenv(std::io::Cursor::new("CS_SERVER_URL\n")).unwrap_err()
        );
        assert!(error.contains("cannot parse"), "{error}");
    }

    #[test]
    fn capacity_is_clamped() {
        assert_eq!(
            resolve(&["--capacity", "9999"]).unwrap().capacity,
            MAX_AGENT_ACTIVE_RUNS
        );
        assert_eq!(resolve(&["--capacity", "0"]).unwrap().capacity, 1);
    }

    #[test]
    fn capacity_from_the_environment_must_be_a_number() {
        let vars = EnvVars {
            capacity: Some("lots".into()),
            ..Default::default()
        };
        let error = format!(
            "{:#}",
            Config::resolve(Args::parse_from(["cs-agent".to_string()]), vars).unwrap_err()
        );
        assert!(error.contains("CS_AGENT_CAPACITY"), "{error}");
    }

    #[test]
    fn plaintext_release_hosts_are_normalised() {
        let config = resolve(&[
            "--allow-plaintext-release-hosts",
            r#"[" Host.Docker.Internal ", ""]"#,
        ])
        .unwrap();
        assert_eq!(
            config.allow_plaintext_release_hosts,
            vec!["host.docker.internal"]
        );
    }

    #[test]
    fn plaintext_release_hosts_must_be_a_json_array() {
        let error = format!(
            "{:#}",
            resolve(&["--allow-plaintext-release-hosts", "crabscheduler-server"]).unwrap_err()
        );
        assert!(error.contains("JSON array"), "{error}");
    }

    #[test]
    fn invalid_label_in_the_environment_is_rejected() {
        let vars = EnvVars {
            labels: Some(r#"["env"]"#.into()),
            ..Default::default()
        };
        let error = format!(
            "{:#}",
            Config::resolve(Args::parse_from(["cs-agent".to_string()]), vars).unwrap_err()
        );
        assert!(error.contains("expected key=value"), "{error}");
    }
}
