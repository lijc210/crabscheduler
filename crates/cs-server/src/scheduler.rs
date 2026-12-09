use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, Utc};
use cs_core::model::TriggerKind;
use cs_core::schedule;
use cs_core::CsResult;
use tokio::time::MissedTickBehavior;
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use crate::state::{AppState, PlannedRun};
use crate::workspaces::Workspaces;

/// Per-job scheduling bookkeeping kept in memory by the scheduler loop.
struct ScheduleState {
    signature: String,
    next_due: Option<DateTime<Utc>>,
}

/// The scheduling engine.
///
/// Once per second it:
/// 1. refreshes the job list and queues runs whose schedule is due,
/// 2. updates the next scheduled runs displayed in the console.
pub struct Scheduler;

impl Scheduler {
    /// `console` supplies the shared runtime settings and release lock; with no
    /// workspace the loop simply has nothing to prune.
    pub fn spawn_retention(states: Workspaces, console: AppState) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let defaults = &console;
            let mut settings = defaults.runtime_config.subscribe();
            let mut ticker = tokio::time::interval(Duration::from_secs(3600));
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            let mut previous = settings.borrow_and_update().retention;
            loop {
                tokio::select! {
                    _ = ticker.tick() => {}
                    change = settings.wait_for(|settings| settings.retention != previous) => {
                        if change.is_err() { break; }
                    }
                }
                let policy = settings.borrow_and_update().retention;
                previous = policy;
                let now = Utc::now();
                for (workspace, state) in &states {
                    if policy.run_retention_days > 0 {
                        let age = chrono::Duration::days(i64::from(policy.run_retention_days));
                        if let Some(cutoff) = now.checked_sub_signed(age) {
                            if let Err(err) = state.store.prune_runs(cutoff).await {
                                error!(workspace, error = %err, "run retention cleanup failed");
                            }
                        }
                    }
                    if let Err(err) = state.store.clean_expired_logs().await {
                        error!(workspace, error = %err, "expired log cleanup failed");
                    }
                }
                if policy.script_release_retention_count > 0 {
                    let _guard = defaults.release_files.write().await;
                    for (workspace, state) in &states {
                        if let Err(err) = state
                            .store
                            .prune_releases(policy.script_release_retention_count)
                            .await
                        {
                            error!(workspace, error = %err, "script release retention cleanup failed");
                        }
                    }
                    if let Err(err) = clean_release_blobs(&states, defaults).await {
                        error!(error = %err, "script release file cleanup failed");
                    }
                }
            }
        })
    }

    /// Spawn the background loop. The returned handle is detached in practice;
    /// it exists so tests or a future admin endpoint can observe the task.
    pub fn spawn(state: AppState) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(1));
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            let mut states: HashMap<Uuid, ScheduleState> = HashMap::new();
            let mut workflow_states: HashMap<Uuid, ScheduleState> = HashMap::new();

            info!("scheduler loop started");
            loop {
                ticker.tick().await;
                if let Err(err) = tick(&state, &mut states, &mut workflow_states).await {
                    error!(error = %err, "scheduler tick failed");
                }
            }
        })
    }

    /// Check agent and run heartbeats independently of job scheduling.
    pub fn spawn_agent_offline_check(state: AppState) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut settings = state.runtime_config.subscribe();
            loop {
                let policy = settings.borrow_and_update().agent_heartbeat;
                let now = Utc::now();
                match state
                    .primary_store
                    .mark_stale_agents(now, policy.offline_after_secs)
                    .await
                {
                    Ok(count) if count > 0 => {
                        info!(count, "agents without heartbeat marked offline")
                    }
                    Ok(_) => {}
                    Err(err) => error!(error = %err, "agent offline check failed"),
                }
                match state
                    .store
                    .expire_leases(now, policy.offline_after_secs)
                    .await
                {
                    Ok(count) if count > 0 => warn!(count, "expired leases marked as failed"),
                    Ok(_) => {}
                    Err(err) => error!(error = %err, "failed to expire run leases"),
                }
                // A policy change wakes the checker, even during a long interval.
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(policy.check_interval_secs)) => {}
                    change = settings.changed() => if change.is_err() { break; },
                }
            }
        })
    }
}

async fn clean_release_blobs(states: &Workspaces, defaults: &AppState) -> CsResult<()> {
    // Inactive workspace databases can still reference the shared files.
    if defaults.store.workspace_binding_count().await? != states.len() as i64 {
        return Ok(());
    }
    let mut referenced = HashSet::new();
    for state in states.values() {
        referenced.extend(state.store.release_blob_hashes().await?);
    }
    let mut entries = tokio::fs::read_dir(defaults.config.script_release_dir())
        .await
        .map_err(cs_core::CsError::internal)?;
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(cs_core::CsError::internal)?
    {
        let name = entry.file_name();
        if name
            .to_str()
            .is_some_and(|name| cs_core::release::is_hex(name, 64) && !referenced.contains(name))
            && entry
                .file_type()
                .await
                .map_err(cs_core::CsError::internal)?
                .is_file()
        {
            if let Err(err) = tokio::fs::remove_file(entry.path()).await {
                warn!(path = %entry.path().display(), error = %err, "could not remove unused script release file");
            }
        }
    }
    Ok(())
}

async fn tick(
    state: &AppState,
    states: &mut HashMap<Uuid, ScheduleState>,
    workflow_states: &mut HashMap<Uuid, ScheduleState>,
) -> CsResult<()> {
    let now = Utc::now();
    let agents = state
        .store
        .list_agents()
        .await?
        .into_iter()
        .map(|overview| overview.agent)
        .collect::<Vec<_>>();
    let jobs = state.store.list_schedulable_jobs().await?;
    let mut alive = HashSet::with_capacity(jobs.len());
    let mut planned_runs = HashMap::with_capacity(jobs.len());

    for job in jobs {
        alive.insert(job.id);

        // Rows saved before runtimes became mandatory can never run: skip them
        // instead of queueing runs that the agent has to fail one by one (a
        // resident row would otherwise restart-fail forever).
        if crate::http::jobs::configured_runtime_id(job.execution.as_ref()).is_none() {
            warn!(
                job = %job.name,
                "job has no execution runtime and is not scheduled; edit it to pick one"
            );
            continue;
        }

        if job.resident {
            states.remove(&job.id);
            if !job.resident_stopped {
                match state
                    .store
                    .create_runs(job.id, TriggerKind::Schedule, &agents)
                    .await
                {
                    Ok(runs) if !runs.is_empty() => {
                        info!(job = %job.name, runs = runs.len(), "resident task started");
                        state.queue_notify.notify_waiters();
                    }
                    Ok(_) => {}
                    Err(err) => {
                        warn!(job = %job.name, error = %err, "failed to start resident task");
                    }
                }
            }
            continue;
        }

        // Re-arm the schedule whenever the job definition changes.
        let signature = format!(
            "{}:{}:{}:{}",
            job.schedule_kind,
            job.schedule_expr,
            job.enabled,
            job.updated_at.timestamp_millis()
        );
        let entry = states.entry(job.id).or_insert_with(|| ScheduleState {
            signature: signature.clone(),
            next_due: schedule::next_after(job.schedule_kind, &job.schedule_expr, now)
                .ok()
                .flatten(),
        });
        if entry.signature != signature {
            debug!(job = %job.name, "schedule changed, re-arming");
            *entry = ScheduleState {
                signature,
                next_due: schedule::next_after(job.schedule_kind, &job.schedule_expr, now)
                    .ok()
                    .flatten(),
            };
        }

        if entry.next_due.is_some_and(|due| due <= now) {
            match state
                .store
                .create_runs(job.id, TriggerKind::Schedule, &agents)
                .await
            {
                Ok(runs) if runs.is_empty() => {
                    debug!(job = %job.name, "skipping schedule tick, no run was queued");
                }
                Ok(runs) => {
                    info!(job = %job.name, runs = runs.len(), "scheduled runs queued");
                    state.queue_notify.notify_waiters();
                }
                Err(err) => {
                    warn!(job = %job.name, error = %err, "failed to queue scheduled run");
                }
            }

            // Recompute from `now` instead of `next_due` to avoid catch-up bursts.
            entry.next_due = schedule::next_after(job.schedule_kind, &job.schedule_expr, now)
                .ok()
                .flatten();
        }

        if let Some(due_at) = entry.next_due {
            planned_runs.insert(
                job.id,
                PlannedRun {
                    job_updated_at: job.updated_at,
                    due_at,
                },
            );
        }
    }

    states.retain(|id, _| alive.contains(id));
    *state.planned_runs.write().await = planned_runs;

    // A delayed retry becomes leaseable without a new run being inserted.
    if state.store.release_due_retries(now).await? {
        state.queue_notify.notify_waiters();
    }

    let workflows = state.store.list_schedulable_workflows().await?;
    let mut active_workflows = HashSet::with_capacity(workflows.len());
    for workflow in workflows {
        active_workflows.insert(workflow.id);
        let signature = format!(
            "{}:{}:{}:{}",
            workflow.schedule_kind,
            workflow.schedule_expr,
            workflow.enabled,
            workflow.updated_at.timestamp_millis()
        );
        let entry = workflow_states
            .entry(workflow.id)
            .or_insert_with(|| ScheduleState {
                signature: signature.clone(),
                next_due: schedule::next_after(
                    workflow.schedule_kind,
                    &workflow.schedule_expr,
                    now,
                )
                .ok()
                .flatten(),
            });
        if entry.signature != signature {
            *entry = ScheduleState {
                signature,
                next_due: schedule::next_after(
                    workflow.schedule_kind,
                    &workflow.schedule_expr,
                    now,
                )
                .ok()
                .flatten(),
            };
        }
        if entry.next_due.is_some_and(|due| due <= now) {
            match state
                .store
                .workflow_has_online_entry_agent(&workflow, &agents)
                .await
            {
                Ok(true) => match state
                    .store
                    .create_workflow_run(workflow.id, TriggerKind::Schedule)
                    .await
                {
                    Ok(run_id) => info!(workflow = %workflow.name, %run_id, "workflow run queued"),
                    Err(err) => {
                        warn!(workflow = %workflow.name, error = %err, "failed to queue workflow")
                    }
                },
                Ok(false) => {
                    debug!(workflow = %workflow.name, "skipping scheduled workflow, no online agent for entry step");
                }
                Err(err) => {
                    warn!(workflow = %workflow.name, error = %err, "could not check workflow agents");
                }
            }
            entry.next_due =
                schedule::next_after(workflow.schedule_kind, &workflow.schedule_expr, now)
                    .ok()
                    .flatten();
        }
    }
    workflow_states.retain(|id, _| active_workflows.contains(id));
    if state.store.advance_workflow_runs(&agents).await? {
        state.queue_notify.notify_waiters();
    }

    Ok(())
}
