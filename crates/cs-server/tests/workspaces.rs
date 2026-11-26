use std::path::Path;

use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use clap::Parser;
use cs_server::{http, workspaces, Config};
use serde_json::{json, Value};
use tower::ServiceExt;

mod common;

async fn console_app(
    catalog: cs_core::api::WorkspaceCatalog,
    states: workspaces::Workspaces,
) -> Router {
    let auth = common::auth(&states[&catalog.default_id].store).await;
    common::authenticated(http::workspace_router(catalog, states, auth)).await
}

const TOKEN: &str = "workspace-integration-test-token";

fn config(base: &Path, roots: &Value) -> Config {
    Config::parse_from([
        "cs-server".into(),
        "--database-url".into(),
        format!("sqlite://{}/main.sqlite", base.display()),
        "--scripts-dir".into(),
        roots.to_string(),
        "--agent-token".into(),
        TOKEN.into(),
        "--script-release-enabled".into(),
        "--script-release-dir".into(),
        base.join("blobs").display().to_string(),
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

fn batch(capacity: usize, workspaces: Value) -> Value {
    json!({"registration":{"name":"shared","hostname":"test","os":"unix","arch":"test","version":"test","capacity":1},
        "capacity":capacity,"workspaces":workspaces})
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
    let (catalog, states) = workspaces::load(config(base, &roots)).await.unwrap();
    let store = states["default"].store.clone();
    let app = console_app(catalog, states).await;
    let initial = post(
        &app,
        "/agent/contact",
        batch(0, json!([{}, {"workspaceId":"ops"}])),
        S::OK,
    )
    .await;
    let id = initial["workspaces"][0]["agentId"].as_str().unwrap();
    let job = post(&app, "/jobs", json!({"name":"pinned","command":"echo ok","scheduleKind":"manual","maxConcurrency":2,"agentIds":[id]}), S::CREATED).await;
    let trigger = format!("/jobs/{}/trigger", job["id"].as_str().unwrap());
    let first = post(&app, &trigger, Value::Null, S::OK).await;
    let poll = post(&app, "/agent/poll", json!({"agentId":id}), S::OK).await;
    assert_eq!(poll["tasks"][0]["runId"], first["runId"]);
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
        true
    );
    assert_eq!(get(&app, "/agents").await[0]["status"], "online");
    let removal = call(&app, "DELETE", &node, Value::Null, S::CONFLICT).await;
    assert!(removal["error"]["message"]
        .as_str()
        .unwrap()
        .contains("等待节点显示离线"));
    // Exercise the database guard even without the HTTP polling fast path.
    assert!(store
        .lease_runs(id.parse().unwrap(), &Default::default(), 1, 60, &[])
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

    let (catalog, states) = workspaces::load(config(base, &roots)).await.unwrap();
    let store = states["default"].store.clone();
    let app = console_app(catalog, states).await;
    let reply = post(&app, "/agent/contact", batch(1, json!([{}])), S::OK).await;
    assert_eq!(reply["workspaces"][0]["agentId"], id);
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
    assert_eq!(
        get(&app, "/workspaces/ops/agents").await[0]["id"],
        initial["workspaces"][1]["agentId"]
    );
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
    let (catalog, states) = workspaces::load(config(base, &roots)).await.unwrap();
    let ops_state = states["ops"].clone();
    let app = console_app(catalog, states).await;

    let initial = get(&app, SETTINGS).await;
    assert_eq!(
        initial,
        json!({"agentHeartbeat":{"pollIntervalSecs":30,"checkIntervalSecs":1,"offlineAfterSecs":90},"logCapture":{"headLines":100,"tailLines":1000,"maxStreamKiB":256},"updatedAt":null})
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
    let ops_db = base.join("main.sqlite.workspaces/ops.sqlite");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", ops_db.display()))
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

    let (catalog, states) = workspaces::load(config(base, &roots)).await.unwrap();
    let app = console_app(catalog, states).await;
    assert_eq!(get(&app, SETTINGS).await, saved);
    assert_eq!(
        get(&app, "/workspaces/ops/agents/heartbeat-policy").await,
        policy
    );
}

#[tokio::test]
async fn workspace_catalog_reports_git_status_without_releases() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let repo = base.join("repo");
    let plain = base.join("plain");
    git2::Repository::init(&repo).unwrap();
    std::fs::create_dir(&plain).unwrap();

    let mut config = config(base, &json!({"default":plain,"repo":repo}));
    config.script_release_enabled = false;
    let (catalog, states) = workspaces::load(config).await.unwrap();
    let app = console_app(catalog, states).await;
    assert_eq!(
        get(&app, "/workspaces").await,
        json!({"defaultId":"default","ids":["default","repo"],"gitRepositories":{"default":false,"repo":true}})
    );
    let scripts = get(&app, "/workspaces/repo/scripts").await;
    assert_eq!(scripts["releaseEnabled"], false);
    assert!(scripts["versionSource"].is_null());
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
    // Start with a legacy deployment (unscoped API and one database), then expand it.
    let roots = json!({"ops":ops,"default":default});
    let mut initial = config(base, &roots);
    initial.scripts_dir = default.clone();
    let (catalog, states) = workspaces::load(initial).await.unwrap();
    let app = console_app(catalog, states).await;
    let node = post(&app, "/agent/register", json!({"name":"legacy","hostname":"test","os":"unix","arch":"test","version":"old","capacity":1}), StatusCode::OK).await;
    let old_job = post(
        &app,
        "/jobs",
        json!({"name":"old","command":"echo legacy","scheduleKind":"manual"}),
        StatusCode::CREATED,
    )
    .await;
    drop(app);

    let (catalog, states) = workspaces::load(config(base, &roots)).await.unwrap();
    let app = console_app(catalog, states).await;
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
    assert_eq!(get(&app, "/workspaces/ops/agents").await, json!([]));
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
        json!({"name":"new","command":"echo ops","scheduleKind":"manual"}),
        StatusCode::CREATED,
    )
    .await;
    let ops_id = ops_job["id"].as_str().unwrap();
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
    let ops_node = &first["workspaces"][1]["agentId"];
    let default_node = &first["workspaces"][2]["agentId"];
    assert_ne!(ops_node, default_node);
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
    assert!(base.join("main.sqlite.workspaces/ops.sqlite").is_file());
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
    let ops_logs = base
        .join("main.sqlite.workspaces/ops.sqlite.run-logs")
        .join(ops_id);
    assert_eq!(std::fs::read_dir(ops_logs).unwrap().count(), 1);
    assert_eq!(
        std::fs::read_dir(base.join("main.sqlite.run-logs"))
            .unwrap()
            .count(),
        0
    );
    let swapped = json!({"ops":default,"default":ops});
    assert!(workspaces::load(config(base, &swapped)).await.is_err());
}
