//! In-memory cache of the runtime log lines each agent pushes with its contact.
//!
//! Node identity is global, so the cache is intentionally not stored per
//! workspace: one instance is shared by every `AppState` built by
//! [`crate::workspaces::load`]. Lines are kept only in memory; a server restart
//! starts from an empty buffer and the next contact repopulates it.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use cs_core::api::{
    AgentLogEntry, AgentLogPage, AGENT_LOG_BUFFER_LINES, MAX_AGENT_LOG_MESSAGE_CHARS,
};
use tokio::sync::RwLock;
use uuid::Uuid;

/// Nodes cached at once, so a burst of registrations cannot grow this without
/// bound. The least recently heard node is evicted first.
const MAX_TRACKED_AGENTS: usize = 1024;

/// A console poll renews its node's subscription. The window is a few times the
/// panel's poll interval so a slow request or a hidden tab does not drop the
/// stream, while closing the panel still stops it promptly.
const WATCH_TTL: Duration = Duration::from_secs(15);

/// Shared, cheaply cloneable store of agent log lines.
#[derive(Clone, Default)]
pub struct AgentLogs {
    nodes: Arc<RwLock<HashMap<Uuid, Node>>>,
}

#[derive(Default)]
struct Node {
    entries: VecDeque<AgentLogEntry>,
    latest_seq: u64,
    /// Identifies the agent process that produced the buffered lines.
    session: Option<Uuid>,
    received_at: Option<DateTime<Utc>>,
}

impl AgentLogs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Store freshly reported lines.
    ///
    /// Lines at or below the highest stored sequence are ignored: long-poll
    /// retries resend the same batch, and a replayed batch must not duplicate
    /// entries. A changed session means the agent restarted and its sequence
    /// numbers began again, so the previous stream is dropped.
    pub async fn ingest(&self, agent_id: Uuid, session: Option<Uuid>, batch: &[AgentLogEntry]) {
        if batch.is_empty() {
            return;
        }
        let mut nodes = self.nodes.write().await;
        if !nodes.contains_key(&agent_id) && nodes.len() >= MAX_TRACKED_AGENTS {
            if let Some(oldest) = nodes
                .iter()
                .min_by_key(|(_, node)| node.received_at)
                .map(|(id, _)| *id)
            {
                nodes.remove(&oldest);
            }
        }
        let node = nodes.entry(agent_id).or_default();
        if session.is_some() && node.session != session {
            node.entries.clear();
            node.latest_seq = 0;
            node.session = session;
        }
        for entry in batch {
            if entry.seq <= node.latest_seq {
                continue;
            }
            node.entries.push_back(AgentLogEntry {
                seq: entry.seq,
                at: entry.at,
                level: entry.level,
                target: clamp(&entry.target),
                message: clamp(&entry.message),
            });
            node.latest_seq = entry.seq;
        }
        while node.entries.len() > AGENT_LOG_BUFFER_LINES {
            node.entries.pop_front();
        }
        node.received_at = Some(Utc::now());
    }

    /// Lines after `after`, oldest first, capped at `limit`.
    pub async fn page(&self, agent_id: Uuid, after: u64, limit: usize) -> AgentLogPage {
        let nodes = self.nodes.read().await;
        let Some(node) = nodes.get(&agent_id) else {
            return AgentLogPage {
                entries: Vec::new(),
                latest_seq: 0,
                oldest_seq: 0,
                received_at: None,
            };
        };
        AgentLogPage {
            entries: node
                .entries
                .iter()
                .filter(|entry| entry.seq > after)
                .take(limit)
                .cloned()
                .collect(),
            latest_seq: node.latest_seq,
            oldest_seq: node.entries.front().map_or(0, |entry| entry.seq),
            received_at: node.received_at,
        }
    }

    /// Drop everything cached for a node, e.g. after it is retired.
    pub async fn forget(&self, agent_id: Uuid) {
        self.nodes.write().await.remove(&agent_id);
    }

    /// Session and highest sequence held for a node, used to tell the agent
    /// where to resume when a stream opens.
    pub async fn cursor(&self, agent_id: Uuid) -> (Option<Uuid>, u64) {
        let nodes = self.nodes.read().await;
        nodes
            .get(&agent_id)
            .map_or((None, 0), |node| (node.session, node.latest_seq))
    }
}

/// In-memory record of which nodes a console is currently watching.
///
/// This is deliberately not a setting: it is created when someone opens the log
/// panel, renewed by every read, and gone shortly after the panel closes.
#[derive(Clone)]
pub struct LogWatches {
    inner: Arc<Mutex<HashMap<Uuid, Instant>>>,
    ttl: Duration,
}

impl Default for LogWatches {
    fn default() -> Self {
        Self::new(WATCH_TTL)
    }
}

impl LogWatches {
    pub fn new(ttl: Duration) -> Self {
        Self {
            inner: Arc::default(),
            ttl,
        }
    }

    /// Renew the subscription and report whether this is a fresh one, so the
    /// caller can wake idle long polls only once instead of on every poll.
    pub fn watch(&self, agent_id: Uuid) -> bool {
        let now = Instant::now();
        let mut watches = self.lock();
        let fresh = watches
            .get(&agent_id)
            .is_none_or(|expires_at| *expires_at <= now);
        watches.insert(agent_id, now + self.ttl);
        fresh
    }

    pub fn is_active(&self, agent_id: Uuid) -> bool {
        let now = Instant::now();
        let mut watches = self.lock();
        match watches.get(&agent_id) {
            Some(expires_at) if *expires_at > now => true,
            Some(_) => {
                watches.remove(&agent_id);
                false
            }
            None => false,
        }
    }

    /// Stop streaming immediately, e.g. when the node is retired.
    pub fn forget(&self, agent_id: Uuid) {
        self.lock().remove(&agent_id);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, Instant>> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Agents may be older or newer than the server; never trust their sizes.
fn clamp(value: &str) -> String {
    if value.chars().count() <= MAX_AGENT_LOG_MESSAGE_CHARS {
        return value.to_owned();
    }
    let mut text: String = value.chars().take(MAX_AGENT_LOG_MESSAGE_CHARS).collect();
    text.push('…');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use cs_core::api::AgentLogLevel;

    fn entry(seq: u64, message: &str) -> AgentLogEntry {
        AgentLogEntry {
            seq,
            at: Utc::now(),
            level: AgentLogLevel::Info,
            target: "cs_agent".into(),
            message: message.into(),
        }
    }

    #[tokio::test]
    async fn returns_only_lines_after_the_cursor() {
        let logs = AgentLogs::new();
        let id = Uuid::new_v4();
        logs.ingest(id, None, &[entry(1, "one"), entry(2, "two")])
            .await;

        let page = logs.page(id, 1, 10).await;
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].message, "two");
        assert_eq!(page.latest_seq, 2);
        assert_eq!(page.oldest_seq, 1);
        assert!(page.received_at.is_some());
    }

    #[tokio::test]
    async fn replayed_batches_are_not_duplicated() {
        let logs = AgentLogs::new();
        let id = Uuid::new_v4();
        let batch = [entry(1, "one"), entry(2, "two")];
        logs.ingest(id, None, &batch).await;
        logs.ingest(id, None, &batch).await;

        let page = logs.page(id, 0, 10).await;
        assert_eq!(page.entries.len(), 2);
    }

    #[tokio::test]
    async fn a_new_session_discards_the_old_stream() {
        let logs = AgentLogs::new();
        let id = Uuid::new_v4();
        let first = Uuid::new_v4();
        logs.ingest(id, Some(first), &[entry(1, "before restart")])
            .await;

        // The restarted process starts again at sequence 1.
        logs.ingest(id, Some(Uuid::new_v4()), &[entry(1, "after restart")])
            .await;

        let page = logs.page(id, 0, 10).await;
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].message, "after restart");
        assert_eq!(page.latest_seq, 1);
    }

    #[tokio::test]
    async fn keeps_only_the_newest_lines() {
        let logs = AgentLogs::new();
        let id = Uuid::new_v4();
        let batch: Vec<_> = (1..=AGENT_LOG_BUFFER_LINES as u64 + 5)
            .map(|seq| entry(seq, "line"))
            .collect();
        logs.ingest(id, None, &batch).await;

        let page = logs.page(id, 0, AGENT_LOG_BUFFER_LINES).await;
        assert_eq!(page.entries.len(), AGENT_LOG_BUFFER_LINES);
        assert_eq!(page.oldest_seq, 6);
        assert_eq!(page.latest_seq, AGENT_LOG_BUFFER_LINES as u64 + 5);
    }

    #[tokio::test]
    async fn unknown_agents_have_an_empty_page() {
        let logs = AgentLogs::new();
        let page = logs.page(Uuid::new_v4(), 0, 10).await;
        assert!(page.entries.is_empty());
        assert_eq!(page.latest_seq, 0);
        assert!(page.received_at.is_none());
    }

    #[tokio::test]
    async fn watches_expire_without_a_reader() {
        let watches = LogWatches::new(Duration::from_millis(40));
        let id = Uuid::new_v4();
        assert!(!watches.is_active(id));

        // The first read creates the subscription, later reads only renew it.
        assert!(watches.watch(id));
        assert!(!watches.watch(id));
        assert!(watches.is_active(id));

        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(!watches.is_active(id));
        // A closed panel therefore opens a fresh stream on the next visit.
        assert!(watches.watch(id));
    }
}
