use std::path::Path;

use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use cs_server::{http, workspaces, Config, Store};
use serde_json::{json, Value};
use tower::ServiceExt;

mod common;

#[tokio::test]
async fn legacy_workspace_database_is_merged_into_the_primary_one() {
    use uuid::Uuid;

    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let default = base.join("default-scripts");
    let ops = base.join("ops-scripts");
    std::fs::create_dir(&default).unwrap();
    std::fs::create_dir(&ops).unwrap();

    // A database in the pre-1.0 layout: one file per workspace, named after it.
    let legacy_db = base.join("data/crabscheduler.db.workspaces/ops.sqlite");
    std::fs::create_dir_all(legacy_db.parent().unwrap()).unwrap();
    // Run the embedded migrations so the file has the current schema, then
    // insert through a plain pool: the store handle is workspace-scoped.
    drop(Store::connect_workspace(&legacy_db).await.unwrap());
    let legacy_pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", legacy_db.display()))
        .await
        .unwrap();
    let job_id = Uuid::new_v4();
    let now = chrono::Utc::now().to_rfc3339();
    sqlx::query(
        "INSERT INTO jobs (workspace_id, id, name, command, schedule_kind, created_at, updated_at)
         VALUES (0, ?, 'legacy-target', 'echo legacy', 'manual', ?, ?)",
    )
    .bind(job_id.to_string())
    .bind(&now)
    .bind(&now)
    .execute(&legacy_pool)
    .await
    .unwrap();
    legacy_pool.close().await;

    let roots = json!({"default":default,"ops":ops});
    let (catalog, states, _console) = workspaces::load(config(base, &roots)).await.unwrap();
    let ops_id = catalog
        .infos
        .iter()
        .find(|info| info.name == "ops")
        .expect("ops workspace")
        .id;

    // The row is readable through the workspace scope it was merged into.
    let merged = states["ops"].store.get_job(job_id).await.unwrap();
    assert_eq!(merged.name, "legacy-target");
    // The legacy file is archived, not deleted, so an operator can still recover it.
    assert!(
        !legacy_db.is_file(),
        "legacy database should be merged away"
    );
    assert!(
        base.join("data/crabscheduler.db.workspaces/ops.sqlite.merged")
            .is_file(),
        "the merged database should be kept for recovery"
    );

    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}/data/crabscheduler.db",
        base.display()
    ))
    .await
    .unwrap();
    let workspace_id: i64 = sqlx::query_scalar("SELECT workspace_id FROM jobs WHERE id = ?")
        .bind(job_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(workspace_id, ops_id);
    pool.close().await;
}

async fn console_app(
    catalog: cs_core::api::WorkspaceCatalog,
    states: workspaces::Workspaces,
    console: cs_server::state::AppState,
) -> Router {
    let auth = common::auth(&console.store).await;
    common::authenticated(http::workspace_router(catalog, states, auth, console).0).await
}

#[tokio::test]
async fn admin_creates_workspaces_and_checks_the_script_path() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let default = base.join("default-scripts");
    let ops = base.join("ops-scripts");
    std::fs::create_dir(&default).unwrap();
    std::fs::create_dir(&ops).unwrap();

    let (catalog, states, console) = workspaces::load(config(base, &json!({"default": default})))
        .await
        .unwrap();
    let app = console_app(catalog, states, console).await;

    let missing = post(
        &app,
        "/admin/workspaces",
        json!({
            "name": "ops",
            "scriptRoot": base.join("does-not-exist"),
        }),
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert!(
        missing["error"]["message"]
            .as_str()
            .unwrap()
            .contains("脚本目录不存在"),
        "{missing}"
    );

    let created = post(
        &app,
        "/admin/workspaces",
        json!({"name": "ops", "scriptRoot": ops}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(created["name"], "ops");
    assert!(created["id"].is_i64(), "{created}");
    assert_eq!(created["isDefault"], false);

    let catalog = get(&app, "/workspaces").await;
    let ids = catalog["ids"].as_array().unwrap();
    assert!(ids.iter().any(|id| id == "default"));
    assert!(ids.iter().any(|id| id == "ops"));

    let scripts = get(&app, "/workspaces/ops/scripts").await;
    assert_eq!(
        scripts["dir"],
        json!(ops.canonicalize().unwrap().to_string_lossy()),
        "{scripts}"
    );

    let duplicate = post(
        &app,
        "/admin/workspaces",
        json!({"name": "second", "scriptRoot": ops}),
        StatusCode::CONFLICT,
    )
    .await;
    assert!(
        duplicate["error"]["message"]
            .as_str()
            .unwrap()
            .contains("已被其他空间使用"),
        "{duplicate}"
    );
}

const TOKEN: &str = "workspace-integration-test-token";

#[tokio::test]
async fn admin_edits_workspace_name_and_script_root() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let default = base.join("default-scripts");
    let ops = base.join("ops-scripts");
    let moved = base.join("ops-moved");
    for dir in [&default, &ops, &moved] {
        std::fs::create_dir(dir).unwrap();
    }
    let moved = std::fs::canonicalize(&moved).unwrap();

    let (catalog, states, console) = workspaces::load(config(base, &json!({"default": default})))
        .await
        .unwrap();
    let app = console_app(catalog, states, console).await;

    post(
        &app,
        "/admin/workspaces",
        json!({"name": "ops", "scriptRoot": ops}),
        StatusCode::OK,
    )
    .await;

    // Rename and move in one request.
    let updated = call(
        &app,
        "PUT",
        "/admin/workspaces/ops",
        json!({"name": "ops-renamed", "scriptRoot": moved}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(updated["name"], "ops-renamed");
    assert_eq!(updated["scriptRoot"], moved.to_string_lossy().as_ref());
    assert_eq!(updated["isDefault"], false);

    let listed = get(&app, "/admin/workspaces").await;
    let names: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|workspace| workspace["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"ops-renamed"), "{listed}");
    assert!(!names.contains(&"ops"), "{listed}");

    // The catalog drives the console's workspace picker.
    let catalog = get(&app, "/workspaces").await;
    assert!(catalog["ids"]
        .as_array()
        .unwrap()
        .iter()
        .any(|id| id == "ops-renamed"));

    // The rebuilt state answers on the new name and no longer on the old one.
    let jobs = get(&app, "/workspaces/ops-renamed/jobs").await;
    assert!(jobs.is_array(), "{jobs}");
    call(
        &app,
        "GET",
        "/workspaces/ops/jobs",
        Value::Null,
        StatusCode::NOT_FOUND,
    )
    .await;

    // Guards: duplicate name, overlapping directory, unknown workspace, bad name.
    call(
        &app,
        "PUT",
        "/admin/workspaces/ops-renamed",
        json!({"name": "default"}),
        StatusCode::CONFLICT,
    )
    .await;
    call(
        &app,
        "PUT",
        "/admin/workspaces/ops-renamed",
        json!({"scriptRoot": default}),
        StatusCode::CONFLICT,
    )
    .await;
    call(
        &app,
        "PUT",
        "/admin/workspaces/ghost",
        json!({"name": "ghost-2"}),
        StatusCode::NOT_FOUND,
    )
    .await;
    call(
        &app,
        "PUT",
        "/admin/workspaces/ops-renamed",
        json!({"name": "bad/name"}),
        StatusCode::BAD_REQUEST,
    )
    .await;
}

fn config(base: &Path, roots: &Value) -> Config {
    Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        roots.to_string(),
        "--agent-token".into(),
        TOKEN.into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        base.join("data").display().to_string(),
        "--backup-dir".into(),
        base.join("backups").display().to_string(),
    ])
}

async fn call(app: &Router, method: &str, path: &str, body: Value, status: StatusCode) -> Value {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(format!("/api/v1{path}"))
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {TOKEN}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let actual = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(
        actual,
        status,
        "{method} {path}: {}",
        String::from_utf8_lossy(&bytes)
    );
    if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    }
}

async fn get(app: &Router, path: &str) -> Value {
    call(app, "GET", path, Value::Null, StatusCode::OK).await
}

async fn post(app: &Router, path: &str, body: Value, status: StatusCode) -> Value {
    call(app, "POST", path, body, status).await
}

/// Every job and workflow step names an execution runtime now. Fixtures that
/// only need one install this shell and reference it from their payloads.
fn shell_execution() -> Value {
    json!({"runtimeId":"shell","args":[],"env":{}})
}

async fn install_shell_runtime(app: &Router) {
    call(
        app,
        "PUT",
        "/settings/execution-runtimes",
        json!([{"id":"shell","name":"Shell","program":"sh","args":[],"env":{}}]),
        StatusCode::OK,
    )
    .await;
}

fn batch(capacity: usize, workspaces: Value) -> Value {
    // A current agent always reports release state (an empty list when it has
    // not installed anything yet). Omitting it means release sync is disabled,
    // which now suspends task dispatch.
    let workspaces: Vec<_> = workspaces
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            let mut entry = entry.clone();
            if entry.get("readyReleases").is_none() {
                entry["readyReleases"] = json!([]);
            }
            entry
        })
        .collect();
    json!({"registration":{"name":"shared","hostname":"test","os":"unix","arch":"test","version":"test","capacity":1},
        "protocolVersion":2,"supportsExecutionOptions":true,"capacity":capacity,"workspaces":workspaces})
}

#[tokio::test]
async fn agent_long_poll_returns_as_soon_as_a_run_is_queued() {
    use std::time::Duration;
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("scripts");
    std::fs::create_dir(&root).unwrap();
    let config = config(temp.path(), &json!({"default":root}));
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let app = console_app(catalog, states, console).await;
    install_shell_runtime(&app).await;
    let job = post(
        &app,
        "/jobs",
        json!({"name":"long-poll","command":"echo ok","scheduleKind":"manual",
            "execution":shell_execution()}),
        S::CREATED,
    )
    .await;

    let mut payload = batch(1, json!([{"workspaceId":"default"}]));
    payload["longPoll"] = json!(true);
    payload["supportsExecutionOptions"] = json!(true);
    let waiting_app = app.clone();
    let waiting =
        tokio::spawn(
            async move { call(&waiting_app, "POST", "/agent/contact", payload, S::OK).await },
        );
    tokio::time::sleep(Duration::from_millis(50)).await;
    post(
        &app,
        &format!("/jobs/{}/trigger", job["id"].as_str().unwrap()),
        Value::Null,
        S::OK,
    )
    .await;

    let response = tokio::time::timeout(Duration::from_secs(2), waiting)
        .await
        .expect("long poll should wake when a run is queued")
        .unwrap();
    assert_eq!(
        response["workspaces"][0]["tasks"].as_array().unwrap().len(),
        1
    );
}

#[tokio::test]
async fn configured_execution_is_persisted_and_sent_only_to_agents_that_support_it() {
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let (default, ops) = (temp.path().join("default"), temp.path().join("ops"));
    std::fs::create_dir(&default).unwrap();
    std::fs::create_dir(&ops).unwrap();
    let config = config(temp.path(), &json!({"default":default,"ops":ops}));
    let (catalog, states, console) = workspaces::load(config.clone()).await.unwrap();
    let app = console_app(catalog, states, console).await;
    let runtimes = json!([{"id":"python","name":"Python","program":"python3","args":["-u"],"env":{"MODE":"runtime"}}]);
    let saved_runtimes = json!([{"id":"python","name":"Python","program":"python3","args":["-u"],"env":{"MODE":"runtime"},"inUse":false}]);
    let settings = "/settings/execution-runtimes";
    assert_eq!(
        call(&app, "PUT", settings, runtimes.clone(), S::OK).await,
        saved_runtimes
    );
    assert_eq!(
        get(&app, "/workspaces/ops/execution-runtimes").await,
        json!([{"id":"python","name":"Python"}])
    );
    let jobs = "/workspaces/ops/jobs";
    let execution = json!({"runtimeId":"python","args":["main.py"],"env":{"MODE":"job"}});
    let job = post(
        &app,
        jobs,
        json!({"name":"app","command":"main.py","scheduleKind":"manual","execution":execution}),
        S::CREATED,
    )
    .await;
    assert_eq!(job["execution"], execution);
    let job_path = format!("{jobs}/{}", job["id"].as_str().unwrap());
    drop(app);

    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let app = console_app(catalog, states, console).await;
    assert_eq!(
        get(&app, settings).await,
        json!([{"id":"python","name":"Python","program":"python3","args":["-u"],"env":{"MODE":"runtime"},"inUse":true}])
    );
    assert_eq!(get(&app, &job_path).await["execution"], execution);
    // Register the leasing node before the trigger: the run is pinned to it,
    // and later contacts only receive it when they support execution options.
    post(
        &app,
        "/agent/contact",
        batch(1, json!([{"workspaceId":"ops"}])),
        S::OK,
    )
    .await;
    post(&app, &format!("{job_path}/trigger"), Value::Null, S::OK).await;
    let mut legacy_payload = batch(1, json!([{"workspaceId":"ops"}]));
    // A build from before execution options cannot understand these runs.
    legacy_payload["supportsExecutionOptions"] = json!(false);
    let legacy = post(&app, "/agent/contact", legacy_payload.clone(), S::OK).await;
    assert_eq!(legacy["workspaces"][0]["tasks"], json!([]));
    let mut modern_payload = legacy_payload;
    modern_payload["supportsExecutionOptions"] = json!(true);
    let modern = post(&app, "/agent/contact", modern_payload, S::OK).await;
    let task = &modern["workspaces"][0]["tasks"][0];
    assert_eq!(task["runtime"], runtimes[0]);
    assert_eq!(task["execution"], execution);
}

#[tokio::test]
async fn release_retention_sweeps_shared_files_after_checking_all_workspaces() {
    use cs_core::release::{sha256, GitVersion, ReleaseFile, ReleaseManifest};

    let temp = tempfile::tempdir().unwrap();
    let default_root = temp.path().join("default");
    let ops_root = temp.path().join("ops");
    std::fs::create_dir(&default_root).unwrap();
    std::fs::create_dir(&ops_root).unwrap();
    let config = config(temp.path(), &json!({"default":default_root,"ops":ops_root}));
    let (catalog, states, console) = workspaces::load(config.clone()).await.unwrap();
    let mut files = Vec::new();
    for (workspace, index) in [("default", 1), ("default", 2), ("default", 3), ("ops", 2)] {
        let content = [index];
        let hash = sha256(&content);
        let path = config.script_release_dir().join(&hash);
        std::fs::write(&path, content).unwrap();
        files.push(path);
        states[workspace]
            .store
            .publish(&ReleaseManifest {
                version: GitVersion {
                    id: format!("{index:040x}"),
                    summary: "test".into(),
                    author: "test".into(),
                    committed_at: chrono::Utc::now(),
                },
                files: vec![ReleaseFile {
                    path: "test.sh".into(),
                    size: 1,
                    sha256: hash,
                    executable: true,
                }],
            })
            .await
            .unwrap();
    }

    let cleanup = cs_server::scheduler::Scheduler::spawn_retention(states.clone(), console.clone());
    let app = console_app(catalog, states, console).await;
    assert!(files[0].exists());
    let policy = json!({"runRetentionDays":0,"scriptReleaseRetentionCount":1,"agentReleaseRetentionCount":5});
    let saved = call(
        &app,
        "PUT",
        "/settings/retention",
        policy.clone(),
        StatusCode::OK,
    )
    .await;
    assert_eq!(saved["retention"], policy);
    let report = post(
        &app,
        "/agent/contact",
        batch(0, json!([{"workspaceId":"ops"}])),
        StatusCode::OK,
    )
    .await;
    assert_eq!(report["releaseRetentionCount"], 5);
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    assert_eq!(
        get(
            &console_app(catalog, states, console).await,
            "/settings/agent-heartbeat"
        )
        .await["retention"],
        policy
    );
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while files[0].exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(files[1..].iter().all(|path| path.exists()));
    cleanup.abort();
}

#[tokio::test]
async fn backup_policy_exports_yaml_and_restores_selected_workspace() {
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("default");
    std::fs::create_dir(&root).unwrap();
    let config = config(temp.path(), &json!({"default":root}));
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let app = console_app(catalog, states, console).await;

    let policy = get(&app, "/backups/policy").await;
    assert_eq!(policy["intervalHours"], 24);
    assert_eq!(policy["keepCount"], 10);

    let bundle = post(&app, "/backups/bundle", Value::Null, S::OK).await;
    assert!(bundle["fileName"].as_str().unwrap().ends_with(".yaml"));
    let bundle_content = bundle["content"].as_str().unwrap();
    assert!(bundle_content.contains("crabscheduler.io/backup-bundle/v1"));
    for kind in ["tasks", "workflows", "settings", "users"] {
        assert!(bundle_content.contains(&format!("\"{kind}\":")));
    }
    assert!(bundle_content.contains("\"webhookDefaults\":"));

    install_shell_runtime(&app).await;
    let job = post(
        &app,
        "/workspaces/default/jobs",
        json!({"name":"backup-job","command":"echo safe","scheduleKind":"manual",
            "execution":shell_execution()}),
        S::CREATED,
    )
    .await;
    let entry = post(&app, "/backups/bundles", Value::Null, S::OK).await;
    let file = get(
        &app,
        &format!("/backups/bundles/{}", entry["id"].as_str().unwrap()),
    )
    .await;
    // A stored backup is the same all-categories bundle as the export.
    assert!(file["content"]
        .as_str()
        .unwrap()
        .contains("crabscheduler.io/backup-bundle/v1"));

    let document = json!({
        "apiVersion":"crabscheduler.io/backup/v1",
        "kind":"tasks",
        "workspaces":[{"id":"default","items":[{
            "id":job["id"], "name":"restored-name", "description":"", "command":"echo safe",
            "execution":{"runtimeId":"shell","args":[],"env":{}},
            "notification":null, "scriptPath":null, "workingDir":null,
            "agentIds":[], "executionMode":"random_one", "scheduleKind":"manual",
            "scheduleExpr":"", "enabled":false, "resident":false, "maxConcurrency":1,
            "timeoutSecs":300, "labels":{}, "createdAt":job["createdAt"], "updatedAt":job["updatedAt"]
        }]}]
    });
    let restored = post(
        &app,
        "/backups/tasks/restore",
        json!({"document":document,"workspaceIds":["default"],"mode":"overwrite"}),
        S::OK,
    )
    .await;
    assert_eq!(restored["imported"], 1);
    let restored_job = get(
        &app,
        &format!("/workspaces/default/jobs/{}", job["id"].as_str().unwrap()),
    )
    .await;
    assert_eq!(restored_job["name"], "restored-name");
}

#[tokio::test]
async fn workflow_backups_keep_dependencies_and_chain_legacy_documents() {
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("default");
    std::fs::create_dir(&root).unwrap();
    let config = config(temp.path(), &json!({"default":root}));
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let app = console_app(catalog, states, console).await;
    install_shell_runtime(&app).await;

    let workflow = post(
        &app,
        "/workflows",
        json!({
            "name":"dag backup","description":"","scheduleKind":"manual","scheduleExpr":"",
            "steps":[
                {"id":"0b0b0b0b-0000-4000-8000-000000000003","name":"join","command":"echo j","execution":{"runtimeId":"shell"},
                 "executionMode":"random_one","maxConcurrency":1,"timeoutSecs":300,
                 "dependsOn":["0b0b0b0b-0000-4000-8000-000000000001","0b0b0b0b-0000-4000-8000-000000000002"],
                 "agentIds":["0d0d0d0d-0000-4000-8000-00000000000d"]},
                {"id":"0b0b0b0b-0000-4000-8000-000000000001","name":"a","command":"echo a","execution":{"runtimeId":"shell"},
                 "executionMode":"random_one","maxConcurrency":1,"timeoutSecs":300,"dependsOn":[]},
                {"id":"0b0b0b0b-0000-4000-8000-000000000002","name":"b","command":"echo b","execution":{"runtimeId":"shell"},
                 "executionMode":"random_one","maxConcurrency":1,"timeoutSecs":300,"dependsOn":[]}
            ]
        }),
        S::CREATED,
    )
    .await;
    // The server stores steps in dependency order, so the fan-in step comes last.
    let steps = workflow["steps"].as_array().unwrap();
    assert_eq!(steps[2]["name"], "join");
    assert_eq!(steps[2]["dependsOn"].as_array().unwrap().len(), 2);
    assert_eq!(steps[2]["agentIds"].as_array().unwrap().len(), 1);

    let entry = post(&app, "/backups/bundles", Value::Null, S::OK).await;
    let file = get(
        &app,
        &format!("/backups/bundles/{}", entry["id"].as_str().unwrap()),
    )
    .await;
    assert!(file["content"].as_str().unwrap().contains("dependsOn"));

    let mut document_workflow = workflow.clone();
    document_workflow["name"] = json!("restored dag");
    let document = json!({
        "apiVersion":"crabscheduler.io/backup/v1",
        "kind":"workflows",
        "workspaces":[{"id":"default","items":[{"workflow":document_workflow}]}]
    });
    let restored = post(
        &app,
        "/backups/workflows/restore",
        json!({"document":document,"workspaceIds":["default"],"mode":"overwrite"}),
        S::OK,
    )
    .await;
    assert_eq!(restored["imported"], 1);
    let workflow_id = workflow["id"].as_str().unwrap();
    let after = get(&app, &format!("/workflows/{workflow_id}")).await;
    let join = after["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["name"] == "join")
        .unwrap();
    assert_eq!(join["dependsOn"].as_array().unwrap().len(), 2);

    // Documents written before step DAGs carry no `dependsOn` key at all; those
    // steps only ever ran as a chain and must not turn into parallel roots.
    let legacy_steps = workflow["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| {
            let mut step = step.clone();
            step.as_object_mut().unwrap().remove("dependsOn");
            step
        })
        .collect::<Vec<_>>();
    let mut legacy_workflow = workflow.clone();
    legacy_workflow["name"] = json!("legacy chain");
    legacy_workflow["steps"] = json!(legacy_steps);
    let legacy_document = json!({
        "apiVersion":"crabscheduler.io/backup/v1",
        "kind":"workflows",
        "workspaces":[{"id":"default","items":[{"workflow":legacy_workflow}]}]
    });
    let restored = post(
        &app,
        "/backups/workflows/restore",
        json!({"document":legacy_document,"workspaceIds":["default"],"mode":"overwrite"}),
        S::OK,
    )
    .await;
    assert_eq!(restored["imported"], 1);
    let after = get(&app, &format!("/workflows/{workflow_id}")).await;
    let steps = after["steps"].as_array().unwrap();
    assert!(steps[0]["dependsOn"].as_array().unwrap().is_empty());
    for index in 1..steps.len() {
        assert_eq!(
            steps[index]["dependsOn"],
            json!([steps[index - 1]["id"].clone()]),
            "legacy steps must keep their serial order"
        );
    }
}

#[tokio::test]
async fn node_filters_and_run_heartbeats_follow_assignments() {
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let scripts = base.join("scripts");
    std::fs::create_dir(&scripts).unwrap();
    let (catalog, states, console) = workspaces::load(config(base, &json!({"default":scripts})))
        .await
        .unwrap();
    let store = states["default"].store.clone();
    let app = console_app(catalog, states, console).await;
    let registration = post(&app, "/agent/contact", batch(0, json!([{}])), S::OK).await;
    let agent = registration["agentId"].as_str().unwrap();

    install_shell_runtime(&app).await;
    let mut runs = Vec::new();
    for (name, routing) in [
        ("assigned", json!({"agentIds":[agent]})),
        ("automatic", json!({})),
        ("label mismatch", json!({"labels":{"env":"prod"}})),
    ] {
        let mut job = json!({"name":name,"command":"echo ok","scheduleKind":"manual",
            "timeoutSecs":300,"execution":shell_execution()});
        job.as_object_mut()
            .unwrap()
            .extend(routing.as_object().unwrap().clone());
        let job = post(&app, "/jobs", job, S::CREATED).await;
        if name != "label mismatch" {
            let path = format!("/jobs/{}/trigger", job["id"].as_str().unwrap());
            let run = post(&app, &path, Value::Null, S::OK).await;
            runs.push(run["runId"].as_str().unwrap().to_owned());
        }
    }
    let jobs = get(&app, &format!("/jobs?agentId={agent}")).await;
    let names: std::collections::BTreeSet<_> = jobs
        .as_array()
        .unwrap()
        .iter()
        .map(|job| job["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        std::collections::BTreeSet::from(["assigned", "automatic"])
    );

    let mut claim = batch(2, json!([{"agentId":agent,"activeRunIds":[]}]));
    claim["registration"]["capacity"] = json!(2);
    let reply = post(&app, "/agent/contact", claim, S::OK).await;
    assert_eq!(reply["workspaces"][0]["tasks"].as_array().unwrap().len(), 2);
    let records = format!("/runs?agentId={agent}&status=running");
    assert_eq!(get(&app, &records).await["total"], 2);
    assert_eq!(get(&app, "/agents").await[0]["runningCount"], 2);

    // Simulate a process restart that keeps the node identity but loses one run.
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}/data/crabscheduler.db",
        base.display()
    ))
    .await
    .unwrap();
    let old = (chrono::Utc::now() - chrono::Duration::seconds(130))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    sqlx::query(
        "UPDATE job_runs SET started_at = ?, last_reported_at = ? WHERE status = 'running'",
    )
    .bind(&old)
    .bind(&old)
    .execute(&pool)
    .await
    .unwrap();
    let renewal = post(
        &app,
        "/agent/contact",
        batch(0, json!([{"agentId":agent,"activeRunIds":[runs[0]]}])),
        S::OK,
    )
    .await;
    assert!(renewal["workspaces"][0]["error"].is_null());
    assert_eq!(
        store.expire_leases(chrono::Utc::now(), 15).await.unwrap(),
        1
    );
    assert_eq!(get(&app, &records).await["total"], 1);
    let node = &get(&app, "/agents").await[0];
    assert_eq!(node["runningCount"], 1);
    assert_eq!(node["status"], "online");
    assert_eq!(
        get(&app, &format!("/runs/{}", runs[1])).await["status"],
        "failed"
    );

    let deadline = store
        .get_run(runs[0].parse().unwrap())
        .await
        .unwrap()
        .lease_expires_at
        .unwrap();
    assert_eq!(store.expire_leases(deadline, 600).await.unwrap(), 1);
    assert_eq!(get(&app, "/agents").await[0]["runningCount"], 0);
}

#[tokio::test]
async fn job_execution_modes_route_each_run_to_its_selected_node() {
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let scripts = temp.path().join("scripts");
    std::fs::create_dir(&scripts).unwrap();
    let (catalog, states, console) =
        workspaces::load(config(temp.path(), &json!({"default":scripts})))
            .await
            .unwrap();
    let app = console_app(catalog, states, console).await;
    install_shell_runtime(&app).await;
    let contact = |name: &str, zone: &str, capacity| {
        let mut request = batch(capacity, json!([{}]));
        request["registration"]["name"] = json!(name);
        request["registration"]["labels"] = json!({"env":"prod","zone":zone});
        request
    };
    let first = post(&app, "/agent/contact", contact("first", "a", 0), S::OK).await;
    let second = post(&app, "/agent/contact", contact("second", "a", 0), S::OK).await;
    let first = first["agentId"].as_str().unwrap();
    let second = second["agentId"].as_str().unwrap();
    let other = post(&app, "/agent/contact", contact("other", "b", 0), S::OK).await;
    let other = other["agentId"].as_str().unwrap();
    let second_path = format!("/agents/{second}");
    call(
        &app,
        "PATCH",
        &second_path,
        json!({"acceptsTasks":false}),
        S::NO_CONTENT,
    )
    .await;

    let all = post(
        &app,
        "/jobs",
        json!({"name":"all","command":"echo ok","scheduleKind":"manual",
        "execution":shell_execution(),
        "executionMode":"all","labels":{"env":"prod","zone":"a"}}),
        S::CREATED,
    )
    .await;
    let path = format!("/jobs/{}/trigger", all["id"].as_str().unwrap());
    let runs = post(&app, &path, Value::Null, S::OK).await;
    assert_eq!(runs["runIds"].as_array().unwrap().len(), 2);
    assert_eq!(runs["runId"], runs["runIds"][0]);
    post(&app, &path, Value::Null, S::CONFLICT).await;

    for node in [first, second] {
        let queued = get(&app, &format!("/runs?agentId={node}&status=queued")).await;
        assert_eq!(queued["total"], 1);
        assert_eq!(queued["items"][0]["targetAgentId"], node);
        assert!(queued["items"][0]["agentId"].is_null());
    }
    for (name, zone) in [("second", "a"), ("other", "b")] {
        let reply = post(&app, "/agent/contact", contact(name, zone, 1), S::OK).await;
        assert_eq!(reply["workspaces"][0]["tasks"], json!([]));
    }
    let reply = post(&app, "/agent/contact", contact("first", "a", 1), S::OK).await;
    assert_eq!(reply["workspaces"][0]["tasks"].as_array().unwrap().len(), 1);

    let random = post(
        &app,
        "/jobs",
        json!({"name":"random","command":"echo ok","scheduleKind":"manual",
        "execution":shell_execution(),
        "executionMode":"random_one","agentIds":[first,second]}),
        S::CREATED,
    )
    .await;
    let path = format!("/jobs/{}/trigger", random["id"].as_str().unwrap());
    let runs = post(&app, &path, Value::Null, S::OK).await;
    assert_eq!(runs["runIds"], json!([runs["runId"]]));
    let run = get(&app, &format!("/runs/{}", runs["runId"].as_str().unwrap())).await;
    assert_eq!(run["targetAgentId"], first);
    assert_eq!(
        get(&app, &format!("/runs?agentId={other}")).await["total"],
        0
    );

    call(
        &app,
        "PATCH",
        &second_path,
        json!({"acceptsTasks":true}),
        S::NO_CONTENT,
    )
    .await;
    let reply = post(&app, "/agent/contact", contact("second", "a", 1), S::OK).await;
    assert_eq!(reply["workspaces"][0]["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(reply["workspaces"][0]["tasks"][0]["jobId"], all["id"]);
}

#[tokio::test]
async fn agent_capacity_can_raise_and_lower_the_shared_workspace_budget() {
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let (default, ops) = (base.join("default"), base.join("ops"));
    std::fs::create_dir(&default).unwrap();
    std::fs::create_dir(&ops).unwrap();
    let (catalog, states, console) =
        workspaces::load(config(base, &json!({"default":default,"ops":ops})))
            .await
            .unwrap();
    let app = console_app(catalog, states, console).await;
    install_shell_runtime(&app).await;
    let report = |free, occupied| {
        let mut request = batch(free, json!([{}, {"workspaceId":"ops"}]));
        request["registration"]["capacity"] = json!(2);
        request["occupiedSlots"] = json!(occupied);
        request
    };
    let initial = post(&app, "/agent/contact", report(0, 0), S::OK).await;
    assert_eq!(initial["effectiveCapacity"], 2);
    let ops_id = initial["agentId"].as_str().unwrap();
    let capacity_path = format!("/workspaces/ops/agents/{ops_id}/capacity");
    call(&app, "PUT", &capacity_path, json!(257), S::BAD_REQUEST).await;
    call(&app, "PUT", &capacity_path, json!(3), S::NO_CONTENT).await;
    let node = &get(&app, "/agents").await[0];
    assert_eq!(node["capacity"], 2);
    assert_eq!(node["capacityOverride"], 3);

    for workspace in ["default", "ops"] {
        let prefix = format!("/workspaces/{workspace}/jobs");
        let job = post(
            &app,
            &prefix,
            json!({"name":"capacity","command":"echo ok","scheduleKind":"manual","maxConcurrency":2,
                "execution":shell_execution()}),
            S::CREATED,
        )
        .await;
        let trigger = format!("{prefix}/{}/trigger", job["id"].as_str().unwrap());
        for _ in 0..2 {
            post(&app, &trigger, Value::Null, S::OK).await;
        }
    }

    let raised = post(&app, "/agent/contact", report(3, 0), S::OK).await;
    assert_eq!(raised["effectiveCapacity"], 3);
    assert_eq!(
        raised["workspaces"][0]["tasks"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        raised["workspaces"][1]["tasks"].as_array().unwrap().len(),
        1
    );

    call(&app, "PUT", &capacity_path, json!(1), S::NO_CONTENT).await;
    let lowered = post(&app, "/agent/contact", report(2, 3), S::OK).await;
    assert_eq!(lowered["effectiveCapacity"], 1);
    assert_eq!(lowered["workspaces"][1]["tasks"], json!([]));
    assert_eq!(get(&app, "/agents").await[0]["runningCount"], 2);
    assert_eq!(
        get(&app, "/workspaces/ops/agents").await[0]["runningCount"],
        1
    );
    assert_eq!(
        get(&app, "/workspaces/ops/runs?status=queued").await["total"],
        1
    );

    call(&app, "PUT", &capacity_path, Value::Null, S::NO_CONTENT).await;
    assert_eq!(
        post(&app, "/agent/contact", report(0, 3), S::OK).await["effectiveCapacity"],
        2
    );
    assert!(get(&app, "/agents").await[0]["capacityOverride"].is_null());
}

#[tokio::test]
async fn agent_maintenance_and_retirement_are_safe_and_workspace_scoped() {
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let (default, ops) = (base.join("default"), base.join("ops"));
    std::fs::create_dir(&default).unwrap();
    std::fs::create_dir(&ops).unwrap();
    let roots = json!({"default":default,"ops":ops});
    let (catalog, states, console) = workspaces::load(config(base, &roots)).await.unwrap();
    let store = states["default"].store.clone();
    let app = console_app(catalog, states, console).await;
    let initial = post(
        &app,
        "/agent/contact",
        batch(0, json!([{}, {"workspaceId":"ops"}])),
        S::OK,
    )
    .await;
    let id = initial["agentId"].as_str().unwrap();
    let job = post(&app, "/jobs", json!({"name":"pinned","command":"echo ok","scheduleKind":"manual","maxConcurrency":2,"agentIds":[id],"execution":shell_execution()}), S::CREATED).await;
    let trigger = format!("/jobs/{}/trigger", job["id"].as_str().unwrap());
    let first = post(&app, &trigger, Value::Null, S::OK).await;
    let poll = post(
        &app,
        "/agent/contact",
        batch(1, json!([{"agentId":id}])),
        S::OK,
    )
    .await;
    assert_eq!(poll["workspaces"][0]["tasks"][0]["runId"], first["runId"]);
    let queued = post(&app, &trigger, Value::Null, S::OK).await;
    let queued_path = format!("/runs/{}", queued["runId"].as_str().unwrap());

    let node = format!("/workspaces/default/agents/{id}");
    assert_eq!(get(&app, "/agents").await[0]["acceptsTasks"], true);
    call(
        &app,
        "PATCH",
        &node,
        json!({"acceptsTasks":false}),
        S::NO_CONTENT,
    )
    .await;
    assert_eq!(
        get(&app, "/workspaces/ops/agents").await[0]["acceptsTasks"],
        false
    );
    assert_eq!(get(&app, "/agents").await[0]["status"], "online");
    let removal = call(&app, "DELETE", &node, Value::Null, S::CONFLICT).await;
    assert!(removal["error"]["message"]
        .as_str()
        .unwrap()
        .contains("等待节点显示离线"));
    // Exercise the database guard even without the HTTP polling fast path.
    assert!(store
        .lease_runs_with_access(
            id.parse().unwrap(),
            &Default::default(),
            cs_server::store::LeaseOptions {
                accepts_tasks: false,
                capacity: 1,
                reports_runs: false,
                supports_execution_options: false,
            },
        )
        .await
        .unwrap()
        .is_empty());
    store
        .mark_stale_agents(chrono::Utc::now() + chrono::Duration::minutes(3), 90)
        .await
        .unwrap();
    assert_eq!(get(&app, "/agents").await[0]["status"], "offline");
    let removal = call(&app, "DELETE", &node, Value::Null, S::CONFLICT).await;
    assert!(removal["error"]["message"]
        .as_str()
        .unwrap()
        .contains("未完成的执行"));
    assert_eq!(
        post(&app, "/agent/poll", json!({"agentId":id}), S::OK).await["tasks"],
        json!([])
    );
    assert_eq!(get(&app, "/agents").await[0]["status"], "online");
    let result = json!({"runId":first["runId"],"agentId":id,"status":"succeeded","exitCode":0,"output":"ok"});
    let reply = post(
        &app,
        "/agent/contact",
        batch(1, json!([{"agentId":id,"results":[result]}])),
        S::OK,
    )
    .await;
    assert_eq!(reply["workspaces"][0]["results"][0]["finalReceipt"], true);
    assert!(reply["workspaces"][0]["results"][0]["error"].is_null());
    assert_eq!(reply["workspaces"][0]["tasks"], json!([]));
    assert_eq!(get(&app, &queued_path).await["status"], "queued");
    drop(app);
    drop(store);

    let (catalog, states, console) = workspaces::load(config(base, &roots)).await.unwrap();
    let store = states["default"].store.clone();
    let app = console_app(catalog, states, console).await;
    let reply = post(&app, "/agent/contact", batch(1, json!([{}])), S::OK).await;
    assert_eq!(reply["agentId"], id);
    assert_eq!(reply["workspaces"][0]["tasks"], json!([]));
    assert_eq!(get(&app, "/agents").await[0]["acceptsTasks"], false);

    call(
        &app,
        "PATCH",
        &format!("/agents/{id}"),
        json!({"acceptsTasks":true}),
        S::NO_CONTENT,
    )
    .await;
    let reply = post(
        &app,
        "/agent/contact",
        batch(1, json!([{"agentId":id}])),
        S::OK,
    )
    .await;
    assert_eq!(reply["workspaces"][0]["tasks"][0]["runId"], queued["runId"]);

    post(
        &app,
        "/agent/runs/result",
        json!({"runId":queued["runId"],"agentId":id,"status":"succeeded","output":"done"}),
        S::NO_CONTENT,
    )
    .await;
    store
        .mark_stale_agents(chrono::Utc::now() + chrono::Duration::minutes(3), 90)
        .await
        .unwrap();
    assert_eq!(get(&app, "/agents").await[0]["acceptsTasks"], true);
    let removal = call(&app, "DELETE", &node, Value::Null, S::CONFLICT).await;
    assert!(removal["error"]["message"]
        .as_str()
        .unwrap()
        .contains("任务绑定"));
    let job_path = format!("/jobs/{}", job["id"].as_str().unwrap());
    call(&app, "PATCH", &job_path, json!({"agentIds":[]}), S::OK).await;
    call(&app, "DELETE", &node, Value::Null, S::NO_CONTENT).await;
    call(&app, "DELETE", &node, Value::Null, S::NOT_FOUND).await;
    assert_eq!(get(&app, "/agents").await, json!([]));
    assert_eq!(get(&app, "/workspaces/ops/agents").await, json!([]));
    let completed = get(&app, &queued_path).await;
    assert_eq!(completed["status"], "succeeded");
    assert_eq!(completed["output"], "done");
}

#[tokio::test]
async fn heartbeat_settings_are_global_live_and_persistent() {
    use std::time::Duration;

    const SETTINGS: &str = "/settings/agent-heartbeat";
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let (default, ops) = (base.join("default"), base.join("ops"));
    std::fs::create_dir(&default).unwrap();
    std::fs::create_dir(&ops).unwrap();
    let roots = json!({"default":default,"ops":ops});
    let (catalog, states, console) = workspaces::load(config(base, &roots)).await.unwrap();
    let ops_state = states["ops"].clone();
    let app = console_app(catalog, states, console).await;

    let initial = get(&app, SETTINGS).await;
    assert_eq!(
        initial,
        json!({"agentHeartbeat":{"pollIntervalSecs":30,"checkIntervalSecs":5,"offlineAfterSecs":60},"logCapture":{"headLines":100,"tailLines":1000,"maxStreamKiB":256},"retention":{"runRetentionDays":30,"scriptReleaseRetentionCount":10,"agentReleaseRetentionCount":5},"autoDisableAfterFailures":10,"updatedAt":null})
    );
    call(
        &app,
        "GET",
        &format!("/workspaces/ops{SETTINGS}"),
        Value::Null,
        StatusCode::NOT_FOUND,
    )
    .await;
    call(
        &app,
        "PUT",
        SETTINGS,
        json!({"pollIntervalSecs":30,"checkIntervalSecs":1,"offlineAfterSecs":30}),
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(get(&app, SETTINGS).await, initial);
    call(
        &app,
        "PUT",
        "/settings/log-capture",
        json!({"headLines":10001,"tailLines":0}),
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(get(&app, SETTINGS).await, initial);
    for limit in [0, 10241] {
        call(
            &app,
            "PUT",
            "/settings/log-capture",
            json!({"headLines":0,"tailLines":25,"maxStreamKiB":limit}),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    let log_policy = json!({"headLines":0,"tailLines":25,"maxStreamKiB":10240});
    let saved_logs = call(
        &app,
        "PUT",
        "/settings/log-capture",
        log_policy.clone(),
        StatusCode::OK,
    )
    .await;
    assert_eq!(saved_logs["logCapture"], log_policy);
    assert_eq!(saved_logs["agentHeartbeat"], initial["agentHeartbeat"]);
    let legacy_update = call(
        &app,
        "PUT",
        "/settings/log-capture",
        json!({"headLines":0,"tailLines":25}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(legacy_update["logCapture"], log_policy);

    let slow = json!({"pollIntervalSecs":10,"checkIntervalSecs":90,"offlineAfterSecs":120});
    let cross_origin = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1{SETTINGS}"))
                .header("content-type", "application/json")
                .header("host", "scheduler.test")
                .header("origin", "https://elsewhere.test")
                .body(Body::from(slow.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_origin.status(), StatusCode::FORBIDDEN);
    call(&app, "PUT", SETTINGS, slow.clone(), StatusCode::OK).await;
    assert_eq!(
        get(&app, "/workspaces/ops/agents/heartbeat-policy").await,
        slow
    );

    let report = post(
        &app,
        "/agent/contact",
        batch(0, json!([{"workspaceId":"ops"}])),
        StatusCode::OK,
    )
    .await;
    assert_eq!(report["pollIntervalSecs"], 10);
    assert_eq!(report["logCapture"], log_policy);
    // Age the node's contact without using real time or modifying the scheduler clock.
    let primary_db = base.join("data/crabscheduler.db");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", primary_db.display()))
        .await
        .unwrap();
    let aged = (chrono::Utc::now() - chrono::Duration::seconds(60)).to_rfc3339();
    sqlx::query("UPDATE agents SET last_heartbeat_at = ?")
        .bind(aged)
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let checker = cs_server::scheduler::Scheduler::spawn_agent_offline_check(ops_state.clone());
    tokio::task::yield_now().await;
    assert_eq!(
        get(&app, "/workspaces/ops/agents").await[0]["status"],
        "online"
    );

    let policy = json!({"pollIntervalSecs":9,"checkIntervalSecs":1,"offlineAfterSecs":50});
    let saved = call(&app, "PUT", SETTINGS, policy.clone(), StatusCode::OK).await;
    assert_eq!(saved["agentHeartbeat"], policy);
    assert_eq!(saved["logCapture"], log_policy);
    chrono::DateTime::parse_from_rfc3339(saved["updatedAt"].as_str().unwrap()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while get(&app, "/workspaces/ops/agents").await[0]["status"] != "offline" {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    checker.abort();
    drop(ops_state);
    drop(app);

    let (catalog, states, console) = workspaces::load(config(base, &roots)).await.unwrap();
    let app = console_app(catalog, states, console).await;
    assert_eq!(get(&app, SETTINGS).await, saved);
    assert_eq!(
        get(&app, "/workspaces/ops/agents/heartbeat-policy").await,
        policy
    );
}

#[tokio::test]
async fn plain_path_scripts_dir_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let scripts = base.join("scripts");
    std::fs::create_dir(&scripts).unwrap();

    for value in [
        "scripts".to_owned(),
        scripts.display().to_string(),
        format!("  {} ", scripts.display()),
        "[]".to_owned(),
    ] {
        let mut config = config(base, &json!({"default":scripts}));
        config.scripts_dir = Some(std::path::PathBuf::from(value.clone()));
        let error = match workspaces::load(config).await {
            Ok(_) => panic!("`{value}` must be rejected"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("must be a JSON object"),
            "`{value}` must be rejected, got: {error}"
        );
    }

    // The JSON form of the very same directory loads fine.
    let mut config = config(base, &json!({"default":scripts}));
    config.scripts_dir = Some(std::path::PathBuf::from(
        json!({"default": scripts}).to_string(),
    ));
    workspaces::load(config).await.unwrap();
}

#[tokio::test]
async fn workspace_catalog_reports_git_status_and_version_sources() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let repo = base.join("repo");
    let plain = base.join("plain");
    git2::Repository::init(&repo).unwrap();
    std::fs::create_dir(&plain).unwrap();

    let config = config(base, &json!({"default":plain,"repo":repo}));
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let app = console_app(catalog, states, console).await;
    assert_eq!(
        get(&app, "/workspaces").await,
        json!({"defaultId":"default","ids":["default","repo"],"gitRepositories":{"default":false,"repo":true}})
    );
    let scripts = get(&app, "/workspaces/repo/scripts").await;
    assert_eq!(scripts["releaseEnabled"], true);
    assert_eq!(scripts["versionSource"], "git");
    assert_eq!(get(&app, "/scripts").await["versionSource"], "snapshot");
}

#[tokio::test]
async fn workspaces_isolate_data_and_share_the_batch_lease_budget() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let (default, ops) = (base.join("legacy-scripts"), base.join("ops-scripts"));
    for (dir, text) in [(&default, "echo legacy"), (&ops, "echo ops")] {
        std::fs::create_dir(dir).unwrap();
        std::fs::write(dir.join("run.sh"), format!("#!/bin/sh\n{text}\n")).unwrap();
    }
    // Start with a single workspace; the administrator adds `ops` at runtime.
    let roots = json!({"default": default});
    let initial = config(base, &roots);
    let (catalog, states, console) = workspaces::load(initial).await.unwrap();
    let app = console_app(catalog, states, console).await;
    install_shell_runtime(&app).await;
    let node = post(&app, "/agent/register", json!({"name":"legacy","hostname":"test","os":"unix","arch":"test","version":"old","capacity":1}), StatusCode::OK).await;
    let old_job = post(
        &app,
        "/jobs",
        json!({"name":"old","command":"echo legacy","scheduleKind":"manual",
            "execution":shell_execution()}),
        StatusCode::CREATED,
    )
    .await;
    post(
        &app,
        "/admin/workspaces",
        json!({"name":"ops","scriptRoot":ops}),
        StatusCode::OK,
    )
    .await;

    assert_eq!(
        get(&app, "/agent/workspaces").await,
        json!(["default", "ops"])
    );
    assert_eq!(
        get(&app, "/workspaces").await,
        json!({"defaultId":"default","ids":["default","ops"],"gitRepositories":{"default":false,"ops":false}})
    );
    let old_id = old_job["id"].as_str().unwrap();
    assert_eq!(
        get(&app, &format!("/workspaces/default/jobs/{old_id}")).await["id"],
        old_id
    );
    call(
        &app,
        "GET",
        &format!("/workspaces/ops/jobs/{old_id}"),
        Value::Null,
        StatusCode::NOT_FOUND,
    )
    .await;
    for (scope, contents) in [("default", "echo legacy"), ("ops", "echo ops")] {
        assert!(
            get(&app, &format!("/workspaces/{scope}/scripts/run.sh")).await["content"]
                .as_str()
                .unwrap()
                .contains(contents)
        );
    }
    assert_eq!(get(&app, "/agents").await[0]["id"], node["agentId"]);
    assert_eq!(get(&app, "/agents").await[0]["label"], "");
    assert_eq!(
        get(&app, "/workspaces/ops/agents").await[0]["id"],
        node["agentId"]
    );
    assert!(call(
        &app,
        "GET",
        "/workspaces/missing/jobs",
        Value::Null,
        StatusCode::NOT_FOUND
    )
    .await["error"]
        .is_object());

    let ops_job = post(
        &app,
        "/workspaces/ops/jobs",
        json!({"name":"new","command":"echo ops","scheduleKind":"manual",
            "execution":shell_execution()}),
        StatusCode::CREATED,
    )
    .await;
    let ops_id = ops_job["id"].as_str().unwrap();
    // Register the leasing node before the triggers and pin both jobs to it:
    // single-node mode locks a target at trigger time, and the later contacts
    // come from this same node.
    let pre_contact = post(
        &app,
        "/agent/contact",
        batch(1, json!([{}, {"workspaceId":"ops"}])),
        StatusCode::OK,
    )
    .await;
    let shared_id = pre_contact["agentId"].as_str().unwrap().to_owned();
    call(
        &app,
        "PATCH",
        &format!("/jobs/{old_id}"),
        json!({"agentIds":[shared_id]}),
        StatusCode::OK,
    )
    .await;
    call(
        &app,
        "PATCH",
        &format!("/workspaces/ops/jobs/{ops_id}"),
        json!({"agentIds":[shared_id]}),
        StatusCode::OK,
    )
    .await;
    let old_run = post(
        &app,
        &format!("/jobs/{old_id}/trigger"),
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let ops_run = post(
        &app,
        &format!("/workspaces/ops/jobs/{ops_id}/trigger"),
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert_eq!(get(&app, "/runs").await["total"], 1);
    assert_eq!(get(&app, "/workspaces/ops/runs").await["total"], 1);

    let mut request = batch(
        1,
        json!([{"workspaceId":"missing"},{"workspaceId":"ops"},{}]),
    );
    let display_label = " 构建节点, Linux = ARM64 ";
    request["registration"]["label"] = json!(display_label);
    request["registration"]["labels"] = json!({"env":"dev"});
    let first = post(&app, "/agent/contact", request, StatusCode::OK).await;
    assert!(first["workspaces"][0]["error"].is_string());
    let ops_node = &first["agentId"];
    let default_node = &first["agentId"];
    assert_eq!(ops_node, default_node);
    assert_eq!(
        first["workspaces"][1]["tasks"][0]["runId"],
        ops_run["runId"]
    );
    assert_eq!(first["workspaces"][2]["tasks"], json!([]));
    assert_eq!(
        get(&app, "/workspaces/ops/agents").await[0]["id"],
        *ops_node
    );
    assert_eq!(get(&app, "/agents").await.as_array().unwrap().len(), 2);
    let ops_agent = &get(&app, "/workspaces/ops/agents").await[0];
    assert_eq!(ops_agent["label"], display_label);
    assert_eq!(ops_agent["labels"], json!({"env":"dev"}));
    let ops_workspace_id = get(&app, "/admin/workspaces")
        .await
        .as_array()
        .unwrap()
        .iter()
        .find(|workspace| workspace["name"] == "ops")
        .expect("ops workspace")["id"]
        .as_i64()
        .unwrap();
    let ops_database = base.join(format!(
        "data/crabscheduler.db.workspaces/{ops_workspace_id}.sqlite"
    ));
    // Workspace data lives in the primary database now, keyed by workspace_id;
    // the old per-workspace file is merged away at startup.
    let primary_database = base.join("data/crabscheduler.db");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", primary_database.display()))
        .await
        .unwrap();
    assert!(
        !ops_database.is_file(),
        "the per-workspace database should be merged into the primary one"
    );
    let local_release_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM workspace_agent_releases WHERE workspace_id = ? AND agent_id = ?",
    )
    .bind(ops_workspace_id)
    .bind(ops_node.as_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(local_release_rows, 1);
    pool.close().await;

    post(
        &app,
        "/agent/contact",
        batch(1, json!([{}, {"workspaceId":"default"}])),
        StatusCode::BAD_REQUEST,
    )
    .await;
    let result = json!({"agentId":ops_node,"runId":ops_run["runId"],"status":"succeeded","exitCode":0,"output":"finished","stderr":"warning","durationMs":3});
    for i in 0..2 {
        let reply = post(
            &app,
            "/agent/contact",
            batch(
                1,
                json!([
                    {"agentId":default_node,"results":[result.clone()]},
                    {"workspaceId":"ops","agentId":ops_node,"results":[result.clone()]}
                ]),
            ),
            StatusCode::OK,
        )
        .await;
        assert!(reply["workspaces"][0]["results"][0]["error"].is_string());
        assert_eq!(reply["workspaces"][1]["results"][0]["finalReceipt"], true);
        assert!(reply["workspaces"][1]["results"][0]["error"].is_null());
        if i == 0 {
            assert_eq!(
                reply["workspaces"][0]["tasks"][0]["runId"],
                old_run["runId"]
            );
        }
    }
    let run_id = ops_run["runId"].as_str().unwrap();
    let path = format!("/workspaces/ops/runs/{run_id}");
    let detail = get(&app, &path).await;
    assert_eq!(detail["output"], "finished");
    assert_eq!(detail["stderr"], "warning");
    assert!(detail["error"].is_null());
    let page = get(&app, "/workspaces/ops/runs").await;
    assert!(page["items"][0]["output"].is_null());
    assert!(page["items"][0]["stderr"].is_null());
    assert!(
        get(&app, &format!("/workspaces/ops/jobs/{ops_id}/runs")).await["items"][0]["output"]
            .is_null()
    );
    call(
        &app,
        "GET",
        &format!("/runs/{run_id}"),
        Value::Null,
        StatusCode::NOT_FOUND,
    )
    .await;
    // Run logs of every workspace share the primary database's log directory.
    let ops_logs = base.join("data/crabscheduler.db.run-logs").join(ops_id);
    assert_eq!(std::fs::read_dir(ops_logs).unwrap().count(), 1);
}

#[tokio::test]
async fn script_hide_rules_are_global_and_persisted() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let (default, ops) = (base.join("default-scripts"), base.join("ops-scripts"));
    std::fs::create_dir(&default).unwrap();
    std::fs::create_dir(&ops).unwrap();
    for root in [&default, &ops] {
        std::fs::write(root.join("run.sh"), "echo ok\n").unwrap();
        std::fs::create_dir(root.join("__pycache__")).unwrap();
        std::fs::write(root.join("__pycache__/run.cpython-310.pyc"), "bin").unwrap();
    }
    let roots = json!({"default":default,"ops":ops});
    let (catalog, states, console) = workspaces::load(config(base, &roots)).await.unwrap();
    let app = console_app(catalog, states, console).await;

    const FILTERS: &str = "/settings/script-filters";
    // A fresh install starts with the shipped defaults instead of an empty list.
    assert_eq!(
        get(&app, FILTERS).await,
        json!({"hidePatterns":cs_server::script_filters::default_hide_patterns(),"updatedAt":null})
    );
    for path in ["/scripts", "/workspaces/ops/scripts"] {
        let listing = get(&app, path).await;
        // The shipped defaults already hide the Python cache directory.
        assert_eq!(listing["hiddenCount"], 1);
        assert_eq!(listing["items"].as_array().unwrap().len(), 1);
        assert_eq!(listing["items"][0]["name"], "run.sh");
        assert_eq!(listing["directories"], json!([]));
    }

    let saved = call(
        &app,
        "PUT",
        FILTERS,
        json!({"hidePatterns":[" *.pyc ","__pycache__","*.pyc"]}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(saved["hidePatterns"], json!(["*.pyc", "__pycache__"]));
    chrono::DateTime::parse_from_rfc3339(saved["updatedAt"].as_str().unwrap()).unwrap();
    for path in ["/scripts", "/workspaces/ops/scripts"] {
        let listing = get(&app, path).await;
        assert_eq!(listing["hiddenCount"], 1);
        assert_eq!(
            listing["items"].as_array().unwrap().len(),
            1,
            "only run.sh stays visible"
        );
        assert_eq!(listing["items"][0]["name"], "run.sh");
        assert_eq!(listing["directories"], json!([]));
    }

    // Patterns are validated before anything is stored.
    for body in [json!({"hidePatterns":[""]}), json!({"hidePatterns":["/"]})] {
        call(&app, "PUT", FILTERS, body, StatusCode::BAD_REQUEST).await;
    }
    assert_eq!(get(&app, FILTERS).await, saved);
    // Hidden files stay reachable for existing jobs.
    assert_eq!(get(&app, "/scripts/run.sh").await["content"], "echo ok\n");

    let (catalog, states, console) = workspaces::load(config(base, &roots)).await.unwrap();
    let app = console_app(catalog, states, console).await;
    assert_eq!(get(&app, FILTERS).await, saved);
    assert_eq!(get(&app, "/workspaces/ops/scripts").await["hiddenCount"], 1);

    // Saving an empty list turns the rules off for good: the defaults must not
    // come back after a restart.
    let cleared = call(
        &app,
        "PUT",
        FILTERS,
        json!({"hidePatterns":[]}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(cleared["hidePatterns"], json!([]));
    assert_eq!(get(&app, "/scripts").await["hiddenCount"], 0);
    let (catalog, states, console) = workspaces::load(config(base, &roots)).await.unwrap();
    let app = console_app(catalog, states, console).await;
    assert_eq!(get(&app, FILTERS).await["hidePatterns"], json!([]));
}

#[tokio::test]
async fn task_backups_export_and_restore_job_groups() {
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("scripts");
    std::fs::create_dir(&root).unwrap();
    let config = config(temp.path(), &json!({"default":root}));
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let app = console_app(catalog, states, console).await;
    install_shell_runtime(&app).await;

    let group = post(&app, "/job-groups", json!({"name":"Ops"}), S::CREATED).await;
    let group_id = group["id"].as_str().unwrap().to_owned();
    let job = post(
        &app,
        "/jobs",
        json!({
            "name":"grouped",
            "command":"echo ok",
            "scheduleKind":"manual",
            "execution":shell_execution(),
            "groupName":"Ops"
        }),
        S::CREATED,
    )
    .await;
    let job_id = job["id"].as_str().unwrap().to_owned();
    assert_eq!(job["groupName"], "Ops");

    let entry = post(&app, "/backups/bundles", Value::Null, S::OK).await;
    let document = get(
        &app,
        &format!("/backups/bundles/{}", entry["id"].as_str().unwrap()),
    )
    .await;
    let content = document["content"].as_str().unwrap();
    assert!(content.contains("\"groups\":"), "{content}");
    assert!(content.contains("Ops"), "{content}");

    // Removing the group leaves the job ungrouped; restoring the backup has to
    // recreate the group and re-attach the job.
    call(
        &app,
        "DELETE",
        &format!("/job-groups/{group_id}?ungroup=true"),
        Value::Null,
        S::NO_CONTENT,
    )
    .await;
    assert_eq!(
        get(&app, &format!("/jobs/{job_id}")).await["groupName"],
        Value::Null
    );

    // The YAML writer has no YAML reader counterpart in the test crate, so the
    // document is rebuilt from the exported job plus the exported group id.
    let mut exported_job = job.clone();
    exported_job.as_object_mut().unwrap().remove("nextRunAt");
    exported_job.as_object_mut().unwrap().remove("groupName");
    let restored = post(
        &app,
        "/backups/tasks/restore",
        json!({
            "document": {
                "apiVersion":"crabscheduler.io/backup/v1",
                "kind":"tasks",
                "workspaces":[{
                    "id":"default",
                    "groups":[{
                        "id":group_id,
                        "name":"Ops",
                        "sortOrder":1,
                        "createdAt":group["createdAt"],
                        "updatedAt":group["updatedAt"]
                    }],
                    "items":[exported_job]
                }]
            },
            "workspaceIds":["default"],
            "mode":"overwrite"
        }),
        S::OK,
    )
    .await;
    assert_eq!(restored["imported"], 1);

    let job = get(&app, &format!("/jobs/{job_id}")).await;
    assert_eq!(job["groupName"], "Ops");
    let groups = get(&app, "/job-groups").await;
    let names: Vec<_> = groups
        .as_array()
        .unwrap()
        .iter()
        .map(|group| group["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["Ops"]);
    assert_eq!(groups[0]["jobCount"], 1);
}

#[tokio::test]
async fn task_restore_reuses_groups_by_name() {
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("scripts");
    std::fs::create_dir(&root).unwrap();
    let config = config(temp.path(), &json!({"default":root}));
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let app = console_app(catalog, states, console).await;
    install_shell_runtime(&app).await;

    let group = post(&app, "/job-groups", json!({"name":"Ops"}), S::CREATED).await;
    let existing_id = group["id"].as_str().unwrap().to_owned();

    // The backup was taken from another server, so the group carries a foreign
    // id but the same (case-insensitive) name.
    let foreign_id = "6c1e0a74-7f9c-4b25-9d0c-3f4f0f4a1b2c";
    let now = "2026-01-01T00:00:00Z";
    let restored = post(
        &app,
        "/backups/tasks/restore",
        json!({
            "document": {
                "apiVersion":"crabscheduler.io/backup/v1",
                "kind":"tasks",
                "workspaces":[{
                    "id":"default",
                    "groups":[{
                        "id":foreign_id,
                        "name":"ops",
                        "sortOrder":1,
                        "createdAt":now,
                        "updatedAt":now
                    }],
                    "items":[{
                        "id":"11111111-1111-4111-8111-111111111111",
                        "name":"restored",
                        "description":"",
                        "command":"echo ok",
                        "execution":{"runtimeId":"shell","args":[],"env":{}},
                        "groupId":foreign_id,
                        "agentIds":[],
                        "scheduleKind":"manual",
                        "scheduleExpr":"",
                        "enabled":true,
                        "maxConcurrency":1,
                        "timeoutSecs":300,
                        "labels":{},
                        "createdAt":now,
                        "updatedAt":now
                    }]
                }]
            },
            "workspaceIds":["default"],
            "mode":"merge"
        }),
        S::OK,
    )
    .await;
    assert_eq!(restored["imported"], 1);

    let groups = get(&app, "/job-groups").await;
    assert_eq!(groups.as_array().unwrap().len(), 1, "{groups}");
    assert_eq!(groups[0]["id"], existing_id.as_str());
    assert_eq!(groups[0]["jobCount"], 1);

    let job = get(&app, "/jobs/11111111-1111-4111-8111-111111111111").await;
    assert_eq!(job["groupId"], existing_id.as_str());
    assert_eq!(job["groupName"], "Ops");
}

#[tokio::test]
async fn outdated_agent_protocol_is_rejected_and_flagged() {
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let scripts = base.join("scripts");
    std::fs::create_dir(&scripts).unwrap();
    let (catalog, states, console) = workspaces::load(config(base, &json!({"default":scripts})))
        .await
        .unwrap();
    let app = console_app(catalog, states, console).await;

    let registered = post(&app, "/agent/contact", batch(0, json!([{}])), S::OK).await;
    assert!(registered["agentId"].is_string());
    assert_eq!(get(&app, "/agents").await[0]["protocolOutdated"], false);

    // Builds that predate the protocol field send no version at all; rejecting
    // them keeps the failure visible instead of stranding leased runs.
    let mut legacy = batch(1, json!([{}]));
    legacy.as_object_mut().unwrap().remove("protocolVersion");
    let rejected = post(&app, "/agent/contact", legacy, S::CONFLICT).await;
    assert!(
        rejected.to_string().contains("protocol"),
        "expected a protocol error, got {rejected}"
    );

    let nodes = get(&app, "/agents").await;
    assert_eq!(nodes[0]["protocolVersion"], 0);
    assert_eq!(nodes[0]["protocolOutdated"], true);

    // A current agent clears the flag again.
    post(&app, "/agent/contact", batch(0, json!([{}])), S::OK).await;
    let nodes = get(&app, "/agents").await;
    assert_eq!(nodes[0]["protocolVersion"], 2);
    assert_eq!(nodes[0]["protocolOutdated"], false);
}

#[tokio::test]
async fn agent_logs_are_buffered_and_paged() {
    use uuid::Uuid;
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let scripts = base.join("scripts");
    std::fs::create_dir(&scripts).unwrap();
    let (catalog, states, console) = workspaces::load(config(base, &json!({"default":scripts})))
        .await
        .unwrap();
    let app = console_app(catalog, states, console).await;

    // No console is watching yet, so the node is not asked to stream anything.
    let registered = post(&app, "/agent/contact", batch(0, json!([{}])), S::OK).await;
    assert!(registered["logStream"].is_null());
    let id = registered["agentId"].as_str().unwrap().to_owned();

    // Reading the log panel subscribes the console to this node.
    let page = get(&app, &format!("/agents/{id}/logs")).await;
    assert!(page["entries"].as_array().unwrap().is_empty());

    let reply = post(&app, "/agent/contact", batch(0, json!([{}])), S::OK).await;
    let directive = &reply["logStream"];
    assert_eq!(directive["intervalMs"], 1000);
    assert_eq!(directive["afterSeq"], 0);
    assert!(directive["session"].is_null());

    // Lines arrive on the dedicated stream, not on the contact payload.
    let session = "6f1f0b3c-9f1b-4c3f-9a39-1a8e1b7c2d11";
    let push = json!({"agentId": id, "session": session, "entries": [
        {"seq":1,"at":"2026-12-02T03:00:00Z","level":"info","target":"cs_agent","message":"starting"},
        {"seq":2,"at":"2026-12-02T03:00:05Z","level":"warn","target":"cs_agent::releases","message":"sync failed"},
    ]});
    let stored = post(&app, "/agent/logs", push.clone(), S::OK).await;
    assert_eq!(stored["latestSeq"], 2);

    let page = get(&app, &format!("/agents/{id}/logs")).await;
    assert_eq!(page["latestSeq"], 2);
    assert_eq!(page["oldestSeq"], 1);
    assert_eq!(page["entries"][0]["level"], "info");
    assert_eq!(page["entries"][1]["target"], "cs_agent::releases");
    assert!(page["receivedAt"].is_string());

    // The cursor is exclusive, as the console relies on it for incremental polls.
    let page = get(&app, &format!("/agents/{id}/logs?after=1")).await;
    assert_eq!(page["entries"].as_array().unwrap().len(), 1);
    assert_eq!(page["entries"][0]["message"], "sync failed");

    // A retried push replays the same batch; stored lines must not double up.
    post(&app, "/agent/logs", push, S::OK).await;
    let page = get(&app, &format!("/agents/{id}/logs")).await;
    assert_eq!(page["entries"].as_array().unwrap().len(), 2);

    // The agent restarting starts a new session at sequence 1.
    let restarted = json!({"agentId": id, "session": "0b6f2a51-2c7d-4a1e-8f2b-6d0c9a4e7f33",
        "entries": [{"seq":1,"at":"2026-12-02T04:00:00Z","level":"error","target":"cs_agent","message":"restarted"}]});
    post(&app, "/agent/logs", restarted, S::OK).await;
    let page = get(&app, &format!("/agents/{id}/logs")).await;
    assert_eq!(page["entries"].as_array().unwrap().len(), 1);
    assert_eq!(page["entries"][0]["message"], "restarted");
    assert_eq!(page["latestSeq"], 1);

    // The directive now resumes from the new session and its cursor.
    let reply = post(&app, "/agent/contact", batch(0, json!([{}])), S::OK).await;
    assert_eq!(
        reply["logStream"]["session"],
        "0b6f2a51-2c7d-4a1e-8f2b-6d0c9a4e7f33"
    );
    assert_eq!(reply["logStream"]["afterSeq"], 1);

    // Limit is honoured and clamped.
    let page = get(&app, &format!("/agents/{id}/logs?limit=0")).await;
    assert_eq!(page["entries"].as_array().unwrap().len(), 1);

    // Unknown nodes are a plain 404 rather than an empty buffer.
    call(
        &app,
        "GET",
        &format!("/agents/{}/logs", Uuid::new_v4()),
        Value::Null,
        S::NOT_FOUND,
    )
    .await;
}

#[tokio::test]
async fn live_run_logs_follow_the_run_lifecycle() {
    use uuid::Uuid;
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let scripts = base.join("scripts");
    std::fs::create_dir(&scripts).unwrap();
    let (catalog, states, console) = workspaces::load(config(base, &json!({"default":scripts})))
        .await
        .unwrap();
    let app = console_app(catalog, states, console).await;
    install_shell_runtime(&app).await;

    let job = post(
        &app,
        "/jobs",
        json!({"name":"live","command":"echo hi","scheduleKind":"manual",
            "execution":shell_execution()}),
        S::CREATED,
    )
    .await;
    // Register the node first so the manual trigger can pin the run to it.
    post(&app, "/agent/contact", batch(1, json!([{}])), S::OK).await;
    let run_id = post(
        &app,
        &format!("/jobs/{}/trigger", job["id"].as_str().unwrap()),
        Value::Null,
        S::OK,
    )
    .await["runId"]
        .as_str()
        .unwrap()
        .to_owned();

    // A queued run has no output yet and opens nothing.
    assert_eq!(
        get(&app, &format!("/runs/{run_id}/logs")).await["running"],
        false
    );

    // Leasing it starts execution; the panel then subscribes.
    let reply = post(&app, "/agent/contact", batch(1, json!([{}])), S::OK).await;
    let agent_id = reply["agentId"].as_str().unwrap().to_owned();
    assert_eq!(reply["workspaces"][0]["tasks"][0]["runId"], run_id);

    let live = get(&app, &format!("/runs/{run_id}/logs")).await;
    assert_eq!(live["running"], true);
    assert_eq!(live["entries"], json!([]));

    // Reading is what asks the node to stream.
    let contact = post(&app, "/agent/contact", batch(0, json!([{}])), S::OK).await;
    assert_eq!(contact["runLogStreams"][0]["runId"], run_id);

    let session = Uuid::new_v4().to_string();
    let push = json!({"agentId":agent_id,"runId":run_id,"session":session,
    "entries":[
        {"seq":1,"at":"2026-12-02T03:00:00Z","stream":"stdout","text":"hello"},
        {"seq":2,"at":"2026-12-02T03:00:01Z","stream":"stderr","text":"oops"}
    ]});
    let stored = post(&app, "/agent/run-logs", push, S::OK).await;
    assert_eq!(stored["latestSeq"], 2);
    assert_eq!(stored["stop"], false);

    let page = get(&app, &format!("/runs/{run_id}/logs?after=1")).await;
    assert_eq!(page["entries"].as_array().unwrap().len(), 1);
    assert_eq!(page["entries"][0]["text"], "oops");
    assert_eq!(page["entries"][0]["stream"], "stderr");

    // Closing the process drops the buffer at once and tells the node to stop.
    let close =
        json!({"agentId":agent_id,"runId":run_id,"session":session,"entries":[],"closed":true});
    let ack = post(&app, "/agent/run-logs", close, S::OK).await;
    assert_eq!(ack["stop"], true);

    let page = get(&app, &format!("/runs/{run_id}/logs")).await;
    assert_eq!(page["running"], false);
    assert_eq!(page["entries"], json!([]));
    // Polling again must not reopen the stream for a finished run.
    let after_close = post(&app, "/agent/contact", batch(0, json!([{}])), S::OK).await;
    assert!(after_close["runLogStreams"].is_null(), "{after_close}");

    // Unknown runs are a plain 404.
    call(
        &app,
        "GET",
        &format!("/runs/{}/logs", Uuid::new_v4()),
        Value::Null,
        S::NOT_FOUND,
    )
    .await;
}

fn config_without_workspaces(base: &Path) -> Config {
    Config::from_argv([
        "cs-server".into(),
        "--agent-token".into(),
        TOKEN.into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        base.join("data").display().to_string(),
        "--backup-dir".into(),
        base.join("backups").display().to_string(),
    ])
}

#[tokio::test]
async fn empty_installation_starts_without_creating_a_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();

    let (catalog, states, console) = workspaces::load(config_without_workspaces(base))
        .await
        .unwrap();
    assert!(catalog.ids.is_empty(), "启动不应自动创建空间");
    assert!(catalog.default_id.is_none(), "没有空间时 defaultId 为 null");
    assert!(states.is_empty());
    assert!(console.scripts.is_none(), "没有空间时不存在脚本根");
    assert!(!base.join("scripts").exists(), "不应自动创建脚本目录");

    let app = console_app(catalog, states, console).await;
    let catalog = get(&app, "/workspaces").await;
    assert!(catalog["defaultId"].is_null(), "{catalog}");
    assert_eq!(catalog["ids"], json!([]));
    // 未带空间前缀的业务路由仍然是 JSON 404，不会被 SPA fallback 吞掉。
    let error = call(&app, "GET", "/jobs", Value::Null, StatusCode::NOT_FOUND).await;
    assert_eq!(error["error"]["code"], "not_found", "{error}");
}

#[tokio::test]
async fn the_first_workspace_created_in_the_console_becomes_the_default() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let scripts = base.join("scripts");
    std::fs::create_dir(&scripts).unwrap();

    let (catalog, states, console) = workspaces::load(config_without_workspaces(base))
        .await
        .unwrap();
    let app = console_app(catalog, states, console).await;
    let created = post(
        &app,
        "/admin/workspaces",
        json!({ "name": "default", "scriptRoot": scripts.display().to_string() }),
        StatusCode::OK,
    )
    .await;
    assert_eq!(created["name"], "default");
    assert_eq!(created["isDefault"], true, "{created}");

    // 重启（依旧不传 --scripts-dir）：空间从数据库恢复，默认空间与主库绑定也恢复。
    let (catalog, states, console) = workspaces::load(config_without_workspaces(base))
        .await
        .unwrap();
    assert_eq!(catalog.default_id.as_deref(), Some("default"));
    assert!(states.contains_key("default"));
    let app = console_app(catalog, states, console).await;
    let jobs = get(&app, "/jobs").await;
    assert!(
        jobs.is_array() || jobs["items"].is_array(),
        "首个空间创建后 legacy 路由应可用: {jobs}"
    );
}

/// A backup has to carry everything a task needs to run: environment variables
/// and the callback it subscribes to. Restore also has to honour the
/// scheduled/resident split the console offers.
#[tokio::test]
async fn backups_keep_environment_variables_and_restore_one_task_kind_at_a_time() {
    use StatusCode as S;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("default");
    std::fs::create_dir(&root).unwrap();
    let config = config(temp.path(), &json!({"default":root}));
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let app = console_app(catalog, states, console).await;
    install_shell_runtime(&app).await;

    // A callback both tasks can subscribe to.
    let hooks = call(
        &app,
        "PUT",
        "/settings/webhooks",
        json!([{"name":"hook","url":"https://example.com/hook","headers":{},"enabled":true}]),
        S::OK,
    )
    .await;
    let hook_id = hooks[0]["id"].as_str().unwrap().to_owned();

    let scheduled = post(
        &app,
        "/workspaces/default/jobs",
        json!({
            "name":"scheduled-env", "command":"echo s", "scheduleKind":"manual",
            "execution":{"runtimeId":"shell","env":{"APP_ENV":"prod","API_SECRET":"secret-value"}},
            "notification":{"webhookId":hook_id,"events":["succeeded"]}
        }),
        S::CREATED,
    )
    .await;
    let resident = post(
        &app,
        "/workspaces/default/jobs",
        json!({
            "name":"resident-env", "command":"echo r", "scheduleKind":"manual",
            "resident":true, "maxConcurrency":1, "timeoutSecs":30,
            "execution":{"runtimeId":"shell","env":{"APP_ENV":"prod"}}
        }),
        S::CREATED,
    )
    .await;
    assert_eq!(resident["resident"], true, "{resident}");

    // The exported bundle carries the variables and the callback reference.
    let entry = post(&app, "/backups/bundles", Value::Null, S::OK).await;
    let backup_file = get(
        &app,
        &format!("/backups/bundles/{}", entry["id"].as_str().unwrap()),
    )
    .await;
    let backup_yaml = backup_file["content"].as_str().unwrap();
    for expected in ["APP_ENV", "API_SECRET", "secret-value", hook_id.as_str()] {
        assert!(
            backup_yaml.contains(expected),
            "task backup should contain {expected}: {backup_yaml}"
        );
    }
    assert!(backup_yaml.contains("https://example.com/hook"));

    // Settings are restorable server-side now, callbacks keep their identifier.
    let settings_document = json!({
        "apiVersion":"crabscheduler.io/backup/v1", "kind":"settings",
        "data":{
            "runtimeSettings":{
                "agentHeartbeat":{"pollIntervalSecs":7,"checkIntervalSecs":15,"offlineAfterSecs":45},
                "logCapture":{"headLines":50,"tailLines":200,"maxStreamKiB":256},
                "retention":{"runRetentionDays":14,"scriptReleaseRetentionCount":3,"agentReleaseRetentionCount":2},
                "autoDisableAfterFailures":6,
                "updatedAt":null
            },
            "scriptFilters":{"hidePatterns":["*.log"],"updatedAt":null},
            "executionRuntimes":[
                {"id":"python","name":"Python","program":"python3","args":["-u"],"env":{"MODE":"runtime"}},
                {"id":"shell","name":"Shell","program":"sh","args":["-c"],"env":{}}
            ],
            "webhooks":[{
                "id":hook_id, "name":"hook-restored", "url":"https://example.com/hook",
                "headers":{"X-Token":"t"}, "enabled":true
            }],
            "webhookDefaults":{"webhookId":hook_id,"events":["failed"]}
        }
    });
    let restored = post(
        &app,
        "/backups/settings/restore",
        json!({"document":settings_document,"mode":"overwrite"}),
        S::OK,
    )
    .await;
    assert!(restored["imported"].as_u64().unwrap() >= 3, "{restored}");
    let hooks = get(&app, "/settings/webhooks").await;
    assert_eq!(
        hooks[0]["id"], hook_id,
        "callback identifiers survive: {hooks}"
    );
    assert_eq!(hooks[0]["name"], "hook-restored");
    assert_eq!(
        get(&app, "/settings/execution-runtimes").await[0]["id"],
        "python"
    );
    let runtime_settings = get(&app, "/settings/agent-heartbeat").await;
    assert_eq!(runtime_settings["agentHeartbeat"]["pollIntervalSecs"], 7);
    assert_eq!(runtime_settings["logCapture"]["tailLines"], 200);
    assert_eq!(runtime_settings["retention"]["runRetentionDays"], 14);
    assert_eq!(runtime_settings["autoDisableAfterFailures"], 6);

    // Remove both tasks, then restore one kind at a time.
    for job in [&scheduled, &resident] {
        call(
            &app,
            "DELETE",
            &format!("/workspaces/default/jobs/{}", job["id"].as_str().unwrap()),
            Value::Null,
            S::NO_CONTENT,
        )
        .await;
    }

    let scheduled_item = json!({
        "id":scheduled["id"], "name":"scheduled-env", "description":"",
        "command":"echo s", "group_id":null, "notification":{"webhookId":hook_id,"events":["succeeded"]},
        "execution":{"runtimeId":"shell","args":[],"env":{"APP_ENV":"prod","API_SECRET":"secret-value"}},
        "scriptPath":null, "workingDir":null, "agentIds":[], "executionMode":"random_one",
        "scheduleKind":"manual", "scheduleExpr":"", "enabled":false, "resident":false,
        "maxConcurrency":1, "timeoutSecs":300, "labels":{},
        "createdAt":scheduled["createdAt"], "updatedAt":scheduled["updatedAt"]
    });
    let resident_item = json!({
        "id":resident["id"], "name":"resident-env", "description":"",
        "command":"echo r", "group_id":null, "notification":null,
        "execution":{"runtimeId":"shell","args":[],"env":{"APP_ENV":"prod"}},
        "scriptPath":null, "workingDir":null, "agentIds":[], "executionMode":"random_one",
        "scheduleKind":"manual", "scheduleExpr":"", "enabled":false, "resident":true,
        "maxConcurrency":1, "timeoutSecs":30, "labels":{},
        "createdAt":resident["createdAt"], "updatedAt":resident["updatedAt"]
    });
    let tasks_document = json!({
        "apiVersion":"crabscheduler.io/backup/v1", "kind":"tasks",
        "workspaces":[{"id":"default","items":[scheduled_item, resident_item]}]
    });

    let first = post(
        &app,
        "/backups/tasks/restore",
        json!({
            "document":tasks_document, "workspaceIds":["default"],
            "mode":"overwrite", "taskKinds":["scheduled"]
        }),
        S::OK,
    )
    .await;
    assert_eq!(first["imported"], 1, "{first}");
    assert_eq!(first["skipped"], 1, "{first}");
    let jobs = get(&app, "/workspaces/default/jobs").await;
    let names: Vec<&str> = jobs
        .as_array()
        .unwrap()
        .iter()
        .map(|job| job["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["scheduled-env"], "{jobs}");
    // The variables came back with the task, not just with the file.
    assert_eq!(jobs[0]["execution"]["env"]["API_SECRET"], "secret-value");
    assert_eq!(jobs[0]["notification"]["webhooks"][0]["webhookId"], hook_id);

    let second = post(
        &app,
        "/backups/tasks/restore",
        json!({
            "document":tasks_document, "workspaceIds":["default"],
            "mode":"overwrite", "taskKinds":["resident"]
        }),
        S::OK,
    )
    .await;
    assert_eq!(second["imported"], 1, "{second}");
    let jobs = get(&app, "/workspaces/default/jobs").await;
    let mut names: Vec<&str> = jobs
        .as_array()
        .unwrap()
        .iter()
        .map(|job| job["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["resident-env", "scheduled-env"], "{jobs}");
}
