use std::path::PathBuf;

use anyhow::Context;
use clap::Parser;

/// Everything the control plane needs before it can start.
///
/// Values come from, in order of precedence: command-line flags, `CS_*`
/// environment variables, then built-in defaults. There is deliberately no
/// configuration file: container, Helm and bare-metal deployments all set the
/// same environment variables, so one set of docs and one code path cover them.
#[derive(Debug, Clone)]
pub struct Config {
    /// Address the HTTP server listens on.
    pub bind: String,

    /// Shared secret agents must present as `Authorization: Bearer <token>`.
    pub agent_token: String,

    /// Directory containing the built web UI. Served when it exists.
    pub web_dir: PathBuf,

    /// JSON object mapping workspace IDs to script directories, e.g.
    /// `{"default":"scripts"}`.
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

/// Runtime environment, set through `CS_ENV`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Env {
    /// Normal operation: console login is required.
    Production,
    /// Development mode: console authentication is disabled.
    Dev,
}

impl Env {
    /// Value used when neither the environment nor a flag selects one.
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
    /// Resolve the configuration from the process arguments and environment.
    pub fn load() -> anyhow::Result<Self> {
        Self::resolve(Args::parse(), EnvVars::from_process())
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
        Self::resolve(Args::parse_from(args), EnvVars::default()).expect("invalid configuration")
    }

    fn resolve(args: Args, vars: EnvVars) -> anyhow::Result<Self> {
        let agent_token = args
            .agent_token
            .or(vars.agent_token)
            .context("set the `CS_AGENT_TOKEN` environment variable (or pass --agent-token)")?;
        // An empty shared secret would let anyone send `Authorization: Bearer `
        // and look like an agent.
        anyhow::ensure!(
            !agent_token.trim().is_empty(),
            "`CS_AGENT_TOKEN` must not be empty"
        );
        let env = match (args.env.as_deref(), vars.env.as_deref()) {
            (Some(value), _) => Env::parse(value, "--env")?,
            (None, Some(value)) => Env::parse(value, "CS_ENV")?,
            (None, None) => Env::DEFAULT,
        };
        let cookie_secure = match (args.cookie_secure, vars.cookie_secure) {
            (Some(raw), _) => parse_bool(&raw, "--cookie-secure")?,
            (None, Some(raw)) => parse_bool(&raw, "CS_COOKIE_SECURE")?,
            (None, None) => false,
        };
        // Production console login must not hand out a session cookie that the
        // browser will also send over plaintext HTTP. Refuse to start rather
        // than silently serve an insecure configuration. Dev mode has no
        // console login, so the flag is irrelevant there.
        if env == Env::Production && !cookie_secure {
            anyhow::bail!(
                "CS_ENV=production requires CS_COOKIE_SECURE=true: the console session cookie \
                 would otherwise be sent over plaintext HTTP, exposing the session token. \
                 Fix: set `CS_COOKIE_SECURE=true` (or pass `--cookie-secure true`) and put the \
                 console behind an HTTPS reverse proxy. If you intentionally run a local \
                 plain-HTTP setup without console login, set `CS_ENV=dev` instead."
            );
        }

        let mut config = Self {
            bind: args
                .bind
                .or(vars.bind)
                .unwrap_or_else(|| "127.0.0.1:8080".into()),
            agent_token,
            web_dir: args
                .web_dir
                .or(vars.web_dir)
                .unwrap_or_else(|| PathBuf::from("web/dist")),
            scripts_dir: args
                .scripts_dir
                .or(vars.workspaces)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r#"{"default":"scripts"}"#)),
            data_dir: args
                .data_dir
                .or(vars.data_dir)
                .unwrap_or_else(|| PathBuf::from("/data/crabscheduler-server")),
            // backup_dir 跟随 data_dir（除非显式指定），自定义数据目录时备份不会落到无关位置。
            // backup_dir follows data_dir unless set explicitly, so a custom data
            // directory never leaves its backups in an unrelated location.
            backup_dir: args.backup_dir.or(vars.backup_dir).unwrap_or_default(),
            log: args.log.or(vars.log).unwrap_or_else(|| "info".into()),
            admin_username: args.admin_username.or(vars.admin_username),
            admin_password: args.admin_password.or(vars.admin_password),
            cookie_secure,
            env,
        };
        if config.backup_dir.as_os_str().is_empty() {
            config.backup_dir = config.data_dir.join("backups");
        }
        Ok(config)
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

/// Settings read from `CS_*` environment variables.
///
/// This is the only configuration source for container and Helm deployments.
/// Only [`Config::load`] reads the process environment; [`Config::from_argv`]
/// passes an empty set, so tests and embedders stay independent of whatever the
/// caller has exported.
#[derive(Debug, Default)]
struct EnvVars {
    bind: Option<String>,
    agent_token: Option<String>,
    web_dir: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    backup_dir: Option<PathBuf>,
    log: Option<String>,
    /// JSON object, the same shape as `--workspaces`.
    workspaces: Option<String>,
    admin_username: Option<String>,
    admin_password: Option<String>,
    cookie_secure: Option<String>,
    env: Option<String>,
}

impl EnvVars {
    fn from_process() -> Self {
        Self {
            bind: var("CS_BIND"),
            agent_token: var("CS_AGENT_TOKEN"),
            web_dir: var("CS_WEB_DIR").map(PathBuf::from),
            data_dir: var("CS_DATA_DIR").map(PathBuf::from),
            backup_dir: var("CS_BACKUP_DIR").map(PathBuf::from),
            log: var("CS_LOG"),
            workspaces: var("CS_WORKSPACES"),
            admin_username: var("CS_ADMIN_USERNAME"),
            admin_password: var("CS_ADMIN_PASSWORD"),
            cookie_secure: var("CS_COOKIE_SECURE"),
            env: var("CS_ENV"),
        }
    }
}

/// Read one variable, treating an empty value as unset: compose interpolations
/// such as `${CS_LOG:-}` easily produce empty strings, and an empty `bind` would
/// be worse than falling back to the default.
fn var(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

#[derive(Debug, Parser)]
#[command(
    name = "crabscheduler-server",
    version,
    about = "Crabscheduler control plane"
)]
struct Args {
    /// Address the HTTP server listens on (`CS_BIND`).
    #[arg(long)]
    bind: Option<String>,

    /// Shared secret agents must present (`CS_AGENT_TOKEN`).
    #[arg(long)]
    agent_token: Option<String>,

    /// Directory containing the built web UI (`CS_WEB_DIR`).
    #[arg(long)]
    web_dir: Option<PathBuf>,

    /// JSON object mapping workspace IDs to script directories (`CS_WORKSPACES`).
    #[arg(long, visible_alias = "workspaces")]
    scripts_dir: Option<String>,

    /// Root directory for persistent server data (`CS_DATA_DIR`).
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Directory for YAML configuration backups (`CS_BACKUP_DIR`).
    #[arg(long)]
    backup_dir: Option<PathBuf>,

    /// Tracing filter (`CS_LOG`).
    #[arg(long)]
    log: Option<String>,

    /// Built-in administrator username (`CS_ADMIN_USERNAME`).
    #[arg(long)]
    admin_username: Option<String>,

    /// Built-in administrator password (`CS_ADMIN_PASSWORD`).
    #[arg(long)]
    admin_password: Option<String>,

    /// Mark the session cookie `Secure` (`CS_COOKIE_SECURE`).
    #[arg(long)]
    cookie_secure: Option<String>,

    /// Runtime environment: `production` (default) or `dev`, which disables
    /// console login (`CS_ENV`).
    #[arg(long, value_name = "ENV")]
    env: Option<String>,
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

    fn resolve(values: &[&str]) -> anyhow::Result<Config> {
        let mut argv = vec!["cs-server".to_string()];
        argv.extend(values.iter().map(|value| value.to_string()));
        Config::resolve(Args::parse_from(argv), EnvVars::default())
    }

    #[test]
    fn flags_supply_values() {
        let config = resolve(&[
            "--bind",
            "0.0.0.0:9000",
            "--agent-token",
            "from-flag-token",
            "--log",
            "warn",
            "--admin-username",
            "ops",
            "--admin-password",
            "correct-horse-battery",
            "--cookie-secure",
            "true",
            "--workspaces",
            r#"{"default":"scripts","ops":"/srv/ops"}"#,
        ])
        .unwrap();
        assert_eq!(config.bind, "0.0.0.0:9000");
        assert_eq!(config.log, "warn");
        assert_eq!(config.agent_token, "from-flag-token");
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
    fn defaults_apply_when_nothing_is_set() {
        let config = resolve(&["--agent-token", "t", "--cookie-secure", "true"]).unwrap();
        assert_eq!(config.bind, "127.0.0.1:8080");
        assert_eq!(config.log, "info");
        assert_eq!(config.web_dir, PathBuf::from("web/dist"));
        assert_eq!(config.env, Env::Production);
        assert_eq!(
            config.scripts_dir,
            PathBuf::from(r#"{"default":"scripts"}"#)
        );
        assert_eq!(config.data_dir, PathBuf::from("/data/crabscheduler-server"));
        assert_eq!(
            config.backup_dir,
            PathBuf::from("/data/crabscheduler-server/backups")
        );
        assert!(config.admin_username.is_none());
    }

    #[test]
    fn backup_dir_follows_a_custom_data_dir() {
        let config = resolve(&[
            "--agent-token",
            "t",
            "--cookie-secure",
            "true",
            "--data-dir",
            "/srv/crabscheduler",
        ])
        .unwrap();
        assert_eq!(
            config.backup_dir,
            PathBuf::from("/srv/crabscheduler/backups")
        );
    }

    #[test]
    fn environment_supplies_values() {
        let vars = EnvVars {
            bind: Some("0.0.0.0:9100".into()),
            agent_token: Some("env-token-0123456789".into()),
            log: Some("debug".into()),
            cookie_secure: Some("true".into()),
            admin_username: Some("ops".into()),
            admin_password: Some("correct-horse-battery".into()),
            workspaces: Some(r#"{"default":"/app/scripts"}"#.into()),
            ..Default::default()
        };
        let config = Config::resolve(Args::parse_from(["cs-server".to_string()]), vars).unwrap();
        assert_eq!(config.bind, "0.0.0.0:9100");
        assert_eq!(config.log, "debug");
        assert_eq!(config.agent_token, "env-token-0123456789");
        assert!(config.cookie_secure);
        assert_eq!(config.admin_username.as_deref(), Some("ops"));
        assert_eq!(
            config.scripts_dir,
            PathBuf::from(r#"{"default":"/app/scripts"}"#)
        );
    }

    #[test]
    fn flags_win_over_the_environment() {
        let vars = EnvVars {
            bind: Some("127.0.0.1:9100".into()),
            agent_token: Some("from-env".into()),
            log: Some("trace".into()),
            ..Default::default()
        };
        let mut argv = vec![
            "cs-server".to_string(),
            "--bind".into(),
            "0.0.0.0:9200".into(),
            "--cookie-secure".into(),
            "true".into(),
        ];
        let config = Config::resolve(Args::parse_from(argv.clone()), vars).unwrap();
        assert_eq!(config.bind, "0.0.0.0:9200");
        // 未在命令行覆盖的项继续来自环境变量。
        assert_eq!(config.log, "trace");
        assert_eq!(config.agent_token, "from-env");

        argv.extend([
            "--log".into(),
            "warn".into(),
            "--agent-token".into(),
            "t".into(),
        ]);
        let config = Config::resolve(Args::parse_from(argv), EnvVars::default()).unwrap();
        assert_eq!(config.log, "warn");
    }

    #[test]
    fn empty_environment_values_fall_back_to_defaults() {
        std::env::set_var("CS_BIND", "");
        std::env::set_var("CS_LOG", "   ");
        std::env::set_var("CS_AGENT_TOKEN", "t");
        std::env::set_var("CS_COOKIE_SECURE", "true");
        let config = Config::resolve(
            Args::parse_from(["cs-server".to_string()]),
            EnvVars::from_process(),
        )
        .unwrap();
        std::env::remove_var("CS_BIND");
        std::env::remove_var("CS_LOG");
        std::env::remove_var("CS_AGENT_TOKEN");
        std::env::remove_var("CS_COOKIE_SECURE");
        assert_eq!(config.bind, "127.0.0.1:8080");
        assert_eq!(config.log, "info");
    }

    #[test]
    fn unknown_env_is_rejected() {
        let error = format!(
            "{:#}",
            resolve(&[
                "--agent-token",
                "t",
                "--cookie-secure",
                "true",
                "--env",
                "staging"
            ])
            .unwrap_err()
        );
        assert!(error.contains("--env"), "{error}");
        assert!(error.contains("`production` or `dev`"), "{error}");

        let vars = EnvVars {
            agent_token: Some("t".into()),
            cookie_secure: Some("true".into()),
            env: Some("staging".into()),
            ..Default::default()
        };
        let error = format!(
            "{:#}",
            Config::resolve(Args::parse_from(["cs-server".to_string()]), vars).unwrap_err()
        );
        assert!(error.contains("CS_ENV"), "{error}");
    }

    #[test]
    fn empty_token_is_rejected() {
        let error = resolve(&["--agent-token", " ", "--cookie-secure", "true"])
            .unwrap_err()
            .to_string();
        assert!(error.contains("must not be empty"), "{error}");
    }

    #[test]
    fn token_is_required_with_a_hint() {
        let error = resolve(&["--bind", "127.0.0.1:8080"])
            .unwrap_err()
            .to_string();
        assert!(error.contains("CS_AGENT_TOKEN"), "{error}");
    }

    #[test]
    fn production_requires_a_secure_cookie() {
        let error = format!(
            "{:#}",
            resolve(&["--agent-token", "t", "--cookie-secure", "false"]).unwrap_err()
        );
        assert!(error.contains("production"), "{error}");
        assert!(error.contains("CS_COOKIE_SECURE"), "{error}");
        assert!(error.contains("HTTPS"), "{error}");
        assert!(error.contains("CS_ENV=dev"), "{error}");

        let config = resolve(&["--agent-token", "t", "--cookie-secure", "true"]).unwrap();
        assert!(config.cookie_secure);
    }

    #[test]
    fn dev_needs_no_secure_cookie() {
        let config = resolve(&[
            "--agent-token",
            "t",
            "--cookie-secure",
            "false",
            "--env",
            "dev",
        ])
        .unwrap();
        assert_eq!(config.env, Env::Dev);
        assert!(!config.cookie_secure);
    }
}
