pub mod agent_api;
pub mod agents;
pub mod auth;
pub(crate) mod console;
pub mod dashboard;
pub(crate) mod execution_runtimes;
pub mod job_groups;
pub mod jobs;
pub mod logs;
mod openapi;
pub mod runs;
pub(crate) mod script_releases;
pub mod scripts;
pub(crate) mod settings;
pub(crate) mod webhook_settings;
pub mod workflows;

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::routing::{delete, get, patch, post, put};
use axum::{middleware, Extension, Json, Router};
use cs_core::api::{WorkspaceCatalog, MAX_AGENT_BATCH_BYTES};
use serde::Deserialize;
use serde_json::{json, Value};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;
use utoipa_swagger_ui::SwaggerUi;

use crate::backups::{BackupKind, BackupService};
use crate::error::ApiError;
use crate::state::AppState;
use crate::workspaces::Workspaces;

use self::agent_api::{heartbeat, poll, register, submit_result};
pub use self::console::ConsoleAuth;

#[derive(Debug, Clone, Default, Deserialize, utoipa::IntoParams)]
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
pub fn router(state: AppState, console: ConsoleAuth) -> Router {
    let states = Workspaces::from([("default".into(), state)]);
    workspace_router(
        crate::workspaces::catalog("default".into(), &states),
        states,
        console,
    )
}

fn scoped_api(state: AppState, legacy: bool, console: ConsoleAuth, workspace_id: String) -> Router {
    let mut agent_routes = Router::new()
        .route(
            "/agent/script-releases/{commit}",
            get(script_releases::manifest),
        )
        .route(
            "/agent/script-releases/{commit}/blobs/{hash}",
            get(script_releases::blob),
        );
    if legacy {
        agent_routes = agent_routes
            .route("/agent/register", post(register))
            .route("/agent/heartbeat", post(heartbeat))
            .route("/agent/poll", post(poll))
            .route("/agent/runs/result", post(submit_result));
    }
    let agent_routes = agent_routes.route_layer(middleware::from_fn_with_state(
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
        );

    Router::new()
        .route("/dashboard/summary", get(dashboard::summary))
        .route("/jobs", get(jobs::list).post(jobs::create))
        .route(
            "/job-groups",
            get(job_groups::list).post(job_groups::create),
        )
        .route(
            "/job-groups/{id}",
            patch(job_groups::update).delete(job_groups::remove),
        )
        .route("/execution-runtimes", get(execution_runtimes::options))
        .route("/webhooks", get(webhook_settings::options))
        .route(
            "/jobs/{id}",
            get(jobs::get_one).patch(jobs::update).delete(jobs::remove),
        )
        .route("/jobs/{id}/trigger", post(jobs::trigger))
        .route("/jobs/{id}/clone", post(jobs::clone_job))
        .route("/jobs/{id}/schedule-preview", get(jobs::schedule_preview))
        .route("/jobs/{id}/runs", get(jobs::runs))
        .route("/workflows", get(workflows::list).post(workflows::create))
        .route(
            "/workflows/{id}",
            get(workflows::get_one)
                .put(workflows::update)
                .delete(workflows::remove),
        )
        .route("/workflows/{id}/enabled", patch(workflows::set_enabled))
        .route(
            "/workflows/{id}/schedule-preview",
            get(workflows::schedule_preview),
        )
        .route("/workflows/{id}/trigger", post(workflows::trigger))
        .route("/workflow-runs", get(workflows::list_runs))
        .route(
            "/workflow-runs/{id}",
            get(workflows::get_run).delete(workflows::remove_run),
        )
        .route("/runs", get(runs::list))
        .route("/runs/delete", post(runs::remove_many))
        .route("/runs/{id}", get(runs::get_one).delete(runs::remove))
        .route("/runs/{id}/logs", get(runs::logs))
        .route("/scripts", get(scripts::list).post(scripts::create))
        .route("/script-directories", post(scripts::create_directory))
        .route(
            "/script-directories/{*name}",
            delete(scripts::remove_directory),
        )
        .route(
            "/scripts/{*name}",
            get(scripts::get_one)
                .put(scripts::update)
                .delete(scripts::remove),
        )
        .route("/agents", get(agents::list))
        .route("/agents/heartbeat-policy", get(agents::heartbeat_policy))
        .route("/agents/{id}/logs", get(agents::logs))
        .route(
            "/agents/{id}/logs/watch",
            axum::routing::delete(agents::unwatch_logs),
        )
        .route(
            "/agents/{id}/capacity",
            put(agents::update_capacity)
                .layer(DefaultBodyLimit::max(4096))
                .layer(middleware::from_fn(console::require_admin)),
        )
        .route(
            "/agents/{id}",
            delete(agents::retire)
                .merge(axum::routing::patch(agents::update).layer(DefaultBodyLimit::max(4096)))
                .layer(middleware::from_fn(console::require_admin)),
        )
        .merge(release_routes)
        .route_layer(middleware::from_fn_with_state(
            (console, workspace_id),
            console::require_workspace,
        ))
        .merge(agent_routes)
        .with_state(state)
}

pub fn workspace_router(
    catalog: WorkspaceCatalog,
    states: Workspaces,
    console: ConsoleAuth,
) -> Router {
    let default = states[&catalog.default_id].clone();
    let states = Arc::new(states);
    let batch = agent_api::BatchState {
        default_id: catalog.default_id.clone(),
        states: states.clone(),
    };
    let account_routes = Router::new()
        .route(
            "/auth/login",
            post(console::login).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/auth/logout", post(console::logout))
        .route_layer(middleware::from_fn(auth::require_same_origin))
        .route("/auth/me", get(console::me))
        .with_state(console.clone());
    let user_routes = Router::new()
        .route("/users", get(console::users).post(console::create))
        .route(
            "/users/{username}",
            axum::routing::patch(console::update).delete(console::remove),
        )
        .layer(DefaultBodyLimit::max(64 * 1024))
        .route_layer(middleware::from_fn(console::require_admin))
        .with_state(console.clone());
    let backup_service = BackupService::new(
        (*states).clone(),
        &catalog.default_id,
        default.config.backup_dir.clone(),
        console.clone(),
    );
    let backup_routes = Router::new()
        .route(
            "/backups/policy",
            get(backup_policy).merge(
                put(save_backup_policy).layer(middleware::from_fn(auth::require_same_origin)),
            ),
        )
        .route(
            "/backups/{kind}",
            get(list_backups)
                .merge(post(create_backup).layer(middleware::from_fn(auth::require_same_origin)))
                .layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route(
            "/backups/bundle",
            post(create_backup_bundle)
                .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
                .layer(middleware::from_fn(auth::require_same_origin)),
        )
        .route("/backups/{kind}/{id}", get(read_backup))
        .route(
            "/backups/{kind}/restore",
            post(restore_backup)
                .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
                .layer(middleware::from_fn(auth::require_same_origin)),
        )
        .layer(middleware::from_fn(console::require_admin))
        .with_state(backup_service);
    let console_routes = Router::new()
        .route(
            "/webhooks/defaults",
            get(webhook_settings::get_defaults).with_state(default.clone()),
        )
        .route(
            "/settings/webhooks",
            get(webhook_settings::list)
                .put(webhook_settings::save)
                .layer(DefaultBodyLimit::max(256 * 1024))
                .layer(middleware::from_fn(console::require_admin))
                .with_state(default.clone()),
        )
        .route(
            "/settings/webhooks/test",
            post(webhook_settings::test)
                .layer(DefaultBodyLimit::max(64 * 1024))
                .layer(middleware::from_fn(console::require_admin))
                .with_state(default.clone()),
        )
        .route(
            "/settings/webhook-defaults",
            put(webhook_settings::save_defaults)
                .layer(middleware::from_fn(auth::require_same_origin))
                .layer(middleware::from_fn(console::require_admin))
                .with_state(default.clone()),
        )
        .route(
            "/settings/execution-runtimes",
            get(execution_runtimes::list)
                .put(execution_runtimes::save)
                .layer(DefaultBodyLimit::max(256 * 1024))
                .layer(middleware::from_fn(console::require_admin))
                .with_state(default.clone()),
        )
        .route(
            "/settings/agent-heartbeat",
            get(settings::get)
                .merge(put(settings::update).layer(middleware::from_fn(auth::require_same_origin)))
                .with_state(default.clone()),
        )
        .route(
            "/settings/log-capture",
            put(settings::update_log_capture)
                .layer(middleware::from_fn(auth::require_same_origin))
                .with_state(default.clone()),
        )
        .route("/workspaces", get(console::workspaces))
        .route(
            "/logs",
            get(logs::list)
                .layer(middleware::from_fn(console::require_admin))
                .with_state(default.clone()),
        )
        .route(
            "/server-node",
            get(logs::node)
                .layer(middleware::from_fn(console::require_admin))
                .with_state(default.clone()),
        )
        .route(
            "/user-agent-options",
            get(console::agent_access_options).layer(middleware::from_fn(console::require_admin)),
        )
        .route(
            "/settings/retention",
            put(settings::update_retention).with_state(default.clone()),
        )
        .route(
            "/settings/failure-guard",
            put(settings::update_failure_guard)
                .layer(middleware::from_fn(auth::require_same_origin))
                .with_state(default.clone()),
        )
        .route(
            "/settings/script-filters",
            get(settings::get_script_filters)
                .merge(
                    put(settings::update_script_filters)
                        .layer(middleware::from_fn(auth::require_same_origin)),
                )
                .with_state(default.clone()),
        )
        .merge(user_routes)
        .merge(backup_routes)
        .route_layer(middleware::from_fn_with_state(
            console.clone(),
            console::require_console,
        ))
        .layer(Extension(Arc::new(catalog)))
        .layer(Extension(states.clone()));
    let mut api = scoped_api(
        default.clone(),
        true,
        console.clone(),
        batch.default_id.clone(),
    )
    .layer(Extension(states.clone()))
    .merge(console_routes)
    .merge(account_routes)
    .route("/health", get(health).with_state(default.clone()))
    .merge(
        Router::new()
            .route("/agent/workspaces", get(agent_api::workspace_ids))
            .route(
                "/agent/contact",
                post(agent_api::contact).layer(DefaultBodyLimit::max(MAX_AGENT_BATCH_BYTES)),
            )
            .route(
                "/agent/logs",
                post(agent_api::push_logs).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
            )
            .route(
                "/agent/run-logs",
                post(agent_api::push_run_logs).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
            )
            .route_layer(middleware::from_fn_with_state(
                default.clone(),
                auth::require_agent_token,
            ))
            .with_state(batch.clone()),
    );
    for (id, state) in batch.states.iter() {
        api = api.nest(
            &format!("/workspaces/{id}"),
            scoped_api(state.clone(), false, console.clone(), id.clone())
                .layer(Extension(batch.states.clone())),
        );
    }

    let mut app = Router::new()
        // Unknown API paths must not fall through to the SPA index.html.
        .nest(
            "/api",
            Router::new().nest("/v1", api).fallback(api_not_found),
        )
        .merge(SwaggerUi::new("/doc").url("/api-docs/openapi.json", openapi::document()))
        .layer(TraceLayer::new_for_http());

    let index = default.config.web_dir.join("index.html");
    if index.is_file() {
        // Any unmatched path is handed to the SPA so client-side routes such as
        // `/jobs` load the Vue app instead of returning 404.
        app = app.fallback_service(
            ServeDir::new(&default.config.web_dir).fallback(ServeFile::new(index)),
        );
    } else {
        app = app.route("/", get(root_hint));
    }

    app
}

#[utoipa::path(
    get,
    path = "/api/v1/health",
    tag = "Console",
    responses((status = 200, description = "Service health", body = Value))
)]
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

async fn backup_policy(
    State(backups): State<BackupService>,
) -> Result<Json<crate::backups::BackupPolicy>, ApiError> {
    Ok(Json(backups.policy().await?))
}

async fn save_backup_policy(
    State(backups): State<BackupService>,
    Json(policy): Json<crate::backups::BackupPolicy>,
) -> Result<Json<crate::backups::BackupPolicy>, ApiError> {
    Ok(Json(backups.save_policy(policy).await?))
}

async fn list_backups(
    State(backups): State<BackupService>,
    Path(kind): Path<String>,
) -> Result<Json<Vec<crate::backups::BackupEntry>>, ApiError> {
    let kind = kind.parse::<BackupKind>()?;
    Ok(Json(backups.list(kind).await?))
}

async fn create_backup(
    State(backups): State<BackupService>,
    Path(kind): Path<String>,
) -> Result<Json<crate::backups::BackupEntry>, ApiError> {
    let kind = kind.parse::<BackupKind>()?;
    Ok(Json(backups.create(kind).await?))
}

async fn create_backup_bundle(
    State(backups): State<BackupService>,
) -> Result<Json<crate::backups::BackupFile>, ApiError> {
    Ok(Json(backups.bundle().await?))
}

async fn read_backup(
    State(backups): State<BackupService>,
    Path((kind, id)): Path<(String, String)>,
) -> Result<Json<crate::backups::BackupFile>, ApiError> {
    let kind = kind.parse::<BackupKind>()?;
    Ok(Json(backups.read(kind, &id).await?))
}

async fn restore_backup(
    State(backups): State<BackupService>,
    Path(kind): Path<String>,
    Json(request): Json<crate::backups::RestoreRequest>,
) -> Result<Json<crate::backups::RestoreResult>, ApiError> {
    let kind = kind.parse::<BackupKind>()?;
    Ok(Json(backups.restore(kind, request).await?))
}

async fn root_hint() -> &'static str {
    "crabscheduler API is running.\n\
     Build the web UI with `cd web && npm install && npm run build`, \
     or run `npm run dev` and open http://localhost:5173.\n"
}
