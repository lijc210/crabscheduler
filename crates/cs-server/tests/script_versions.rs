use std::fs;
use std::path::Path;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use cs_core::api::AgentRegisterRequest;
use cs_core::model::{Agent, TriggerKind};
use cs_server::{http, AppState, Config, Store};
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

mod common;

async fn console_app(state: AppState) -> Router {
    let auth = common::auth(&state.store).await;
    common::authenticated(http::router(state, auth)).await
}

const TOKEN: &str = "isolated-script-version-test";

async fn application(store: &Store, root: &Path, data: &Path) -> AppState {
    // The workspace loader is bypassed here, so the script directory is a plain
    // path rather than the JSON object used at startup.
    let mut config = Config::from_argv([
        "cs-server".to_string(),
        "--agent-token".to_string(),
        TOKEN.to_string(),
        "--cookie-secure".to_string(),
        "true".to_string(),
        "--web-dir".to_string(),
        data.join("no-web").display().to_string(),
        "--scripts-dir".to_string(),
        root.canonicalize().unwrap().display().to_string(),
        "--data-dir".to_string(),
        data.display().to_string(),
        "--backup-dir".to_string(),
        data.parent().unwrap().join("backups").display().to_string(),
    ]);
    config.scripts_dir = Some(root.canonicalize().unwrap());
    // Every job names an execution runtime; these tests only care about how the
    // release is pinned and synced, so one shell runtime is enough.
    store
        .save_execution_runtimes(&[cs_core::api::ExecutionRuntime {
            id: "shell".into(),
            name: "Shell".into(),
            program: "sh".into(),
            args: vec!["-c".into()],
            env: Default::default(),
        }])
        .await
        .unwrap();
    let runtime_config = cs_server::runtime_settings::RuntimeConfig::load(store.clone())
        .await
        .unwrap();
    // Workspace data lives in the shared database now, so the handle must be
    // scoped even when the loader is bypassed.
    AppState::new(store.clone().with_workspace(1), config, runtime_config).unwrap()
}

async fn call(app: &Router, method: &str, path: &str, body: Value, status: StatusCode) -> Value {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(format!("/api/v1{path}"))
                .header("authorization", format!("Bearer {TOKEN}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let actual = response.status();
    if actual.is_success() && matches!(path, "/agent/poll" | "/agent/heartbeat") {
        assert_eq!(
            response.headers()[cs_core::api::AGENT_POLL_INTERVAL_HEADER],
            "30"
        );
    }
    let raw = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(
        actual,
        status,
        "{method} {path}: {}",
        String::from_utf8_lossy(&raw)
    );
    if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap()
    }
}

async fn get(app: &Router, path: &str) -> Value {
    call(app, "GET", path, Value::Null, StatusCode::OK).await
}

async fn commit(app: &Router, preview: &Value, message: &str, status: StatusCode) -> Value {
    call(
        app,
        "POST",
        "/script-commits",
        json!({"paths": preview["paths"], "revision": preview["revision"], "message": message}),
        status,
    )
    .await
}

async fn publish(app: &Router, id: &str, status: StatusCode) -> Value {
    call(
        app,
        "POST",
        "/script-releases",
        json!({"commit": id}),
        status,
    )
    .await
}

#[cfg(unix)]
async fn verify_agent_downloads(app: Router, first: &str, second: &str, cache: &Path) {
    use std::sync::{Arc, Mutex};

    use axum::extract::Request;
    use axum::middleware::{self, Next};
    use cs_core::release::sha256;

    let downloads = Arc::new(Mutex::new(Vec::new()));
    let recorded = downloads.clone();
    let app = app.layer(middleware::from_fn(move |request: Request, next: Next| {
        if let Some((_, hash)) = request.uri().path().rsplit_once("/blobs/") {
            recorded.lock().unwrap().push(hash.to_owned());
        }
        next.run(request)
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = cs_agent::client::build(TOKEN).unwrap();
    cs_agent::releases::install(&client, &base, cache, first)
        .await
        .unwrap();
    assert_eq!(downloads.lock().unwrap().len(), 3);
    downloads.lock().unwrap().clear();

    let installed = cs_agent::releases::install(&client, &base, cache, second)
        .await
        .unwrap();
    let changed = b"#!/bin/sh\necho two";
    assert_eq!(fs::read(installed.join("run.sh")).unwrap(), changed);
    assert_eq!(
        fs::read(installed.join("new.txt")).unwrap(),
        b"same dependency"
    );
    assert_eq!(*downloads.lock().unwrap(), [sha256(changed)]);
    downloads.lock().unwrap().clear();

    cs_agent::releases::install(&client, &base, cache, first)
        .await
        .unwrap();
    assert!(downloads.lock().unwrap().is_empty());
    server.abort();
}

fn script(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[tokio::test]
async fn agent_contacts_advertise_current_release_and_report_failures() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("scripts");
    fs::create_dir(&root).unwrap();
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let state = application(&store, &root, &base.path().join("blobs")).await;
    let app = console_app(state.clone()).await;
    assert_eq!(
        get(&app, "/agents/heartbeat-policy").await,
        json!({"pollIntervalSecs":30, "checkIntervalSecs":5, "offlineAfterSecs":60})
    );
    let registration = json!({"name":"node", "hostname":"test", "os":"unix", "arch":"test",
        "version":"test", "capacity":1});
    let registered = call(
        &app,
        "POST",
        "/agent/register",
        registration.clone(),
        StatusCode::OK,
    )
    .await;
    let agent = &registered["agentId"];
    assert!(get(&app, "/agents").await[0]["scriptRelease"].is_null());
    let no_release = call(
        &app,
        "POST",
        "/agent/poll",
        json!({"agentId":agent,"readyReleases":[]}),
        StatusCode::OK,
    )
    .await;
    assert!(no_release["currentRelease"].is_null());

    let mut manifest = cs_core::release::ReleaseManifest {
        version: cs_core::release::GitVersion {
            id: "a".repeat(40),
            summary: "first".into(),
            author: String::new(),
            committed_at: chrono::Utc::now(),
        },
        files: vec![],
    };
    let first = state.store.publish(&manifest).await.unwrap();
    let release = get(&app, "/agents").await[0]["scriptRelease"].clone();
    assert_eq!(release["versionId"], first.commit);
    assert_eq!(release["status"], "not_ready");
    call(
        &app,
        "POST",
        "/agent/poll",
        json!({"agentId":agent,"readyReleases":["invalid"]}),
        StatusCode::OK,
    )
    .await;
    let release = get(&app, "/agents").await[0]["scriptRelease"].clone();
    assert_eq!(release["versionId"], first.commit);
    assert_eq!(release["status"], "not_ready");
    call(
        &app,
        "POST",
        "/agent/poll",
        json!({"agentId":agent,"readyReleases":[manifest.version.id]}),
        StatusCode::OK,
    )
    .await;
    // Legacy heartbeat omits the release arrays and must not erase the last report.
    call(
        &app,
        "POST",
        "/agent/heartbeat",
        json!({"agentId":agent}),
        StatusCode::NO_CONTENT,
    )
    .await;
    let nodes = get(&app, "/agents").await;
    assert_eq!(nodes[0]["scriptRelease"]["versionId"], first.commit);
    assert_eq!(nodes[0]["scriptRelease"]["status"], "ready");
    assert_eq!(nodes[0]["localScriptRelease"]["versionId"], first.commit);
    assert_eq!(nodes[0]["localScriptRelease"]["summary"], "first");
    let published_at = nodes[0]["localScriptRelease"]["publishedAt"]
        .as_str()
        .unwrap();
    let published_at = chrono::DateTime::parse_from_rfc3339(published_at).unwrap();
    assert_eq!(
        published_at.timestamp_millis(),
        first.published_at.timestamp_millis()
    );

    manifest.version.id = "b".repeat(40);
    manifest.version.summary = "second".into();
    state.store.publish(&manifest).await.unwrap();
    let release = get(&app, "/agents").await[0]["scriptRelease"].clone();
    assert_eq!(release["versionId"], manifest.version.id);
    assert_eq!(release["status"], "not_ready");
    let compatibility = call(
        &app,
        "POST",
        "/agent/poll",
        json!({"agentId":agent}),
        StatusCode::OK,
    )
    .await;
    assert!(compatibility["pendingRelease"].is_null());
    assert!(compatibility["currentRelease"].is_null());
    let heartbeat = call(&app, "POST", "/agent/heartbeat",
        json!({"agentId":agent,"readyReleases":[first.commit],"failedReleases":[manifest.version.id]}),
        StatusCode::OK).await;
    assert_eq!(heartbeat["pendingRelease"], manifest.version.id);
    let overview = get(&app, "/agents").await;
    assert_eq!(overview[0]["scriptRelease"]["status"], "failed");
    assert_eq!(overview[0]["localScriptRelease"]["versionId"], first.commit);
    let poll = call(
        &app,
        "POST",
        "/agent/poll",
        json!({"agentId":agent,"readyReleases":[first.commit]}),
        StatusCode::OK,
    )
    .await;
    assert!(poll["pendingRelease"].is_null());
    assert_eq!(poll["currentRelease"], manifest.version.id);
    assert_eq!(poll["tasks"], json!([]));

    let report = json!({"agentId":agent,"readyReleases":[manifest.version.id,first.commit],"failedReleases":[]});
    call(
        &app,
        "POST",
        "/agent/heartbeat",
        report,
        StatusCode::NO_CONTENT,
    )
    .await;
    let release = get(&app, "/agents").await[0]["scriptRelease"].clone();
    assert_eq!(release["status"], "ready");
    assert!(release["reportedAt"].is_string(), "{release}");
    assert_eq!(
        get(&app, "/agents").await[0]["localScriptRelease"]["summary"],
        "second"
    );
    call(
        &app,
        "POST",
        "/agent/register",
        registration,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        get(&app, "/agents").await[0]["scriptRelease"]["status"],
        "not_ready"
    );
}

#[tokio::test]
async fn a_node_with_a_pending_release_still_receives_the_run() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("scripts");
    fs::create_dir(&root).unwrap();
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let state = application(&store, &root, &base.path().join("blobs")).await;
    let app = console_app(state.clone()).await;

    // Publish a version containing an executable script.
    let content = b"echo ok\n";
    let manifest = cs_core::release::ReleaseManifest {
        version: cs_core::release::GitVersion {
            id: "a".repeat(40),
            summary: "first".into(),
            author: String::new(),
            committed_at: chrono::Utc::now(),
        },
        files: vec![cs_core::release::ReleaseFile {
            path: "run.sh".into(),
            sha256: cs_core::release::sha256(content),
            size: content.len() as u64,
            executable: true,
        }],
    };
    let first = state.store.publish(&manifest).await.unwrap();

    let registered = call(
        &app,
        "POST",
        "/agent/register",
        json!({"name":"node", "hostname":"test", "os":"unix", "arch":"test",
            "version":"test", "capacity":1}),
        StatusCode::OK,
    )
    .await;
    let agent = registered["agentId"].clone();

    let job = call(
        &app,
        "POST",
        "/jobs",
        json!({"name":"release-job", "scriptPath":"run.sh", "agentIds":[agent],
            "scheduleKind":"manual", "execution":{"runtimeId":"shell"}}),
        StatusCode::CREATED,
    )
    .await;
    call(
        &app,
        "POST",
        &format!("/jobs/{}/trigger", job["id"].as_str().unwrap()),
        Value::Null,
        StatusCode::OK,
    )
    .await;

    // The node has not installed the release yet: the run is still dispatched
    // (nothing is withheld) and the node learns which version to pull. The
    // agent fails the run itself right before execution.
    // Jobs carry an execution runtime now, so only agents that speak the
    // current protocol are dispatched to.
    let poll = call(
        &app,
        "POST",
        "/agent/contact",
        json!({
            "registration":{"name":"node","hostname":"test","os":"unix","arch":"test",
                "version":"test","capacity":1},
            "protocolVersion":2,
            "agentId":agent,
            "capacity":1,
            "supportsExecutionOptions":true,
            "workspaces":[{"readyReleases":[]}]
        }),
        StatusCode::OK,
    )
    .await;
    let poll = &poll["workspaces"][0];
    assert_eq!(poll["tasks"].as_array().map(Vec::len), Some(1));
    let run_id = poll["tasks"][0]["runId"].as_str().unwrap();
    assert_eq!(poll["pendingRelease"], first.commit);

    // The agent-side readiness check reports the failure through the normal
    // result path, so the run reaches a terminal state with a clear error.
    call(
        &app,
        "POST",
        "/agent/runs/result",
        json!({"runId":run_id,"agentId":agent,"status":"failed",
            "error":format!("script version {} is not installed (or not synced) on this node", first.commit)}),
        StatusCode::NO_CONTENT,
    )
    .await;
    let run = get(&app, &format!("/runs/{run_id}")).await;
    assert_eq!(run["status"], "failed");
    assert!(
        run["error"]
            .as_str()
            .unwrap_or_default()
            .contains("not installed"),
        "{run}"
    );

    // Once the version is ready a fresh trigger is dispatched as usual.
    let ready = call(
        &app,
        "POST",
        "/agent/contact",
        json!({
            "registration":{"name":"node","hostname":"test","os":"unix","arch":"test",
                "version":"test","capacity":1},
            "protocolVersion":2,
            "agentId":agent,
            "capacity":0,
            "supportsExecutionOptions":true,
            "workspaces":[{"readyReleases":[first.commit]}]
        }),
        StatusCode::OK,
    )
    .await;
    assert!(ready["workspaces"][0]["pendingRelease"].is_null());
    call(
        &app,
        "POST",
        &format!("/jobs/{}/trigger", job["id"].as_str().unwrap()),
        Value::Null,
        StatusCode::OK,
    )
    .await;
    let poll = call(
        &app,
        "POST",
        "/agent/contact",
        json!({
            "registration":{"name":"node","hostname":"test","os":"unix","arch":"test",
                "version":"test","capacity":1},
            "protocolVersion":2,
            "agentId":agent,
            "capacity":1,
            "supportsExecutionOptions":true,
            "workspaces":[{"readyReleases":[first.commit]}]
        }),
        StatusCode::OK,
    )
    .await;
    let poll = &poll["workspaces"][0];
    assert_eq!(poll["tasks"].as_array().map(Vec::len), Some(1));
    assert_eq!(poll["tasks"][0]["jobName"], "release-job");
}

#[tokio::test]
async fn a_node_without_release_reports_is_shown_as_unsupported() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("plain");
    fs::create_dir_all(&root).unwrap();
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let state = application(&store, &root, &base.path().join("data")).await;
    let app = console_app(state.clone()).await;
    let registered = call(
        &app,
        "POST",
        "/agent/register",
        json!({"name":"no-release", "hostname":"test", "os":"unix", "arch":"test",
            "version":"test", "capacity":1}),
        StatusCode::OK,
    )
    .await;
    let agent = &registered["agentId"];
    let manifest = cs_core::release::ReleaseManifest {
        version: cs_core::release::GitVersion {
            id: "c".repeat(40),
            summary: "first".into(),
            author: String::new(),
            committed_at: chrono::Utc::now(),
        },
        files: vec![],
    };
    let release = state.store.publish(&manifest).await.unwrap();

    call(
        &app,
        "POST",
        "/agent/poll",
        json!({"agentId":agent,"readyReleases":[release.commit]}),
        StatusCode::OK,
    )
    .await;
    let overview = get(&app, "/agents").await;
    assert_eq!(overview[0]["scriptRelease"]["status"], "ready");
    let reported_at = overview[0]["scriptRelease"]["reportedAt"].clone();

    // The agent restarts with release sync disabled: its batch contact still
    // arrives, but without `readyReleases`. The old status must not linger as a
    // stale "not ready" report.
    let contact = call(
        &app,
        "POST",
        "/agent/contact",
        json!({
            "registration":{"name":"no-release","hostname":"test","os":"unix","arch":"test",
                "version":"test","capacity":1},
            "protocolVersion":2,
            "agentId":agent,
            "capacity":1,
            "workspaces":[{}]
        }),
        StatusCode::OK,
    )
    .await;
    assert!(contact["workspaces"][0]["currentRelease"].is_null());
    let overview = get(&app, "/agents").await;
    assert_eq!(overview[0]["scriptRelease"]["versionId"], release.commit);
    assert_eq!(overview[0]["scriptRelease"]["status"], "unsupported");
    assert_eq!(overview[0]["scriptRelease"]["reportedAt"], reported_at);

    // Release sync stays off, but ordinary command jobs are dispatched as
    // usual; only released-script runs would fail on the node itself.
    let job = call(
        &app,
        "POST",
        "/jobs",
        json!({"name":"plain", "command":"echo ok", "scheduleKind":"manual",
            "execution":{"runtimeId":"shell"}}),
        StatusCode::CREATED,
    )
    .await;
    let job_id = Uuid::parse_str(job["id"].as_str().unwrap()).unwrap();
    let agents: Vec<cs_core::model::Agent> = store_agents(&state.store).await;
    state
        .store
        .create_runs(job_id, TriggerKind::Manual, &agents)
        .await
        .unwrap();
    let contact = call(
        &app,
        "POST",
        "/agent/contact",
        json!({
            "registration":{"name":"no-release","hostname":"test","os":"unix","arch":"test",
                "version":"test","capacity":1},
            "protocolVersion":2,
            "agentId":agent,
            "capacity":1,
            "supportsExecutionOptions":true,
            "workspaces":[{}]
        }),
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        contact["workspaces"][0]["tasks"].as_array().unwrap().len(),
        1
    );

    let poll = call(
        &app,
        "POST",
        "/agent/poll",
        json!({"agentId":agent,"readyReleases":[release.commit]}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(poll["tasks"], json!([]));
    assert_eq!(
        get(&app, "/agents").await[0]["scriptRelease"]["status"],
        "ready"
    );
}

#[tokio::test]
async fn snapshots_are_reviewed_scoped_and_republished_without_the_worktree() {
    let base = tempfile::tempdir().unwrap();
    git2::Repository::init(base.path()).unwrap();
    let root = base.path().join("plain");
    let other = base.path().join("other");
    let blobs = base.path().join("blobs");
    let releases = blobs.join("script-releases");
    for dir in [&root, &other, &blobs, &releases] {
        fs::create_dir(dir).unwrap();
    }
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let state = application(&store, &root, &blobs).await;
    let app = console_app(state.clone()).await;
    let other_state = application(&store, &other, &blobs).await;
    let other_app = console_app(other_state.clone()).await;
    assert_eq!(get(&app, "/scripts").await["versionSource"], "snapshot");
    assert_eq!(get(&app, "/scripts").await["releasedVersion"], Value::Null);

    script(&root.join("run.sh"), "#!/bin/sh\necho one");
    fs::write(root.join("dep.txt"), "same dependency").unwrap();
    fs::write(root.join("gone.txt"), "old file").unwrap();
    fs::write(root.join(".env"), "ignored").unwrap();
    let stale = get(&app, "/script-commits").await;
    assert_eq!(stale["paths"], json!(["dep.txt", "gone.txt", "run.sh"]));
    script(&root.join("run.sh"), "#!/bin/sh\necho reviewed");
    commit(&app, &stale, "stale", StatusCode::CONFLICT).await;
    assert_eq!(
        fs::read_dir(blobs.join("script-releases")).unwrap().count(),
        0
    );
    let reviewed = get(&app, "/script-commits").await;
    let first = commit(&app, &reviewed, "baseline", StatusCode::CREATED).await;
    let first_id = first["id"].as_str().unwrap();
    let manifest_path = format!("/agent/script-releases/{first_id}");
    call(
        &app,
        "GET",
        &manifest_path,
        Value::Null,
        StatusCode::NOT_FOUND,
    )
    .await;
    assert_eq!(get(&app, "/script-commits").await["paths"], json!([]));
    assert_eq!(
        get(&app, "/script-releases").await["publications"],
        json!([])
    );
    publish(&app, first_id, StatusCode::CREATED).await;
    publish(&app, first_id, StatusCode::CONFLICT).await;

    let job = call(
        &app,
        "POST",
        "/jobs",
        json!({"name":"snapshot", "command":"", "scriptPath":"run.sh",
        "scheduleKind":"interval", "scheduleExpr":"1h",
        "execution":{"runtimeId":"shell"}}),
        StatusCode::CREATED,
    )
    .await;
    let job_id = Uuid::parse_str(job["id"].as_str().unwrap()).unwrap();
    // The run is only used to verify script pinning; a registered node gives
    // the single-node mode an eligible target.
    state
        .store
        .register_agent(&AgentRegisterRequest {
            name: "pinned".into(),
            hostname: "test".into(),
            os: "linux".into(),
            arch: "arm64".into(),
            version: "test".into(),
            labels: Default::default(),
            label: String::new(),
            capacity: 1,
            protocol_version: 0,
        })
        .await
        .unwrap();
    let agents: Vec<cs_core::model::Agent> = store_agents(&state.store).await;
    let run_id = state
        .store
        .create_runs(job_id, TriggerKind::Manual, &agents)
        .await
        .unwrap()[0];

    script(&root.join("run.sh"), "#!/bin/sh\necho two");
    fs::remove_file(root.join("gone.txt")).unwrap();
    fs::write(root.join("new.txt"), "same dependency").unwrap();
    let reviewed = get(&app, "/script-commits").await;
    assert_eq!(
        reviewed["changes"],
        json!([
            {"path":"gone.txt","kind":"deleted"}, {"path":"new.txt","kind":"added"}, {"path":"run.sh","kind":"modified"}
        ])
    );
    let second = commit(&app, &reviewed, "second", StatusCode::CREATED).await;
    let second_id = second["id"].as_str().unwrap();
    assert_eq!(
        fs::read_dir(blobs.join("script-releases")).unwrap().count(),
        4
    );
    let deleted_history = get(&app, "/script-releases?path=gone.txt").await;
    assert_eq!(deleted_history["pathChanges"][first_id], "added");
    assert_eq!(deleted_history["pathChanges"][second_id], "deleted");
    assert_eq!(
        get(&app, "/script-releases?path=run.sh").await["pathChanges"][second_id],
        "modified"
    );
    assert_eq!(
        get(&app, &format!("/script-releases?before={second_id}")).await["versions"][0]["id"],
        first_id
    );

    assert_eq!(
        get(&other_app, "/script-releases").await["versions"],
        json!([])
    );
    assert_eq!(
        get(&other_app, "/scripts").await["releasedVersion"],
        Value::Null
    );
    publish(&other_app, first_id, StatusCode::NOT_FOUND).await;
    assert!(other_state
        .store
        .create_runs(job_id, TriggerKind::Manual, &[])
        .await
        .is_err());
    assert_eq!(
        other_state
            .store
            .get_run(run_id)
            .await
            .unwrap()
            .script_commit
            .as_deref(),
        Some(first_id)
    );
    assert_eq!(
        get(&other_app, &manifest_path).await["version"]["id"],
        first_id
    );

    // The directory need not even exist while publishing a saved snapshot.
    fs::rename(&root, base.path().join("moved")).unwrap();
    publish(&app, second_id, StatusCode::CREATED).await;
    let agent = call(
        &app,
        "POST",
        "/agent/register",
        json!({"name":"pinned", "hostname":"test", "os":"unix", "arch":"test", "version":"test", "capacity":1}),
        StatusCode::OK,
    )
    .await;
    let report = json!({"agentId":agent["agentId"],"readyReleases":[]});
    // A capacity-0 poll still advertises the pending release but leases nothing.
    let other_poll = call(
        &other_app,
        "POST",
        "/agent/poll",
        json!({"agentId":agent["agentId"],"capacity":0,"readyReleases":[]}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(other_poll["pendingRelease"], first_id);
    assert!(other_poll["currentRelease"].is_null());
    assert_eq!(other_poll["tasks"], json!([]));
    let poll = call(&app, "POST", "/agent/poll", report.clone(), StatusCode::OK).await;
    assert_eq!(poll["pendingRelease"], first_id);
    assert_eq!(poll["currentRelease"], second_id);
    // Runs are dispatched regardless of release readiness; the node fails
    // them itself when the version is missing locally. Legacy polling leases
    // nothing now, so the dispatch is checked over the batch contact.
    assert_eq!(poll["tasks"], json!([]));
    let dispatch = call(
        &app,
        "POST",
        "/agent/contact",
        json!({
            "registration":{"name":"pinned","hostname":"test","os":"unix","arch":"test",
                "version":"test","capacity":1},
            "protocolVersion":2,
            "agentId":agent["agentId"],
            "capacity":1,
            "supportsExecutionOptions":true,
            "workspaces":[{"readyReleases":[]}]
        }),
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        dispatch["workspaces"][0]["tasks"].as_array().map(Vec::len),
        Some(1)
    );
    publish(&app, first_id, StatusCode::CREATED).await;
    let poll = call(&app, "POST", "/agent/poll", report, StatusCode::OK).await;
    assert_eq!(poll["currentRelease"], first_id);
    assert_eq!(
        get(&app, "/script-releases").await["publications"][0]["commit"],
        first_id
    );
    assert_eq!(
        get(&other_app, "/script-releases").await["publications"],
        json!([])
    );

    #[cfg(unix)]
    verify_agent_downloads(other_app, first_id, second_id, &base.path().join("agent")).await;
}

#[tokio::test]
async fn an_independent_git_worktree_keeps_the_git_flow() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("git");
    let blobs = base.path().join("blobs");
    let git = git2::Repository::init(&root).unwrap();
    let mut config = git.config().unwrap();
    config.set_str("user.name", "Test").unwrap();
    config
        .set_str("user.email", "test@example.invalid")
        .unwrap();
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let app = console_app(application(&store, &root, &blobs).await).await;
    assert_eq!(get(&app, "/scripts").await["versionSource"], "git");
    script(&root.join("run.sh"), "#!/bin/sh\necho hello");
    let stale = get(&app, "/script-commits").await;
    assert_eq!(stale["changes"], json!([{"path":"run.sh","kind":"added"}]));
    script(&root.join("run.sh"), "#!/bin/sh\necho different");
    commit(&app, &stale, "stale", StatusCode::CONFLICT).await;
    let preview = get(&app, "/script-commits").await;
    let version = commit(&app, &preview, "git commit", StatusCode::CREATED).await;
    let id = git.head().unwrap().target().unwrap().to_string();
    assert_eq!(version["id"], id);
    publish(&app, &id, StatusCode::CREATED).await;
    assert_eq!(get(&app, "/scripts").await["releasedVersion"]["id"], id);
}

async fn store_agents(store: &Store) -> Vec<Agent> {
    store
        .list_agents()
        .await
        .unwrap()
        .into_iter()
        .map(|overview| overview.agent)
        .collect()
}
