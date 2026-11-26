use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use cs_core::api::ScriptVersionSource;
use cs_core::release::sha256;
use cs_core::CsResult;
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use crate::config::Config;
use crate::runtime_settings::RuntimeConfig;
use crate::scripts::ScriptStore;
use crate::store::Store;

/// Shared, cheaply cloneable application context.
#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub config: Arc<Config>,
    pub runtime_config: RuntimeConfig,
    pub scripts: ScriptStore,
    pub started_at: DateTime<Utc>,
    pub(crate) is_git_repository: Option<bool>,
    pub(crate) script_source: Option<ScriptVersionSource>,
    pub(crate) snapshot_scan: Arc<Mutex<()>>,
    pub(crate) planned_runs: Arc<RwLock<HashMap<Uuid, PlannedRun>>>,
}

pub(crate) struct PlannedRun {
    pub job_updated_at: DateTime<Utc>,
    pub due_at: DateTime<Utc>,
}

impl AppState {
    pub fn new(
        mut store: Store,
        mut config: Config,
        scripts_root: Option<PathBuf>,
        runtime_config: RuntimeConfig,
    ) -> CsResult<Self> {
        let script_source = if let Some(root) = scripts_root {
            let kind = crate::script_releases::source(&root)?;
            let prefix: &[u8] = match kind {
                ScriptVersionSource::Git => b"git:",
                ScriptVersionSource::Snapshot => b"snapshot:",
            };
            store = store.with_script_scope(sha256(
                &[prefix, root.as_os_str().as_encoded_bytes()].concat(),
            ));
            config.scripts_dir = root;
            Some(kind)
        } else {
            None
        };
        let is_git_repository = script_source
            .or_else(|| crate::script_releases::source(&config.scripts_dir).ok())
            .map(|kind| matches!(kind, ScriptVersionSource::Git));
        let scripts = ScriptStore::new(config.scripts_dir.clone());
        Ok(Self {
            store,
            config: Arc::new(config),
            runtime_config,
            scripts,
            started_at: Utc::now(),
            is_git_repository,
            script_source,
            snapshot_scan: Arc::default(),
            planned_runs: Arc::default(),
        })
    }
}
