use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::Router;
use cs_server::http::ConsoleAuth;
use cs_server::Store;
use tower::ServiceExt;

const PASSWORD: &str = "integration-test-password";

pub async fn auth(store: &Store) -> ConsoleAuth {
    ConsoleAuth::new(store.clone(), "admin", PASSWORD.into(), false)
        .await
        .unwrap()
}

pub async fn authenticated(app: Router) -> Router {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                // Fixtures use cookie_secure=true; make the login look like it
                // arrived through an HTTPS reverse proxy.
                .header("x-forwarded-proto", "https")
                .body(Body::from(
                    serde_json::json!({"username":"admin","password":PASSWORD}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let cookie = HeaderValue::from_str(cookie).unwrap();
    app.layer(middleware::from_fn(move |mut req: Request, next: Next| {
        let cookie = cookie.clone();
        async move {
            req.headers_mut().insert(header::COOKIE, cookie);
            next.run(req).await
        }
    }))
}
