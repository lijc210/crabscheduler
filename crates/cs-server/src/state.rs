use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use cs_core::api::ScriptVersionSource;
use cs_core::release::sha256;
use cs_core::CsResult;
use tokio::sync::{Mutex, Notify, RwLock};
use uuid::Uuid;

use crate::config::Config;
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
    pub scripts: ScriptStore,
    pub started_at: DateTime<Utc>,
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
        let root = &config.scripts_dir;
        let script_source = crate::script_releases::source(root)?;
        let prefix: &[u8] = match script_source {
            ScriptVersionSource::Git => b"git:",
            ScriptVersionSource::Snapshot => b"snapshot:",
        };
        let store = store.with_script_scope(sha256(
            &[prefix, root.as_os_str().as_encoded_bytes()].concat(),
        ));
        let scripts = ScriptStore::new(config.scripts_dir.clone());
        Ok(Self {
            primary_store: store.clone(),
            store,
            config: Arc::new(config),
            runtime_config,
            scripts,
            started_at: Utc::now(),
            script_source,
            snapshot_scan: Arc::default(),
            release_files: Arc::default(),
            planned_runs: Arc::default(),
            queue_notify: Arc::default(),
        })
    }
}
