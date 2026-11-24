use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::config::Config;
use crate::scripts::ScriptStore;
use crate::store::Store;

/// Shared, cheaply cloneable application context.
#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub config: Arc<Config>,
    pub scripts: ScriptStore,
    pub started_at: DateTime<Utc>,
    pub(crate) planned_runs: Arc<RwLock<HashMap<Uuid, PlannedRun>>>,
}

pub(crate) struct PlannedRun {
    pub job_updated_at: DateTime<Utc>,
    pub due_at: DateTime<Utc>,
}

impl AppState {
    pub fn new(store: Store, config: Config) -> Self {
        let scripts = ScriptStore::new(config.scripts_dir.clone());
        Self {
            store,
            config: Arc::new(config),
            scripts,
            started_at: Utc::now(),
            planned_runs: Arc::default(),
        }
    }
}
