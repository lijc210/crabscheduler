use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;

use anyhow::Context;
use clap::Parser;

/// Environment file read at startup when the binary runs from a directory that
/// contains one. It only sets `CS_*` variables; agents and containers may still
/// receive the same values from the real process environment.
const ENV_FILE: &str = ".env";

/// Everything the control plane needs before it can start.
///
/// Values come from, in order of precedence: command-line flags, exported `CS_*`
/// variables, `CS_*` entries in the current directory's `.env`, then built-in
/// defaults. There is no schema-based config file: container, Helm and
/// bare-metal deployments all use the same environment variables, so one set of
/// docs and one code path cover them.
#[derive(Debug, Clone)]
pub struct Config {
    /// Address the HTTP server listens on.
    pub bind: String,

    /// Shared secret agents must present as `Authorization: Bearer <token>`.
    pub agent_token: String,

    /// Directory containing the built web UI. Served when it exists.
    pub web_dir: PathBuf,

    /// Optional first-run workspace bootstrap as a JSON object, e.g.
    /// `{"default":"scripts"}`. Not created implicitly: when the database has
    /// no workspace and this is unset, the server starts empty and the console
    /// guides the administrator through creating the first workspace.
    pub scripts_dir: Option<PathBuf>,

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
        // `production` + `CS_COOKIE_SECURE=false` is allowed on purpose: an
        // intranet deployment without TLS should still be able to run. The
        // trade-off is not silent — the console shows a permanent warning and the
        // server logs one at startup (see `http::security`).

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
            scripts_dir: args.scripts_dir.map(PathBuf::from),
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

/// Settings read from `CS_*` variables, including entries from `.env`.
///
/// This is the only configuration source for container and Helm deployments.
/// Only [`Config::load`] reads the process environment and `.env`;
/// [`Config::from_argv`] passes an empty set, so tests and embedders stay
/// independent of the caller's setup.
#[derive(Debug, Default)]
struct EnvVars {
    bind: Option<String>,
    agent_token: Option<String>,
    web_dir: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    backup_dir: Option<PathBuf>,
    log: Option<String>,
    admin_username: Option<String>,
    admin_password: Option<String>,
    cookie_secure: Option<String>,
    env: Option<String>,
}

impl EnvVars {
    fn from_process() -> anyhow::Result<Self> {
        Ok(Self::from_dotenv(&read_dotenv()?))
    }

    fn from_dotenv(dotenv: &BTreeMap<String, String>) -> Self {
        Self {
            bind: var("CS_BIND", dotenv),
            agent_token: var("CS_AGENT_TOKEN", dotenv),
            web_dir: var("CS_WEB_DIR", dotenv).map(PathBuf::from),
            data_dir: var("CS_DATA_DIR", dotenv).map(PathBuf::from),
            backup_dir: var("CS_BACKUP_DIR", dotenv).map(PathBuf::from),
            log: var("CS_SERVER_LOG", dotenv),
            admin_username: var("CS_ADMIN_USERNAME", dotenv),
            admin_password: var("CS_ADMIN_PASSWORD", dotenv),
            cookie_secure: var("CS_COOKIE_SECURE", dotenv),
            env: var("CS_ENV", dotenv),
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
/// such as `${CS_SERVER_LOG:-}` easily produce empty strings, and an empty `bind` would
/// be worse than falling back to the default.
fn var(name: &str, dotenv: &BTreeMap<String, String>) -> Option<String> {
    std::env::var(name)
        .ok()
        .or_else(|| dotenv.get(name).cloned())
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

    /// Optional first-run bootstrap for workspaces, as a JSON object mapping
    /// names to script directories. Without it an empty database starts with
    /// no workspace and the console creates the first one.
    #[arg(long)]
    scripts_dir: Option<String>,

    /// Root directory for persistent server data (`CS_DATA_DIR`).
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Directory for YAML configuration backups (`CS_BACKUP_DIR`).
    #[arg(long)]
    backup_dir: Option<PathBuf>,

    /// Tracing filter (`CS_SERVER_LOG`).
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

    // Several tests touch `CS_*` process variables; keep them from racing.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
            "--scripts-dir",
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
            serde_json::from_str(config.scripts_dir.as_deref().unwrap().to_str().unwrap()).unwrap();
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
        assert!(config.scripts_dir.is_none());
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
            ..Default::default()
        };
        let config = Config::resolve(Args::parse_from(["cs-server".to_string()]), vars).unwrap();
        assert_eq!(config.bind, "0.0.0.0:9100");
        assert_eq!(config.log, "debug");
        assert_eq!(config.agent_token, "env-token-0123456789");
        assert!(config.cookie_secure);
        assert_eq!(config.admin_username.as_deref(), Some("ops"));
        assert!(config.scripts_dir.is_none());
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
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::env::set_var("CS_BIND", "");
        std::env::set_var("CS_SERVER_LOG", "   ");
        std::env::set_var("CS_AGENT_TOKEN", "t");
        std::env::set_var("CS_COOKIE_SECURE", "true");
        let config = Config::resolve(
            Args::parse_from(["cs-server".to_string()]),
            EnvVars::from_dotenv(&BTreeMap::new()),
        )
        .unwrap();
        std::env::remove_var("CS_BIND");
        std::env::remove_var("CS_SERVER_LOG");
        std::env::remove_var("CS_AGENT_TOKEN");
        std::env::remove_var("CS_COOKIE_SECURE");
        assert_eq!(config.bind, "127.0.0.1:8080");
        assert_eq!(config.log, "info");
    }

    #[test]
    fn dotenv_supplies_values() {
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let file = parse_dotenv(std::io::Cursor::new(
            "CS_BIND=0.0.0.0:9300\n\
             CS_AGENT_TOKEN=file-token\n\
             CS_SERVER_LOG=debug\n\
             CS_COOKIE_SECURE=true\n",
        ))
        .unwrap();
        let config = Config::resolve(
            Args::parse_from(["cs-server".to_string()]),
            EnvVars::from_dotenv(&file),
        )
        .unwrap();
        assert_eq!(config.bind, "0.0.0.0:9300");
        assert_eq!(config.agent_token, "file-token");
        assert_eq!(config.log, "debug");
        assert!(config.cookie_secure);
    }

    #[test]
    fn exported_environment_wins_over_dotenv() {
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let file = parse_dotenv(std::io::Cursor::new(
            "CS_BIND=0.0.0.0:9300\nCS_AGENT_TOKEN=file-token\nCS_COOKIE_SECURE=true\n",
        ))
        .unwrap();
        std::env::set_var("CS_BIND", "127.0.0.1:9400");
        let vars = EnvVars::from_dotenv(&file);
        std::env::remove_var("CS_BIND");
        let config = Config::resolve(Args::parse_from(["cs-server".to_string()]), vars).unwrap();
        assert_eq!(config.bind, "127.0.0.1:9400");
        assert_eq!(config.agent_token, "file-token");
    }

    #[test]
    fn malformed_dotenv_is_rejected() {
        let error = format!(
            "{:#}",
            parse_dotenv(std::io::Cursor::new("CS_BIND\n")).unwrap_err()
        );
        assert!(error.contains("cannot parse"), "{error}");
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
    fn production_allows_a_plaintext_cookie_and_reports_it() {
        // 允许启动，但配置必须如实反映"不安全的会话"，由控制台和日志去提示。
        let config = resolve(&["--agent-token", "t", "--cookie-secure", "false"]).unwrap();
        assert_eq!(config.env, Env::Production);
        assert!(!config.cookie_secure);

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
