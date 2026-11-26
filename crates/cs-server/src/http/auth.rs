use axum::extract::{Request, State};
use axum::http::{header, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::Response;

use crate::error::ApiError;
use crate::state::AppState;

/// Guards agent-only endpoints with a shared bearer token.
pub async fn require_agent_token(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let expected = format!("Bearer {}", state.config.agent_token);
    let provided = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());

    if provided != Some(expected.as_str()) {
        return Err(ApiError::unauthorized(
            "missing or invalid agent token (Authorization: Bearer <token>)",
        ));
    }

    Ok(next.run(request).await)
}

pub async fn require_script_releases(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if !state.config.script_release_enabled {
        return Err(ApiError::not_found("脚本版本发布未启用"));
    }
    // Console mutations are same-origin. Proxies must preserve the public Host header.
    if request.method() == Method::POST {
        ensure_same_origin(&request)?;
    }
    Ok(next.run(request).await)
}

pub async fn require_same_origin(request: Request, next: Next) -> Result<Response, ApiError> {
    ensure_same_origin(&request)?;
    Ok(next.run(request).await)
}

pub(super) fn ensure_same_origin(request: &Request) -> Result<(), ApiError> {
    if let Some(origin) = request.headers().get(header::ORIGIN) {
        let origin = origin
            .to_str()
            .ok()
            .and_then(|value| value.parse::<Uri>().ok());
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|value| value.to_str().ok());
        if !origin.as_ref().is_some_and(|uri| {
            matches!(uri.scheme_str(), Some("http" | "https"))
                && uri
                    .authority()
                    .zip(host)
                    .is_some_and(|(authority, host)| authority.as_str().eq_ignore_ascii_case(host))
        }) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "forbidden",
                "不允许跨站修改控制台数据",
            ));
        }
    }
    Ok(())
}
