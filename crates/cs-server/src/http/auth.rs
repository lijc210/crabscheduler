use axum::extract::{Request, State};
use axum::http::header::AUTHORIZATION;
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
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok());

    if provided != Some(expected.as_str()) {
        return Err(ApiError::unauthorized(
            "missing or invalid agent token (Authorization: Bearer <token>)",
        ));
    }

    Ok(next.run(request).await)
}
