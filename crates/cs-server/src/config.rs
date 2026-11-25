use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Clone, Parser)]
#[command(name = "cs-server", version, about = "Crabscheduler control plane")]
pub struct Config {
    /// Address the HTTP server listens on.
    #[arg(long, env = "CS_BIND", default_value = "127.0.0.1:8080")]
    pub bind: String,

    /// SQLite connection string. Postgres support is planned.
    #[arg(
        long,
        env = "CS_DATABASE_URL",
        default_value = "sqlite://data/crabscheduler.db"
    )]
    pub database_url: String,

    /// Shared secret agents must present as `Authorization: Bearer <token>`.
    #[arg(
        long,
        env = "CS_AGENT_TOKEN",
        default_value = "dev-agent-token-change-me"
    )]
    pub agent_token: String,

    /// Directory containing the built web UI. Served when it exists.
    #[arg(long, env = "CS_WEB_DIR", default_value = "web/dist")]
    pub web_dir: PathBuf,

    /// Directory whose regular files are exposed as editable scripts in the UI.
    #[arg(long, env = "CS_SCRIPTS_DIR", default_value = "scripts")]
    pub scripts_dir: PathBuf,

    /// Enable script versions and releases for a trusted console.
    #[arg(long, env = "CS_SCRIPT_RELEASE_ENABLED", default_value_t = false)]
    pub script_release_enabled: bool,

    /// Persistent content-addressed storage for published scripts.
    #[arg(
        long,
        env = "CS_SCRIPT_RELEASE_DIR",
        default_value = "data/script-releases"
    )]
    pub script_release_dir: PathBuf,

    /// How long an agent owns a run before the lease is considered expired.
    #[arg(long, env = "CS_AGENT_LEASE_SECS", default_value_t = 120)]
    pub agent_lease_secs: i64,

    /// An agent without a heartbeat for this long is reported as offline.
    #[arg(long, env = "CS_AGENT_OFFLINE_SECS", default_value_t = 90)]
    pub agent_offline_secs: i64,

    /// Tracing filter, e.g. `info`, `debug`, `cs_server=debug,tower_http=debug`.
    #[arg(long, env = "CS_LOG", default_value = "info")]
    pub log: String,
}
