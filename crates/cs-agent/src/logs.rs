//! In-process buffer of the agent's own runtime log lines.
//!
//! The console shows these lines for each node, so every event that passes the
//! configured filter is also kept in a bounded ring buffer. The main loop ships
//! the lines the server has not stored yet with its next contact request; when
//! the server is unreachable the newest lines simply age out of the buffer.
//!
//! Runtime logs are always written in English, independent of the console's
//! display language. Do not introduce non-English text into `tracing` events.

use std::collections::VecDeque;
use std::error::Error;
use std::fmt::Debug;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use cs_core::api::{
    AgentLogEntry, AgentLogLevel, AGENT_LOG_BUFFER_LINES, MAX_AGENT_LOG_MESSAGE_CHARS,
};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::Layer;

/// Lines kept in memory until the server stores them.
pub struct LogBuffer {
    entries: Mutex<VecDeque<AgentLogEntry>>,
    next_seq: AtomicU64,
}

impl Default for LogBuffer {
    fn default() -> Self {
        Self {
            entries: Mutex::new(VecDeque::with_capacity(AGENT_LOG_BUFFER_LINES)),
            next_seq: AtomicU64::new(1),
        }
    }
}

impl LogBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Append one line, keeping the buffer bounded.
    ///
    /// Logging must never take the agent down, so a poisoned lock is recovered
    /// instead of propagated.
    fn push(&self, level: AgentLogLevel, target: &str, message: String) {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let entry = AgentLogEntry {
            seq,
            at: Utc::now(),
            level,
            target: target.to_owned(),
            message,
        };
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries.push_back(entry);
        while entries.len() > AGENT_LOG_BUFFER_LINES {
            entries.pop_front();
        }
    }

    /// Lines newer than `after`, oldest first.
    ///
    /// When more than `limit` lines are pending the oldest are skipped so a
    /// node that just reconnected reports current activity instead of lagging
    /// behind a long backlog forever.
    pub fn pending(&self, after: u64, limit: usize) -> Vec<AgentLogEntry> {
        if limit == 0 {
            return Vec::new();
        }
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let pending = entries.iter().filter(|entry| entry.seq > after).count();
        entries
            .iter()
            .filter(|entry| entry.seq > after)
            .skip(pending.saturating_sub(limit))
            .cloned()
            .collect()
    }
}

/// Collects the textual representation of an event's fields.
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
        self.record(
            field.name(),
            format!("{value} (source: {:?})", value.source()),
        );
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

/// `tracing` layer that mirrors events into a [`LogBuffer`].
pub struct CaptureLayer {
    buffer: Arc<LogBuffer>,
}

impl CaptureLayer {
    pub fn new(buffer: Arc<LogBuffer>) -> Self {
        Self { buffer }
    }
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
        if message.chars().count() > MAX_AGENT_LOG_MESSAGE_CHARS {
            message = message.chars().take(MAX_AGENT_LOG_MESSAGE_CHARS).collect();
            message.push('…');
        }
        self.buffer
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
    use tracing::info;
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn keeps_only_the_newest_pending_lines() {
        let buffer = LogBuffer::new();
        for index in 0..10 {
            buffer.push(AgentLogLevel::Info, "test", format!("line {index}"));
        }

        let pending = buffer.pending(0, 3);
        assert_eq!(pending.len(), 3);
        assert_eq!(pending[0].message, "line 7");
        assert_eq!(pending[2].message, "line 9");
    }

    #[test]
    fn returns_only_lines_after_the_cursor() {
        let buffer = LogBuffer::new();
        buffer.push(AgentLogLevel::Info, "test", "one".into());
        buffer.push(AgentLogLevel::Warn, "test", "two".into());

        let pending = buffer.pending(1, 10);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].seq, 2);
        assert_eq!(pending[0].level, AgentLogLevel::Warn);
    }

    #[test]
    fn buffer_stays_bounded() {
        let buffer = LogBuffer::new();
        for _ in 0..AGENT_LOG_BUFFER_LINES + 20 {
            buffer.push(AgentLogLevel::Info, "test", "line".into());
        }
        let entries = buffer
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(entries.len(), AGENT_LOG_BUFFER_LINES);
    }

    #[test]
    fn capture_layer_records_events_with_fields() {
        let buffer = Arc::new(LogBuffer::new());
        let subscriber = tracing_subscriber::registry().with(CaptureLayer::new(buffer.clone()));
        tracing::subscriber::with_default(subscriber, || {
            info!(
                workspace = "default",
                commit = "abc",
                "script version ready"
            );
        });

        let pending = buffer.pending(0, 10);
        assert_eq!(pending.len(), 1);
        assert_eq!(
            pending[0].message,
            "script version ready workspace=default commit=abc"
        );
        assert_eq!(pending[0].target, module_path!());
    }
}
