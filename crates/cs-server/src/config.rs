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
    #[arg(long, env = "CS_AGENT_TOKEN", hide_env_values = true)]
    pub agent_token: String,

    /// Directory containing the built web UI. Served when it exists.
    #[arg(long, env = "CS_WEB_DIR", default_value = "web/dist")]
    pub web_dir: PathBuf,

    /// JSON object mapping workspace IDs to script directories, e.g.
    /// `{"default":"scripts"}`. Plain paths are rejected.
    #[arg(
        long,
        env = "CS_SCRIPTS_DIR",
        default_value = r#"{"default":"scripts"}"#
    )]
    pub scripts_dir: PathBuf,

    /// Persistent content-addressed storage for published scripts.
    #[arg(
        long,
        env = "CS_SCRIPT_RELEASE_DIR",
        default_value = "data/script-releases"
    )]
    pub script_release_dir: PathBuf,

    /// Private directory for automatic and manual YAML configuration backups.
    #[arg(long, env = "CS_BACKUP_DIR", default_value = "data/backups")]
    pub backup_dir: PathBuf,

    /// Tracing filter, e.g. `info`, `debug`, `cs_server=debug,tower_http=debug`.
    #[arg(long, env = "CS_LOG", default_value = "info")]
    pub log: String,
}
