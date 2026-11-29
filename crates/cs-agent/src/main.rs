use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use cs_agent::{client, config, executor, releases};
use cs_core::api::{
    valid_workspace_id, AgentContactRequest, AgentRegisterRequest, AgentReleaseReport,
    TaskResultRequest, WorkspaceContact, WorkspaceContactResponse,
    DEFAULT_AGENT_POLL_INTERVAL_SECS, MAX_AGENT_ACTIVE_RUNS, MAX_AGENT_BATCH_RESULTS,
    MAX_AGENT_BATCH_RESULT_BYTES, MAX_AGENT_POLL_INTERVAL_SECS, MAX_AGENT_WORKSPACES,
};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{info, warn};
use uuid::Uuid;

const FLUSH_WINDOW: Duration = Duration::from_millis(150);
type Install = JoinHandle<(String, anyhow::Result<PathBuf>)>;

struct RunningRun {
    release_commit: Option<String>,
    stop: watch::Sender<bool>,
}

struct ReleaseFailure {
    commit: String,
    retry_at: Instant,
    delay: Duration,
}

#[derive(Default)]
struct Workspace {
    id: Option<String>,
    ready: VecDeque<(String, PathBuf)>,
    failed: VecDeque<ReleaseFailure>,
    installing: Option<Install>,
    running: HashMap<Uuid, RunningRun>,
    pending_release: Option<String>,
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
                warn!(workspace = ?self.id, %commit, error = %err, "script version sync failed");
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
                });
                self.failed.truncate(256);
            }
            Err(err) => warn!(workspace = ?self.id, error = %err, "script sync worker failed"),
        }
    }

    fn schedule_install(
        &mut self,
        http: &reqwest::Client,
        config: &config::Config,
        reply: &WorkspaceContactResponse,
        trim_blobs: bool,
    ) {
        if self.installing.is_some() || !releases::supported(&config.server_url) {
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
    if let Err(error) = dotenvy::from_filename(".env.agent") {
        anyhow::ensure!(
            error.not_found(),
            "unable to load .env.agent; check its permissions and format"
        );
    }
    let config = config::Config::parse();
    let base_capacity = config::capacity()?;
    let mut capacity = base_capacity;
    config::init_tracing(&config.log);
    let http = client::build(&config.token)?;
    let workspace_ids = client::workspace_ids(&http, &config.server_url).await?;
    let mut seen = HashSet::new();
    anyhow::ensure!(
        !workspace_ids.is_empty()
            && workspace_ids.len() <= MAX_AGENT_WORKSPACES
            && workspace_ids
                .iter()
                .all(|id| valid_workspace_id(id) && seen.insert(id)),
        "server returned invalid or duplicate workspace IDs"
    );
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
        labels: config::parse_labels(&config.labels)?,
        label: String::new(),
        capacity: base_capacity as i64,
    };
    let agent_id = client::register(&http, &config.server_url, &registration).await?;
    let supports_releases = releases::supported(&config.server_url);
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

    loop {
        let pending: usize = workspaces
            .iter()
            .map(|workspace| workspace.results.len())
            .sum();
        if shutdown.is_some() && pending == 0 && running == 0 {
            break;
        }
        let due = flush_at
            .map_or(next_poll, |flush| next_poll.min(flush))
            .max(next_request);
        tokio::select! {
            _ = tokio::signal::ctrl_c(), if shutdown.is_none() => {
                info!("shutdown requested, draining tasks and results");
                shutdown = Some(Instant::now() + Duration::from_secs(30));
                continue;
            }
            _ = tokio::time::sleep_until(shutdown.unwrap_or(due)), if shutdown.is_some() => {
                warn!(running, pending, "shutdown drain timed out");
                break;
            }
            Some((index, result)) = completed_rx.recv() => {
                running -= 1;
                workspaces[index].running.remove(&result.run_id);
                workspaces[index].results.push_back(result);
                flush_at.get_or_insert(Instant::now() + FLUSH_WINDOW);
                continue;
            }
            _ = tokio::time::sleep_until(due) => {}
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
                },
            });
        }
        let request = AgentContactRequest {
            supports_execution_options: true,
            long_poll: true,
            registration: registration.clone(),
            agent_id: Some(agent_id),
            occupied_slots: Some(running + pending),
            capacity: if periodic && shutdown.is_none() {
                capacity.saturating_sub(running + pending)
            } else {
                0
            },
            workspaces: entries,
        };
        let response = client::contact(&http, &config.server_url, &request).await;
        let mut leased = 0;
        let mut transient = false;
        match response {
            Ok(response) => {
                capacity = response
                    .effective_capacity
                    .filter(|capacity| (1..=MAX_AGENT_ACTIVE_RUNS).contains(capacity))
                    .unwrap_or(base_capacity);
                let release_retention_count = response.release_retention_count as usize;
                retry = Duration::from_secs(1);
                if (1..=MAX_AGENT_POLL_INTERVAL_SECS).contains(&response.poll_interval_secs) {
                    interval = Duration::from_secs(response.poll_interval_secs);
                }
                for (index, reply) in order.iter().copied().zip(response.workspaces) {
                    let ws = &mut workspaces[index];
                    if ws.id.as_ref().is_some_and(|id| id != &reply.workspace_id) {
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
                        tokio::spawn(async move {
                            let result = executor::execute_managed(
                                agent_id,
                                &task,
                                release.as_deref(),
                                log_capture,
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
                warn!(error = %err, retry_in = ?retry, "agent contact failed");
                next_request = Instant::now() + retry;
                retry = (retry * 2).min(interval);
            }
        }
    }
    Ok(())
}
