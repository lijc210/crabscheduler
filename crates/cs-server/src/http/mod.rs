pub mod agent_api;
pub mod agents;
pub mod auth;
pub mod dashboard;
pub mod jobs;
pub mod runs;
mod script_releases;
pub mod scripts;

use axum::extract::State;
use axum::routing::{delete, get, post};
use axum::{middleware, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::error::ApiError;
use crate::state::AppState;

use self::agent_api::{heartbeat, poll, register, submit_result};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PaginationQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

/// Clamp pagination parameters to a sane range.
pub fn resolve_pagination(query: &PaginationQuery) -> (i64, i64) {
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0).max(0);
    (limit, offset)
}

/// Build the complete application router.
pub fn router(state: AppState) -> Router {
    let agent_routes = Router::new()
        .route("/agent/register", post(register))
        .route("/agent/heartbeat", post(heartbeat))
        .route("/agent/poll", post(poll))
        .route("/agent/runs/result", post(submit_result))
        .route(
            "/agent/script-releases/{commit}",
            get(script_releases::manifest),
        )
        .route(
            "/agent/script-releases/{commit}/blobs/{hash}",
            get(script_releases::blob),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_agent_token,
        ));

    let release_routes = Router::new()
        .route(
            "/script-releases",
            get(script_releases::history).post(script_releases::publish),
        )
        .route(
            "/script-commits",
            get(script_releases::changes).post(script_releases::commit),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_script_releases,
        ));

    let api = Router::new()
        .route("/health", get(health))
        .route("/dashboard/summary", get(dashboard::summary))
        .route("/jobs", get(jobs::list).post(jobs::create))
        .route(
            "/jobs/{id}",
            get(jobs::get_one).patch(jobs::update).delete(jobs::remove),
        )
        .route("/jobs/{id}/trigger", post(jobs::trigger))
        .route("/jobs/{id}/schedule-preview", get(jobs::schedule_preview))
        .route("/jobs/{id}/runs", get(jobs::runs))
        .route("/runs", get(runs::list))
        .route("/runs/{id}", get(runs::get_one))
        .route("/scripts", get(scripts::list).post(scripts::create))
        .route("/script-directories", post(scripts::create_directory))
        .route(
            "/scripts/{*name}",
            get(scripts::get_one).put(scripts::update),
        )
        .route("/agents", get(agents::list))
        .route("/agents/{id}", delete(agents::remove))
        .merge(agent_routes)
        .merge(release_routes)
        // Unknown API paths must not fall through to the SPA index.html.
        .fallback(api_not_found)
        .with_state(state.clone());

    let mut app = Router::new()
        .nest("/api/v1", api)
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http());

    let index = state.config.web_dir.join("index.html");
    if index.is_file() {
        // Any unmatched path is handed to the SPA so client-side routes such as
        // `/jobs` load the Vue app instead of returning 404.
        app = app
            .fallback_service(ServeDir::new(&state.config.web_dir).fallback(ServeFile::new(index)));
    } else {
        app = app.route("/", get(root_hint));
    }

    app
}

async fn health(State(state): State<AppState>) -> Json<Value> {
    let uptime = chrono::Utc::now()
        .signed_duration_since(state.started_at)
        .num_seconds();
    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "uptimeSecs": uptime,
    }))
}

async fn api_not_found() -> ApiError {
    ApiError::not_found("API endpoint not found")
}

async fn root_hint() -> &'static str {
    "crabscheduler API is running.\n\
     Build the web UI with `cd web && npm install && npm run build`, \
     or run `npm run dev` and open http://localhost:5173.\n"
}
