use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::Parser;
use serde::Deserialize;

/// Default configuration file, looked up in the working directory.
pub const CONFIG_FILE: &str = "cs-server.toml";

/// Everything the control plane needs before it can start.
///
/// Values come from, in order of precedence: command-line flags, `CS_*`
/// environment variables, the TOML configuration file, then built-in defaults.
/// Environment variables stay supported so container images and service units
/// can override individual settings without editing the file.
#[derive(Debug, Clone)]
pub struct Config {
    /// Address the HTTP server listens on.
    pub bind: String,

    /// Shared secret agents must present as `Authorization: Bearer <token>`.
    pub agent_token: String,

    /// Directory containing the built web UI. Served when it exists.
    pub web_dir: PathBuf,

    /// JSON object mapping workspace IDs to script directories, e.g.
    /// `{"default":"scripts"}`. Written as a `[workspaces]` table in TOML.
    pub scripts_dir: PathBuf,

    /// Root directory for persistent server data, including published scripts.
    pub data_dir: PathBuf,

    /// Private directory for automatic and manual YAML configuration backups.
    pub backup_dir: PathBuf,

    /// Tracing filter, e.g. `info`, `cs_server=debug,tower_http=debug`.
    pub log: String,

    /// Built-in administrator; unused when [`Config::env`] is [`Env::Dev`].
    pub admin_username: Option<String>,

    /// Built-in administrator password, at least 12 bytes.
    pub admin_password: Option<String>,

    /// Mark the session cookie `Secure`; required when serving over HTTPS.
    pub cookie_secure: bool,

    /// Runtime environment. `dev` disables console login; `production` requires
    /// the built-in administrator credentials. Any listener works either way,
    /// but the console only accepts `localhost` or a literal IP address as the
    /// `Host` header, never a domain name.
    pub env: Env,
}

/// Runtime environment, written as `env` in `cs-server.toml` and read from the
/// `ENV` environment variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Env {
    /// Normal operation: console login is required.
    Production,
    /// Development mode: console authentication is disabled.
    Dev,
}

impl Env {
    /// Value used when neither the file nor the environment selects one.
    pub const DEFAULT: Self = Self::Production;

    fn parse(raw: &str, source: &str) -> anyhow::Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "production" => Ok(Self::Production),
            "dev" => Ok(Self::Dev),
            _ => anyhow::bail!("{source} must be `production` or `dev`, got `{raw}`"),
        }
    }

    pub fn is_dev(self) -> bool {
        matches!(self, Self::Dev)
    }
}

impl Config {
    /// Resolve the configuration from the process arguments and environment,
    /// then overlay the TOML file they point at.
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

        let agent_token = args
            .agent_token
            .or(file.agent_token)
            .context("set `agent_token` in cs-server.toml (or CS_AGENT_TOKEN)")?;
        // The template ships an empty string; an empty shared secret would let
        // anyone send `Authorization: Bearer ` and look like an agent.
        anyhow::ensure!(
            !agent_token.trim().is_empty(),
            "`agent_token` in cs-server.toml must not be empty"
        );
        // `ENV` predates the TOML file; keep it working for scripts and the
        // container image, where it overrides whatever the file says.
        let env = match args.env.as_deref() {
            Some(value) => Env::parse(value, "ENV")?,
            None => match file.env.as_deref() {
                Some(value) => Env::parse(value, "`env` in cs-server.toml")?,
                None => Env::DEFAULT,
            },
        };
        let scripts_dir = match args.scripts_dir {
            // The environment keeps the historical JSON-object shape.
            Some(value) => PathBuf::from(value),
            None => match file.workspaces {
                Some(workspaces) => PathBuf::from(
                    serde_json::to_string(&workspaces)
                        .context("could not render the workspaces table")?,
                ),
                None => PathBuf::from(r#"{"default":"scripts"}"#),
            },
        };
        let cookie_secure = match args.cookie_secure {
            Some(raw) => parse_bool(&raw, "CS_AUTH_COOKIE_SECURE")?,
            None => file.cookie_secure.unwrap_or(false),
        };

        Ok(Self {
            bind: args
                .bind
                .or(file.bind)
                .unwrap_or_else(|| "127.0.0.1:8080".into()),
            agent_token,
            web_dir: args
                .web_dir
                .or(file.web_dir)
                .unwrap_or_else(|| PathBuf::from("web/dist")),
            scripts_dir,
            data_dir: args
                .data_dir
                .or(file.data_dir)
                .unwrap_or_else(|| PathBuf::from("data")),
            backup_dir: args
                .backup_dir
                .or(file.backup_dir)
                .unwrap_or_else(|| PathBuf::from("data/backups")),
            log: args.log.or(file.log).unwrap_or_else(|| "info".into()),
            admin_username: args.admin_username.or(file.admin_username),
            admin_password: args.admin_password.or(file.admin_password),
            cookie_secure,
            env,
        })
    }

    /// SQLite connection string for the primary database under the data directory.
    pub fn database_url(&self) -> String {
        format!(
            "sqlite://{}",
            self.data_dir.join("crabscheduler.db").display()
        )
    }

    /// Content-addressed storage for published scripts.
    pub fn script_release_dir(&self) -> PathBuf {
        self.data_dir.join("script-releases")
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "crabscheduler-server",
    version,
    about = "Crabscheduler control plane"
)]
struct Args {
    /// Path to the TOML configuration file.
    #[arg(long, env = "CS_SERVER_CONFIG", value_name = "PATH")]
    config: Option<PathBuf>,

    /// Address the HTTP server listens on.
    #[arg(long, env = "CS_BIND")]
    bind: Option<String>,

    /// Shared secret agents must present as `Authorization: Bearer <token>`.
    #[arg(long, env = "CS_AGENT_TOKEN", hide_env_values = true)]
    agent_token: Option<String>,

    /// Directory containing the built web UI.
    #[arg(long, env = "CS_WEB_DIR")]
    web_dir: Option<PathBuf>,

    /// JSON object mapping workspace IDs to script directories.
    #[arg(long, env = "CS_WORKSPACES")]
    scripts_dir: Option<String>,

    /// Root directory for persistent server data.
    #[arg(long, env = "CS_SERVER_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// Directory for automatic and manual YAML configuration backups.
    #[arg(long, env = "CS_BACKUP_DIR")]
    backup_dir: Option<PathBuf>,

    /// Tracing filter.
    #[arg(long, env = "CS_LOG")]
    log: Option<String>,

    /// Built-in administrator username.
    #[arg(long, env = "CS_ADMIN_USERNAME")]
    admin_username: Option<String>,

    /// Built-in administrator password.
    #[arg(long, env = "CS_ADMIN_PASSWORD", hide_env_values = true)]
    admin_password: Option<String>,

    /// Mark the session cookie `Secure`.
    #[arg(long, env = "CS_AUTH_COOKIE_SECURE")]
    cookie_secure: Option<String>,

    /// Runtime environment: `production` (default) or `dev`, which disables
    /// console login.
    #[arg(long, env = "ENV", value_name = "ENV", hide_env_values = true)]
    env: Option<String>,
}

/// Shape of `cs-server.toml`. Every key is optional so the file can carry only
/// what differs from the defaults.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    bind: Option<String>,
    agent_token: Option<String>,
    web_dir: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    backup_dir: Option<PathBuf>,
    log: Option<String>,
    /// Workspace ID → script directory; the file form of `CS_WORKSPACES`.
    workspaces: Option<BTreeMap<String, PathBuf>>,
    admin_username: Option<String>,
    admin_password: Option<String>,
    cookie_secure: Option<bool>,
    /// Runtime environment: `production` or `dev`. The file form of `ENV`.
    env: Option<String>,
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

fn parse_bool(raw: &str, name: &str) -> anyhow::Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        _ => anyhow::bail!("{name} must be true or false"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(dir: &Path, body: &str) -> Vec<String> {
        let path = dir.join("cs-server.toml");
        fs::write(&path, body).unwrap();
        vec![
            "cs-server".to_string(),
            "--config".to_string(),
            path.display().to_string(),
        ]
    }

    fn resolve(values: Vec<String>) -> anyhow::Result<Config> {
        Config::resolve(Args::parse_from(values))
    }

    #[test]
    fn toml_supplies_values_and_flags_win() {
        let dir = tempfile::tempdir().unwrap();
        let mut values = argv(
            dir.path(),
            r#"
bind = "0.0.0.0:9000"
agent_token = "from-file-token"
log = "debug"
admin_username = "ops"
admin_password = "correct-horse-battery"
cookie_secure = true

[workspaces]
default = "scripts"
ops = "/srv/ops"
"#,
        );
        values.extend(["--log".into(), "warn".into()]);
        let config = resolve(values).unwrap();
        assert_eq!(config.bind, "0.0.0.0:9000");
        assert_eq!(config.log, "warn");
        assert_eq!(config.agent_token, "from-file-token");
        assert_eq!(config.admin_username.as_deref(), Some("ops"));
        assert_eq!(
            config.admin_password.as_deref(),
            Some("correct-horse-battery")
        );
        assert!(config.cookie_secure);
        assert_eq!(config.env, Env::Production);
        let dirs: serde_json::Value =
            serde_json::from_str(config.scripts_dir.to_str().unwrap()).unwrap();
        assert_eq!(dirs["default"], "scripts");
        assert_eq!(dirs["ops"], "/srv/ops");
    }

    #[test]
    fn missing_default_file_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("absent.toml");
        let file = FileConfig::read(&missing, false).unwrap();
        assert!(file.agent_token.is_none());
        let error = FileConfig::read(&missing, true).unwrap_err().to_string();
        assert!(error.contains("not found"), "{error}");
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let values = argv(dir.path(), "bind = \"127.0.0.1:8080\"\nbindd = \"typo\"\n");
        let error = format!("{:#}", resolve(values).unwrap_err());
        assert!(error.contains("bindd"), "{error}");
    }

    #[test]
    fn env_defaults_to_production_and_the_environment_wins() {
        let dir = tempfile::tempdir().unwrap();
        let defaults = resolve(argv(dir.path(), "agent_token = \"t\"\n")).unwrap();
        assert_eq!(defaults.env, Env::Production);

        let dir = tempfile::tempdir().unwrap();
        let from_file = resolve(argv(dir.path(), "agent_token = \"t\"\nenv = \"dev\"\n")).unwrap();
        assert_eq!(from_file.env, Env::Dev);
        assert!(from_file.env.is_dev());

        let dir = tempfile::tempdir().unwrap();
        let mut values = argv(dir.path(), "agent_token = \"t\"\nenv = \"dev\"\n");
        values.extend(["--env".into(), "production".into()]);
        assert_eq!(resolve(values).unwrap().env, Env::Production);
    }

    #[test]
    fn unknown_env_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let error = format!(
            "{:#}",
            resolve(argv(dir.path(), "agent_token = \"t\"\nenv = \"staging\"\n")).unwrap_err()
        );
        assert!(error.contains("`env` in cs-server.toml"), "{error}");
        assert!(error.contains("`production` or `dev`"), "{error}");
    }

    #[test]
    fn empty_token_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let error = resolve(argv(dir.path(), "agent_token = \"\"\n"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("must not be empty"), "{error}");
    }

    #[test]
    fn token_is_required_with_a_hint() {
        let dir = tempfile::tempdir().unwrap();
        let error = resolve(argv(dir.path(), "bind = \"127.0.0.1:8080\"\n"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("agent_token"), "{error}");
    }

    #[test]
    fn scripts_dir_defaults_to_the_default_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let config = resolve(argv(dir.path(), "agent_token = \"t\"\n")).unwrap();
        assert_eq!(
            config.scripts_dir,
            PathBuf::from(r#"{"default":"scripts"}"#)
        );
    }
}
