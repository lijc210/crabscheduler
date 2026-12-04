use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use cs_core::api::ScriptVersionSource;
use cs_core::release::sha256;
use cs_core::{CsError, CsResult};
use tokio::sync::{Mutex, Notify, RwLock};
use uuid::Uuid;

use crate::agent_logs::{AgentLogs, LogWatches};
use crate::config::Config;
use crate::run_log_streams::RunLogStreams;
use crate::runtime_settings::RuntimeConfig;
use crate::scripts::ScriptStore;
use crate::store::Store;

/// Shared, cheaply cloneable application context.
#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub(crate) primary_store: Store,
    pub config: Arc<Config>,
    pub runtime_config: RuntimeConfig,
    /// Script store of this workspace; `None` for the console-only state that
    /// exists before the first workspace is created.
    pub scripts: Option<ScriptStore>,
    pub started_at: DateTime<Utc>,
    /// Display name of this workspace.
    pub workspace_name: String,
    /// Runtime log lines recently reported by every node. Shared across
    /// workspaces because agent identity is global.
    pub agent_logs: AgentLogs,
    /// Nodes whose log panel is open right now, also global and never persisted.
    pub log_watches: LogWatches,
    /// Live output of running executions, only while a console watches them.
    pub run_log_streams: RunLogStreams,
    pub(crate) script_source: ScriptVersionSource,
    pub(crate) snapshot_scan: Arc<Mutex<()>>,
    pub(crate) release_files: Arc<RwLock<()>>,
    pub(crate) planned_runs: Arc<RwLock<HashMap<Uuid, PlannedRun>>>,
    pub(crate) queue_notify: Arc<Notify>,
}

pub(crate) struct PlannedRun {
    pub job_updated_at: DateTime<Utc>,
    pub due_at: DateTime<Utc>,
}

impl AppState {
    pub fn new(store: Store, config: Config, runtime_config: RuntimeConfig) -> CsResult<Self> {
        let (script_source, scripts, store) = match &config.scripts_dir {
            Some(root) => {
                let script_source = crate::script_releases::source(root)?;
                let prefix: &[u8] = match script_source {
                    ScriptVersionSource::Git => b"git:",
                    ScriptVersionSource::Snapshot => b"snapshot:",
                };
                let store = store.with_script_scope(sha256(
                    &[prefix, root.as_os_str().as_encoded_bytes()].concat(),
                ));
                (script_source, Some(ScriptStore::new(root.clone())), store)
            }
            // No workspace yet: nothing may be scoped to a script directory, so
            // every request that needs one is rejected before it gets here.
            None => (ScriptVersionSource::Snapshot, None, store),
        };
        Ok(Self {
            primary_store: store.clone(),
            store,
            config: Arc::new(config),
            runtime_config,
            scripts,
            started_at: Utc::now(),
            workspace_name: "默认空间".to_owned(),
            agent_logs: AgentLogs::new(),
            log_watches: LogWatches::default(),
            run_log_streams: RunLogStreams::default(),
            script_source,
            snapshot_scan: Arc::default(),
            release_files: Arc::default(),
            planned_runs: Arc::default(),
            queue_notify: Arc::default(),
        })
    }

    /// Script store of a workspace, or the console-only error when this state
    /// has no workspace yet.
    pub fn scripts(&self) -> CsResult<&ScriptStore> {
        self.scripts.as_ref().ok_or_else(no_workspace)
    }

    /// Script root of a workspace; see [`AppState::scripts`].
    pub fn scripts_root(&self) -> CsResult<&std::path::Path> {
        self.config.scripts_dir.as_deref().ok_or_else(no_workspace)
    }
}

fn no_workspace() -> CsError {
    CsError::not_found("还没有工作空间，请先在控制台创建")
}
