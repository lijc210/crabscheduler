use std::sync::Arc;

use chrono::{DateTime, Utc};

use crate::config::Config;
use crate::store::Store;

/// Shared, cheaply cloneable application context.
#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub config: Arc<Config>,
    pub started_at: DateTime<Utc>,
}

impl AppState {
    pub fn new(store: Store, config: Config) -> Self {
        Self {
            store,
            config: Arc::new(config),
            started_at: Utc::now(),
        }
    }
}
