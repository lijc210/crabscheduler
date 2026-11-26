use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use clap::Parser;
use cs_server::{http, workspaces, Config};
use serde_json::{json, Value};
use tower::ServiceExt;

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    body: Value,
    headers: &[(&str, &str)],
    expected: StatusCode,
) -> Response {
    let mut req = Request::builder()
        .method(method)
        .uri(format!("/api/v1{path}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::HOST, "scheduler.test");
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    let result = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    assert_eq!(result.status(), expected, "{method} {path}");
    result
}

async fn json_body(response: Response) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

async fn login(app: &Router, username: &str, password: &str, expected: StatusCode) -> Response {
    send(
        app,
        "POST",
        "/auth/login",
        json!({"username":username,"password":password}),
        &[],
        expected,
    )
    .await
}

fn session(response: &Response) -> String {
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    for attribute in ["HttpOnly", "SameSite=Strict", "Secure", "Max-Age=28800"] {
        assert!(cookie.contains(attribute), "missing {attribute}");
    }
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    cookie.split(';').next().unwrap().to_owned()
}

#[tokio::test]
async fn accounts_enforce_permissions_and_revoke_sessions() {
    const ADMIN_PASSWORD: &str = "test-admin-password";
    const OLD: &str = "test-old-password";
    const NEW: &str = "test-new-password";
    const USER: &str = "reader";
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("console.db");
    let config = Config::parse_from([
        "cs-server".into(),
        "--database-url".into(),
        format!("sqlite://{}", db.display()),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--script-release-dir".into(),
        dir.path().join("blobs").display().to_string(),
    ]);
    let (catalog, states) = workspaces::load(config).await.unwrap();
    let auth = http::ConsoleAuth::new(
        states[&catalog.default_id].store.clone(),
        "admin",
        ADMIN_PASSWORD.into(),
        true,
    )
    .await
    .unwrap();
    let app = http::workspace_router(catalog, states, auth);

    send(&app, "GET", "/health", Value::Null, &[], S::OK).await;
    for path in [
        "/jobs",
        "/workspaces/default/jobs",
        "/workspaces",
        "/settings/agent-heartbeat",
        "/users",
        "/auth/me",
    ] {
        send(&app, "GET", path, Value::Null, &[], S::UNAUTHORIZED).await;
    }
    let agent_header = [("authorization", "Bearer test-console-agent-token")];
    send(
        &app,
        "GET",
        "/jobs",
        Value::Null,
        &agent_header,
        S::UNAUTHORIZED,
    )
    .await;
    let agent = json!({"name":"agent","hostname":"host","os":"linux","arch":"arm64","version":"test","capacity":1});
    send(
        &app,
        "POST",
        "/agent/register",
        agent.clone(),
        &[],
        S::UNAUTHORIZED,
    )
    .await;
    send(&app, "POST", "/agent/register", agent, &agent_header, S::OK).await;
    send(
        &app,
        "POST",
        "/auth/login",
        json!({"username":"admin","password":ADMIN_PASSWORD}),
        &[("origin", "https://elsewhere.test")],
        S::FORBIDDEN,
    )
    .await;

    let admin_session = login(&app, "ADMIN", ADMIN_PASSWORD, S::OK).await;
    let admin_cookie = session(&admin_session);
    assert_eq!(
        json_body(admin_session).await,
        json!({"username":"admin","isAdmin":true,"canWrite":true})
    );
    let admin = [("cookie", admin_cookie.as_str())];
    send(
        &app,
        "POST",
        "/users",
        json!({"username":"ADMIN","password":OLD}),
        &admin,
        S::BAD_REQUEST,
    )
    .await;
    send(
        &app,
        "POST",
        "/users",
        json!({"username":USER,"password":OLD,"workspaceIds":["default"]}),
        &admin,
        S::CREATED,
    )
    .await;
    assert_eq!(
        json_body(send(&app, "GET", "/users", Value::Null, &admin, S::OK).await).await,
        json!([{"username":USER,"enabled":true,"canWrite":false,"workspaceIds":["default"]}])
    );

    let member_session = session(&login(&app, USER, OLD, S::OK).await);
    let member = [("cookie", member_session.as_str())];
    send(
        &app,
        "GET",
        "/workspaces/default/jobs",
        Value::Null,
        &member,
        S::OK,
    )
    .await;
    send(&app, "POST", "/jobs", json!({}), &member, S::FORBIDDEN).await;
    send(&app, "GET", "/users", Value::Null, &member, S::FORBIDDEN).await;
    send(
        &app,
        "POST",
        "/jobs",
        json!({}),
        &[
            ("cookie", admin_cookie.as_str()),
            ("origin", "https://elsewhere.test"),
        ],
        S::FORBIDDEN,
    )
    .await;

    send(
        &app,
        "PATCH",
        "/users/reader",
        json!({"password":NEW}),
        &admin,
        S::OK,
    )
    .await;
    send(
        &app,
        "GET",
        "/auth/me",
        Value::Null,
        &member,
        S::UNAUTHORIZED,
    )
    .await;
    login(&app, USER, OLD, S::UNAUTHORIZED).await;
    let reset_session = session(&login(&app, USER, NEW, S::OK).await);
    let reset = [("cookie", reset_session.as_str())];
    send(
        &app,
        "PATCH",
        "/users/reader",
        json!({"enabled":false}),
        &admin,
        S::OK,
    )
    .await;
    send(&app, "GET", "/jobs", Value::Null, &reset, S::UNAUTHORIZED).await;
    login(&app, USER, NEW, S::UNAUTHORIZED).await;
    send(
        &app,
        "PATCH",
        "/users/reader",
        json!({"enabled":true}),
        &admin,
        S::OK,
    )
    .await;
    let new_session = session(&login(&app, USER, NEW, S::OK).await);
    let new_member = [("cookie", new_session.as_str())];
    send(
        &app,
        "DELETE",
        "/users/reader",
        Value::Null,
        &admin,
        S::NO_CONTENT,
    )
    .await;
    send(
        &app,
        "GET",
        "/auth/me",
        Value::Null,
        &new_member,
        S::UNAUTHORIZED,
    )
    .await;
    let logout = send(
        &app,
        "POST",
        "/auth/logout",
        Value::Null,
        &admin,
        S::NO_CONTENT,
    )
    .await;
    assert!(logout.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .contains("Max-Age=0"));
    send(&app, "GET", "/users", Value::Null, &admin, S::UNAUTHORIZED).await;
}

async fn start_app(config: Config) -> Router {
    let (catalog, states) = workspaces::load(config).await.unwrap();
    let auth = http::ConsoleAuth::new(
        states[&catalog.default_id].store.clone(),
        "admin",
        "test-admin-password".into(),
        true,
    )
    .await
    .unwrap();
    http::workspace_router(catalog, states, auth)
}

#[tokio::test]
async fn workspace_permissions_filter_catalog_and_allow_only_scoped_writes() {
    use StatusCode as S;
    const PASSWORD: &str = "test-member-password";
    let dir = tempfile::tempdir().unwrap();
    let default = dir.path().join("default");
    let ops = dir.path().join("ops");
    std::fs::create_dir(&default).unwrap();
    std::fs::create_dir(&ops).unwrap();
    let config = Config::parse_from([
        "cs-server".into(),
        "--database-url".into(),
        format!("sqlite://{}/console.db", dir.path().display()),
        "--scripts-dir".into(),
        json!({"default":default,"ops":ops}).to_string(),
        "--agent-token".into(),
        "console-agent-token".into(),
        "--script-release-dir".into(),
        dir.path().join("blobs").display().to_string(),
    ]);
    let app = start_app(config.clone()).await;
    let admin_cookie = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let admin = [("cookie", admin_cookie.as_str())];
    send(
        &app,
        "POST",
        "/users",
        json!({"username":"member","password":PASSWORD}),
        &admin,
        S::CREATED,
    )
    .await;
    let cookie = session(&login(&app, "member", PASSWORD, S::OK).await);
    let member = [("cookie", cookie.as_str())];
    let catalog =
        json_body(send(&app, "GET", "/workspaces", Value::Null, &member, S::OK).await).await;
    assert_eq!(
        catalog,
        json!({"defaultId":null,"ids":[],"gitRepositories":{}})
    );
    send(&app, "GET", "/jobs", Value::Null, &member, S::NOT_FOUND).await;

    send(
        &app,
        "PATCH",
        "/users/member",
        json!({"workspaceIds":["unknown"]}),
        &admin,
        S::BAD_REQUEST,
    )
    .await;
    send(
        &app,
        "PATCH",
        "/users/member",
        json!({"workspaceIds":["ops"],"canWrite":true}),
        &admin,
        S::OK,
    )
    .await;
    send(
        &app,
        "GET",
        "/auth/me",
        Value::Null,
        &member,
        S::UNAUTHORIZED,
    )
    .await;
    drop(app);
    let app = start_app(config).await;

    let response = login(&app, "member", PASSWORD, S::OK).await;
    let cookie = session(&response);
    assert_eq!(
        json_body(response).await,
        json!({"username":"member","isAdmin":false,"canWrite":true})
    );
    let member = [("cookie", cookie.as_str())];
    let catalog =
        json_body(send(&app, "GET", "/workspaces", Value::Null, &member, S::OK).await).await;
    assert_eq!(catalog["defaultId"], "ops");
    assert_eq!(catalog["ids"], json!(["ops"]));
    assert_eq!(
        catalog["gitRepositories"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        vec!["ops"]
    );
    for path in [
        "/jobs",
        "/workspaces/default/jobs",
        "/workspaces/missing/jobs",
    ] {
        send(&app, "GET", path, Value::Null, &member, S::NOT_FOUND).await;
        send(&app, "POST", path, json!({}), &member, S::NOT_FOUND).await;
    }
    send(
        &app,
        "PUT",
        "/settings/agent-heartbeat",
        json!({}),
        &member,
        S::FORBIDDEN,
    )
    .await;
    send(
        &app,
        "PUT",
        "/settings/log-capture",
        json!({}),
        &member,
        S::FORBIDDEN,
    )
    .await;
    send(&app, "GET", "/users", Value::Null, &member, S::FORBIDDEN).await;

    let registration = json!({"registration":{"name":"test-node","hostname":"test-host", "os":"linux","arch":"arm64","version":"test","capacity":1},"capacity":0,"workspaces":[{"workspaceId":"ops"}]});
    let response = send(
        &app,
        "POST",
        "/agent/contact",
        registration,
        &[("authorization", "Bearer console-agent-token")],
        S::OK,
    )
    .await;
    let contact = json_body(response).await;
    let node = format!(
        "/workspaces/ops/agents/{}",
        contact["workspaces"][0]["agentId"].as_str().unwrap()
    );
    send(
        &app,
        "PATCH",
        &node,
        json!({"acceptsTasks":false}),
        &member,
        S::FORBIDDEN,
    )
    .await;

    let admin_cookie = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let admin = [("cookie", admin_cookie.as_str())];
    send(
        &app,
        "PATCH",
        &node,
        json!({"acceptsTasks":false}),
        &admin,
        S::NO_CONTENT,
    )
    .await;
    send(&app, "DELETE", &node, Value::Null, &member, S::FORBIDDEN).await;
    send(
        &app,
        "PATCH",
        &node,
        json!({"acceptsTasks":true}),
        &admin,
        S::NO_CONTENT,
    )
    .await;
    send(&app, "DELETE", &node, Value::Null, &member, S::FORBIDDEN).await;

    let job = json!({"name":"test job","command":"echo ok","scheduleKind":"manual"});
    let jobs = "/workspaces/ops/jobs";
    send(
        &app,
        "POST",
        jobs,
        job.clone(),
        &[
            ("cookie", cookie.as_str()),
            ("origin", "https://elsewhere.test"),
        ],
        S::FORBIDDEN,
    )
    .await;
    let job = json_body(send(&app, "POST", jobs, job, &member, S::CREATED).await).await;
    let id = job["id"].as_str().unwrap();
    let detail = format!("{jobs}/{id}");
    send(
        &app,
        "PATCH",
        &detail,
        json!({"timeoutSecs":120}),
        &member,
        S::OK,
    )
    .await;
    send(
        &app,
        "POST",
        &format!("{detail}/trigger"),
        Value::Null,
        &member,
        S::OK,
    )
    .await;
}
