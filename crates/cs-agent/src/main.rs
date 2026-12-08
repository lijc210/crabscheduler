use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cs_agent::{client, config, docker, executor, logs, releases};
use cs_core::api::{
    valid_workspace_name, AgentContactRequest, AgentLogPushRequest, AgentLogStream,
    AgentRegisterRequest, AgentReleaseReport, AgentRunLogPushRequest, RunLogStream,
    TaskResultRequest, WorkspaceContact, WorkspaceContactResponse, AGENT_PROTOCOL_VERSION,
    DEFAULT_AGENT_POLL_INTERVAL_SECS, MAX_AGENT_ACTIVE_RUNS, MAX_AGENT_BATCH_RESULTS,
    MAX_AGENT_BATCH_RESULT_BYTES, MAX_AGENT_LOG_ENTRIES, MAX_AGENT_POLL_INTERVAL_SECS,
    MAX_AGENT_WORKSPACES, MAX_RUN_LOG_ENTRIES,
};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{info, warn};
use uuid::Uuid;

const FLUSH_WINDOW: Duration = Duration::from_millis(150);

/// How often a download in flight is re-checked. The console shows the result,
/// so waiting for the next poll (up to 25 s) made a finished install look stuck.
const INSTALL_RECHECK: Duration = Duration::from_millis(500);
type Install = JoinHandle<(String, anyhow::Result<PathBuf>)>;

struct RunningRun {
    release_commit: Option<String>,
    stop: watch::Sender<bool>,
}

struct ReleaseFailure {
    commit: String,
    retry_at: Instant,
    delay: Duration,
    /// Why the last attempt failed, reported to the server so the console can
    /// show it instead of a bare "failed, will retry".
    error: String,
}

/// One line, bounded: the reason is stored per report and rendered in a tooltip.
fn failure_reason(err: &anyhow::Error) -> String {
    // `{:#}` keeps the context chain on one line: "cannot create the release
    // cache `…`: permission denied".
    format!("{err:#}")
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(512)
        .collect()
}

/// Dedicated log stream for a node whose log panel is open in the console.
///
/// The server opens it by sending a directive with a contact response and stops
/// it by omitting the directive once the panel leaves. Lines are buffered in the
/// agent, so a closed panel loses nothing locally; it just stops uploading.
struct LogStream {
    stop: watch::Sender<bool>,
    directive: Arc<Mutex<AgentLogStream>>,
}

fn start_log_stream(
    http: &reqwest::Client,
    server_url: &str,
    agent_id: Uuid,
    session: Uuid,
    buffer: Arc<logs::LogBuffer>,
    directive: AgentLogStream,
) -> LogStream {
    let directive = Arc::new(Mutex::new(directive));
    let (stop, mut stop_rx) = watch::channel(false);
    let http = http.clone();
    let server_url = server_url.to_owned();
    let shared = Arc::clone(&directive);
    tokio::spawn(async move {
        let mut cursor: Option<u64> = None;
        let mut delay = interval_of(&shared);
        loop {
            let (interval, after, same_session) = {
                let current = lock(&shared);
                (
                    Duration::from_millis(current.interval_ms.clamp(200, 10_000)),
                    current.after_seq,
                    current.session == Some(session),
                )
            };
            let start = match cursor {
                // First push: resume where the server left off, or replay the
                // buffer when the stored session belongs to an older process.
                None if same_session => after,
                None => 0,
                // A server restart clears its cache; replay what it is missing.
                Some(current) if same_session && after < current => after,
                Some(current) => current,
            };
            cursor = Some(start);
            let entries = buffer.pending(start, MAX_AGENT_LOG_ENTRIES);
            if !entries.is_empty() {
                let last = entries.last().map_or(start, |entry| entry.seq);
                let request = AgentLogPushRequest {
                    agent_id,
                    session: Some(session),
                    entries,
                };
                match client::push_logs(&http, &server_url, &request).await {
                    Ok(response) => {
                        cursor = Some(response.latest_seq.max(last));
                        delay = interval;
                    }
                    Err(err) => {
                        tracing::debug!(error = %err, "agent log push failed");
                        delay = (delay * 2).min(Duration::from_secs(30));
                    }
                }
            }
            tokio::select! {
                _ = stop_rx.changed() => break,
                _ = tokio::time::sleep(delay) => {}
            }
        }
    });
    LogStream { stop, directive }
}

fn interval_of(directive: &Arc<Mutex<AgentLogStream>>) -> Duration {
    Duration::from_millis(lock(directive).interval_ms.clamp(200, 10_000))
}

fn lock<T>(shared: &Arc<Mutex<T>>) -> std::sync::MutexGuard<'_, T> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Dedicated live-output stream for one running execution.
///
/// The server opens it while a console watches the run and closes it by
/// omitting the directive. Lines are buffered in the executor, so closing the
/// panel loses nothing locally; it just stops uploading.
struct RunLogStreamHandle {
    stop: watch::Sender<bool>,
    directive: Arc<Mutex<RunLogStream>>,
    task: JoinHandle<()>,
}

fn start_run_log_stream(
    http: &reqwest::Client,
    server_url: &str,
    agent_id: Uuid,
    session: Uuid,
    tap: Arc<executor::RunLogTap>,
    directive: RunLogStream,
) -> RunLogStreamHandle {
    let run_id = directive.run_id;
    let directive = Arc::new(Mutex::new(directive));
    let (stop, mut stop_rx) = watch::channel(false);
    let http = http.clone();
    let server_url = server_url.to_owned();
    let shared = Arc::clone(&directive);
    let task = tokio::spawn(async move {
        let mut cursor: Option<u64> = None;
        let mut sent_dropped = 0u64;
        let mut delay = Duration::from_millis(lock(&shared).interval_ms.clamp(200, 10_000));
        loop {
            let (interval, after) = {
                let current = lock(&shared);
                (
                    Duration::from_millis(current.interval_ms.clamp(200, 10_000)),
                    // A server that knows this process's session can tell us
                    // where to resume; otherwise start at the beginning.
                    if current.session == Some(session) {
                        current.after_seq
                    } else {
                        0
                    },
                )
            };
            // Resume where the server stopped; a server restart reports a lower
            // cursor and gets the lines replayed.
            let start = match cursor {
                None => after,
                Some(current) if after < current => after,
                Some(current) => current,
            };
            cursor = Some(start);
            let entries = tap.pending(start, MAX_RUN_LOG_ENTRIES);
            let closed = tap.is_closed();
            let dropped_total = tap.dropped();
            if entries.is_empty() && !closed {
                tokio::select! {
                    _ = stop_rx.changed() => break,
                    _ = tokio::time::sleep(interval) => {}
                }
                continue;
            }
            let last = entries.last().map_or(start, |entry| entry.seq);
            let request = AgentRunLogPushRequest {
                agent_id,
                run_id,
                session,
                entries,
                dropped: dropped_total.saturating_sub(sent_dropped),
                closed,
            };
            match client::push_run_logs(&http, &server_url, &request).await {
                Ok(response) => {
                    cursor = Some(response.latest_seq.max(last));
                    sent_dropped = dropped_total;
                    // The process ended and its tail is acknowledged, or the
                    // server no longer wants this stream.
                    if closed || response.stop {
                        break;
                    }
                    delay = interval;
                }
                Err(err) => {
                    tracing::debug!(run = %run_id, error = %err, "run log push failed");
                    delay = (delay * 2).min(Duration::from_secs(10));
                }
            }
            tokio::select! {
                _ = stop_rx.changed() => break,
                _ = tokio::time::sleep(delay) => {}
            }
        }
    });
    RunLogStreamHandle {
        stop,
        directive,
        task,
    }
}

/// Match the local streaming tasks to the runs the server is watching.
fn sync_run_log_streams(
    handles: &mut HashMap<Uuid, RunLogStreamHandle>,
    directives: &[RunLogStream],
    taps: &HashMap<Uuid, Arc<executor::RunLogTap>>,
    http: &reqwest::Client,
    server_url: &str,
    agent_id: Uuid,
    session: Uuid,
) {
    handles.retain(|_, handle| !handle.task.is_finished());
    let wanted: HashSet<Uuid> = directives.iter().map(|entry| entry.run_id).collect();
    let stale: Vec<Uuid> = handles
        .keys()
        .filter(|run_id| !wanted.contains(run_id))
        .copied()
        .collect();
    for run_id in stale {
        if let Some(handle) = handles.remove(&run_id) {
            let _ = handle.stop.send(true);
        }
    }
    for directive in directives {
        match handles.get_mut(&directive.run_id) {
            Some(handle) => *lock(&handle.directive) = directive.clone(),
            None => {
                let Some(tap) = taps.get(&directive.run_id) else {
                    continue;
                };
                let handle = start_run_log_stream(
                    http,
                    server_url,
                    agent_id,
                    session,
                    Arc::clone(tap),
                    directive.clone(),
                );
                handles.insert(directive.run_id, handle);
            }
        }
    }
}

#[derive(Default)]
struct Workspace {
    id: Option<String>,
    ready: VecDeque<(String, PathBuf)>,
    failed: VecDeque<ReleaseFailure>,
    installing: Option<Install>,
    running: HashMap<Uuid, RunningRun>,
    pending_release: Option<String>,
    /// Commit already reported as stuck because release sync is disabled.
    unsupported_warned: Option<String>,
    results: VecDeque<TaskResultRequest>,
}

impl Workspace {
    async fn collect_install(&mut self) {
        if !self
            .installing
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            return;
        }
        let Some(handle) = self.installing.take() else {
            return;
        };
        match handle.await {
            Ok((commit, Ok(path))) => {
                info!(workspace = ?self.id, %commit, "script version ready");
                self.failed.retain(|failure| failure.commit != commit);
                self.ready.push_front((commit, path));
                self.ready.truncate(256);
            }
            Ok((commit, Err(err))) => {
                let reason = failure_reason(&err);
                warn!(workspace = ?self.id, %commit, error = %reason, "script version sync failed");
                let previous = self
                    .failed
                    .iter()
                    .position(|failure| failure.commit == commit)
                    .and_then(|pos| self.failed.remove(pos));
                let delay = previous.map_or(Duration::from_secs(10), |failure| {
                    (failure.delay * 2).min(Duration::from_secs(300))
                });
                self.failed.push_front(ReleaseFailure {
                    commit,
                    retry_at: Instant::now() + delay,
                    delay,
                    error: reason,
                });
                self.failed.truncate(256);
            }
            Err(err) => warn!(workspace = ?self.id, error = %err, "script sync worker failed"),
        }
    }

    /// Warn once per commit that this agent cannot install because release
    /// sync is off for the configured server URL. Without it the console shows
    /// "pending" forever and the log stays silent about the cause.
    fn warn_unsupported_release(&mut self, reason: &'static str, reply: &WorkspaceContactResponse) {
        let Some(commit) = reply
            .poll
            .pending_release
            .iter()
            .chain(&reply.poll.current_release)
            .find(|commit| !self.ready.iter().any(|(id, _)| id == *commit))
        else {
            return;
        };
        if self.unsupported_warned.as_deref() == Some(commit.as_str()) {
            return;
        }
        warn!(
            workspace = ?self.id,
            %commit,
            reason,
            "published script version will not be installed, see the matching startup warning"
        );
        self.unsupported_warned = Some(commit.clone());
    }

    fn schedule_install(
        &mut self,
        http: &reqwest::Client,
        config: &config::Config,
        reply: &WorkspaceContactResponse,
        trim_blobs: bool,
    ) {
        if self.installing.is_some()
            || !releases::supported(&config.server_url, &config.allow_plaintext_release_hosts)
        {
            return;
        }
        let candidate = reply
            .poll
            .pending_release
            .iter()
            .chain(&reply.poll.current_release)
            .find(|commit| {
                !self.ready.iter().any(|(id, _)| id == *commit)
                    && !self.failed.iter().any(|failure| {
                        &failure.commit == *commit && Instant::now() < failure.retry_at
                    })
            });
        if let Some(commit) = candidate.cloned() {
            let http = http.clone();
            let url = config.server_url.clone();
            let workspace = self.id.clone();
            let root = self.release_root(config);
            info!(
                workspace = ?workspace,
                %commit,
                "pulling published script version"
            );
            self.installing = Some(tokio::spawn(async move {
                let result = releases::install_cached(
                    &http,
                    &url,
                    &root,
                    &commit,
                    workspace.as_deref(),
                    trim_blobs,
                )
                .await;
                (commit, result)
            }));
        }
    }

    fn release_root(&self, config: &config::Config) -> PathBuf {
        let release_dir = config.release_dir();
        match &self.id {
            Some(id) => release_dir.join("workspaces").join(id),
            None => release_dir,
        }
    }

    async fn prune_releases(
        &mut self,
        config: &config::Config,
        current: Option<&str>,
        keep: usize,
    ) -> anyhow::Result<()> {
        if keep == 0 || self.installing.is_some() {
            return Ok(());
        }
        let protected = self
            .running
            .values()
            .filter_map(|run| run.release_commit.as_deref())
            .chain(current)
            .chain(self.pending_release.as_deref())
            .collect();
        let excess =
            releases::excess_versions(&self.release_root(config), keep, &protected).await?;
        for (id, path) in excess {
            self.ready.retain(|(ready, _)| ready != &id);
            if let Err(err) = tokio::fs::remove_dir_all(&path).await {
                warn!(commit = %id, error = %err, "could not remove cached script version");
            }
        }
        Ok(())
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = config::Config::load()?;
    let base_capacity = config.capacity;
    let mut capacity = base_capacity;
    let log_buffer = config::init_tracing(&config.log);
    // Only the agent-with-docker variant ships the CLI. When it cannot reach the
    // daemon, every container task fails on its own with a message that does not
    // say how to fix it; report the reason once, before the first run.
    tokio::spawn(async {
        if let Some(issue) = docker::inspect().await {
            warn!(
                detail = %issue.detail,
                socket = docker::SOCKET,
                socket_gid = %issue
                    .socket_gid
                    .map_or_else(|| "unknown".to_owned(), |gid| gid.to_string()),
                advice = %issue.advice,
                "docker CLI cannot reach the Docker daemon: container tasks will fail"
            );
        }
    });
    // Identifies this process so the server drops the previous stream's lines
    // when the sequence numbers restart.
    let log_session = Uuid::new_v4();
    // Opened and closed by directives from the server while a console watches.
    let mut log_stream: Option<LogStream> = None;
    // Live output of running executions; buffers exist for every active run but
    // only leave the node while one of them is watched.
    let mut run_log_taps: HashMap<Uuid, Arc<executor::RunLogTap>> = HashMap::new();
    let mut run_log_streams: HashMap<Uuid, RunLogStreamHandle> = HashMap::new();
    let http = client::build(&config.token)?;
    // A fresh server has no workspace until an administrator creates the first
    // one in the console. That is a normal state: wait for it instead of
    // exiting, so the agent container does not crash-loop during setup.
    let workspace_ids = loop {
        let ids = client::workspace_ids(&http, &config.server_url).await?;
        let mut seen = HashSet::new();
        anyhow::ensure!(
            ids.len() <= MAX_AGENT_WORKSPACES
                && ids
                    .iter()
                    .all(|id| valid_workspace_name(id) && seen.insert(id)),
            "server returned invalid or duplicate workspace names"
        );
        if !ids.is_empty() {
            break ids;
        }
        warn!(
            server = %config.server_url,
            "server has no workspace yet: waiting for an administrator to create one in the console"
        );
        tokio::time::sleep(Duration::from_secs(15)).await;
    };
    let mut workspaces: Vec<_> = workspace_ids
        .iter()
        .map(|id| Workspace {
            id: Some(id.clone()),
            ..Workspace::default()
        })
        .collect();
    let registration = AgentRegisterRequest {
        name: config.name.clone(),
        hostname: config::hostname(),
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        labels: config.labels.clone(),
        label: String::new(),
        capacity: base_capacity as i64,
        protocol_version: AGENT_PROTOCOL_VERSION,
    };
    let agent_id = client::register(&http, &config.server_url, &registration).await?;
    info!(
        agent = %registration.name,
        hostname = %registration.hostname,
        %agent_id,
        server = %config.server_url,
        workspaces = workspace_ids.len(),
        capacity = base_capacity,
        protocol = AGENT_PROTOCOL_VERSION,
        "agent started"
    );
    let unsupported =
        releases::unsupported_reason(&config.server_url, &config.allow_plaintext_release_hosts);
    let supports_releases = unsupported.is_none();
    if let Some(reason) = unsupported {
        warn!(
            server = %config.server_url,
            reason,
            "script release sync is disabled: this agent reports no release status, so the \
             console keeps the published version at \"pending\" and never installs it"
        );
    } else if releases::trusted_plaintext(&config.server_url, &config.allow_plaintext_release_hosts)
    {
        info!(
            server = %config.server_url,
            "script release sync uses plaintext HTTP because this host is listed in \
             allow_plaintext_release_hosts; make sure the network path to it is trusted"
        );
    }
    let (completed_tx, mut completed_rx) =
        mpsc::channel::<(usize, TaskResultRequest)>(MAX_AGENT_ACTIVE_RUNS);
    let mut running = 0usize;
    let mut cursor = 0;
    let mut interval = Duration::from_secs(DEFAULT_AGENT_POLL_INTERVAL_SECS);
    let mut retry = Duration::from_secs(1);
    let mut next_poll = Instant::now();
    let mut next_request = Instant::now();
    let mut flush_at: Option<Instant> = None;
    let mut shutdown: Option<Instant> = None;

    // Ctrl+C (SIGINT) and SIGTERM both drain through the same path: containers and
    // orchestration systems stop a pod with SIGTERM, and it must not kill in-flight
    // runs. The handler outlives the loop body. It used to be created inside the
    // loop, so a signal arriving while a long-poll contact was in flight was dropped
    // and Ctrl+C appeared to do nothing.
    let (interrupt_tx, mut interrupts) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            let mut interrupt =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                    .expect("failed to install SIGINT handler");
            let mut terminate =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("failed to install SIGTERM handler");
            loop {
                tokio::select! {
                    _ = interrupt.recv() => {}
                    _ = terminate.recv() => {}
                }
                if interrupt_tx.send(()).is_err() {
                    break;
                }
            }
        }
        #[cfg(not(unix))]
        {
            while tokio::signal::ctrl_c().await.is_ok() {
                if interrupt_tx.send(()).is_err() {
                    break;
                }
            }
        }
    });

    loop {
        let pending: usize = workspaces
            .iter()
            .map(|workspace| workspace.results.len())
            .sum();
        if shutdown.is_some() && pending == 0 && running == 0 {
            break;
        }
        // A download in flight must not wait for the next poll: the result is
        // what the console shows. Re-check shortly and skip the contact below —
        // there is nothing to report until the download finishes.
        let installing = workspaces
            .iter()
            .any(|workspace| workspace.installing.is_some());
        let due = if installing {
            Instant::now() + INSTALL_RECHECK
        } else {
            flush_at
                .map_or(next_poll, |flush| next_poll.min(flush))
                .max(next_request)
        };
        tokio::select! {
            _ = interrupts.recv() => {
                if begin_drain(&mut shutdown, running, pending) {
                    break;
                }
                continue;
            }
            _ = tokio::time::sleep_until(shutdown.unwrap_or(due)), if shutdown.is_some() => {
                warn!(running, pending, "shutdown drain timed out");
                break;
            }
            Some((index, result)) = completed_rx.recv() => {
                running -= 1;
                workspaces[index].running.remove(&result.run_id);
                run_log_taps.remove(&result.run_id);
                workspaces[index].results.push_back(result);
                flush_at.get_or_insert(Instant::now() + FLUSH_WINDOW);
                continue;
            }
            _ = tokio::time::sleep_until(due) => {}
        }

        if installing {
            // Collect a finished download right away; the next iteration has
            // `installing = false` and reports the new state in its contact.
            for workspace in workspaces.iter_mut() {
                workspace.collect_install().await;
            }
            // A version just became ready (or failed): report it now instead of
            // waiting for the next poll, which can be 25 s away.
            next_poll = Instant::now();
            continue;
        }

        let periodic = Instant::now() >= next_poll;
        let order: Vec<_> = (0..workspaces.len())
            .map(|i| (cursor + i) % workspaces.len())
            .collect();
        let mut result_count = 0;
        let mut result_bytes = 0;
        let mut entries = Vec::with_capacity(workspaces.len());
        for &index in &order {
            let ws = &mut workspaces[index];
            ws.collect_install().await;
            let mut results = Vec::new();
            for result in &ws.results {
                if result_count == MAX_AGENT_BATCH_RESULTS {
                    break;
                }
                let bytes = serde_json::to_vec(result)?.len();
                if result_bytes + bytes > MAX_AGENT_BATCH_RESULT_BYTES {
                    break;
                }
                result_bytes += bytes;
                result_count += 1;
                results.push(result.clone());
            }
            entries.push(WorkspaceContact {
                workspace_id: ws.id.clone(),
                active_run_ids: Some(
                    ws.running
                        .keys()
                        .copied()
                        .chain(ws.results.iter().map(|result| result.run_id))
                        .collect(),
                ),
                results,
                releases: AgentReleaseReport {
                    ready_releases: supports_releases
                        .then(|| ws.ready.iter().map(|(id, _)| id.clone()).collect()),
                    failed_releases: supports_releases.then(|| {
                        ws.failed
                            .iter()
                            .map(|failure| failure.commit.clone())
                            .collect()
                    }),
                    // Same set as `failed_releases`, with the reason attached.
                    release_errors: supports_releases.then(|| {
                        ws.failed
                            .iter()
                            .map(|failure| (failure.commit.clone(), failure.error.clone()))
                            .collect()
                    }),
                },
            });
        }
        let request = AgentContactRequest {
            supports_execution_options: true,
            long_poll: true,
            registration: registration.clone(),
            protocol_version: AGENT_PROTOCOL_VERSION,
            agent_id: Some(agent_id),
            occupied_slots: Some(running + pending),
            // Lines travel on the dedicated stream, not on the contact payload.
            log_session: None,
            logs: Vec::new(),
            capacity: if periodic && shutdown.is_none() {
                capacity.saturating_sub(running + pending)
            } else {
                0
            },
            workspaces: entries,
        };
        // A contact can stay open for the whole poll interval. When a run
        // finishes meanwhile, drop the request and resend right away so the
        // result reaches the server promptly.
        let response = tokio::select! {
            response = client::contact(&http, &config.server_url, &request) => Some(response),
            Some((index, result)) = completed_rx.recv() => {
                running -= 1;
                workspaces[index].running.remove(&result.run_id);
                run_log_taps.remove(&result.run_id);
                workspaces[index].results.push_back(result);
                flush_at = Some(Instant::now());
                continue;
            }
            _ = interrupts.recv() => None,
            // The drain deadline has to be watched here too: a long-poll contact
            // can hold the loop far past it.
            _ = tokio::time::sleep_until(shutdown.unwrap_or(due)), if shutdown.is_some() => {
                warn!(running, pending, "shutdown drain timed out");
                break;
            }
        };
        // Dropping an in-flight contact is safe: results stay queued until the
        // server returns a final receipt, so the drain pass resends them.
        let Some(response) = response else {
            if begin_drain(&mut shutdown, running, pending) {
                break;
            }
            continue;
        };
        let mut leased = 0;
        let mut transient = false;
        match response {
            Ok(response) => {
                capacity = response
                    .effective_capacity
                    .filter(|capacity| (1..=MAX_AGENT_ACTIVE_RUNS).contains(capacity))
                    .unwrap_or(base_capacity);
                match (log_stream.as_mut(), response.log_stream.clone()) {
                    (None, Some(directive)) => {
                        info!(
                            interval_ms = directive.interval_ms,
                            "log stream opened by console"
                        );
                        log_stream = Some(start_log_stream(
                            &http,
                            &config.server_url,
                            agent_id,
                            log_session,
                            Arc::clone(&log_buffer),
                            directive,
                        ));
                    }
                    (Some(_), None) => {
                        if let Some(stream) = log_stream.take() {
                            let _ = stream.stop.send(true);
                            info!("log stream closed");
                        }
                    }
                    (Some(stream), Some(directive)) => {
                        *lock(&stream.directive) = directive;
                    }
                    (None, None) => {}
                }
                sync_run_log_streams(
                    &mut run_log_streams,
                    &response.run_log_streams,
                    &run_log_taps,
                    &http,
                    &config.server_url,
                    agent_id,
                    log_session,
                );
                let release_retention_count = response.release_retention_count as usize;
                retry = Duration::from_secs(1);
                if (1..=MAX_AGENT_POLL_INTERVAL_SECS).contains(&response.poll_interval_secs) {
                    interval = Duration::from_secs(response.poll_interval_secs);
                }
                let replies = response.workspaces;
                if replies.len() != order.len() {
                    warn!(
                        expected = order.len(),
                        received = replies.len(),
                        "server returned an unexpected number of workspace replies"
                    );
                }
                for (index, reply) in order.iter().copied().zip(replies) {
                    let ws = &mut workspaces[index];
                    if ws.id.as_ref().is_some_and(|id| id != &reply.workspace_id) {
                        warn!(
                            expected = ?ws.id,
                            received = %reply.workspace_id,
                            "dropping a workspace reply for a different workspace"
                        );
                        continue;
                    }
                    if let Some(error) = &reply.error {
                        warn!(workspace = %reply.workspace_id, %error, "workspace report failed");
                    }
                    for receipt in reply.results.iter() {
                        if let Some(error) = &receipt.error {
                            warn!(run = %receipt.run_id, %error, "result submission failed");
                        }
                        if receipt.final_receipt {
                            ws.results.retain(|result| result.run_id != receipt.run_id);
                        } else {
                            transient = true;
                        }
                    }
                    for run_id in &reply.cancelled_run_ids {
                        if let Some(run) = ws.running.get(run_id) {
                            let _ = run.stop.send(true);
                        }
                    }
                    if reply.error.is_none() && leased < request.capacity {
                        ws.pending_release.clone_from(&reply.poll.pending_release);
                    }
                    let mut reply = reply;
                    for task in std::mem::take(&mut reply.poll.tasks) {
                        if leased >= request.capacity {
                            break;
                        }
                        leased += 1;
                        running += 1;
                        let (stop_tx, stop_rx) = watch::channel(false);
                        ws.running.insert(
                            task.run_id,
                            RunningRun {
                                release_commit: task
                                    .released_script
                                    .as_ref()
                                    .map(|script| script.commit.clone()),
                                stop: stop_tx,
                            },
                        );
                        let tx = completed_tx.clone();
                        let release = task.released_script.as_ref().and_then(|script| {
                            ws.ready
                                .iter()
                                .find(|(id, _)| id == &script.commit)
                                .map(|(_, path)| path.clone())
                        });
                        let log_capture = response.log_capture;
                        let tap = executor::RunLogTap::new();
                        run_log_taps.insert(task.run_id, Arc::clone(&tap));
                        tokio::spawn(async move {
                            let result = executor::execute_managed(
                                agent_id,
                                &task,
                                release.as_deref(),
                                log_capture,
                                Some(tap),
                                stop_rx,
                            )
                            .await;
                            let _ = tx.send((index, result)).await;
                        });
                    }
                    if supports_releases && reply.error.is_none() && shutdown.is_none() {
                        if let Err(err) = ws
                            .prune_releases(
                                &config,
                                reply.poll.current_release.as_deref(),
                                release_retention_count,
                            )
                            .await
                        {
                            warn!(workspace = %reply.workspace_id, error = %err, "script cache cleanup failed");
                        }
                        ws.schedule_install(&http, &config, &reply, release_retention_count > 0);
                    } else if let Some(reason) = unsupported {
                        if reply.error.is_none() {
                            ws.warn_unsupported_release(reason, &reply);
                        }
                    }
                }
                if periodic {
                    cursor = (cursor + 1) % workspaces.len();
                    next_poll = Instant::now() + interval;
                }
                next_request = Instant::now();
                let remaining: usize = workspaces.iter().map(|ws| ws.results.len()).sum();
                // If no results were acknowledged, don't spin on a failing workspace.
                flush_at = (remaining > 0).then(|| {
                    Instant::now()
                        + if transient || remaining >= pending {
                            interval
                        } else {
                            FLUSH_WINDOW
                        }
                });
                if shutdown.is_none()
                    && capacity > running + remaining
                    && workspaces
                        .iter()
                        .all(|workspace| workspace.installing.is_none())
                {
                    // Keep one long-poll request outstanding whenever the node
                    // has a free slot; the server returns as soon as work arrives.
                    next_poll = Instant::now();
                }
            }
            Err(err) => {
                if err.to_string().contains("protocol") {
                    warn!(
                        error = %err,
                        retry_in = ?retry,
                        "the server rejected this agent's protocol version; upgrade the agent binary"
                    );
                } else {
                    warn!(error = %err, retry_in = ?retry, "agent contact failed");
                }
                next_request = Instant::now() + retry;
                retry = (retry * 2).min(interval);
            }
        }
    }
    if let Some(stream) = log_stream.take() {
        let _ = stream.stop.send(true);
    }
    Ok(())
}

/// Handle Ctrl+C: the first interrupt starts a bounded drain so running tasks can
/// finish and buffered results still reach the server; the second one exits at
/// once. Returns `true` when the caller should stop immediately.
fn begin_drain(shutdown: &mut Option<Instant>, running: usize, pending: usize) -> bool {
    if shutdown.is_some() {
        warn!(
            running,
            pending, "second interrupt, exiting without draining"
        );
        return true;
    }
    info!(
        running,
        pending,
        "shutdown requested, draining tasks and results; press Ctrl+C again to exit immediately"
    );
    *shutdown = Some(Instant::now() + Duration::from_secs(30));
    false
}
