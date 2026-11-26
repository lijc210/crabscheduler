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

/// Per-job scheduling bookkeeping kept in memory by the scheduler loop.
struct ScheduleState {
    signature: String,
    next_due: Option<DateTime<Utc>>,
}

/// The scheduling engine.
///
/// Once per second it:
/// 1. refreshes the job list and queues runs whose schedule is due,
/// 2. fails runs whose lease expired (agent crash / network partition).
pub struct Scheduler;

impl Scheduler {
    /// Spawn the background loop. The returned handle is detached in practice;
    /// it exists so tests or a future admin endpoint can observe the task.
    pub fn spawn(state: AppState) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(1));
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            let mut states: HashMap<Uuid, ScheduleState> = HashMap::new();

            info!("scheduler loop started");
            loop {
                ticker.tick().await;
                if let Err(err) = tick(&state, &mut states).await {
                    error!(error = %err, "scheduler tick failed");
                }
            }
        })
    }

    /// Check agent contact independently of job scheduling and lease expiry.
    pub fn spawn_agent_offline_check(state: AppState) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut settings = state.runtime_config.subscribe();
            loop {
                let policy = settings.borrow_and_update().agent_heartbeat;
                match state
                    .store
                    .mark_stale_agents(Utc::now(), policy.offline_after_secs)
                    .await
                {
                    Ok(count) if count > 0 => {
                        info!(count, "agents without heartbeat marked offline")
                    }
                    Ok(_) => {}
                    Err(err) => error!(error = %err, "agent offline check failed"),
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

async fn tick(state: &AppState, states: &mut HashMap<Uuid, ScheduleState>) -> CsResult<()> {
    let now = Utc::now();
    let jobs = state.store.list_schedulable_jobs().await?;
    let mut alive = HashSet::with_capacity(jobs.len());
    let mut planned_runs = HashMap::with_capacity(jobs.len());

    for job in jobs {
        alive.insert(job.id);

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
            match state.store.create_run(job.id, TriggerKind::Schedule).await {
                Ok(Some(run)) => {
                    info!(job = %job.name, run = %run.id, "scheduled run queued");
                }
                Ok(None) => {
                    debug!(job = %job.name, "skipping schedule tick, concurrency limit reached");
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

    let expired = state.store.expire_leases(now).await?;
    if expired > 0 {
        warn!(count = expired, "expired leases marked as failed");
    }

    Ok(())
}
