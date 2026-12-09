//! Static bundle serving.
//!
//! A missing build artifact must surface as a real 404. Falling back to
//! `index.html` hands the browser HTML for a `<script type="module">` request,
//! which fails strict MIME checking and hides the actual problem behind
//! "Failed to fetch dynamically imported module".

use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use axum::Router;
use cs_server::{http, workspaces, Config};
use tower::ServiceExt;

const INDEX_HTML: &str = "<!doctype html><div id=\"app\"></div>";
const ASSET_JS: &str = "console.log('ok')\n";

async fn app_with_bundle() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let web = dir.path().join("web");
    std::fs::create_dir_all(web.join("assets")).unwrap();
    std::fs::write(web.join("index.html"), INDEX_HTML).unwrap();
    std::fs::write(web.join("assets/index-abc123.js"), ASSET_JS).unwrap();

    let config = Config::from_argv([
        "cs-server".to_owned(),
        "--env".to_owned(),
        "production".to_owned(),
        "--scripts-dir".to_owned(),
        serde_json::json!({ "default": dir.path().join("scripts") }).to_string(),
        "--agent-token".to_owned(),
        "static-asset-test-token".to_owned(),
        "--web-dir".to_owned(),
        web.display().to_string(),
        "--data-dir".to_owned(),
        dir.path().join("data").display().to_string(),
    ]);
    let (catalog, states, console) = workspaces::load(config).await.unwrap();
    let auth = http::ConsoleAuth::new(
        console.store.clone(),
        "admin",
        "static-asset-password".into(),
        false,
    )
    .await
    .unwrap();
    let app = http::workspace_router(catalog, states, auth, console).0;
    (dir, app)
}

async fn get(app: &Router, uri: &str) -> (StatusCode, Option<String>, Vec<u8>) {
    let response = app
        .clone()
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let cache = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, cache, body)
}

#[tokio::test]
async fn missing_asset_is_a_404_and_never_the_spa_shell() {
    let (_dir, app) = app_with_bundle().await;
    let (status, cache, body) = get(&app, "/assets/index-gone.js").await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(
        !String::from_utf8_lossy(&body).contains("<!doctype html>"),
        "a missing asset must not be answered with index.html"
    );
    // A miss must not be cached, otherwise a later deploy keeps serving it.
    assert_eq!(cache, None);
}

#[tokio::test]
async fn hashed_asset_is_cacheable_forever() {
    let (_dir, app) = app_with_bundle().await;
    let (status, cache, body) = get(&app, "/assets/index-abc123.js").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        cache.as_deref(),
        Some("public, max-age=31536000, immutable")
    );
    assert_eq!(body, ASSET_JS.as_bytes());
}

#[tokio::test]
async fn spa_routes_serve_revalidated_html() {
    let (_dir, app) = app_with_bundle().await;
    for uri in ["/", "/jobs"] {
        let (status, cache, body) = get(&app, uri).await;

        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(cache.as_deref(), Some("no-cache"), "{uri}");
        assert!(
            String::from_utf8_lossy(&body).contains("<!doctype html>"),
            "{uri} should be answered with the SPA shell"
        );
    }
}

#[tokio::test]
async fn unknown_api_paths_stay_json_404() {
    let (_dir, app) = app_with_bundle().await;
    let (status, cache, body) = get(&app, "/api/v1/does-not-exist").await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(cache, None);
    assert!(
        serde_json::from_slice::<serde_json::Value>(&body).is_ok(),
        "API 404s must stay JSON"
    );
}
