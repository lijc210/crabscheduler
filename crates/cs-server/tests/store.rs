use std::collections::BTreeMap;

use chrono::Utc;
use cs_core::api::{AgentRegisterRequest, TaskResultRequest};
use cs_core::model::{Job, RunStatus, ScheduleKind, TriggerKind};
use cs_core::release::{sha256, GitVersion, ReleaseFile, ReleaseManifest};
use cs_server::store::{RunFilter, Store};
use uuid::Uuid;

fn temp_database() -> (String, std::path::PathBuf) {
    let path = std::env::temp_dir().join(format!("crabscheduler-test-{}.db", Uuid::new_v4()));
    (format!("sqlite://{}", path.display()), path)
}

fn sample_job() -> Job {
    let now = Utc::now();
    Job {
        id: Uuid::new_v4(),
        name: "test-job".to_owned(),
        description: String::new(),
        command: "echo hi".to_owned(),
        script_path: None,
        working_dir: None,
        agent_ids: Vec::new(),
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        max_concurrency: 1,
        timeout_secs: 30,
        labels: BTreeMap::new(),
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test]
async fn managed_runs_pin_the_published_commit_and_require_ready_agents() {
    let unscoped = Store::connect("sqlite::memory:").await.unwrap();
    let store = unscoped.clone().with_script_scope("test-scripts".into());
    let mut job = sample_job();
    job.command.clear();
    job.script_path = Some("bin/run.sh".to_owned());
    job.max_concurrency = 3;
    store.insert_job(&job).await.unwrap();
    assert!(store.create_run(job.id, TriggerKind::Manual).await.is_err());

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
    assert!(store.create_run(job.id, TriggerKind::Manual).await.is_err());

    let first = store.publish(&package).await.unwrap().commit;
    let first_run = store
        .create_run(job.id, TriggerKind::Manual)
        .await
        .unwrap()
        .unwrap();
    package.version.id = "b".repeat(40);
    let second = store.publish(&package).await.unwrap().commit;
    let second_run = store
        .create_run(job.id, TriggerKind::Manual)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first_run.script_commit.as_deref(), Some(first.as_str()));
    assert_eq!(second_run.script_commit.as_deref(), Some(second.as_str()));

    let labels = BTreeMap::new();
    let agent = store
        .register_agent(&AgentRegisterRequest {
            name: "release-agent".to_owned(),
            hostname: "host".to_owned(),
            os: "test".to_owned(),
            arch: "test".to_owned(),
            version: "0".to_owned(),
            labels: labels.clone(),
            capacity: 2,
        })
        .await
        .unwrap();
    assert!(store
        .lease_runs(agent, &labels, 2, 60, &[])
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        store.pending_release(agent, &labels, &[]).await.unwrap(),
        Some(first.clone())
    );
    let assigned = store
        .lease_runs(agent, &labels, 2, 60, &[second])
        .await
        .unwrap();
    assert_eq!(assigned.len(), 1);
    assert_eq!(assigned[0].run_id, second_run.id);
    assert_eq!(
        assigned[0].released_script.as_ref().unwrap().path,
        "bin/run.sh"
    );
    let old = store.release(&first).await.unwrap().unwrap();
    store.publish(&old).await.unwrap();
    let republished = store
        .create_run(job.id, TriggerKind::Manual)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(republished.script_commit, Some(first));
    assert_eq!(store.publications().await.unwrap().len(), 3);
}

#[tokio::test]
async fn job_run_lifecycle() {
    let (url, path) = temp_database();
    let store = Store::connect(&url).await.expect("store connects");
    let job = sample_job();
    store.insert_job(&job).await.expect("job inserted");

    let run = store
        .create_run(job.id, TriggerKind::Manual)
        .await
        .expect("run is queued")
        .expect("run is created");
    assert_eq!(run.status, RunStatus::Queued);

    // The concurrency budget is 1, so a second trigger is rejected.
    assert!(store
        .create_run(job.id, TriggerKind::Manual)
        .await
        .expect("query succeeds")
        .is_none());

    let agent_id = store
        .register_agent(&AgentRegisterRequest {
            name: "agent".to_owned(),
            hostname: "host".to_owned(),
            os: "test".to_owned(),
            arch: "test".to_owned(),
            version: "0".to_owned(),
            labels: BTreeMap::new(),
            capacity: 1,
        })
        .await
        .expect("agent registered");

    let tasks = store
        .lease_runs(agent_id, &BTreeMap::new(), 4, 60, &[])
        .await
        .expect("lease succeeds");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].run_id, run.id);

    let leased = store.get_run(run.id).await.expect("run exists");
    assert_eq!(leased.status, RunStatus::Running);

    // While the run is leased, a second poll must not hand it out again.
    assert!(store
        .lease_runs(agent_id, &BTreeMap::new(), 4, 60, &[])
        .await
        .expect("poll succeeds")
        .is_empty());

    store
        .finish_run(&TaskResultRequest {
            run_id: run.id,
            agent_id,
            status: RunStatus::Succeeded,
            exit_code: Some(0),
            output: Some("hi".to_owned()),
            error: None,
            duration_ms: Some(5),
        })
        .await
        .expect("result stored");

    let finished = store.get_run(run.id).await.expect("run exists");
    assert_eq!(finished.status, RunStatus::Succeeded);
    assert_eq!(finished.output.as_deref(), Some("hi"));

    let page = store
        .list_runs(&RunFilter {
            job_id: Some(job.id),
            status: None,
            limit: 10,
            offset: 0,
        })
        .await
        .expect("runs listed");
    assert_eq!(page.total, 1);

    store.delete_job(job.id).await.expect("job deleted");
    assert!(
        store.get_run(run.id).await.is_err(),
        "runs are removed together with the job"
    );

    drop(store);
    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn job_is_leased_to_either_selected_agent_but_not_others() {
    let (url, path) = temp_database();
    let store = Store::connect(&url).await.expect("store connects");

    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let other = Uuid::new_v4();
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
        store
            .create_run(job.id, TriggerKind::Manual)
            .await
            .unwrap()
            .unwrap();
    }

    let tasks = store
        .lease_runs(other, &job.labels, 1, 60, &[])
        .await
        .unwrap();
    assert!(tasks.is_empty(), "unselected agents must not claim the job");
    assert!(
        store
            .lease_runs(first, &BTreeMap::new(), 1, 60, &[])
            .await
            .unwrap()
            .is_empty(),
        "legacy label filters still apply"
    );

    let first_tasks = store
        .lease_runs(first, &job.labels, 1, 60, &[])
        .await
        .unwrap();
    let second_tasks = store
        .lease_runs(second, &job.labels, 1, 60, &[])
        .await
        .unwrap();
    assert_eq!(first_tasks.len(), 1);
    assert_eq!(second_tasks.len(), 1);
    assert_eq!(first_tasks[0].job_id, job.id);
    assert_eq!(second_tasks[0].job_id, job.id);
    assert_ne!(first_tasks[0].run_id, second_tasks[0].run_id);

    job.agent_ids.clear();
    store.save_job(&job).await.unwrap();
    assert!(store.get_job(job.id).await.unwrap().agent_ids.is_empty());

    drop(store);
    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn ineligible_runs_do_not_block_later_eligible_runs() {
    let (url, path) = temp_database();
    let store = Store::connect(&url).await.unwrap();
    let agent = Uuid::new_v4();

    let mut pinned = sample_job();
    pinned.agent_ids = vec![Uuid::new_v4()];
    pinned.max_concurrency = 9;
    store.insert_job(&pinned).await.unwrap();
    for _ in 0..9 {
        store
            .create_run(pinned.id, TriggerKind::Manual)
            .await
            .unwrap()
            .unwrap();
    }

    let eligible = sample_job();
    store.insert_job(&eligible).await.unwrap();
    let run = store
        .create_run(eligible.id, TriggerKind::Manual)
        .await
        .unwrap()
        .unwrap();
    let tasks = store
        .lease_runs(agent, &BTreeMap::new(), 1, 60, &[])
        .await
        .unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].run_id, run.id);

    drop(store);
    let _ = std::fs::remove_file(&path);
}
