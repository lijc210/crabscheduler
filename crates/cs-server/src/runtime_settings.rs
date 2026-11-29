use std::sync::Arc;

use cs_core::api::{
    AgentHeartbeatPolicy, RetentionPolicy, RuntimeSettings, ScriptFilters,
    MAX_AGENT_POLL_INTERVAL_SECS, MAX_LOG_CAPTURE_LINES, MAX_LOG_STREAM_KIB,
};
use cs_core::{CsError, CsResult};
use tokio::sync::{watch, Mutex};

use crate::{script_filters, store::Store};

/// One global policy, persisted in the primary database and shared by all workspaces.
#[derive(Clone)]
pub struct RuntimeConfig {
    store: Store,
    current: Arc<watch::Sender<RuntimeSettings>>,
    filters: Arc<watch::Sender<ScriptFilters>>,
    write_lock: Arc<Mutex<()>>,
}

impl RuntimeConfig {
    pub async fn load(store: Store) -> CsResult<Self> {
        let settings = store.runtime_settings().await?;
        let filters = store.script_filters().await?;
        Ok(Self {
            store,
            current: Arc::new(watch::Sender::new(settings)),
            filters: Arc::new(watch::Sender::new(filters)),
            write_lock: Arc::default(),
        })
    }

    pub fn get(&self) -> RuntimeSettings {
        *self.current.borrow()
    }

    pub fn script_filters(&self) -> ScriptFilters {
        self.filters.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<RuntimeSettings> {
        self.current.subscribe()
    }

    pub fn subscribe_script_filters(&self) -> watch::Receiver<ScriptFilters> {
        self.filters.subscribe()
    }

    /// Replace the script hide rules and return the saved state.
    pub async fn update_script_filters(&self, patterns: Vec<String>) -> CsResult<ScriptFilters> {
        let patterns = script_filters::validate(&patterns)?;
        let config = self.clone();
        tokio::spawn(async move {
            let _guard = config.write_lock.lock().await;
            let saved = config.store.save_script_filters(&patterns).await?;
            config.filters.send_replace(saved.clone());
            Ok(saved)
        })
        .await
        .map_err(|err| CsError::internal(format!("failed to update script filters: {err}")))?
    }

    pub async fn update(&self, policy: AgentHeartbeatPolicy) -> CsResult<RuntimeSettings> {
        let max = MAX_AGENT_POLL_INTERVAL_SECS;
        if !(1..=max).contains(&policy.poll_interval_secs)
            || !(1..=max).contains(&policy.check_interval_secs)
            || !(1..=max as i64).contains(&policy.offline_after_secs)
        {
            return Err(CsError::validation(format!(
                "参数须为 1 到 {max} 之间的整数秒"
            )));
        }
        if policy.offline_after_secs <= policy.poll_interval_secs as i64 {
            return Err(CsError::validation("离线超时必须大于 Agent 上报间隔"));
        }
        if policy.offline_after_secs < policy.check_interval_secs as i64 {
            return Err(CsError::validation("离线超时不能小于离线检查间隔"));
        }
        self.update_settings(move |settings| settings.agent_heartbeat = policy)
            .await
    }

    pub async fn update_log_capture(
        &self,
        head_lines: u32,
        tail_lines: u32,
        max_stream_kib: Option<u32>,
    ) -> CsResult<RuntimeSettings> {
        if head_lines > MAX_LOG_CAPTURE_LINES || tail_lines > MAX_LOG_CAPTURE_LINES {
            return Err(CsError::validation(format!(
                "日志行数须为 0 到 {MAX_LOG_CAPTURE_LINES} 之间的整数"
            )));
        }
        if max_stream_kib.is_some_and(|limit| !(1..=MAX_LOG_STREAM_KIB).contains(&limit)) {
            return Err(CsError::validation(format!(
                "单流上限须为 1 到 {MAX_LOG_STREAM_KIB} KiB 之间的整数"
            )));
        }
        self.update_settings(move |settings| {
            settings.log_capture.head_lines = head_lines;
            settings.log_capture.tail_lines = tail_lines;
            if let Some(limit) = max_stream_kib {
                settings.log_capture.max_stream_kib = limit;
            }
        })
        .await
    }

    pub async fn update_retention(&self, policy: RetentionPolicy) -> CsResult<RuntimeSettings> {
        self.update_settings(move |settings| settings.retention = policy)
            .await
    }

    async fn update_settings(
        &self,
        change: impl FnOnce(&mut RuntimeSettings) + Send + 'static,
    ) -> CsResult<RuntimeSettings> {
        // Serialize writes through commit and notification. Once accepted, a dropped HTTP
        // connection must not leave the database and live policy out of sync.
        let config = self.clone();
        tokio::spawn(async move {
            let _guard = config.write_lock.lock().await;
            let current = config.get();
            let mut next = current;
            change(&mut next);
            if current.agent_heartbeat == next.agent_heartbeat
                && current.log_capture == next.log_capture
                && current.retention == next.retention
            {
                return Ok(current);
            }
            let saved = config.store.save_runtime_settings(next).await?;
            config.current.send_replace(saved);
            Ok(saved)
        })
        .await
        .map_err(|err| CsError::internal(format!("failed to update runtime settings: {err}")))?
    }
}
