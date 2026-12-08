use std::collections::BTreeMap;

use chrono::Utc;
use cs_core::api::{AgentRegisterRequest, AgentReleaseStatus, ExecutionRuntime, TaskResultRequest};
use cs_core::model::Labels;
use cs_core::model::{
    Agent, DisableReason, Job, JobExecutionMode, JobGroup, JobNotification, JobRetryPolicy, JobRun,
    NotificationEvent, NotificationTarget, RetryBackoff, RunStatus, ScheduleKind, TriggerKind,
    Workflow, WorkflowRunStatus, WorkflowStep,
};
use cs_core::release::{sha256, GitVersion, ReleaseFile, ReleaseManifest};
use cs_server::store::{RunFilter, Store};
use uuid::Uuid;

fn temp_database() -> (String, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (format!("sqlite://{}/test.db", dir.path().display()), dir)
}

/// Replays one embedded migration the way an upgrade applies it.
async fn replay_migration(url: &str, sql: &str) {
    let pool = sqlx::SqlitePool::connect(url).await.unwrap();
    sqlx::raw_sql(sql).execute(&pool).await.unwrap();
}

fn sample_job() -> Job {
    let now = Utc::now();
    Job {
        execution: None,
        notification: None,
        id: Uuid::new_v4(),
        name: "test-job".to_owned(),
        description: String::new(),
        command: "echo hi".to_owned(),
        group_id: None,
        script_path: None,
        working_dir: None,
        agent_ids: Vec::new(),
        execution_mode: JobExecutionMode::RandomOne,
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        disable_reason: None,
        resident: false,
        resident_stopped: false,
        retry_policy: None,
        max_concurrency: 1,
        timeout_secs: 30,
        labels: BTreeMap::new(),
        created_at: now,
        updated_at: now,
    }
}

fn workflow_step(job: &Job) -> WorkflowStep {
    WorkflowStep {
        id: Uuid::new_v4(),
        name: job.name.clone(),
        description: job.description.clone(),
        command: job.command.clone(),
        script_path: job.script_path.clone(),
        working_dir: job.working_dir.clone(),
        execution_mode: job.execution_mode,
        max_concurrency: job.max_concurrency,
        timeout_secs: job.timeout_secs,
        labels: job.labels.clone(),
        agent_ids: Vec::new(),
        execution: job.execution.clone(),
        retry_policy: job.retry_policy,
        depends_on: Vec::new(),
    }
}

/// Turn independent steps into a chain: each one waits for its predecessor.
fn chain_steps(mut steps: Vec<WorkflowStep>) -> Vec<WorkflowStep> {
    for index in 1..steps.len() {
        steps[index].depends_on = vec![steps[index - 1].id];
    }
    steps
}

async fn create_run(store: &Store, job_id: Uuid) -> cs_core::CsResult<Option<JobRun>> {
    let agents = agent_snapshot(store).await?;
    let runs = store
        .create_runs(job_id, TriggerKind::Manual, &agents)
        .await?;
    assert!(runs.len() <= 1);
    match runs.first() {
        Some(&id) => store.get_run(id).await.map(Some),
        None => Ok(None),
    }
}

async fn agent_snapshot(store: &Store) -> cs_core::CsResult<Vec<Agent>> {
    Ok(store
        .list_agents()
        .await?
        .into_iter()
        .map(|overview| overview.agent)
        .collect())
}

async fn queue_runs(
    store: &Store,
    job_id: Uuid,
    trigger: TriggerKind,
) -> cs_core::CsResult<Vec<Uuid>> {
    let agents = agent_snapshot(store).await?;
    store.create_runs(job_id, trigger, &agents).await
}

async fn register(store: &Store, name: &str) -> Uuid {
    register_with_labels(store, name, BTreeMap::new()).await
}

async fn register_with_labels(store: &Store, name: &str, labels: Labels) -> Uuid {
    store
        .register_agent(&AgentRegisterRequest {
            name: name.into(),
            hostname: "test".into(),
            os: "linux".into(),
            arch: "arm64".into(),
            version: "test".into(),
            labels,
            label: String::new(),
            capacity: 1,
            protocol_version: 0,
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn agent_identity_is_the_node_name_not_the_hostname() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let agent_id = register(&store, "company-server").await;

    // A recreated container comes back with a different hostname.
    let same = store
        .register_agent(&AgentRegisterRequest {
            name: "company-server".into(),
            hostname: "9f2c1ab4d7e0".into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            version: "test".into(),
            labels: BTreeMap::new(),
            label: String::new(),
            capacity: 2,
            protocol_version: 3,
        })
        .await
        .unwrap();

    assert_eq!(same, agent_id);
    let agents = agent_snapshot(&store).await.unwrap();
    assert_eq!(agents.len(), 1, "one node name keeps one row");
    assert_eq!(agents[0].hostname, "9f2c1ab4d7e0");
    assert_eq!(agents[0].capacity, 2);
}

/// A node that cannot install a version says why. The console reads the reason
/// back from the release report, and only a newly failing version is news.
#[tokio::test]
async fn a_failed_release_report_carries_its_reason_once() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url)
        .await
        .unwrap()
        .with_workspace(1)
        .with_script_scope("test-scripts".into());
    let agent_id = register(&store, "worker").await;

    let package = ReleaseManifest {
        version: GitVersion {
            id: "b".repeat(40),
            summary: "release".to_owned(),
            author: "test".to_owned(),
            committed_at: Utc::now(),
        },
        files: vec![ReleaseFile {
            path: "bin/run.sh".to_owned(),
            sha256: sha256(b""),
            size: 0,
            executable: true,
        }],
    };
    let commit = store.publish(&package).await.unwrap().commit;

    let failed = vec![commit.clone()];
    let reasons = BTreeMap::from([(
        commit.clone(),
        "cached release is damaged: release file is invalid".to_owned(),
    )]);

    // The first report is news; the same one repeated is not.
    let first = store
        .record_workspace_agent_contact(
            agent_id,
            Some(&[]),
            Some(&failed),
            Some(&reasons),
            Some(true),
        )
        .await
        .unwrap();
    assert_eq!(first, failed);
    let again = store
        .record_workspace_agent_contact(
            agent_id,
            Some(&[]),
            Some(&failed),
            Some(&reasons),
            Some(true),
        )
        .await
        .unwrap();
    assert!(again.is_empty(), "a repeated report is not a new failure");

    let mut agents = store.list_agents().await.unwrap();
    let release = agents.remove(0).script_release.expect("active release");
    assert!(matches!(release.status, AgentReleaseStatus::Failed));
    assert_eq!(
        release.error.as_deref(),
        Some("cached release is damaged: release file is invalid")
    );

    // A restart forgets both lists: the console must show "waiting", not a
    // failure left over from the process that just went away.
    register(&store, "worker").await;
    let mut agents = store.list_agents().await.unwrap();
    let release = agents.remove(0).script_release.expect("active release");
    assert!(matches!(release.status, AgentReleaseStatus::NotReady));
    assert_eq!(release.error, None);
}

#[tokio::test]
async fn duplicate_agent_rows_are_merged_by_name() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let kept = register(&store, "worker").await;

    // Rows written by the old name + hostname identity, before the merge runs.
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    sqlx::query("DROP INDEX IF EXISTS idx_agents_name")
        .execute(&pool)
        .await
        .unwrap();
    let stale = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO agents (id, name, hostname, os, arch, version, status, last_heartbeat_at, \
         registered_at) VALUES (?, 'worker', 'old-box', 'linux', 'x86_64', 'old', 'offline', \
         '2020-01-01T00:00:00.000Z', '2020-01-01T00:00:00.000Z')",
    )
    .bind(stale.to_string())
    .execute(&pool)
    .await
    .unwrap();

    store
        .merge_agents_by_name(std::slice::from_ref(&store))
        .await
        .unwrap();

    let agents = agent_snapshot(&store).await.unwrap();
    assert_eq!(agents.len(), 1, "duplicates collapse into the live row");
    assert_eq!(agents[0].id, kept);
    assert!(store.get_agent(stale).await.is_err());

    let rejected = sqlx::query(
        "INSERT INTO agents (id, name, hostname, os, arch, version, last_heartbeat_at, \
         registered_at) VALUES (?, 'worker', 'another', 'linux', 'x86_64', 'new', \
         '2020-01-01T00:00:00.000Z', '2020-01-01T00:00:00.000Z')",
    )
    .bind(Uuid::new_v4().to_string())
    .execute(&pool)
    .await;
    assert!(rejected.is_err(), "the name is unique once merged");
    pool.close().await;
}

#[tokio::test]
async fn agent_online_since_resets_when_it_registers_or_recovers() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let agent_id = register(&store, "uptime-agent").await;
    let first_online_since = store.get_agent(agent_id).await.unwrap().online_since;

    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    assert_eq!(register(&store, "uptime-agent").await, agent_id);
    let registered_again = store.get_agent(agent_id).await.unwrap();
    assert!(registered_again.online_since > first_online_since);

    let stale_at = Utc::now() + chrono::Duration::minutes(5);
    assert_eq!(store.mark_stale_agents(stale_at, 90).await.unwrap(), 1);
    let offline_since = store.get_agent(agent_id).await.unwrap().online_since;
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    store.record_agent_contact(agent_id).await.unwrap();

    let recovered = store.get_agent(agent_id).await.unwrap();
    assert_eq!(recovered.status, cs_core::model::AgentStatus::Online);
    assert!(recovered.online_since > offline_since);
}

#[tokio::test]
async fn scheduled_jobs_skip_when_matching_agents_are_offline_but_manual_runs_queue() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let agent_id = register(&store, "offline-agent").await;
    let stale_at = Utc::now() + chrono::Duration::minutes(5);
    assert_eq!(store.mark_stale_agents(stale_at, 90).await.unwrap(), 1);

    // With a single-node mode, an offline agent skips scheduled triggers and
    // fails manual triggers fast.
    let random_job = sample_job();
    store.insert_job(&random_job).await.unwrap();
    assert!(store
        .create_runs(
            random_job.id,
            TriggerKind::Schedule,
            &agent_snapshot(&store).await.unwrap()
        )
        .await
        .unwrap()
        .is_empty());
    let err = store
        .create_runs(
            random_job.id,
            TriggerKind::Manual,
            &agent_snapshot(&store).await.unwrap(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("没有匹配且在线、接收任务的节点"));

    let mut all = sample_job();
    all.name = "all-nodes job".into();
    all.execution_mode = JobExecutionMode::All;
    all.agent_ids = vec![agent_id];
    store.insert_job(&all).await.unwrap();
    assert!(store
        .create_runs(
            all.id,
            TriggerKind::Schedule,
            &agent_snapshot(&store).await.unwrap()
        )
        .await
        .unwrap()
        .is_empty());

    let first_step = workflow_step(&random_job);
    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "offline workflow".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Interval,
        schedule_expr: "1m".into(),
        enabled: true,
        notification: None,
        steps: vec![first_step],
        created_at: now,
        updated_at: now,
        disable_reason: None,
    };
    assert!(!store
        .workflow_has_online_entry_agent(&workflow, &agent_snapshot(&store).await.unwrap())
        .await
        .unwrap());
    store.record_agent_contact(agent_id).await.unwrap();
    assert!(store
        .workflow_has_online_entry_agent(&workflow, &agent_snapshot(&store).await.unwrap())
        .await
        .unwrap());
}

#[tokio::test]
async fn resident_failures_follow_the_retry_policy() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let mut job = sample_job();
    job.resident = true;
    // A retry policy keeps the resident task alive across attempts, exactly
    // like a normal job: the failed attempt is requeued as attempt 2.
    job.retry_policy = Some(JobRetryPolicy {
        max_attempts: 0,
        delay_secs: 0,
        backoff: RetryBackoff::Fixed,
    });
    store.insert_job(&job).await.unwrap();
    let agent_id = register(&store, "resident-agent").await;

    let run_id = queue_runs(&store, job.id, TriggerKind::Schedule)
        .await
        .unwrap()[0];
    store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    store
        .finish_run(&TaskResultRequest {
            run_id,
            agent_id,
            status: RunStatus::Failed,
            exit_code: Some(9),
            output: None,
            stderr: None,
            error: Some("boom".into()),
            duration_ms: Some(10),
        })
        .await
        .unwrap();
    assert!(!store.get_job(job.id).await.unwrap().resident_stopped);
    let tasks = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    assert_eq!(tasks.len(), 1);
    let retry_run = tasks[0].run_id;
    // Clean exit parks the task as usual.
    store
        .finish_run(&TaskResultRequest {
            run_id: retry_run,
            agent_id,
            status: RunStatus::Succeeded,
            exit_code: Some(0),
            output: None,
            stderr: None,
            error: None,
            duration_ms: Some(10),
        })
        .await
        .unwrap();
    assert!(store.get_job(job.id).await.unwrap().resident_stopped);

    // Without a retry policy the task parks after the failure and a manual
    // trigger re-arms it.
    job.retry_policy = None;
    job.resident_stopped = false;
    job.updated_at = Utc::now();
    store.save_job(&job).await.unwrap();
    let run_id = queue_runs(&store, job.id, TriggerKind::Schedule)
        .await
        .unwrap()[0];
    store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    store
        .finish_run(&TaskResultRequest {
            run_id,
            agent_id,
            status: RunStatus::Failed,
            exit_code: Some(9),
            output: None,
            stderr: None,
            error: Some("boom".into()),
            duration_ms: Some(10),
        })
        .await
        .unwrap();
    assert!(store.get_job(job.id).await.unwrap().resident_stopped);
    job.resident_stopped = false;
    job.updated_at = Utc::now();
    store.save_job(&job).await.unwrap();
    assert!(!queue_runs(&store, job.id, TriggerKind::Manual)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn resident_job_reports_stop_signals_and_persists_clean_exit() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let mut job = sample_job();
    job.resident = true;
    store.insert_job(&job).await.unwrap();
    let agent_id = register(&store, "resident-agent").await;

    let run_id = queue_runs(&store, job.id, TriggerKind::Schedule)
        .await
        .unwrap()[0];
    let assigned = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    assert_eq!(assigned[0].run_id, run_id);
    assert!(assigned[0].resident);

    job.enabled = false;
    job.updated_at = Utc::now();
    store.save_job(&job).await.unwrap();
    assert_eq!(
        store.cancelled_run_ids(agent_id, &[run_id]).await.unwrap(),
        vec![run_id]
    );
    store
        .finish_run(&TaskResultRequest {
            run_id,
            agent_id,
            status: RunStatus::Canceled,
            exit_code: None,
            output: None,
            stderr: None,
            error: Some("disabled".into()),
            duration_ms: Some(10),
        })
        .await
        .unwrap();

    job.enabled = true;
    job.resident_stopped = false;
    job.updated_at = Utc::now();
    store.save_job(&job).await.unwrap();
    let next_run = queue_runs(&store, job.id, TriggerKind::Schedule)
        .await
        .unwrap()[0];
    store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    store
        .finish_run(&TaskResultRequest {
            run_id: next_run,
            agent_id,
            status: RunStatus::Succeeded,
            exit_code: Some(0),
            output: None,
            stderr: None,
            error: None,
            duration_ms: Some(10),
        })
        .await
        .unwrap();
    assert!(store.get_job(job.id).await.unwrap().resident_stopped);
}

#[tokio::test]
async fn workflow_steps_queue_sequentially_and_complete_as_one_run() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let first = sample_job();
    let mut second = sample_job();
    second.name = "second sequential step".into();
    store.insert_job(&first).await.unwrap();
    store.insert_job(&second).await.unwrap();

    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "ordered workflow".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        notification: None,
        steps: chain_steps(vec![workflow_step(&first), workflow_step(&second)]),
        created_at: now,
        updated_at: now,
        disable_reason: None,
    };
    store.save_workflow(&workflow).await.unwrap();
    let visible_jobs = store.list_jobs(None, None).await.unwrap();
    assert_eq!(
        visible_jobs.len(),
        2,
        "workflow definitions do not own legacy jobs"
    );
    assert!(!store.is_workflow_job(first.id).await.unwrap());
    let agent_id = register(&store, "workflow-agent").await;

    let workflow_run_id = store
        .create_workflow_run(workflow.id, TriggerKind::Manual)
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();
    let run = store.get_workflow_run(workflow_run_id).await.unwrap();
    assert_eq!(run.status, WorkflowRunStatus::Queued);
    assert_eq!(run.steps[0].status, "queued");
    assert_eq!(run.steps[1].status, "waiting");
    assert!(store.is_workflow_job(run.steps[0].job_id).await.unwrap());
    assert_eq!(store.list_jobs(None, None).await.unwrap().len(), 2);

    let assigned = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    assert_eq!(assigned.len(), 1);
    store
        .finish_run(&TaskResultRequest {
            run_id: assigned[0].run_id,
            agent_id,
            status: RunStatus::Succeeded,
            exit_code: Some(0),
            output: None,
            stderr: None,
            error: None,
            duration_ms: Some(5),
        })
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();

    let run = store.get_workflow_run(workflow_run_id).await.unwrap();
    assert_eq!(run.steps[0].status, "succeeded");
    assert_eq!(run.steps[1].status, "queued");
    let assigned = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    assert_eq!(assigned.len(), 1);
    assert_eq!(assigned[0].job_id, run.steps[1].job_id);
    store
        .finish_run(&TaskResultRequest {
            run_id: assigned[0].run_id,
            agent_id,
            status: RunStatus::Succeeded,
            exit_code: Some(0),
            output: None,
            stderr: None,
            error: None,
            duration_ms: Some(5),
        })
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();
    assert_eq!(
        store
            .get_workflow_run(workflow_run_id)
            .await
            .unwrap()
            .status,
        WorkflowRunStatus::Succeeded
    );
}

#[tokio::test]
async fn workflow_ignores_legacy_targets_and_sends_one_workflow_notification() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let job = sample_job();
    store.insert_job(&job).await.unwrap();
    let agent_id = register(&store, "workflow-selected-agent").await;
    let hook = Uuid::new_v4();
    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "notified workflow".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        notification: Some(JobNotification {
            webhooks: vec![NotificationTarget {
                webhook_id: hook,
                events: vec![
                    NotificationEvent::Started,
                    NotificationEvent::Succeeded,
                    NotificationEvent::Failed,
                ],
            }],
        }),
        steps: vec![workflow_step(&job)],
        created_at: now,
        updated_at: now,
        disable_reason: None,
    };
    store.save_workflow(&workflow).await.unwrap();
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    sqlx::query("UPDATE workflows SET agent_ids = ? WHERE id = ?")
        .bind(serde_json::to_string(&vec![agent_id]).unwrap())
        .bind(workflow.id.to_string())
        .execute(&pool)
        .await
        .unwrap();
    let run_id = store
        .create_workflow_run(workflow.id, TriggerKind::Manual)
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();
    let run = store.get_workflow_run(run_id).await.unwrap();
    let internal_job = store.get_job(run.steps[0].job_id).await.unwrap();
    assert!(internal_job.agent_ids.is_empty());
    assert!(internal_job.notification.is_none());

    let tasks = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    assert_eq!(tasks.len(), 1);
    let start_event: String = sqlx::query_scalar("SELECT payload FROM webhook_outbox")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&start_event).unwrap()["event"],
        "started"
    );

    store
        .finish_run(&TaskResultRequest {
            run_id: tasks[0].run_id,
            agent_id,
            status: RunStatus::Succeeded,
            exit_code: Some(0),
            output: None,
            stderr: None,
            error: None,
            duration_ms: Some(5),
        })
        .await
        .unwrap();
    let events: Vec<String> = sqlx::query_scalar("SELECT payload FROM webhook_outbox ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        events.len(),
        2,
        "notifications are workflow-level, not per-step"
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&events[1]).unwrap()["event"],
        "succeeded"
    );
}

#[tokio::test]
async fn workflow_can_be_paused_while_a_run_is_active() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let job = sample_job();
    store.insert_job(&job).await.unwrap();

    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "pausable workflow".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Interval,
        schedule_expr: "5m".into(),
        enabled: true,
        notification: None,
        steps: vec![workflow_step(&job)],
        created_at: now,
        updated_at: now,
        disable_reason: None,
    };
    store.save_workflow(&workflow).await.unwrap();
    let run_id = store
        .create_workflow_run(workflow.id, TriggerKind::Schedule)
        .await
        .unwrap();

    store
        .set_workflow_enabled(workflow.id, false)
        .await
        .unwrap();
    assert!(store.list_schedulable_workflows().await.unwrap().is_empty());
    assert_eq!(
        store.get_workflow_run(run_id).await.unwrap().status,
        WorkflowRunStatus::Queued
    );

    let mut edited = workflow.clone();
    edited.name = "edited workflow".into();
    edited.enabled = false;
    edited.updated_at = Utc::now();
    store.save_workflow(&edited).await.unwrap();
    assert_eq!(
        store.get_workflow(workflow.id).await.unwrap().name,
        "edited workflow"
    );

    store.set_workflow_enabled(workflow.id, true).await.unwrap();
    assert_eq!(store.list_schedulable_workflows().await.unwrap().len(), 1);
}

#[tokio::test]
async fn failed_workflow_step_skips_downstream_steps() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let first = sample_job();
    let mut second = sample_job();
    second.name = "second failure step".into();
    store.insert_job(&first).await.unwrap();
    store.insert_job(&second).await.unwrap();
    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "failure workflow".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        notification: None,
        steps: chain_steps(vec![workflow_step(&first), workflow_step(&second)]),
        created_at: now,
        updated_at: now,
        disable_reason: None,
    };
    store.save_workflow(&workflow).await.unwrap();
    let agent_id = register(&store, "workflow-failure-agent").await;
    let workflow_run_id = store
        .create_workflow_run(workflow.id, TriggerKind::Manual)
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();

    let assigned = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    store
        .finish_run(&TaskResultRequest {
            run_id: assigned[0].run_id,
            agent_id,
            status: RunStatus::Failed,
            exit_code: Some(1),
            output: None,
            stderr: None,
            error: Some("step failed".into()),
            duration_ms: Some(5),
        })
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();

    let run = store.get_workflow_run(workflow_run_id).await.unwrap();
    assert_eq!(run.status, WorkflowRunStatus::Failed);
    assert_eq!(run.steps[0].status, "failed");
    assert_eq!(run.steps[1].status, "skipped");
    assert!(store
        .list_runs(&RunFilter {
            job_id: None,
            agent_id: None,
            status: None,
            queued_after: None,
            resident: None,
            limit: 50,
            offset: 0,
        })
        .await
        .unwrap()
        .items
        .is_empty());
}

#[tokio::test]
async fn workflow_dag_runs_independent_branches_in_parallel() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let mut failure = sample_job();
    failure.name = "branch that fails".into();
    let mut parallel = sample_job();
    parallel.name = "independent branch".into();
    let mut join = sample_job();
    join.name = "join step".into();
    for job in [&failure, &parallel, &join] {
        store.insert_job(job).await.unwrap();
    }

    let root = workflow_step(&failure);
    let independent = workflow_step(&parallel);
    let mut dependent = workflow_step(&join);
    dependent.depends_on = vec![root.id];
    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "dag workflow".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        notification: None,
        steps: vec![root.clone(), independent.clone(), dependent.clone()],
        created_at: now,
        updated_at: now,
        disable_reason: None,
    };
    store.save_workflow(&workflow).await.unwrap();

    let agent_id = register(&store, "workflow-dag-agent").await;
    let workflow_run_id = store
        .create_workflow_run(workflow.id, TriggerKind::Manual)
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();

    let run = store.get_workflow_run(workflow_run_id).await.unwrap();
    // Both roots start together; only the step that depends on the failing
    // branch waits, and the snapshot points at run-step ids rather than
    // definition ids.
    assert_eq!(run.steps[0].status, "queued");
    assert_eq!(run.steps[1].status, "queued");
    assert_eq!(run.steps[2].status, "waiting");
    assert_eq!(run.steps[2].depends_on, vec![run.steps[0].id]);
    assert!(run.steps[0].depends_on.is_empty());

    let assigned = store
        .lease_runs(agent_id, &BTreeMap::new(), 2, true, false)
        .await
        .unwrap();
    assert_eq!(assigned.len(), 2);
    let failing_run = assigned
        .iter()
        .find(|task| task.job_id == run.steps[0].job_id)
        .expect("failing branch was leased")
        .run_id;
    let parallel_run = assigned
        .iter()
        .find(|task| task.job_id == run.steps[1].job_id)
        .expect("independent branch was leased")
        .run_id;
    finish_with_status(&store, failing_run, agent_id, RunStatus::Failed).await;

    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();
    let run_after_failure = store.get_workflow_run(workflow_run_id).await.unwrap();
    // The dependent step can never run, but the independent branch must not be
    // cancelled or skipped, and the run is not finalized while work is alive.
    assert_eq!(run_after_failure.steps[0].status, "failed");
    assert_eq!(run_after_failure.steps[1].status, "running");
    assert_eq!(run_after_failure.steps[2].status, "skipped");
    assert_eq!(run_after_failure.status, WorkflowRunStatus::Running);

    finish_with_status(&store, parallel_run, agent_id, RunStatus::Succeeded).await;
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();
    let settled = store.get_workflow_run(workflow_run_id).await.unwrap();
    assert_eq!(settled.steps[1].status, "succeeded");
    assert_eq!(settled.status, WorkflowRunStatus::Failed);
    assert!(settled.finished_at.is_some());
}

#[tokio::test]
async fn workflow_dependency_skips_propagate_through_the_whole_chain() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let mut upstream = sample_job();
    upstream.name = "upstream".into();
    let mut middle = sample_job();
    middle.name = "middle".into();
    let mut downstream = sample_job();
    downstream.name = "downstream".into();
    for job in [&upstream, &middle, &downstream] {
        store.insert_job(job).await.unwrap();
    }
    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "skipping dag".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        notification: None,
        steps: chain_steps(vec![
            workflow_step(&upstream),
            workflow_step(&middle),
            workflow_step(&downstream),
        ]),
        created_at: now,
        updated_at: now,
        disable_reason: None,
    };
    store.save_workflow(&workflow).await.unwrap();
    let agent_id = register(&store, "workflow-skip-agent").await;
    let workflow_run_id = store
        .create_workflow_run(workflow.id, TriggerKind::Manual)
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();

    let first = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap()
        .remove(0);
    finish_with_status(&store, first.run_id, agent_id, RunStatus::Failed).await;
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();

    // One failed step collapses the rest of the chain in a single pass.
    let run = store.get_workflow_run(workflow_run_id).await.unwrap();
    assert_eq!(run.status, WorkflowRunStatus::Failed);
    assert_eq!(run.steps[0].status, "failed");
    assert_eq!(run.steps[1].status, "skipped");
    assert_eq!(run.steps[2].status, "skipped");
}

#[tokio::test]
async fn workflow_step_candidate_nodes_pin_execution() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let job = sample_job();
    store.insert_job(&job).await.unwrap();

    let pinned = register(&store, "pinned-workflow-agent").await;
    let other = register(&store, "other-workflow-agent").await;

    let mut step = workflow_step(&job);
    step.agent_ids = vec![pinned];
    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "pinned workflow".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        notification: None,
        steps: vec![step],
        created_at: now,
        updated_at: now,
        disable_reason: None,
    };
    store.save_workflow(&workflow).await.unwrap();
    assert!(store
        .workflow_has_online_entry_agent(&workflow, &agent_snapshot(&store).await.unwrap())
        .await
        .unwrap());

    let workflow_run_id = store
        .create_workflow_run(workflow.id, TriggerKind::Manual)
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();

    // The pin is snapshotted onto the execution job of this run.
    let run = store.get_workflow_run(workflow_run_id).await.unwrap();
    let snapshot = store.get_job(run.steps[0].job_id).await.unwrap();
    assert_eq!(snapshot.agent_ids, vec![pinned]);

    // A node outside the candidate list cannot lease the step, even when its
    // labels would otherwise match.
    assert!(store
        .lease_runs(other, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap()
        .is_empty());
    let leased = store
        .lease_runs(pinned, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    assert_eq!(leased.len(), 1);
    assert_eq!(leased[0].job_id, run.steps[0].job_id);
}

#[tokio::test]
async fn failing_tasks_are_disabled_after_consecutive_failed_batches() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    store.set_auto_disable_limit(2);
    let job = sample_job();
    store.insert_job(&job).await.unwrap();
    let agent = register(&store, "failure-guard-agent").await;

    let mut enabled = Vec::new();
    for _ in 0..2 {
        let run = create_run(&store, job.id)
            .await
            .unwrap()
            .expect("batch queued");
        let leased = store
            .lease_runs(agent, &BTreeMap::new(), 1, true, false)
            .await
            .unwrap();
        assert_eq!(leased.len(), 1);
        assert_eq!(leased[0].run_id, run.id);
        finish_with_status(&store, run.id, agent, RunStatus::Failed).await;
        enabled.push(store.get_job(job.id).await.unwrap().enabled);
    }
    // One failed batch is not enough; the second one trips the guard.
    assert_eq!(enabled, vec![true, false]);
    // The scheduler only lists enabled tasks, so the schedule really stops --
    // a manual trigger still works, which is what an operator expects.
    assert!(store.list_schedulable_jobs().await.unwrap().is_empty());
    // The console tells a guard trip apart from a manual pause.
    let disabled = store.get_job(job.id).await.unwrap();
    assert_eq!(
        disabled.disable_reason,
        Some(DisableReason::ConsecutiveFailures)
    );

    // Enabling the task again is an explicit decision, so the marker goes away.
    let mut reenabled = disabled;
    reenabled.enabled = true;
    store.save_job(&reenabled).await.unwrap();
    let restored = store.get_job(job.id).await.unwrap();
    assert!(restored.enabled);
    assert_eq!(restored.disable_reason, None);
}

#[tokio::test]
async fn a_retried_batch_counts_as_one_failure_for_the_guard() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    store.set_auto_disable_limit(1);
    let mut job = sample_job();
    job.retry_policy = Some(JobRetryPolicy {
        max_attempts: 2,
        delay_secs: 0,
        backoff: RetryBackoff::Fixed,
    });
    store.insert_job(&job).await.unwrap();
    let agent = register(&store, "retry-guard-agent").await;

    let first = create_run(&store, job.id)
        .await
        .unwrap()
        .expect("batch queued");
    let leased = store
        .lease_runs(agent, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    assert_eq!(leased[0].run_id, first.id);
    finish_with_status(&store, first.id, agent, RunStatus::Failed).await;
    // A retry is pending, so the batch has no verdict yet.
    assert!(store.get_job(job.id).await.unwrap().enabled);

    store
        .release_due_retries(Utc::now() + chrono::Duration::seconds(1))
        .await
        .unwrap();
    let retry = store
        .lease_runs(agent, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    assert_ne!(retry[0].run_id, first.id);
    finish_with_status(&store, retry[0].run_id, agent, RunStatus::Failed).await;
    assert!(
        !store.get_job(job.id).await.unwrap().enabled,
        "two attempts of the same batch are one failure, not two"
    );
}

#[tokio::test]
async fn failing_workflows_are_disabled_after_consecutive_failed_runs() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    store.set_auto_disable_limit(1);
    let job = sample_job();
    store.insert_job(&job).await.unwrap();
    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "guarded workflow".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Interval,
        schedule_expr: "10s".into(),
        enabled: true,
        notification: None,
        steps: vec![workflow_step(&job)],
        created_at: now,
        updated_at: now,
        disable_reason: None,
    };
    store.save_workflow(&workflow).await.unwrap();
    let agent = register(&store, "workflow-guard-agent").await;
    let workflow_run_id = store
        .create_workflow_run(workflow.id, TriggerKind::Manual)
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();
    let leased = store
        .lease_runs(agent, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    assert_eq!(leased.len(), 1);
    finish_with_status(&store, leased[0].run_id, agent, RunStatus::Failed).await;

    assert_eq!(
        store
            .get_workflow_run(workflow_run_id)
            .await
            .unwrap()
            .status,
        WorkflowRunStatus::Failed
    );
    let disabled = store.get_workflow(workflow.id).await.unwrap();
    assert!(
        !disabled.enabled,
        "the workflow schedule stops after the configured streak"
    );
    assert_eq!(
        disabled.disable_reason,
        Some(DisableReason::ConsecutiveFailures)
    );

    store.set_workflow_enabled(workflow.id, true).await.unwrap();
    let restored = store.get_workflow(workflow.id).await.unwrap();
    assert!(restored.enabled);
    assert_eq!(restored.disable_reason, None);
}

#[tokio::test]
async fn bulk_run_deletion_skips_active_and_unknown_ids() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let mut job = sample_job();
    // One batch at a time so each create_run queues a fresh execution.
    job.max_concurrency = 4;
    store.insert_job(&job).await.unwrap();
    let agent = register(&store, "bulk-delete-agent").await;

    let mut finished = Vec::new();
    for _ in 0..2 {
        let run = create_run(&store, job.id)
            .await
            .unwrap()
            .expect("batch queued");
        let leased = store
            .lease_runs(agent, &BTreeMap::new(), 1, true, false)
            .await
            .unwrap();
        assert_eq!(leased[0].run_id, run.id);
        finish_with_status(&store, run.id, agent, RunStatus::Succeeded).await;
        finished.push(run.id);
    }
    let active = create_run(&store, job.id)
        .await
        .unwrap()
        .expect("batch queued");
    let missing = Uuid::new_v4();

    let result = store
        .delete_runs(&[finished[0], active.id, missing, finished[1]])
        .await
        .unwrap();
    assert_eq!(result.deleted, 2);
    assert_eq!(result.skipped_active, 1);
    assert_eq!(result.missing, 1);

    assert!(store.get_run(finished[0]).await.is_err());
    assert!(store.get_run(finished[1]).await.is_err());
    assert_eq!(
        store.get_run(active.id).await.unwrap().status,
        RunStatus::Queued,
        "a queued run survives the batch"
    );

    // The single delete still reports why a run cannot go away.
    assert!(store.delete_run(active.id).await.is_err());
}

#[tokio::test]
async fn standard_runtimes_are_seeded_without_overwriting_existing_ones() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let seeded: Vec<String> = store
        .execution_runtimes()
        .await
        .unwrap()
        .into_iter()
        .map(|runtime| runtime.id)
        .collect();
    // A fresh install ships the standard runtimes in a stable order. `docker` and
    // `java` are not among them: containerised tasks belong in a script run by
    // `shell`, and a jar needs `-jar` before the path a runtime appends.
    assert_eq!(seeded, ["shell", "python", "node"]);

    // Saving replaces the list; the seed must not resurrect a removed runtime
    // on the next start either.
    store
        .save_execution_runtimes(&[ExecutionRuntime {
            id: "python".into(),
            name: "我的 Python".into(),
            program: "/opt/py/bin/python3.12".into(),
            args: vec!["-u".into()],
            env: BTreeMap::from([("APP_ENV".into(), "prod".into())]),
        }])
        .await
        .unwrap();
    drop(store);

    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let runtimes = store.execution_runtimes().await.unwrap();
    let ids: Vec<&str> = runtimes.iter().map(|runtime| runtime.id.as_str()).collect();
    assert_eq!(ids, ["python"], "a saved list is the user's list");
    let python = &runtimes[0];
    assert_eq!(python.program, "/opt/py/bin/python3.12");
    assert_eq!(python.args, ["-u"]);
    assert_eq!(python.env.get("APP_ENV").map(String::as_str), Some("prod"));
}

#[tokio::test]
async fn standard_runtimes_are_merged_into_an_existing_list_without_losing_edits() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    // The list an install seeded before shell/docker existed: python was edited
    // by the administrator and a runtime was added by hand.
    store
        .save_execution_runtimes(&[
            ExecutionRuntime {
                id: "python".into(),
                name: "我的 Python".into(),
                program: "/opt/py/bin/python3.12".into(),
                args: vec!["-u".into()],
                env: BTreeMap::from([("APP_ENV".into(), "prod".into())]),
            },
            ExecutionRuntime {
                id: "java".into(),
                name: "java".into(),
                program: "java".into(),
                args: Vec::new(),
                env: BTreeMap::new(),
            },
            ExecutionRuntime {
                id: "golang".into(),
                name: "go".into(),
                program: "go".into(),
                args: vec!["run".into()],
                env: BTreeMap::new(),
            },
        ])
        .await
        .unwrap();

    // Upgrading runs the seed once more; it fills in the missing ids and puts the
    // standard set back in order without touching what is already configured.
    replay_migration(
        &url,
        include_str!("../migrations/0056_execution_runtime_defaults.sql"),
    )
    .await;
    // The seed ships `docker` and `java` only to have them dropped again on the
    // same upgrade. The `java` row above is the untouched seed, so it goes; the
    // edited `python` and the hand-made `golang` stay.
    replay_migration(
        &url,
        include_str!("../migrations/0058_remove_default_docker_runtime.sql"),
    )
    .await;
    replay_migration(
        &url,
        include_str!("../migrations/0060_remove_default_java_runtime.sql"),
    )
    .await;

    let runtimes = store.execution_runtimes().await.unwrap();
    let ids: Vec<&str> = runtimes.iter().map(|runtime| runtime.id.as_str()).collect();
    assert_eq!(
        ids,
        ["shell", "python", "node", "golang"],
        "standard runtimes lead, hand-made ones follow"
    );
    let python = &runtimes[1];
    assert_eq!(python.name, "我的 Python");
    assert_eq!(python.program, "/opt/py/bin/python3.12");
    assert_eq!(python.args, ["-u"]);
    assert_eq!(python.env.get("APP_ENV").map(String::as_str), Some("prod"));
    assert_eq!(runtimes[0].program, "sh");
}

#[tokio::test]
async fn seeded_runtimes_that_do_not_fit_the_launcher_are_removed_unless_edited() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    // A fresh install seeds `docker` and `java` and drops both again: a container
    // belongs in the script (a runtime cannot mount the release directory nor
    // expand `$PWD`), and a jar needs `-jar` in front of the path.
    let ids: Vec<String> = store
        .execution_runtimes()
        .await
        .unwrap()
        .into_iter()
        .map(|runtime| runtime.id)
        .collect();
    assert_eq!(ids, ["shell", "python", "node"]);

    // An entry the administrator edited is their own configuration and stays.
    store
        .save_execution_runtimes(&[
            ExecutionRuntime {
                id: "docker".into(),
                name: "Docker CLI".into(),
                program: "docker".into(),
                args: vec!["run".into(), "--rm".into()],
                env: BTreeMap::new(),
            },
            ExecutionRuntime {
                id: "java".into(),
                name: "Java 21".into(),
                program: "/opt/jdk-21/bin/java".into(),
                args: vec!["-jar".into()],
                env: BTreeMap::new(),
            },
        ])
        .await
        .unwrap();
    replay_migration(
        &url,
        include_str!("../migrations/0058_remove_default_docker_runtime.sql"),
    )
    .await;
    replay_migration(
        &url,
        include_str!("../migrations/0060_remove_default_java_runtime.sql"),
    )
    .await;
    let runtimes = store.execution_runtimes().await.unwrap();
    let names: Vec<&str> = runtimes
        .iter()
        .map(|runtime| runtime.name.as_str())
        .collect();
    assert_eq!(
        names,
        ["Docker CLI", "Java 21"],
        "edited entries are not seeds"
    );
}

#[tokio::test]
async fn deleting_a_job_keeps_its_history_but_stops_scheduling() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let mut job = sample_job();
    // A scheduled job, so "stops being scheduled" is a real assertion.
    job.schedule_kind = ScheduleKind::Interval;
    job.schedule_expr = "10s".to_owned();
    store.insert_job(&job).await.unwrap();
    let agent_id = register(&store, "history").await;
    let run = create_run(&store, job.id).await.unwrap().unwrap();
    assert_eq!(store.list_schedulable_jobs().await.unwrap().len(), 1);

    store.delete_job(job.id).await.expect("job deleted");

    // The scheduler must stop picking the job up immediately, even before the
    // next scheduling tick recomputes anything.
    assert!(
        store.list_schedulable_jobs().await.unwrap().is_empty(),
        "a deleted job is no longer scheduled"
    );
    assert!(store.list_jobs(None, None).await.unwrap().is_empty());
    assert!(store.get_job(job.id).await.is_err());
    assert_eq!(
        store
            .get_run(run.id)
            .await
            .expect("history survives deletion")
            .job_name
            .as_deref(),
        Some(job.name.as_str())
    );
    // Leasing must not hand out work for a deleted job either.
    assert!(store
        .lease_runs(agent_id, &BTreeMap::new(), 4, false, false)
        .await
        .expect("poll succeeds")
        .is_empty());
    // No new run can be queued for it.
    assert!(store
        .create_runs(
            job.id,
            TriggerKind::Manual,
            &agent_snapshot(&store).await.unwrap()
        )
        .await
        .is_err());

    // Deleting twice must stay a no-op instead of drifting the timestamp.
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    let first: String = sqlx::query_scalar("SELECT deleted_at FROM jobs WHERE id = ?")
        .bind(job.id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
    store
        .delete_job(job.id)
        .await
        .expect("delete is idempotent");
    let second: String = sqlx::query_scalar("SELECT deleted_at FROM jobs WHERE id = ?")
        .bind(job.id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(first, second);

    // A soft-deleted job that no longer exists must still 404.
    assert!(store.delete_job(Uuid::new_v4()).await.is_err());
}

#[tokio::test]
async fn deleting_the_last_run_of_a_job_removes_it_from_dashboard_counts() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let job = sample_job();
    store.insert_job(&job).await.unwrap();
    assert_eq!(store.dashboard_summary(None).await.unwrap().jobs_total, 1);

    store.delete_job(job.id).await.unwrap();
    let summary = store.dashboard_summary(None).await.unwrap();
    assert_eq!(summary.jobs_total, 0);
    assert_eq!(summary.jobs_enabled, 0);
}

#[tokio::test]
async fn lease_expired_runs_explain_themselves_in_lists() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let job = sample_job();
    store.insert_job(&job).await.unwrap();
    let agent_id = register(&store, "expiring").await;
    let run = create_run(&store, job.id).await.unwrap().unwrap();
    assert_eq!(
        store
            .lease_runs(agent_id, &BTreeMap::new(), 1, false, false)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .expire_leases(Utc::now() + chrono::Duration::minutes(5), 60)
            .await
            .unwrap(),
        1
    );
    let detail = store.get_run(run.id).await.unwrap();
    assert_eq!(detail.status, RunStatus::Failed);
    let listed = store
        .list_runs(&RunFilter {
            job_id: Some(job.id),
            agent_id: None,
            status: Some(RunStatus::Failed),
            queued_after: None,
            resident: None,
            limit: 50,
            offset: 0,
        })
        .await
        .unwrap();
    let item = listed
        .items
        .iter()
        .find(|item| item.id == run.id)
        .expect("expired run is listed");
    assert_eq!(item.error, detail.error);
    assert!(item.error.is_some(), "an expired run must never look empty");
}

#[tokio::test]
async fn webhook_events_follow_committed_run_transitions_and_survive_restart() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let mut job = sample_job();
    let hook = Uuid::new_v4();
    job.max_concurrency = 5;
    job.notification = Some(JobNotification {
        webhooks: vec![NotificationTarget {
            webhook_id: hook,
            events: vec![
                NotificationEvent::Started,
                NotificationEvent::Succeeded,
                NotificationEvent::Failed,
            ],
        }],
    });
    store.insert_job(&job).await.unwrap();
    let agent_id = register(&store, "notifier").await;
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    create_run(&store, job.id).await.unwrap().unwrap();
    let queued_events: i64 = sqlx::query_scalar("SELECT count(*) FROM webhook_outbox")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(queued_events, 0);
    for _ in 0..4 {
        create_run(&store, job.id).await.unwrap().unwrap();
    }
    let tasks = store
        .lease_runs(agent_id, &BTreeMap::new(), 5, false, false)
        .await
        .unwrap();
    assert_eq!(tasks.len(), 5);
    for (task, status) in tasks.iter().zip([
        RunStatus::Succeeded,
        RunStatus::Failed,
        RunStatus::Timeout,
        RunStatus::Canceled,
    ]) {
        let result = TaskResultRequest {
            run_id: task.run_id,
            agent_id,
            status,
            exit_code: None,
            output: Some("not sent".into()),
            stderr: None,
            error: None,
            duration_ms: None,
        };
        store.finish_run_once(&result).await.unwrap();
        store.finish_run_once(&result).await.unwrap();
    }
    assert_eq!(
        store
            .expire_leases(Utc::now() + chrono::Duration::minutes(5), 60)
            .await
            .unwrap(),
        1
    );
    // An event excluded by the subscription is not queued.
    job.notification.as_mut().unwrap().webhooks[0].events = vec![NotificationEvent::Succeeded];
    store.save_job(&job).await.unwrap();
    create_run(&store, job.id).await.unwrap().unwrap();
    assert_eq!(
        store
            .lease_runs(agent_id, &BTreeMap::new(), 1, false, false)
            .await
            .unwrap()
            .len(),
        1
    );
    drop(store);
    drop(pool);
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    let entries: Vec<(String, String)> =
        sqlx::query_as("SELECT webhook_id, payload FROM webhook_outbox ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(entries.len(), 9);
    for ((id, raw), (event, status)) in
        entries
            .into_iter()
            .zip([("started", "running"); 5].into_iter().chain([
                ("succeeded", "succeeded"),
                ("failed", "failed"),
                ("failed", "timeout"),
                ("failed", "failed"),
            ]))
    {
        assert_eq!(id, hook.to_string());
        let partial: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(partial["jobId"], job.id.to_string());
        assert_eq!(partial["agentId"], agent_id.to_string());
        assert_eq!(partial["event"], event);
        assert_eq!(partial["status"], status);
        assert!(!raw.contains("not sent"));
    }
}

#[tokio::test]
async fn managed_runs_pin_the_published_commit_and_require_ready_agents() {
    let unscoped = Store::connect("sqlite::memory:")
        .await
        .unwrap()
        .with_workspace(1);
    let store = unscoped.clone().with_script_scope("test-scripts".into());
    let mut job = sample_job();
    job.command.clear();
    job.script_path = Some("bin/run.sh".to_owned());
    job.max_concurrency = 3;
    store.insert_job(&job).await.unwrap();
    assert!(create_run(&store, job.id).await.is_err());

    let mut package = ReleaseManifest {
        version: GitVersion {
            id: "a".repeat(40),
            summary: "first".to_owned(),
            author: "test".to_owned(),
            committed_at: Utc::now(),
        },
        files: vec![ReleaseFile {
            path: "bin/run.sh".to_owned(),
            sha256: sha256(b""),
            size: 0,
            executable: true,
        }],
    };
    // Legacy records have no scope and remain downloadable, but are not active anywhere.
    let legacy = unscoped.publish(&package).await.unwrap().commit;
    assert!(store.release(&legacy).await.unwrap().is_some());
    assert!(store.active_release().await.unwrap().is_none());
    assert!(store.publications().await.unwrap().is_empty());
    assert!(create_run(&store, job.id).await.is_err());

    let labels = BTreeMap::new();
    let agent = store
        .register_agent(&AgentRegisterRequest {
            name: "release-agent".to_owned(),
            hostname: "host".to_owned(),
            os: "test".to_owned(),
            arch: "test".to_owned(),
            version: "0".to_owned(),
            labels: labels.clone(),
            label: String::new(),
            capacity: 2,
            protocol_version: 0,
        })
        .await
        .unwrap();

    let first = store.publish(&package).await.unwrap().commit;
    let first_run = create_run(&store, job.id).await.unwrap().unwrap();
    package.version.id = "b".repeat(40);
    let second = store.publish(&package).await.unwrap().commit;
    let second_run = create_run(&store, job.id).await.unwrap().unwrap();
    assert_eq!(first_run.script_commit.as_deref(), Some(first.as_str()));
    assert_eq!(second_run.script_commit.as_deref(), Some(second.as_str()));

    // Runs are leased regardless of release readiness — the agent fails them
    // itself when the version is missing locally — while `pending_release`
    // still tells the node which version to pull.
    assert_eq!(
        store.pending_release(agent, &labels, &[]).await.unwrap(),
        Some(first.clone())
    );
    let assigned = store
        .lease_runs(agent, &labels, 2, false, false)
        .await
        .unwrap();
    assert_eq!(assigned.len(), 2);
    assert_eq!(assigned[0].run_id, first_run.id);
    assert_eq!(assigned[1].run_id, second_run.id);
    assert_eq!(
        assigned[0].released_script.as_ref().unwrap().path,
        "bin/run.sh"
    );
    assert_eq!(
        store
            .pending_release(agent, &labels, &[first.clone(), second.clone()])
            .await
            .unwrap(),
        None
    );
    let old = store.release(&first).await.unwrap().unwrap();
    store.publish(&old).await.unwrap();
    let republished = create_run(&store, job.id).await.unwrap().unwrap();
    assert_eq!(republished.script_commit, Some(first));
    assert_eq!(store.publications().await.unwrap().len(), 3);

    package.version.id = "c".repeat(40);
    let unreferenced = store.publish(&package).await.unwrap().commit;
    package.version.id = "d".repeat(40);
    let current = store.publish(&package).await.unwrap().commit;
    assert!(store.publish(&package).await.is_err());
    store.prune_releases(1).await.unwrap();
    assert!(store
        .publications()
        .await
        .unwrap()
        .iter()
        .all(|p| p.commit == current));
    assert_eq!(store.current_release_id().await.unwrap(), Some(current));
    assert!(store.release(&second).await.unwrap().is_some());
    assert!(store.release(&unreferenced).await.unwrap().is_none());
}

#[tokio::test]
async fn run_retention_uses_completion_time_and_retries_log_removal_after_restart() {
    let (url, temp) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let mut job = sample_job();
    job.max_concurrency = 4;
    store.insert_job(&job).await.unwrap();
    let agent_id = register(&store, "retention").await;
    let mut runs = Vec::new();
    for _ in 0..4 {
        runs.push(create_run(&store, job.id).await.unwrap().unwrap().id);
    }
    let tasks = store
        .lease_runs(agent_id, &BTreeMap::new(), 3, false, false)
        .await
        .unwrap();
    let expired = tasks[0].run_id;
    let recent = tasks[1].run_id;
    for run_id in [expired, recent] {
        store
            .finish_run(&TaskResultRequest {
                run_id,
                agent_id,
                status: RunStatus::Succeeded,
                exit_code: Some(0),
                output: Some("test log".into()),
                stderr: None,
                error: None,
                duration_ms: Some(5),
            })
            .await
            .unwrap();
    }
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    let cutoff = Utc::now() - chrono::Duration::days(30);
    let old = (cutoff - chrono::Duration::seconds(1))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    sqlx::query("UPDATE job_runs SET queued_at = ?")
        .bind(&old)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE job_runs SET finished_at = ? WHERE id = ?")
        .bind(&old)
        .bind(expired.to_string())
        .execute(&pool)
        .await
        .unwrap();

    store.prune_runs(cutoff).await.unwrap();
    assert!(store.get_run(expired).await.is_err());
    let dir = temp
        .path()
        .join("test.db.run-logs")
        .join(job.id.to_string());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    drop(store);

    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    store.clean_expired_logs().await.unwrap();
    store.clean_expired_logs().await.unwrap();
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
    assert_eq!(
        store.get_run(recent).await.unwrap().output.as_deref(),
        Some("test log")
    );
    assert_eq!(
        store.get_run(tasks[2].run_id).await.unwrap().status,
        RunStatus::Running
    );
    let queued = runs
        .into_iter()
        .find(|id| tasks.iter().all(|task| task.run_id != *id))
        .unwrap();
    assert_eq!(
        store.get_run(queued).await.unwrap().status,
        RunStatus::Queued
    );
}

#[tokio::test]
async fn job_run_lifecycle() {
    let (url, temp) = temp_database();
    let store = Store::connect(&url)
        .await
        .expect("store connects")
        .with_workspace(1);
    let job = sample_job();
    store.insert_job(&job).await.expect("job inserted");
    let agent_id = register(&store, "agent").await;

    let run = create_run(&store, job.id)
        .await
        .expect("run is queued")
        .expect("run is created");
    assert_eq!(run.status, RunStatus::Queued);

    // The concurrency budget is 1, so a second trigger is rejected.
    assert!(create_run(&store, job.id)
        .await
        .expect("query succeeds")
        .is_none());

    let tasks = store
        .lease_runs(agent_id, &BTreeMap::new(), 4, false, false)
        .await
        .expect("lease succeeds");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].run_id, run.id);

    let leased = store.get_run(run.id).await.expect("run exists");
    assert_eq!(leased.status, RunStatus::Running);

    // While the run is leased, a second poll must not hand it out again.
    assert!(store
        .lease_runs(agent_id, &BTreeMap::new(), 4, false, false)
        .await
        .expect("poll succeeds")
        .is_empty());

    let mut result = TaskResultRequest {
        run_id: run.id,
        agent_id: Uuid::new_v4(),
        status: RunStatus::Succeeded,
        exit_code: Some(0),
        output: Some("hi\n[stderr]\n日志".to_owned()),
        stderr: None,
        error: Some("execution diagnostic".to_owned()),
        duration_ms: Some(5),
    };
    let log_dir = temp
        .path()
        .join("test.db.run-logs")
        .join(job.id.to_string());
    assert!(store.finish_run_once(&result).await.is_err());
    assert!(!log_dir.exists(), "another agent cannot create a log");

    result.agent_id = agent_id;
    std::fs::write(&log_dir, "blocked").unwrap();
    assert!(store.finish_run_once(&result).await.is_err());
    assert_eq!(
        store.get_run(run.id).await.unwrap().status,
        RunStatus::Running
    );
    std::fs::remove_file(&log_dir).unwrap();

    store.finish_run_once(&result).await.expect("result stored");
    store
        .finish_run_once(&result)
        .await
        .expect("retry accepted");
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    let (db_output, db_error, hash): (Option<String>, Option<String>, String) =
        sqlx::query_as("SELECT output, error, log_hash FROM job_runs WHERE id = ?")
            .bind(run.id.to_string())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(db_output.is_none() && db_error.is_none());
    let log_file = log_dir.join(format!("{}-{hash}.json", run.id));
    let file = std::fs::read(&log_file).unwrap();
    assert_eq!(sha256(&file), hash);
    let log: serde_json::Value = serde_json::from_slice(&file).unwrap();
    assert_eq!(
        log,
        serde_json::json!({"output": result.output, "error": result.error})
    );
    result.output = Some("changed".into());
    assert!(store.finish_run_once(&result).await.is_err());
    assert_eq!(std::fs::read_dir(&log_dir).unwrap().count(), 1);
    pool.close().await;
    drop(store);

    let store = Store::connect(&url)
        .await
        .expect("store reopens")
        .with_workspace(1);

    let finished = store.get_run(run.id).await.expect("run exists");
    assert_eq!(finished.status, RunStatus::Succeeded);
    assert_eq!(finished.output.as_deref(), Some("hi\n[stderr]\n日志"));
    assert_eq!(finished.error.as_deref(), Some("execution diagnostic"));

    let page = store
        .list_runs(&RunFilter {
            agent_id: None,
            job_id: Some(job.id),
            status: None,
            queued_after: None,
            resident: None,
            limit: 10,
            offset: 0,
        })
        .await
        .expect("runs listed");
    assert_eq!(page.total, 1);
    assert!(page.items[0].output.is_none() && page.items[0].error.is_none());

    store.delete_job(job.id).await.expect("job deleted");
    assert!(
        log_dir.exists(),
        "deleting a job keeps its log files so history stays readable"
    );
    assert!(
        store.get_run(run.id).await.is_ok(),
        "runs outlive the job they belong to"
    );
    assert!(store.get_job(job.id).await.is_err(), "the job is gone");
    assert!(store.list_jobs(None, None).await.unwrap().is_empty());

    // Only an explicit purge removes the history.
    store.purge_job(job.id).await.expect("job purged");
    assert!(!log_dir.exists(), "purge cleans up the log files");
    assert!(store.get_run(run.id).await.is_err(), "runs are purged");

    drop(store);
}

#[tokio::test]
async fn dashboard_summary_applies_range_to_run_metrics_only() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let job = sample_job();
    store.insert_job(&job).await.unwrap();
    let agent_id = register(&store, "dashboard-agent").await;
    let completed_run = create_run(&store, job.id)
        .await
        .unwrap()
        .expect("first run is queued");
    let tasks = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, false, false)
        .await
        .unwrap();
    assert_eq!(tasks[0].run_id, completed_run.id);
    store
        .finish_run_once(&TaskResultRequest {
            run_id: completed_run.id,
            agent_id,
            status: RunStatus::Succeeded,
            exit_code: Some(0),
            output: None,
            stderr: None,
            error: None,
            duration_ms: Some(250),
        })
        .await
        .unwrap();
    create_run(&store, job.id)
        .await
        .unwrap()
        .expect("second run stays queued");

    let in_range = store
        .dashboard_summary(Some(Utc::now() - chrono::Duration::hours(1)))
        .await
        .unwrap();
    assert_eq!(in_range.jobs_total, 1);
    assert_eq!(in_range.runs_count, 2);
    assert_eq!(in_range.runs_succeeded, 1);
    assert_eq!(in_range.runs_queued, 1);
    assert_eq!(in_range.slow_tasks.len(), 1);
    assert_eq!(in_range.slow_tasks[0].job_name, "test-job");
    assert_eq!(in_range.slow_tasks[0].average_duration_ms, 250.0);
    assert_eq!(in_range.slow_tasks[0].max_duration_ms, 250);
    assert_eq!(in_range.slow_tasks[0].runs, 1);

    let outside_range = store
        .dashboard_summary(Some(Utc::now() + chrono::Duration::hours(1)))
        .await
        .unwrap();
    assert_eq!(outside_range.jobs_total, 1);
    assert_eq!(outside_range.runs_count, 0);
    assert_eq!(outside_range.runs_queued, 1);
    assert!(outside_range.slow_tasks.is_empty());

    let all_time = store.dashboard_summary(None).await.unwrap();
    assert_eq!(all_time.runs_count, 2);
}

#[tokio::test]
async fn legacy_run_logs_migrate_only_after_durable_write() {
    use sqlx::{migrate::Migrator, sqlite::SqliteConnectOptions, SqlitePool};

    let (url, temp) = temp_database();
    let options = url
        .parse::<SqliteConnectOptions>()
        .unwrap()
        .create_if_missing(true);
    let pool = SqlitePool::connect_with(options).await.unwrap();
    let migrator = Migrator {
        migrations: sqlx::migrate!("./migrations")
            .iter()
            .filter(|migration| migration.version < 11)
            .cloned()
            .collect::<Vec<_>>()
            .into(),
        ..Migrator::DEFAULT
    };
    migrator.run(&pool).await.unwrap();
    let (job, run) = (Uuid::new_v4(), Uuid::new_v4());
    let timestamp = Utc::now().to_rfc3339();
    sqlx::query("INSERT INTO jobs (id, name, command, schedule_kind, created_at, updated_at) VALUES (?, 'old', 'echo old', 'manual', ?, ?)")
        .bind(job.to_string()).bind(&timestamp).bind(&timestamp).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO job_runs (id, job_id, status, trigger, output, error, queued_at) VALUES (?, ?, 'failed', 'manual', 'legacy stdout', 'legacy error', ?)")
        .bind(run.to_string()).bind(job.to_string()).bind(&timestamp).execute(&pool).await.unwrap();

    let root = temp.path().join("test.db.run-logs");
    std::fs::create_dir(&root).unwrap();
    let log_dir = root.join(job.to_string());
    std::fs::write(&log_dir, "blocked").unwrap();
    assert!(Store::connect(&url).await.is_err());
    let legacy: (String, String, Option<String>) =
        sqlx::query_as("SELECT output, error, log_hash FROM job_runs")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        legacy,
        ("legacy stdout".into(), "legacy error".into(), None)
    );
    std::fs::remove_file(&log_dir).unwrap();

    for _ in 0..2 {
        // 旧库没有 workspaces 行，0053 回填后 workspace_id 保持 0。
        let store = Store::connect(&url).await.unwrap().with_workspace(0);
        let settings = store.runtime_settings().await.unwrap();
        assert_eq!(settings.auto_disable_after_failures, 10);
        let retention = settings.retention;
        assert_eq!(retention.run_retention_days, 30);
        assert_eq!(retention.script_release_retention_count, 10);
        assert_eq!(retention.agent_release_retention_count, 5);
        let saved = store.get_run(run).await.unwrap();
        assert_eq!(saved.output.as_deref(), Some("legacy stdout"));
        assert_eq!(saved.error.as_deref(), Some("legacy error"));
        assert_eq!(std::fs::read_dir(&log_dir).unwrap().count(), 1);
    }
    let remaining: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM job_runs WHERE output IS NOT NULL OR error IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remaining, 0);
    pool.close().await;
}

#[tokio::test]
async fn job_is_leased_to_either_selected_agent_but_not_others() {
    let (url, _temp) = temp_database();
    let store = Store::connect(&url)
        .await
        .expect("store connects")
        .with_workspace(1);

    let env_labels = BTreeMap::from([("env".to_owned(), "dev".to_owned())]);
    let first = register_with_labels(&store, "first", env_labels.clone()).await;
    let second = register_with_labels(&store, "second", env_labels.clone()).await;
    let other = register(&store, "other").await;
    let mut job = sample_job();
    job.agent_ids = vec![first, second];
    job.max_concurrency = 2;
    job.labels.insert("env".to_owned(), "dev".to_owned());
    store.insert_job(&job).await.expect("job inserted");
    assert_eq!(
        store.get_job(job.id).await.unwrap().agent_ids,
        job.agent_ids
    );
    for _ in 0..2 {
        create_run(&store, job.id).await.unwrap().unwrap();
    }

    let tasks = store
        .lease_runs(other, &job.labels, 1, false, false)
        .await
        .unwrap();
    assert!(tasks.is_empty(), "unselected agents must not claim the job");

    // Runs are pinned to their randomly chosen target; only that agent can
    // claim them, and together the two targets own both runs.
    let first_tasks = store
        .lease_runs(first, &env_labels, 2, false, false)
        .await
        .unwrap();
    let second_tasks = store
        .lease_runs(second, &env_labels, 2, false, false)
        .await
        .unwrap();
    assert_eq!(first_tasks.len() + second_tasks.len(), 2);
    for (claimer, claimed) in [(first, &first_tasks), (second, &second_tasks)] {
        for task in claimed {
            assert_eq!(task.job_id, job.id);
            let run = store.get_run(task.run_id).await.unwrap();
            assert_eq!(
                run.target_agent_id,
                Some(claimer),
                "run must be claimed by its pinned target"
            );
        }
    }

    job.agent_ids.clear();
    store.save_job(&job).await.unwrap();
    assert!(store.get_job(job.id).await.unwrap().agent_ids.is_empty());

    drop(store);
}

#[tokio::test]
async fn ineligible_runs_do_not_block_later_eligible_runs() {
    let (url, _temp) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let agent = register(&store, "agent").await;
    let owner = register(&store, "pinned-owner").await;

    // Runs pinned to another agent stay queued and do not block this agent.
    let mut pinned = sample_job();
    pinned.agent_ids = vec![owner];
    pinned.max_concurrency = 9;
    store.insert_job(&pinned).await.unwrap();
    for _ in 0..9 {
        create_run(&store, pinned.id).await.unwrap().unwrap();
    }

    let mut eligible = sample_job();
    eligible.name = "eligible job".into();
    eligible.agent_ids = vec![agent];
    store.insert_job(&eligible).await.unwrap();
    let run = create_run(&store, eligible.id).await.unwrap().unwrap();
    let tasks = store
        .lease_runs(agent, &BTreeMap::new(), 1, false, false)
        .await
        .unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].run_id, run.id);

    drop(store);
}

async fn finish_with_status(store: &Store, run_id: Uuid, agent_id: Uuid, status: RunStatus) {
    store
        .finish_run(&TaskResultRequest {
            run_id,
            agent_id,
            status,
            exit_code: Some(if status == RunStatus::Succeeded { 0 } else { 1 }),
            output: None,
            stderr: None,
            error: None,
            duration_ms: Some(5),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn failed_runs_retry_until_attempts_are_exhausted() {
    let (url, _temp) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let mut job = sample_job();
    job.retry_policy = Some(JobRetryPolicy {
        max_attempts: 3,
        delay_secs: 0,
        backoff: RetryBackoff::Fixed,
    });
    store.insert_job(&job).await.unwrap();
    let agent = register(&store, "retry-agent").await;
    create_run(&store, job.id).await.unwrap().unwrap();

    for attempt in 1..=3 {
        let tasks = store
            .lease_runs(agent, &BTreeMap::new(), 1, false, false)
            .await
            .unwrap();
        assert_eq!(tasks.len(), 1, "attempt {attempt} should be leaseable");
        let run = store.get_run(tasks[0].run_id).await.unwrap();
        assert_eq!(run.attempt, attempt);
        finish_with_status(&store, run.id, agent, RunStatus::Failed).await;
    }

    assert!(
        store
            .lease_runs(agent, &BTreeMap::new(), 1, false, false)
            .await
            .unwrap()
            .is_empty(),
        "no attempts remain"
    );
    let page = store
        .list_runs(&RunFilter {
            agent_id: None,
            job_id: Some(job.id),
            status: None,
            queued_after: None,
            resident: None,
            limit: 10,
            offset: 0,
        })
        .await
        .unwrap();
    let mut attempts = page.items.iter().map(|run| run.attempt).collect::<Vec<_>>();
    attempts.sort_unstable();
    assert_eq!(attempts, [1, 2, 3]);
}

#[tokio::test]
async fn delayed_retries_stay_queued_until_their_delay_elapses() {
    let (url, _temp) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let mut job = sample_job();
    job.retry_policy = Some(JobRetryPolicy {
        max_attempts: 2,
        delay_secs: 3_600,
        backoff: RetryBackoff::Exponential,
    });
    store.insert_job(&job).await.unwrap();
    let agent = register(&store, "delayed-agent").await;

    let first = create_run(&store, job.id).await.unwrap().unwrap();
    let tasks = store
        .lease_runs(agent, &BTreeMap::new(), 1, false, false)
        .await
        .unwrap();
    assert_eq!(tasks[0].run_id, first.id);
    finish_with_status(&store, first.id, agent, RunStatus::Timeout).await;

    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    let retry_at: Option<String> =
        sqlx::query_scalar("SELECT retry_at FROM job_runs WHERE status = 'queued'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(retry_at.is_some());
    assert!(
        !store.release_due_retries(Utc::now()).await.unwrap(),
        "a future retry must not be released yet"
    );
    assert!(
        store
            .lease_runs(agent, &BTreeMap::new(), 1, false, false)
            .await
            .unwrap()
            .is_empty(),
        "a future retry must not be leased yet"
    );

    sqlx::query("UPDATE job_runs SET retry_at = ? WHERE status = 'queued'")
        .bind("2000-01-01T00:00:00.000Z")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        store.release_due_retries(Utc::now()).await.unwrap(),
        "a due retry is released to the queue"
    );
    assert!(
        !store.release_due_retries(Utc::now()).await.unwrap(),
        "releasing an already available run is a no-op"
    );
    let retry_at: Option<String> =
        sqlx::query_scalar("SELECT retry_at FROM job_runs WHERE status = 'queued'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(retry_at.is_none());

    let tasks = store
        .lease_runs(agent, &BTreeMap::new(), 1, false, false)
        .await
        .unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(store.get_run(tasks[0].run_id).await.unwrap().attempt, 2);
    pool.close().await;
}

#[tokio::test]
async fn expired_leases_retry_when_the_job_allows_it() {
    let (url, _temp) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let mut job = sample_job();
    job.retry_policy = Some(JobRetryPolicy {
        max_attempts: 2,
        delay_secs: 0,
        backoff: RetryBackoff::Fixed,
    });
    store.insert_job(&job).await.unwrap();
    let agent = register(&store, "expiring-retry").await;
    let first = create_run(&store, job.id).await.unwrap().unwrap();
    let tasks = store
        .lease_runs(agent, &BTreeMap::new(), 1, false, false)
        .await
        .unwrap();
    assert_eq!(tasks[0].run_id, first.id);

    assert_eq!(
        store
            .expire_leases(Utc::now() + chrono::Duration::minutes(5), 60)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        store.get_run(first.id).await.unwrap().status,
        RunStatus::Failed
    );

    // The zero-delay retry is parked at the expiry time until the scheduler releases it.
    assert!(store
        .release_due_retries(Utc::now() + chrono::Duration::minutes(6))
        .await
        .unwrap());
    let tasks = store
        .lease_runs(agent, &BTreeMap::new(), 1, false, false)
        .await
        .unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(store.get_run(tasks[0].run_id).await.unwrap().attempt, 2);
}

#[tokio::test]
async fn workflow_step_retries_keep_the_workflow_running_until_success() {
    let (url, _temp) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let mut job = sample_job();
    job.retry_policy = Some(JobRetryPolicy {
        max_attempts: 2,
        delay_secs: 0,
        backoff: RetryBackoff::Fixed,
    });
    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "retrying workflow".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        notification: None,
        steps: vec![workflow_step(&job)],
        created_at: now,
        updated_at: now,
        disable_reason: None,
    };
    store.save_workflow(&workflow).await.unwrap();
    let agent = register(&store, "workflow-retry-agent").await;
    let workflow_run_id = store
        .create_workflow_run(workflow.id, TriggerKind::Manual)
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();

    let first = store
        .lease_runs(agent, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap()
        .remove(0);
    finish_with_status(&store, first.run_id, agent, RunStatus::Failed).await;

    let run = store.get_workflow_run(workflow_run_id).await.unwrap();
    assert_eq!(run.status, WorkflowRunStatus::Running);
    assert_eq!(run.steps[0].status, "queued");
    assert_eq!(run.steps[0].job_run.as_ref().unwrap().attempt, 2);

    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();
    assert_eq!(
        store
            .get_workflow_run(workflow_run_id)
            .await
            .unwrap()
            .status,
        WorkflowRunStatus::Running
    );

    let second = store
        .lease_runs(agent, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(second.run_id, run.steps[0].job_run.as_ref().unwrap().id);
    finish_with_status(&store, second.run_id, agent, RunStatus::Succeeded).await;
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();
    let run = store.get_workflow_run(workflow_run_id).await.unwrap();
    assert_eq!(run.status, WorkflowRunStatus::Succeeded);
    assert_eq!(run.steps[0].status, "succeeded");
}

#[tokio::test]
async fn job_groups_organise_jobs_and_survive_renames() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);

    let group = store.find_or_create_job_group("Ops").await.unwrap();
    assert_eq!(group.name, "Ops");
    // Names are matched case-insensitively, so no duplicate group is created.
    let same = store.find_or_create_job_group("ops").await.unwrap();
    assert_eq!(same.id, group.id);

    let mut job = sample_job();
    job.group_id = Some(group.id);
    store.insert_job(&job).await.unwrap();

    let groups = store.list_job_groups().await.unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].job_count, 1);
    assert_eq!(
        store.job_group_names().await.unwrap().get(&group.id),
        Some(&"Ops".to_owned())
    );

    let mut renamed = group.clone();
    renamed.name = "Operations".to_owned();
    store.save_job_group(&renamed).await.unwrap();
    assert_eq!(
        store
            .job_group_name(Some(group.id))
            .await
            .unwrap()
            .as_deref(),
        Some("Operations")
    );
    assert_eq!(
        store.get_job(job.id).await.unwrap().group_id,
        Some(group.id),
        "renaming a group must not touch its jobs"
    );

    let duplicate = JobGroup {
        id: Uuid::new_v4(),
        name: "operations".to_owned(),
        sort_order: 99,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    assert!(matches!(
        store.insert_job_group(&duplicate).await.unwrap_err(),
        cs_core::CsError::Conflict(_)
    ));

    let error = store.delete_job_group(group.id, false).await.unwrap_err();
    assert!(matches!(error, cs_core::CsError::Conflict(_)));
    store.delete_job_group(group.id, true).await.unwrap();
    assert!(store.get_job(job.id).await.unwrap().group_id.is_none());
    assert!(store.list_job_groups().await.unwrap().is_empty());
}

#[tokio::test]
async fn list_runs_separates_resident_and_scheduled_jobs() {
    let (url, _temp) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let _ = register(&store, "kind-filter").await;

    let scheduled = sample_job();
    store.insert_job(&scheduled).await.unwrap();
    let mut daemon = sample_job();
    daemon.name = "daemon-job".to_owned();
    daemon.resident = true;
    store.insert_job(&daemon).await.unwrap();

    create_run(&store, scheduled.id)
        .await
        .unwrap()
        .expect("scheduled run queued");
    create_run(&store, daemon.id)
        .await
        .unwrap()
        .expect("daemon run queued");

    let only = |resident: Option<bool>| RunFilter {
        job_id: None,
        agent_id: None,
        status: None,
        queued_after: None,
        resident,
        limit: 50,
        offset: 0,
    };

    let daemons = store.list_runs(&only(Some(true))).await.unwrap();
    assert_eq!(daemons.total, 1);
    assert_eq!(daemons.items[0].job_id, daemon.id);

    let scheduled_runs = store.list_runs(&only(Some(false))).await.unwrap();
    assert_eq!(scheduled_runs.total, 1);
    assert_eq!(scheduled_runs.items[0].job_id, scheduled.id);

    assert_eq!(store.list_runs(&only(None)).await.unwrap().total, 2);
}

#[tokio::test]
async fn workflow_runs_can_be_deleted_only_after_they_finish() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap().with_workspace(1);
    let job = sample_job();
    store.insert_job(&job).await.unwrap();
    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "deletable workflow".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        notification: None,
        steps: vec![workflow_step(&job)],
        created_at: now,
        updated_at: now,
        disable_reason: None,
    };
    store.save_workflow(&workflow).await.unwrap();
    let agent_id = register(&store, "delete-workflow-agent").await;
    let run_id = store
        .create_workflow_run(workflow.id, TriggerKind::Manual)
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();
    assert!(store.delete_workflow_run(run_id).await.is_err());

    let assigned = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, false)
        .await
        .unwrap();
    assert_eq!(assigned.len(), 1);
    store
        .finish_run(&TaskResultRequest {
            run_id: assigned[0].run_id,
            agent_id,
            status: RunStatus::Succeeded,
            exit_code: Some(0),
            output: Some("done".into()),
            stderr: None,
            error: None,
            duration_ms: Some(5),
        })
        .await
        .unwrap();
    store
        .advance_workflow_runs(&agent_snapshot(&store).await.unwrap())
        .await
        .unwrap();
    assert_eq!(
        store.get_workflow_run(run_id).await.unwrap().status,
        WorkflowRunStatus::Succeeded
    );

    store.delete_workflow_run(run_id).await.unwrap();
    assert!(store.get_workflow_run(run_id).await.is_err());
    assert_eq!(
        store
            .list_runs(&RunFilter {
                job_id: None,
                agent_id: None,
                status: None,
                queued_after: None,
                resident: Some(false),
                limit: 10,
                offset: 0,
            })
            .await
            .unwrap()
            .total,
        0
    );
}
