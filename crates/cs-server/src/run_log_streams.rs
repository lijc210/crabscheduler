//! In-memory live output of running executions.
//!
//! A run's stdout/stderr still arrive once with the result and are archived by
//! [`crate::run_logs`]. This module only holds lines that the agent streams
//! while a console has the run's live panel open, and it drops them as soon as
//! the run ends or the panel closes, so nothing here survives a restart.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cs_core::api::{RunLogEntry, RunLogPage, RUN_LOG_BUFFER_LINES};
use uuid::Uuid;

/// Runs buffered at once; a burst of panels cannot grow this without bound.
const MAX_TRACKED_RUNS: usize = 64;

/// A console poll renews its run's subscription. A few times the panel's poll
/// interval, so a slow request or a hidden tab does not drop the stream, while
/// closing the panel still stops it promptly.
const WATCH_TTL: Duration = Duration::from_secs(15);

/// How long the "this run is over" marker survives. It carries no lines; it
/// only keeps a still-polling panel from reopening a stream for a run whose
/// result has not reached the database yet.
const CLOSED_TTL: Duration = Duration::from_secs(30);

/// Shared, cheaply cloneable store of live run output.
#[derive(Clone)]
pub struct RunLogStreams {
    inner: Arc<Mutex<HashMap<Uuid, Run>>>,
    ttl: Duration,
}

struct Run {
    /// Node executing the run; `None` until the run has been leased.
    agent_id: Option<Uuid>,
    /// Session of the agent process that produced the buffered lines.
    session: Option<Uuid>,
    entries: VecDeque<RunLogEntry>,
    latest_seq: u64,
    /// Lines the agent had to drop because the console could not keep up.
    dropped: u64,
    /// The process ended; lines were dropped and the stream must not reopen.
    closed: bool,
    expires_at: Instant,
}

/// What happened to a push from the agent.
pub enum Ingest {
    /// Lines stored; the agent should resume after `latest_seq`.
    Accepted { latest_seq: u64 },
    /// Nobody is watching this run any more (or it belongs to another node),
    /// so the agent should stop streaming it.
    Stop,
}

impl Default for RunLogStreams {
    fn default() -> Self {
        Self::new(WATCH_TTL)
    }
}

impl RunLogStreams {
    pub fn new(ttl: Duration) -> Self {
        Self {
            inner: Arc::default(),
            ttl,
        }
    }

    /// Renew the subscription behind one open log panel.
    ///
    /// Called on every console read, so a closed panel stops the stream within
    /// one TTL. `agent_id` is filled in when the run is leased after the panel
    /// was already open.
    pub fn subscribe(&self, run_id: Uuid, agent_id: Option<Uuid>) -> bool {
        let now = Instant::now();
        let mut runs = self.lock();
        purge_expired(&mut runs, now);
        let fresh = runs.get(&run_id).is_none();
        if !runs.contains_key(&run_id) && runs.len() >= MAX_TRACKED_RUNS {
            if let Some(oldest) = runs
                .iter()
                .min_by_key(|(_, run)| run.expires_at)
                .map(|(id, _)| *id)
            {
                runs.remove(&oldest);
            }
        }
        let run = runs.entry(run_id).or_insert_with(|| Run {
            agent_id,
            session: None,
            entries: VecDeque::new(),
            latest_seq: 0,
            dropped: 0,
            closed: false,
            expires_at: now + self.ttl,
        });
        if run.agent_id.is_none() {
            run.agent_id = agent_id;
        }
        // A finished run stays closed: reading again must not restart the flow.
        run.expires_at = now + if run.closed { CLOSED_TTL } else { self.ttl };
        fresh
    }

    /// Runs this node should be streaming right now.
    ///
    /// The session is `None` until the node has pushed its first batch; the
    /// agent then streams from the beginning of its own buffer.
    pub fn watched_by(&self, agent_id: Uuid) -> Vec<(Uuid, Option<Uuid>, u64)> {
        let mut runs = self.lock();
        purge_expired(&mut runs, Instant::now());
        runs.iter()
            .filter(|(_, run)| run.agent_id == Some(agent_id) && !run.closed)
            .map(|(id, run)| (*id, run.session, run.latest_seq))
            .collect()
    }

    /// Store freshly pushed lines.
    ///
    /// A changed session means the agent restarted; its sequence numbers began
    /// again, so the previous stream is dropped rather than merged.
    pub fn ingest(
        &self,
        agent_id: Uuid,
        run_id: Uuid,
        session: Uuid,
        entries: &[RunLogEntry],
        dropped: u64,
    ) -> Ingest {
        let now = Instant::now();
        let mut runs = self.lock();
        purge_expired(&mut runs, now);
        let Some(run) = runs.get_mut(&run_id) else {
            return Ingest::Stop;
        };
        if run.closed || run.agent_id.is_some_and(|owner| owner != agent_id) {
            return Ingest::Stop;
        }
        run.agent_id = Some(agent_id);
        run.expires_at = now + self.ttl;
        run.dropped = run.dropped.saturating_add(dropped);
        if run.session != Some(session) {
            run.entries.clear();
            run.latest_seq = 0;
            run.session = Some(session);
        }
        for entry in entries {
            if entry.seq <= run.latest_seq {
                continue;
            }
            run.entries.push_back(entry.clone());
            run.latest_seq = entry.seq;
        }
        while run.entries.len() > RUN_LOG_BUFFER_LINES {
            run.entries.pop_front();
        }
        Ingest::Accepted {
            latest_seq: run.latest_seq,
        }
    }

    /// Lines after `after`, oldest first, capped at `limit`.
    pub fn page(&self, run_id: Uuid, after: u64, limit: usize) -> RunLogPage {
        let mut runs = self.lock();
        purge_expired(&mut runs, Instant::now());
        let Some(run) = runs.get(&run_id) else {
            return RunLogPage {
                entries: Vec::new(),
                latest_seq: 0,
                oldest_seq: 0,
                running: false,
                dropped: 0,
            };
        };
        RunLogPage {
            entries: run
                .entries
                .iter()
                .filter(|entry| entry.seq > after)
                .take(limit)
                .cloned()
                .collect(),
            latest_seq: run.latest_seq,
            oldest_seq: run.entries.front().map_or(0, |entry| entry.seq),
            running: !run.closed,
            dropped: run.dropped,
        }
    }

    /// Discard a run's lines, e.g. when it finished or was canceled.
    ///
    /// A marker stays behind briefly so a panel that is still polling learns
    /// the run is over instead of reopening the stream.
    pub fn close(&self, run_id: Uuid) {
        let mut runs = self.lock();
        let now = Instant::now();
        purge_expired(&mut runs, now);
        if let Some(run) = runs.get_mut(&run_id) {
            run.entries.clear();
            run.latest_seq = 0;
            run.closed = true;
            run.expires_at = now + CLOSED_TTL;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, Run>> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn purge_expired(runs: &mut HashMap<Uuid, Run>, now: Instant) {
    runs.retain(|_, run| run.expires_at > now);
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use cs_core::api::RunLogStreamName;

    use super::*;

    fn line(seq: u64, text: &str) -> RunLogEntry {
        RunLogEntry {
            seq,
            at: Utc::now(),
            stream: RunLogStreamName::Stdout,
            text: text.into(),
        }
    }

    fn accepted(result: Ingest) -> u64 {
        match result {
            Ingest::Accepted { latest_seq } => latest_seq,
            Ingest::Stop => panic!("expected the push to be accepted"),
        }
    }

    #[tokio::test]
    async fn only_watched_runs_accept_lines() {
        let streams = RunLogStreams::default();
        let (run, agent) = (Uuid::new_v4(), Uuid::new_v4());
        let session = Uuid::new_v4();

        assert!(matches!(
            streams.ingest(agent, run, session, &[line(1, "a")], 0),
            Ingest::Stop
        ));

        streams.subscribe(run, Some(agent));
        assert_eq!(
            accepted(streams.ingest(agent, run, session, &[line(1, "a")], 0)),
            1
        );
        let page = streams.page(run, 0, 10);
        assert_eq!(page.entries.len(), 1);
        assert!(page.running);
    }

    #[tokio::test]
    async fn another_node_cannot_push_into_a_run() {
        let streams = RunLogStreams::default();
        let (run, agent) = (Uuid::new_v4(), Uuid::new_v4());
        streams.subscribe(run, Some(agent));
        assert!(matches!(
            streams.ingest(Uuid::new_v4(), run, Uuid::new_v4(), &[line(1, "x")], 0),
            Ingest::Stop
        ));
    }

    #[tokio::test]
    async fn unwatched_runs_expire_and_stop_the_stream() {
        let streams = RunLogStreams::new(Duration::from_millis(40));
        let (run, agent) = (Uuid::new_v4(), Uuid::new_v4());
        let session = Uuid::new_v4();
        streams.subscribe(run, Some(agent));
        accepted(streams.ingest(agent, run, session, &[line(1, "a")], 0));
        assert_eq!(streams.watched_by(agent).len(), 1);

        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(streams.watched_by(agent).is_empty());
        assert!(!streams.page(run, 0, 10).running);
        assert!(matches!(
            streams.ingest(agent, run, session, &[line(2, "b")], 0),
            Ingest::Stop
        ));
    }

    #[tokio::test]
    async fn closing_discards_everything_at_once() {
        let streams = RunLogStreams::default();
        let (run, agent) = (Uuid::new_v4(), Uuid::new_v4());
        streams.subscribe(run, Some(agent));
        accepted(streams.ingest(agent, run, Uuid::new_v4(), &[line(1, "a")], 0));

        streams.close(run);
        let page = streams.page(run, 0, 10);
        assert!(page.entries.is_empty());
        assert!(!page.running);
        assert!(streams.watched_by(agent).is_empty());

        // Reading again must not open a new stream for a finished run.
        streams.subscribe(run, Some(agent));
        assert!(!streams.page(run, 0, 10).running);
        assert!(matches!(
            streams.ingest(agent, run, Uuid::new_v4(), &[line(1, "late")], 0),
            Ingest::Stop
        ));
    }

    #[tokio::test]
    async fn a_new_session_replaces_the_old_lines() {
        let streams = RunLogStreams::default();
        let (run, agent) = (Uuid::new_v4(), Uuid::new_v4());
        streams.subscribe(run, Some(agent));
        accepted(streams.ingest(agent, run, Uuid::new_v4(), &[line(1, "old")], 0));
        accepted(streams.ingest(agent, run, Uuid::new_v4(), &[line(1, "new")], 0));

        let page = streams.page(run, 0, 10);
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].text, "new");
    }

    #[tokio::test]
    async fn replays_are_not_duplicated_and_the_cursor_resumes() {
        let streams = RunLogStreams::default();
        let (run, agent, session) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        streams.subscribe(run, Some(agent));
        let batch = [line(1, "a"), line(2, "b")];
        accepted(streams.ingest(agent, run, session, &batch, 0));
        accepted(streams.ingest(agent, run, session, &batch, 0));

        let page = streams.page(run, 1, 10);
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].text, "b");
        assert_eq!(page.oldest_seq, 1);
        assert_eq!(page.latest_seq, 2);
    }

    #[tokio::test]
    async fn keeps_only_the_newest_lines() {
        let streams = RunLogStreams::default();
        let (run, agent, session) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        streams.subscribe(run, Some(agent));
        let batch: Vec<_> = (1..=RUN_LOG_BUFFER_LINES as u64 + 5)
            .map(|seq| line(seq, "line"))
            .collect();
        accepted(streams.ingest(agent, run, session, &batch, 3));

        let page = streams.page(run, 0, RUN_LOG_BUFFER_LINES);
        assert_eq!(page.entries.len(), RUN_LOG_BUFFER_LINES);
        assert_eq!(page.oldest_seq, 6);
        assert_eq!(page.dropped, 3);
    }
}
