use std::fs;
use std::path::Path;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use cs_core::model::TriggerKind;
use cs_server::{http, AppState, Config, Store};
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

const TOKEN: &str = "isolated-script-version-test";

fn application(store: &Store, root: &Path, blobs: &Path) -> AppState {
    let config = Config {
        bind: "127.0.0.1:0".into(),
        database_url: "sqlite::memory:".into(),
        agent_token: TOKEN.into(),
        web_dir: blobs.join("no-web"),
        scripts_dir: root.into(),
        script_release_enabled: true,
        script_release_dir: blobs.into(),
        agent_lease_secs: 120,
        agent_offline_secs: 90,
        log: "info".into(),
    };
    AppState::new(store.clone(), config, Some(root.canonicalize().unwrap())).unwrap()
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
    let raw = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(
        actual,
        status,
        "{method} {path}: {}",
        String::from_utf8_lossy(&raw)
    );
    serde_json::from_slice(&raw).unwrap()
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
async fn snapshots_are_reviewed_scoped_and_republished_without_the_worktree() {
    let base = tempfile::tempdir().unwrap();
    git2::Repository::init(base.path()).unwrap();
    let root = base.path().join("plain");
    let other = base.path().join("other");
    let blobs = base.path().join("blobs");
    for dir in [&root, &other, &blobs] {
        fs::create_dir(dir).unwrap();
    }
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let state = application(&store, &root, &blobs);
    let app = http::router(state.clone());
    let other_state = application(&store, &other, &blobs);
    let other_app = http::router(other_state.clone());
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
    assert_eq!(fs::read_dir(&blobs).unwrap().count(), 0);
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

    let job = call(
        &app,
        "POST",
        "/jobs",
        json!({"name":"snapshot", "command":"", "scriptPath":"run.sh",
        "scheduleKind":"interval", "scheduleExpr":"1h"}),
        StatusCode::CREATED,
    )
    .await;
    let job_id = Uuid::parse_str(job["id"].as_str().unwrap()).unwrap();
    let run = state
        .store
        .create_run(job_id, TriggerKind::Manual)
        .await
        .unwrap()
        .unwrap();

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
    assert_eq!(fs::read_dir(&blobs).unwrap().count(), 4);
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
        .create_run(job_id, TriggerKind::Manual)
        .await
        .is_err());
    assert_eq!(
        other_state
            .store
            .get_run(run.id)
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
    publish(&app, first_id, StatusCode::CREATED).await;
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
    let app = http::router(application(&store, &root, &blobs));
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
