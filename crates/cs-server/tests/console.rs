use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use axum::response::Response;
use axum::Router;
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
        .header(header::CONTENT_TYPE, "application/json");
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("host"))
    {
        req = req.header(header::HOST, "scheduler.test");
    }
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    let result = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let (parts, body) = result.into_parts();
    let bytes = to_bytes(body, 1024 * 1024).await.unwrap();
    assert_eq!(
        parts.status,
        expected,
        "{method} {path}: {}",
        String::from_utf8_lossy(&bytes)
    );
    Response::from_parts(parts, Body::from(bytes))
}

async fn json_body(response: Response) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

async fn login(app: &Router, username: &str, password: &str, expected: StatusCode) -> Response {
    // Most fixtures run with cookie_secure=true, so they must look like an HTTPS
    // request to reach the handler. The plaintext case has its own test below.
    send(
        app,
        "POST",
        "/auth/login",
        json!({"username":username,"password":password}),
        &[("x-forwarded-proto", "https")],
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
async fn cookie_transport_policy_is_reported_at_login() {
    use StatusCode as S;
    const PASSWORD: &str = "transport-test-password";

    async fn app_with_cookie(dir: &std::path::Path, secure: bool) -> Router {
        let config = Config::from_argv([
            "cs-server".into(),
            "--env".into(),
            "production".into(),
            "--scripts-dir".into(),
            json!({"default": dir.join("scripts")}).to_string(),
            "--agent-token".into(),
            "transport-test-agent-token".into(),
            "--cookie-secure".into(),
            secure.to_string(),
            "--data-dir".into(),
            dir.join(format!("data-{secure}")).display().to_string(),
        ]);
        let (catalog, states, console) = workspaces::load(config).await.unwrap();
        let auth = http::ConsoleAuth::new(console.store.clone(), "admin", PASSWORD.into(), secure)
            .await
            .unwrap();
        http::workspace_router(catalog, states, auth, console).0
    }

    let dir = tempfile::tempdir().unwrap();

    // Secure cookie over plaintext HTTP: only login is rejected, and the body
    // explains what to change. Other console endpoints keep their 401 meaning.
    let app = app_with_cookie(dir.path(), true).await;
    let response = send(
        &app,
        "POST",
        "/auth/login",
        json!({"username":"admin","password":PASSWORD}),
        &[],
        StatusCode::UPGRADE_REQUIRED,
    )
    .await;
    let body = json_body(response).await;
    assert_eq!(body["error"]["code"], "https_required");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("X-Forwarded-Proto"));
    send(
        &app,
        "GET",
        "/workspaces",
        Value::Null,
        &[],
        S::UNAUTHORIZED,
    )
    .await;
    let status = json_body(send(&app, "GET", "/security", Value::Null, &[], S::OK).await).await;
    assert_eq!(status["env"], "production");
    assert_eq!(status["cookieSecure"], true);
    assert_eq!(status["secureRequest"], false);
    assert_eq!(status["warnings"].as_array().unwrap().len(), 1);

    // Plaintext cookie in production is allowed, but the public status endpoint
    // carries a warning the web login page shows continuously.
    let app = app_with_cookie(dir.path(), false).await;
    let response = send(
        &app,
        "POST",
        "/auth/login",
        json!({"username":"admin","password":PASSWORD}),
        &[],
        S::OK,
    )
    .await;
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(!cookie.contains("Secure"), "{cookie}");
    let status = json_body(send(&app, "GET", "/security", Value::Null, &[], S::OK).await).await;
    assert_eq!(status["cookieSecure"], false);
    assert_eq!(status["warnings"].as_array().unwrap().len(), 1);
    assert!(status["warnings"][0]
        .as_str()
        .unwrap()
        .contains("CS_COOKIE_SECURE"));
}

#[tokio::test]
async fn development_console_accepts_local_requests_without_a_session() {
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let auth = http::ConsoleAuth::local_development(console.store.clone(), "admin", false).unwrap();
    let app = http::workspace_router(catalog, states, auth, console).0;
    let spec = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api-docs/openapi.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(spec.status(), StatusCode::OK);
    let spec = json_body(spec).await;
    assert_eq!(spec["openapi"], "3.1.0");
    assert!(spec["paths"]["/api/v1/jobs"].is_object());
    assert!(spec["paths"]["/api/v1/workspaces/{workspaceId}/jobs"].is_object());
    assert!(spec["paths"]["/api/v1/agent/contact"].is_object());
    assert!(spec["paths"]["/api/v1/agent/workspaces"].is_object());
    assert!(spec["paths"]["/api/v1/user-agent-options"].is_object());
    assert_eq!(
        spec["components"]["securitySchemes"]["AgentToken"]["scheme"],
        "bearer"
    );
    let doc = app
        .clone()
        .oneshot(Request::builder().uri("/doc").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(doc.status(), StatusCode::SEE_OTHER);
    assert_eq!(doc.headers()[header::LOCATION], "/doc/");
    let doc = app
        .clone()
        .oneshot(Request::builder().uri("/doc/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(doc.status(), StatusCode::OK);
    let doc = to_bytes(doc.into_body(), 1024 * 1024).await.unwrap();
    assert!(String::from_utf8_lossy(&doc).contains("Swagger UI"));
    let local = [("host", "localhost:5173")];
    let me = send(&app, "GET", "/auth/me", Value::Null, &local, S::OK).await;
    assert!(!me.headers().contains_key(header::SET_COOKIE));
    assert_eq!(
        json_body(me).await,
        json!({"username":"admin","isAdmin":true,"canWrite":true,"devMode":true})
    );
    send(&app, "GET", "/users", Value::Null, &local, S::OK).await;
    install_shell_runtime(&app, &local).await;
    let job = json!({"name":"local","command":"echo ok","scheduleKind":"manual","execution":shell_execution()});
    send(
        &app,
        "POST",
        "/jobs",
        job.clone(),
        &[
            ("host", "localhost:5173"),
            ("origin", "http://localhost:5173"),
        ],
        S::CREATED,
    )
    .await;
    send(
        &app,
        "POST",
        "/jobs",
        job,
        &[("host", "localhost:5173"), ("origin", "https://other.test")],
        S::FORBIDDEN,
    )
    .await;
    send(
        &app,
        "GET",
        "/workspaces/default/jobs",
        Value::Null,
        &[("host", "[::1]:8080")],
        S::OK,
    )
    .await;
    send(&app, "GET", "/auth/me", Value::Null, &[], S::FORBIDDEN).await;
    send(
        &app,
        "POST",
        "/agent/contact",
        Value::Null,
        &local,
        S::UNAUTHORIZED,
    )
    .await;
}

#[tokio::test]
async fn development_console_on_a_lan_listener_accepts_ip_hosts_only() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let auth = http::ConsoleAuth::local_development(console.store.clone(), "admin", true).unwrap();
    let app = http::workspace_router(catalog, states, auth, console).0;

    // A literal address reaches the console when dev mode is bound off loopback.
    let me = send(
        &app,
        "GET",
        "/auth/me",
        Value::Null,
        &[("host", "192.168.1.8:8080")],
        StatusCode::OK,
    )
    .await;
    assert_eq!(json_body(me).await["devMode"], true);
    send(
        &app,
        "GET",
        "/auth/me",
        Value::Null,
        &[("host", "localhost:5173")],
        StatusCode::OK,
    )
    .await;

    // A domain name still fails, which is what blocks DNS rebinding.
    send(
        &app,
        "GET",
        "/auth/me",
        Value::Null,
        &[("host", "console.example.com")],
        StatusCode::FORBIDDEN,
    )
    .await;
}

#[tokio::test]
async fn accounts_enforce_permissions_and_revoke_sessions() {
    const ADMIN_PASSWORD: &str = "test-admin-password";
    const OLD: &str = "test-old-password";
    const NEW: &str = "test-new-password";
    const USER: &str = "reader";
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let auth = http::ConsoleAuth::new(console.store.clone(), "admin", ADMIN_PASSWORD.into(), true)
        .await
        .unwrap();
    let app = http::workspace_router(catalog, states, auth, console).0;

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
    for (name, value) in [("dev-node", "dev"), ("prod-node", "prod")] {
        send(
            &app,
            "POST",
            "/agent/register",
            json!({"name":name,"hostname":name,"os":"linux","arch":"arm64","version":"test","capacity":1,"labels":{"env":value}}),
            &agent_header,
            S::OK,
        )
        .await;
    }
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
    let agent_options = json_body(
        send(
            &app,
            "GET",
            "/user-agent-options",
            Value::Null,
            &admin,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(agent_options["agents"].as_array().unwrap().len(), 3);
    assert_eq!(agent_options["labels"].as_array().unwrap().len(), 2);
    send(
        &app,
        "POST",
        "/users",
        json!({"username":"bad_agent","password":OLD,"workspaceIds":["default"],"agentIds":["not-a-uuid"]}),
        &admin,
        S::BAD_REQUEST,
    )
    .await;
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
        json!({"username":USER,"password":OLD,"workspaceIds":["default"],"agentLabels":[{"key":"env","value":"dev"}]}),
        &admin,
        S::CREATED,
    )
    .await;
    assert_eq!(
        json_body(send(&app, "GET", "/users", Value::Null, &admin, S::OK).await).await,
        json!([{"username":USER,"enabled":true,"canWrite":false,"workspaceIds":["default"],"agentIds":[],"agentLabels":[{"key":"env","value":"dev"}]}])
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
    let visible_agents = json_body(
        send(
            &app,
            "GET",
            "/workspaces/default/agents",
            Value::Null,
            &member,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(visible_agents.as_array().unwrap().len(), 1);
    assert_eq!(visible_agents[0]["labels"]["env"], "dev");
    let selected_agent_id = agent_options["agents"][0]["id"].as_str().unwrap();
    send(
        &app,
        "POST",
        "/users",
        json!({"username":"node_reader","password":OLD,"workspaceIds":["default"],"agentIds":[selected_agent_id]}),
        &admin,
        S::CREATED,
    )
    .await;
    let node_reader = session(&login(&app, "node_reader", OLD, S::OK).await);
    let node_reader = [("cookie", node_reader.as_str())];
    let selected_agents = json_body(
        send(
            &app,
            "GET",
            "/workspaces/default/agents",
            Value::Null,
            &node_reader,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(selected_agents.as_array().unwrap().len(), 1);
    assert_eq!(selected_agents[0]["id"], selected_agent_id);
    send(
        &app,
        "PATCH",
        "/users/node_reader",
        json!({"agentIds":[],"agentLabels":[]}),
        &admin,
        S::OK,
    )
    .await;
    send(
        &app,
        "GET",
        "/auth/me",
        Value::Null,
        &node_reader,
        S::UNAUTHORIZED,
    )
    .await;
    let refreshed_node_reader = session(&login(&app, "node_reader", OLD, S::OK).await);
    let refreshed_node_reader = [("cookie", refreshed_node_reader.as_str())];
    let all_agents = json_body(
        send(
            &app,
            "GET",
            "/workspaces/default/agents",
            Value::Null,
            &refreshed_node_reader,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(all_agents.as_array().unwrap().len(), 3);
    // Server logs are administrator-only; the page is hidden for other roles.
    let server_logs = json_body(
        send(
            &app,
            "GET",
            "/logs",
            Value::Null,
            &[("cookie", admin_cookie.as_str())],
            S::OK,
        )
        .await,
    )
    .await;
    assert!(server_logs["bind"].is_string());
    assert!(server_logs["startedAt"].is_string());
    assert!(server_logs["entries"].is_array());
    send(&app, "GET", "/logs", Value::Null, &member, S::FORBIDDEN).await;

    // The "server node" page describes this control-plane process.
    let server_node = json_body(
        send(
            &app,
            "GET",
            "/server-node",
            Value::Null,
            &[("cookie", admin_cookie.as_str())],
            S::OK,
        )
        .await,
    )
    .await;
    assert!(server_node["name"].is_string());
    assert!(server_node["bind"].is_string());
    assert!(server_node["version"].is_string());
    assert!(server_node["startedAt"].is_string());
    assert!(server_node["uptimeSecs"].as_i64().unwrap() >= 0);
    assert!(server_node["workspaceCount"].as_u64().unwrap() >= 1);
    assert!(server_node["totalAgents"].as_i64().unwrap() >= 0);
    assert!(
        server_node["onlineAgents"].as_i64().unwrap()
            <= server_node["totalAgents"].as_i64().unwrap()
    );
    send(
        &app,
        "GET",
        "/server-node",
        Value::Null,
        &member,
        S::FORBIDDEN,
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
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let auth = http::ConsoleAuth::new(
        console.store.clone(),
        "admin",
        "test-admin-password".into(),
        true,
    )
    .await
    .unwrap();
    http::workspace_router(catalog, states, auth, console).0
}

/// Every job and workflow step must name an execution runtime. Tests that only
/// care about other behaviour install this one and reference it from payloads.
fn shell_execution() -> Value {
    json!({"runtimeId":"shell","args":[],"env":{}})
}

async fn install_shell_runtime(app: &Router, headers: &[(&str, &str)]) {
    send(
        app,
        "PUT",
        "/settings/execution-runtimes",
        json!([{"id":"shell","name":"Shell","program":"sh","args":[],"env":{}}]),
        headers,
        StatusCode::OK,
    )
    .await;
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
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default":default,"ops":ops}).to_string(),
        "--agent-token".into(),
        "console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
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
    let defaults = json_body(
        send(
            &app,
            "GET",
            "/webhooks/defaults",
            Value::Null,
            &member,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(defaults["webhooks"], json!([]));
    send(
        &app,
        "PUT",
        "/settings/webhook-defaults",
        json!({"webhookId":null,"events":[]}),
        &member,
        S::FORBIDDEN,
    )
    .await;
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

    let registration = json!({"registration":{"name":"test-node","hostname":"test-host", "os":"linux","arch":"arm64","version":"test","capacity":1},"protocolVersion":2,"capacity":0,"workspaces":[{"workspaceId":"ops"}]});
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
        contact["agentId"].as_str().unwrap()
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

    for method in ["GET", "PUT"] {
        send(
            &app,
            method,
            "/settings/execution-runtimes",
            json!([]),
            &member,
            S::FORBIDDEN,
        )
        .await;
    }
    let runtimes =
        json!([{"id":"python","name":"Python","program":"python3","env":{"MODE":"runtime"}}]);
    send(
        &app,
        "PUT",
        "/settings/execution-runtimes",
        runtimes,
        &admin,
        S::OK,
    )
    .await;
    let options = send(
        &app,
        "GET",
        "/workspaces/ops/execution-runtimes",
        Value::Null,
        &member,
        S::OK,
    )
    .await;
    assert_eq!(
        json_body(options).await,
        json!([{"id":"python","name":"Python"}])
    );
    let runtime_job = json!({"name":"runtime use","command":"echo ok","scheduleKind":"manual",
        "execution":{"runtimeId":"python","args":[],"env":{}}});
    send(
        &app,
        "POST",
        "/workspaces/ops/jobs",
        runtime_job,
        &member,
        S::CREATED,
    )
    .await;
    let runtime_list = json_body(
        send(
            &app,
            "GET",
            "/settings/execution-runtimes",
            Value::Null,
            &admin,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(runtime_list[0]["inUse"], true);
    send(
        &app,
        "PUT",
        "/settings/execution-runtimes",
        json!([]),
        &admin,
        S::BAD_REQUEST,
    )
    .await;

    for method in ["GET", "PUT"] {
        send(
            &app,
            method,
            "/settings/webhooks",
            json!([]),
            &member,
            S::FORBIDDEN,
        )
        .await;
    }
    send(
        &app,
        "GET",
        "/workspaces/default/webhooks",
        Value::Null,
        &member,
        S::NOT_FOUND,
    )
    .await;
    let list = json_body(
        send(
            &app,
            "PUT",
            "/settings/webhooks",
            json!([{"name":"Alerts","url":"https://example.com/hook","headers":{"Authorization":"Bearer test-token","X-Receiver-Key":"receiver-key"}}]),
            &admin,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(list[0]["headers"]["authorization"], "Bearer test-token");
    assert_eq!(list[0]["headers"]["x-receiver-key"], "receiver-key");
    let hook_id = &list[0]["id"];
    assert_eq!(list[0]["inUse"], false);
    send(
        &app,
        "PUT",
        "/settings/webhook-defaults",
        json!({"webhooks":[{"webhookId":hook_id,"events":["started","failed"]}]}),
        &admin,
        S::OK,
    )
    .await;
    let hooks = json_body(
        send(
            &app,
            "GET",
            "/settings/webhooks",
            Value::Null,
            &admin,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(hooks[0]["inUse"], true);
    send(
        &app,
        "PUT",
        "/settings/webhooks",
        json!([]),
        &admin,
        S::BAD_REQUEST,
    )
    .await;
    let defaults = json_body(
        send(
            &app,
            "GET",
            "/webhooks/defaults",
            Value::Null,
            &member,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(defaults["webhooks"][0]["webhookId"], *hook_id);
    assert_eq!(
        defaults["webhooks"][0]["events"],
        json!(["started", "failed"])
    );
    send(
        &app,
        "PUT",
        "/settings/webhook-defaults",
        json!({"webhooks":[{"webhookId":"00000000-0000-0000-0000-000000000000","events":["started"]}]}),
        &admin,
        S::BAD_REQUEST,
    )
    .await;
    send(&app, "PUT", "/settings/webhooks",
        json!([{"name":"Bad","url":"https://example.com/hook","headers":{"Host":"attacker.example"}}]),
        &admin, S::BAD_REQUEST).await;
    let options = json_body(
        send(
            &app,
            "GET",
            "/workspaces/ops/webhooks",
            Value::Null,
            &member,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(options, json!([{"id":hook_id,"name":"Alerts"}]));
    // 旧格式的单渠道通知也能创建，读取时归一为列表。
    let job = json!({"name":"test job","command":"echo ok","scheduleKind":"manual",
        "execution":{"runtimeId":"python","args":[],"env":{}},
        "notification":{"webhookId":hook_id,"events":["failed"]}});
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
    assert_eq!(
        job["notification"],
        json!({"webhooks":[{"webhookId":hook_id,"events":["failed"]}]})
    );
    send(
        &app,
        "PUT",
        "/settings/webhook-defaults",
        json!({"webhookId":null,"events":["started","failed"]}),
        &admin,
        S::OK,
    )
    .await;
    send(
        &app,
        "PUT",
        "/settings/webhooks",
        json!([]),
        &admin,
        S::BAD_REQUEST,
    )
    .await;
    send(
        &app,
        "PUT",
        "/settings/webhook-defaults",
        json!({"webhooks":[{"webhookId":hook_id,"events":["started","failed"]}]}),
        &admin,
        S::OK,
    )
    .await;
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
        "PATCH",
        &detail,
        json!({"notification":{"webhookId":hook_id,"events":[]}}),
        &member,
        S::BAD_REQUEST,
    )
    .await;
    let cleared = json_body(
        send(
            &app,
            "PATCH",
            &detail,
            json!({"notification":null}),
            &member,
            S::OK,
        )
        .await,
    )
    .await;
    assert!(cleared.get("notification").is_none());
    send(
        &app,
        "POST",
        &format!("{detail}/trigger"),
        Value::Null,
        &member,
        S::OK,
    )
    .await;
    send(
        &app,
        "PUT",
        "/settings/webhook-defaults",
        json!({"webhookId":null,"events":["started","failed"]}),
        &admin,
        S::OK,
    )
    .await;
    send(&app, "PUT", "/settings/webhooks", json!([]), &admin, S::OK).await;
    let defaults = json_body(
        send(
            &app,
            "GET",
            "/webhooks/defaults",
            Value::Null,
            &member,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(defaults["webhooks"], json!([]));
}

#[tokio::test]
async fn failure_guard_setting_defaults_to_ten_and_rejects_out_of_range_values() {
    use StatusCode as S;
    let dir = tempfile::tempdir().unwrap();
    let scripts = dir.path().join("scripts");
    std::fs::create_dir(&scripts).unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": scripts}).to_string(),
        "--agent-token".into(),
        "console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin_cookie = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let admin = [("cookie", admin_cookie.as_str())];

    // Shipped default: ten consecutive failed batches trips the guard.
    let settings = json_body(
        send(
            &app,
            "GET",
            "/settings/agent-heartbeat",
            Value::Null,
            &admin,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(settings["autoDisableAfterFailures"], 10);

    for (value, expected) in [(25, S::OK), (100, S::OK), (0, S::OK), (101, S::BAD_REQUEST)] {
        let response = send(
            &app,
            "PUT",
            "/settings/failure-guard",
            json!({"autoDisableAfterFailures":value}),
            &admin,
            expected,
        )
        .await;
        if expected == S::OK {
            assert_eq!(json_body(response).await["autoDisableAfterFailures"], value);
        }
    }
}

#[tokio::test]
async fn bulk_run_deletion_validates_the_target_list() {
    use StatusCode as S;
    let dir = tempfile::tempdir().unwrap();
    let scripts = dir.path().join("scripts");
    std::fs::create_dir(&scripts).unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": scripts}).to_string(),
        "--agent-token".into(),
        "console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin_cookie = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let admin = [("cookie", admin_cookie.as_str())];

    send(
        &app,
        "POST",
        "/runs/delete",
        json!({"ids":[]}),
        &admin,
        S::BAD_REQUEST,
    )
    .await;
    let too_many: Vec<String> = (0..201).map(|_| uuid::Uuid::new_v4().to_string()).collect();
    send(
        &app,
        "POST",
        "/runs/delete",
        json!({"ids":too_many}),
        &admin,
        S::BAD_REQUEST,
    )
    .await;

    // An unknown id is reported instead of failing the whole request.
    let result = json_body(
        send(
            &app,
            "POST",
            "/runs/delete",
            json!({"ids":[uuid::Uuid::new_v4(), uuid::Uuid::new_v4()]}),
            &admin,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(result["deleted"], 0);
    assert_eq!(result["missing"], 2);
    assert_eq!(result["skippedActive"], 0);
}

#[tokio::test]
async fn resident_retry_policy_roundtrip_and_validation() {
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let headers = [
        ("cookie", admin.as_str()),
        ("origin", "http://scheduler.test"),
    ];

    install_shell_runtime(&app, &headers).await;

    // Resident jobs accept a retry policy: maxAttempts 0 means unlimited.
    let job = json_body(
        send(
            &app,
            "POST",
            "/jobs",
            json!({
                "name":"daemon",
                "command":"sleep 30",
                "scheduleKind":"manual",
                "execution":shell_execution(),
                "resident":true,
                "retryPolicy":{"maxAttempts":0,"delaySecs":30,"backoff":"exponential"}
            }),
            &headers,
            S::CREATED,
        )
        .await,
    )
    .await;
    let job_id = job["id"].as_str().unwrap().to_owned();
    assert_eq!(job["retryPolicy"]["maxAttempts"], 0);
    assert_eq!(job["retryPolicy"]["delaySecs"], 30);

    // Null clears the policy; the resident task then stops on failure.
    let updated = json_body(
        send(
            &app,
            "PATCH",
            &format!("/jobs/{job_id}"),
            json!({"retryPolicy":null}),
            &headers,
            S::OK,
        )
        .await,
    )
    .await;
    assert!(updated.get("retryPolicy").is_none());

    // Out-of-range maxAttempts values are rejected.
    for attempts in [1, 11, -1] {
        send(
            &app,
            "PATCH",
            &format!("/jobs/{job_id}"),
            json!({"retryPolicy":{"maxAttempts":attempts,"delaySecs":30,"backoff":"fixed"}}),
            &headers,
            S::BAD_REQUEST,
        )
        .await;
    }

    // A finite cap works for resident tasks too.
    send(
        &app,
        "PATCH",
        &format!("/jobs/{job_id}"),
        json!({"retryPolicy":{"maxAttempts":3,"delaySecs":30,"backoff":"fixed"}}),
        &headers,
        S::OK,
    )
    .await;
    let stored = json_body(
        send(
            &app,
            "GET",
            &format!("/jobs/{job_id}"),
            Value::Null,
            &headers,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(stored["retryPolicy"]["maxAttempts"], 3);
}

#[tokio::test]
async fn job_clone_copies_config_and_stays_disabled() {
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let headers = [
        ("cookie", admin.as_str()),
        ("origin", "http://scheduler.test"),
    ];

    install_shell_runtime(&app, &headers).await;
    let source = json!({
        "name":"nightly-backup",
        "description":"copy me",
        "command":"run-backup.sh",
        "scheduleKind":"cron",
        "scheduleExpr":"0 2 * * *",
        "execution":shell_execution(),
        "labels":{"env":"prod"},
        "timeoutSecs":120,
        "groupName":"Ops",
        "retryPolicy":{"maxAttempts":3,"delaySecs":10,"backoff":"exponential"}
    });
    let source = json_body(send(&app, "POST", "/jobs", source, &headers, S::CREATED).await).await;
    let source_id = source["id"].as_str().unwrap().to_owned();

    // An empty body falls back to "<name> 副本"; the clone starts disabled.
    let cloned = json_body(
        send(
            &app,
            "POST",
            &format!("/jobs/{source_id}/clone"),
            json!({}),
            &headers,
            S::CREATED,
        )
        .await,
    )
    .await;
    assert_eq!(cloned["name"], "nightly-backup 副本");
    assert_eq!(cloned["description"], "copy me");
    assert_eq!(cloned["command"], "run-backup.sh");
    assert_eq!(cloned["scheduleKind"], "cron");
    assert_eq!(cloned["scheduleExpr"], "0 2 * * *");
    assert_eq!(cloned["labels"]["env"], "prod");
    assert_eq!(cloned["timeoutSecs"], 120);
    assert_eq!(cloned["groupName"], "Ops");
    assert_eq!(cloned["retryPolicy"]["maxAttempts"], 3);
    assert_eq!(cloned["enabled"], false);
    assert_ne!(cloned["id"], source_id.as_str());
    assert!(cloned.get("nextRunAt").is_none());

    // A custom name wins over the default suffix.
    let named = json_body(
        send(
            &app,
            "POST",
            &format!("/jobs/{source_id}/clone"),
            json!({"name":"  staging-backup  "}),
            &headers,
            S::CREATED,
        )
        .await,
    )
    .await;
    assert_eq!(named["name"], "staging-backup");

    let jobs = json_body(send(&app, "GET", "/jobs", Value::Null, &headers, S::OK).await).await;
    assert_eq!(jobs.as_array().map(Vec::len), Some(3));

    // Unknown ids still yield 404.
    send(
        &app,
        "POST",
        "/jobs/00000000-0000-0000-0000-000000000000/clone",
        json!({}),
        &headers,
        S::NOT_FOUND,
    )
    .await;
}

#[tokio::test]
async fn jobs_and_steps_must_name_an_execution_runtime() {
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let headers = [
        ("cookie", admin.as_str()),
        ("origin", "http://scheduler.test"),
    ];

    // There is no direct-execution or implicit-shell path: a job without a
    // runtime would fail on every node, so saving one is rejected.
    send(
        &app,
        "POST",
        "/jobs",
        json!({"name":"no-runtime","command":"echo ok","scheduleKind":"manual"}),
        &headers,
        S::BAD_REQUEST,
    )
    .await;
    // A runtime alone is not an entry point either.
    send(
        &app,
        "POST",
        "/jobs",
        json!({"name":"no-entry","scheduleKind":"manual","execution":{"runtimeId":"shell"}}),
        &headers,
        S::BAD_REQUEST,
    )
    .await;
    install_shell_runtime(&app, &headers).await;
    let job = json_body(
        send(
            &app,
            "POST",
            "/jobs",
            json!({"name":"with-runtime","command":"echo ok","scheduleKind":"manual",
                "execution":shell_execution()}),
            &headers,
            S::CREATED,
        )
        .await,
    )
    .await;
    assert_eq!(job["execution"]["runtimeId"], "shell");

    // Workflow steps follow the same rule.
    send(
        &app,
        "POST",
        "/workflows",
        json!({
            "name":"no-runtime dag","scheduleKind":"manual","scheduleExpr":"",
            "enabled":true,
            "steps":[{"name":"only","command":"echo ok","executionMode":"random_one",
                "maxConcurrency":1,"timeoutSecs":300,"dependsOn":[]}]
        }),
        &headers,
        S::BAD_REQUEST,
    )
    .await;
}

#[tokio::test]
async fn job_names_are_unique_among_live_jobs() {
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let headers = [
        ("cookie", admin.as_str()),
        ("origin", "http://scheduler.test"),
    ];
    install_shell_runtime(&app, &headers).await;
    let named = |name: &str| json!({"name": name, "command": "echo ok", "scheduleKind": "manual", "execution": shell_execution()});

    let first =
        json_body(send(&app, "POST", "/jobs", named("alpha"), &headers, S::CREATED).await).await;
    let first_id = first["id"].as_str().unwrap().to_owned();

    // Exact and case-insensitive duplicates are rejected.
    send(&app, "POST", "/jobs", named("alpha"), &headers, S::CONFLICT).await;
    send(&app, "POST", "/jobs", named("ALPHA"), &headers, S::CONFLICT).await;

    // Renaming onto a taken name conflicts; keeping one's own name (any case) is fine.
    send(
        &app,
        "PATCH",
        &format!("/jobs/{first_id}"),
        json!({"name": "beta"}),
        &headers,
        S::OK,
    )
    .await;
    let second =
        json_body(send(&app, "POST", "/jobs", named("gamma"), &headers, S::CREATED).await).await;
    let second_id = second["id"].as_str().unwrap().to_owned();
    send(
        &app,
        "PATCH",
        &format!("/jobs/{second_id}"),
        json!({"name": "beta"}),
        &headers,
        S::CONFLICT,
    )
    .await;
    send(
        &app,
        "PATCH",
        &format!("/jobs/{second_id}"),
        json!({"name": "GAMMA"}),
        &headers,
        S::OK,
    )
    .await;

    // Cloning with an explicit taken name conflicts; the default clone name
    // keeps suffixing ("副本", "副本 2", …) until it is free.
    send(
        &app,
        "POST",
        &format!("/jobs/{first_id}/clone"),
        json!({"name": "GAMMA"}),
        &headers,
        S::CONFLICT,
    )
    .await;
    let cloned = json_body(
        send(
            &app,
            "POST",
            &format!("/jobs/{first_id}/clone"),
            json!({}),
            &headers,
            S::CREATED,
        )
        .await,
    )
    .await;
    assert_eq!(cloned["name"], "beta 副本");
    let cloned_again = json_body(
        send(
            &app,
            "POST",
            &format!("/jobs/{first_id}/clone"),
            json!({}),
            &headers,
            S::CREATED,
        )
        .await,
    )
    .await;
    assert_eq!(cloned_again["name"], "beta 副本 2");
}

#[tokio::test]
async fn job_groups_create_assign_and_delete() {
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let headers = [
        ("cookie", admin.as_str()),
        ("origin", "http://scheduler.test"),
    ];

    let created = send(
        &app,
        "POST",
        "/job-groups",
        json!({"name":"Ops"}),
        &headers,
        S::CREATED,
    )
    .await;
    let group = json_body(created).await;
    let group_id = group["id"].as_str().unwrap().to_owned();
    assert_eq!(group["jobCount"], 0);

    // The unique index is case-insensitive.
    send(
        &app,
        "POST",
        "/job-groups",
        json!({"name":"ops"}),
        &headers,
        S::CONFLICT,
    )
    .await;

    install_shell_runtime(&app, &headers).await;
    // Saving a job with a group name reuses the existing group.
    let job = json!({
        "name":"grouped",
        "command":"echo ok",
        "scheduleKind":"manual",
        "execution":shell_execution(),
        "groupName":"Ops"
    });
    let job = json_body(send(&app, "POST", "/jobs", job, &headers, S::CREATED).await).await;
    assert_eq!(job["groupId"], group_id.as_str());
    assert_eq!(job["groupName"], "Ops");

    let groups =
        json_body(send(&app, "GET", "/job-groups", Value::Null, &headers, S::OK).await).await;
    assert_eq!(groups[0]["jobCount"], 1);

    send(
        &app,
        "DELETE",
        &format!("/job-groups/{group_id}"),
        Value::Null,
        &headers,
        S::CONFLICT,
    )
    .await;
    send(
        &app,
        "DELETE",
        &format!("/job-groups/{group_id}?ungroup=true"),
        Value::Null,
        &headers,
        S::NO_CONTENT,
    )
    .await;

    let job_id = job["id"].as_str().unwrap();
    let job = json_body(
        send(
            &app,
            "GET",
            &format!("/jobs/{job_id}"),
            Value::Null,
            &headers,
            S::OK,
        )
        .await,
    )
    .await;
    assert!(job.get("groupId").is_none());
    assert!(job.get("groupName").is_none());
}

#[tokio::test]
async fn job_groups_validate_names_and_filter_jobs() {
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let headers = [
        ("cookie", admin.as_str()),
        ("origin", "http://scheduler.test"),
    ];

    for name in [json!("   "), json!("x".repeat(51)), json!("bad\nname")] {
        send(
            &app,
            "POST",
            "/job-groups",
            json!({ "name": name }),
            &headers,
            S::BAD_REQUEST,
        )
        .await;
    }

    let group = json_body(
        send(
            &app,
            "POST",
            "/job-groups",
            json!({"name":"Ops"}),
            &headers,
            S::CREATED,
        )
        .await,
    )
    .await;
    let group_id = group["id"].as_str().unwrap().to_owned();

    // Renaming only changes the display name; jobs keep their reference.
    let renamed = json_body(
        send(
            &app,
            "PATCH",
            &format!("/job-groups/{group_id}"),
            json!({"name":"Operations","sortOrder":7}),
            &headers,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(renamed["name"], "Operations");
    assert_eq!(renamed["sortOrder"], 7);

    install_shell_runtime(&app, &headers).await;
    let grouped = json_body(
        send(
            &app,
            "POST",
            "/jobs",
            json!({
                "name":"grouped",
                "command":"echo ok",
                "scheduleKind":"manual",
                "execution":shell_execution(),
                "groupId": group_id
            }),
            &headers,
            S::CREATED,
        )
        .await,
    )
    .await;
    assert_eq!(grouped["groupName"], "Operations");
    send(
        &app,
        "POST",
        "/jobs",
        json!({"name":"loose","command":"echo ok","scheduleKind":"manual","execution":shell_execution()}),
        &headers,
        S::CREATED,
    )
    .await;

    let names = |value: Value| -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|job| job["name"].as_str().unwrap().to_owned())
            .collect()
    };
    // Group names match case-insensitively; an empty value selects ungrouped jobs.
    assert_eq!(
        names(
            json_body(
                send(
                    &app,
                    "GET",
                    "/jobs?group=operations",
                    Value::Null,
                    &headers,
                    S::OK,
                )
                .await,
            )
            .await
        ),
        vec!["grouped"]
    );
    assert_eq!(
        names(
            json_body(send(&app, "GET", "/jobs?group=", Value::Null, &headers, S::OK).await).await
        ),
        vec!["loose"]
    );

    // A group id must exist before a job can reference it.
    send(
        &app,
        "POST",
        "/jobs",
        json!({
            "name":"dangling",
            "command":"echo ok",
            "scheduleKind":"manual",
            "groupId": uuid::Uuid::new_v4().to_string()
        }),
        &headers,
        S::NOT_FOUND,
    )
    .await;
}

#[tokio::test]
async fn scripts_and_directories_can_be_deleted() {
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let headers = [
        ("cookie", admin.as_str()),
        ("origin", "http://scheduler.test"),
    ];

    send(
        &app,
        "POST",
        "/script-directories",
        json!({"name":"deploy"}),
        &headers,
        S::CREATED,
    )
    .await;
    send(
        &app,
        "POST",
        "/scripts",
        json!({"name":"deploy/one.sh"}),
        &headers,
        S::CREATED,
    )
    .await;
    send(
        &app,
        "POST",
        "/scripts",
        json!({"name":"deploy/two.sh"}),
        &headers,
        S::CREATED,
    )
    .await;

    send(
        &app,
        "DELETE",
        "/scripts/deploy/one.sh",
        Value::Null,
        &headers,
        S::NO_CONTENT,
    )
    .await;
    send(
        &app,
        "DELETE",
        "/scripts/deploy/one.sh",
        Value::Null,
        &headers,
        S::NOT_FOUND,
    )
    .await;
    let listing =
        json_body(send(&app, "GET", "/scripts", Value::Null, &headers, S::OK).await).await;
    assert_eq!(listing["items"][0]["name"], "deploy/two.sh");

    send(
        &app,
        "DELETE",
        "/script-directories/deploy",
        Value::Null,
        &headers,
        S::NO_CONTENT,
    )
    .await;
    let listing =
        json_body(send(&app, "GET", "/scripts", Value::Null, &headers, S::OK).await).await;
    assert_eq!(listing["items"], json!([]));
    assert_eq!(listing["directories"], json!([]));
    send(
        &app,
        "DELETE",
        "/script-directories/deploy",
        Value::Null,
        &headers,
        S::NOT_FOUND,
    )
    .await;
}

#[tokio::test]
async fn script_content_is_saved_verbatim() {
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let headers = [
        ("cookie", admin.as_str()),
        ("origin", "http://scheduler.test"),
    ];

    send(
        &app,
        "POST",
        "/scripts",
        json!({"name":"deploy.sh"}),
        &headers,
        S::CREATED,
    )
    .await;

    // Content is not inspected: a detached container is caught after the run
    // (by the container label), not by rejecting the save.
    let content = "#!/bin/sh\ndocker run -d --name api api:latest\n";
    send(
        &app,
        "PUT",
        "/scripts/deploy.sh",
        json!({"content": content}),
        &headers,
        S::OK,
    )
    .await;
    let saved = json_body(
        send(
            &app,
            "GET",
            "/scripts/deploy.sh",
            Value::Null,
            &headers,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(saved["content"], content);
}

#[tokio::test]
async fn scripts_and_directories_can_be_renamed_from_the_console() {
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let headers = [
        ("cookie", admin.as_str()),
        ("origin", "http://scheduler.test"),
    ];

    send(
        &app,
        "POST",
        "/scripts",
        json!({"name":"old.sh"}),
        &headers,
        S::CREATED,
    )
    .await;
    let renamed = send(
        &app,
        "POST",
        "/script-renames",
        json!({"from":"old.sh","to":"new.sh"}),
        &headers,
        S::OK,
    )
    .await;
    assert_eq!(json_body(renamed).await["name"], "new.sh");
    let listing =
        json_body(send(&app, "GET", "/scripts", Value::Null, &headers, S::OK).await).await;
    let names: Vec<&str> = listing["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["new.sh"], "{listing}");

    // Directories keep their contents and report the usual 4xx for bad targets.
    send(
        &app,
        "POST",
        "/script-directories",
        json!({"name":"ops"}),
        &headers,
        S::CREATED,
    )
    .await;
    send(
        &app,
        "POST",
        "/script-renames",
        json!({"from":"ops","to":"ops2"}),
        &headers,
        S::OK,
    )
    .await;
    send(
        &app,
        "POST",
        "/script-renames",
        json!({"from":"new.sh","to":"missing/new.sh"}),
        &headers,
        S::BAD_REQUEST,
    )
    .await;
    send(
        &app,
        "POST",
        "/script-renames",
        json!({"from":"new.sh","to":"ops2"}),
        &headers,
        S::CONFLICT,
    )
    .await;
}

#[tokio::test]
async fn finished_runs_can_be_deleted_but_active_runs_cannot() {
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let console = [
        ("cookie", admin.as_str()),
        ("origin", "http://scheduler.test"),
    ];
    let agent = [("authorization", "Bearer test-console-agent-token")];

    let node = json_body(send(
        &app,
        "POST",
        "/agent/register",
        json!({"name":"runner","hostname":"test","os":"unix","arch":"test","version":"1","capacity":1}),
        &agent,
        S::OK,
    )
    .await).await;
    let agent_id = node["agentId"].as_str().unwrap();

    install_shell_runtime(&app, &console).await;
    let job = json_body(
        send(
            &app,
            "POST",
            "/jobs",
            json!({"name":"history","command":"echo ok","scheduleKind":"manual","execution":shell_execution()}),
            &console,
            S::CREATED,
        )
        .await,
    )
    .await;
    let run = json_body(
        send(
            &app,
            "POST",
            &format!("/jobs/{}/trigger", job["id"].as_str().unwrap()),
            Value::Null,
            &console,
            S::OK,
        )
        .await,
    )
    .await;
    let run_id = run["runId"].as_str().unwrap();

    let active = json_body(
        send(
            &app,
            "DELETE",
            &format!("/runs/{run_id}"),
            Value::Null,
            &console,
            S::CONFLICT,
        )
        .await,
    )
    .await;
    assert!(active["error"]["message"]
        .as_str()
        .unwrap()
        .contains("排队中或运行中的记录不能删除"));

    // Runs carrying an execution runtime are only leased to agents that speak
    // the current protocol, so this node contacts through the batch route.
    let leased = json_body(
        send(
            &app,
            "POST",
            "/agent/contact",
            json!({
                "registration":{"name":"runner","hostname":"test","os":"unix","arch":"test","version":"1","capacity":1},
                "protocolVersion":2,
                "capacity":1,
                "supportsExecutionOptions":true,
                "workspaces":[{"workspaceId":"default"}]
            }),
            &agent,
            S::OK,
        )
        .await,
    )
    .await;
    assert_eq!(leased["workspaces"][0]["tasks"][0]["runId"], run_id);
    send(
        &app,
        "POST",
        "/agent/runs/result",
        json!({"runId":run_id,"agentId":agent_id,"status":"succeeded","exitCode":0,"output":"done"}),
        &agent,
        S::NO_CONTENT,
    )
    .await;

    send(
        &app,
        "DELETE",
        &format!("/runs/{run_id}"),
        Value::Null,
        &console,
        S::NO_CONTENT,
    )
    .await;
    send(
        &app,
        "GET",
        &format!("/runs/{run_id}"),
        Value::Null,
        &console,
        S::NOT_FOUND,
    )
    .await;
    send(
        &app,
        "DELETE",
        &format!("/runs/{run_id}"),
        Value::Null,
        &console,
        S::NOT_FOUND,
    )
    .await;
}

#[tokio::test]
async fn webhook_test_send_validates_destination_and_headers() {
    use StatusCode as S;

    let dir = tempfile::tempdir().unwrap();
    let config = Config::from_argv([
        "cs-server".into(),
        "--scripts-dir".into(),
        json!({"default": dir.path().join("scripts")}).to_string(),
        "--agent-token".into(),
        "test-console-agent-token".into(),
        "--cookie-secure".into(),
        "true".into(),
        "--data-dir".into(),
        dir.path().join("data").display().to_string(),
    ]);
    let app = start_app(config).await;
    let admin = session(&login(&app, "admin", "test-admin-password", S::OK).await);
    let headers = [
        ("cookie", admin.as_str()),
        ("origin", "http://scheduler.test"),
    ];

    let bad_url = json_body(
        send(
            &app,
            "POST",
            "/settings/webhooks/test",
            json!({"url": "http://127.0.0.1:8080/hook"}),
            &headers,
            S::BAD_REQUEST,
        )
        .await,
    )
    .await;
    assert!(bad_url["error"]["message"]
        .as_str()
        .unwrap()
        .contains("公网"));

    let bad_headers = json_body(
        send(
            &app,
            "POST",
            "/settings/webhooks/test",
            json!({"url": "https://hooks.example.com/receiver",
               "headers": {"content-type": "application/json"}}),
            &headers,
            S::BAD_REQUEST,
        )
        .await,
    )
    .await;
    assert!(bad_headers["error"]["message"]
        .as_str()
        .unwrap()
        .contains("不允许自定义"));
}
