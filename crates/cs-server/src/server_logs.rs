//! In-memory capture of the control plane's own runtime log.
//!
//! The console shows these lines under 配置管理 → 服务端日志. They are kept only
//! in memory (the newest [`SERVER_LOG_BUFFER_LINES`] lines) and are cleared when
//! the process restarts; stdout remains the durable destination chosen by the
//! operator.
//!
//! Runtime logs are always written in English, independent of the console's
//! display language. Do not introduce non-English text into `tracing` events.

use std::collections::VecDeque;
use std::error::Error;
use std::fmt::Debug;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use chrono::Utc;
use cs_core::api::{
    AgentLogEntry, AgentLogLevel, MAX_AGENT_LOG_MESSAGE_CHARS, SERVER_LOG_BUFFER_LINES,
};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

static LOGS: OnceLock<ServerLogs> = OnceLock::new();

/// Shared buffer, cheap to clone into the tracing layer.
#[derive(Clone, Default)]
pub struct ServerLogs {
    entries: Arc<Mutex<VecDeque<AgentLogEntry>>>,
    next_seq: Arc<AtomicU64>,
}

impl ServerLogs {
    fn push(&self, level: AgentLogLevel, target: &str, message: String) {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let entry = AgentLogEntry {
            seq,
            at: Utc::now(),
            level,
            target: target.to_owned(),
            message: truncate(message),
        };
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries.push_back(entry);
        while entries.len() > SERVER_LOG_BUFFER_LINES {
            entries.pop_front();
        }
    }

    fn page(&self, after: u64, limit: usize) -> (Vec<AgentLogEntry>, u64, u64) {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let fresh = entries
            .iter()
            .filter(|entry| entry.seq > after)
            .take(limit)
            .cloned()
            .collect();
        let latest = entries.back().map_or(0, |entry| entry.seq);
        let oldest = entries.front().map_or(0, |entry| entry.seq);
        (fresh, latest, oldest)
    }
}

/// Install the stdout + in-memory subscriber. The console buffer is a
/// process-wide singleton because the log belongs to this server instance.
pub fn install(level: &str) {
    let filter = EnvFilter::new(level);
    let logs = ServerLogs::default();
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .with(CaptureLayer { logs: logs.clone() })
        .init();
    let _ = LOGS.set(logs);
}

/// Lines after `after`, plus the newest and oldest sequence still retained.
pub fn page(after: u64, limit: usize) -> (Vec<AgentLogEntry>, u64, u64) {
    LOGS.get()
        .map_or_else(|| (Vec::new(), 0, 0), |logs| logs.page(after, limit))
}

fn truncate(mut message: String) -> String {
    if message.chars().count() <= MAX_AGENT_LOG_MESSAGE_CHARS {
        return message;
    }
    message = message
        .chars()
        .take(MAX_AGENT_LOG_MESSAGE_CHARS)
        .collect::<String>();
    message.push('…');
    message
}

/// Collects an event's fields into a single line, mirroring the agent.
#[derive(Default)]
struct Fields {
    message: String,
    extra: Vec<String>,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.record(field.name(), value.to_owned());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        self.record(field.name(), format!("{value:?}"));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.record(field.name(), value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.record(field.name(), value.to_string());
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.record(field.name(), value.to_string());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.record(field.name(), value.to_string());
    }

    fn record_error(&mut self, field: &Field, value: &(dyn Error + 'static)) {
        self.record(field.name(), value.to_string());
    }
}

impl Fields {
    fn record(&mut self, name: &str, value: String) {
        if name == "message" {
            self.message = value;
        } else {
            self.extra.push(format!("{name}={value}"));
        }
    }
}

struct CaptureLayer {
    logs: ServerLogs,
}

impl<S: Subscriber> Layer<S> for CaptureLayer {
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
        let metadata = event.metadata();
        let mut fields = Fields::default();
        event.record(&mut fields);
        let mut message = fields.message;
        if !fields.extra.is_empty() {
            if !message.is_empty() {
                message.push(' ');
            }
            message.push_str(&fields.extra.join(" "));
        }
        self.logs
            .push(level(metadata.level()), metadata.target(), message);
    }
}

fn level(level: &Level) -> AgentLogLevel {
    match *level {
        Level::ERROR => AgentLogLevel::Error,
        Level::WARN => AgentLogLevel::Warn,
        Level::INFO => AgentLogLevel::Info,
        Level::DEBUG => AgentLogLevel::Debug,
        Level::TRACE => AgentLogLevel::Trace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_is_incremental_and_bounded() {
        let logs = ServerLogs::default();
        for index in 0..SERVER_LOG_BUFFER_LINES + 10 {
            logs.push(AgentLogLevel::Info, "test", format!("line {index}"));
        }

        let (entries, latest, oldest) = logs.page(0, 5);
        assert_eq!(oldest, 11);
        assert_eq!(latest, SERVER_LOG_BUFFER_LINES as u64 + 10);
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].seq, 11);

        let (entries, _, _) = logs.page(latest - 1, 10);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].seq, latest);
    }

    #[test]
    fn uninstalled_buffer_reads_as_empty() {
        // The global is only set by `install`, which the test binary never calls.
        let (entries, latest, oldest) = page(0, 10);
        assert!(entries.is_empty());
        assert_eq!(latest, 0);
        assert_eq!(oldest, 0);
    }
}
