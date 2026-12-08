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
pub(crate) mod security;
pub(crate) mod settings;
pub(crate) mod webhook_deliveries;
pub(crate) mod webhook_settings;
pub mod workflows;

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, OriginalUri, Path, State};
use axum::http::{header, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::{any, delete, get, patch, post, put};
use axum::{
    http::{Request, Uri},
    middleware, Extension, Json, Router,
};
use cs_core::api::{
    CreateWorkspaceRequest, UpdateWorkspaceRequest, WorkspaceCatalog, WorkspaceInfo,
    MAX_AGENT_BATCH_BYTES,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tower::{ServiceBuilder, ServiceExt};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;
use utoipa_swagger_ui::SwaggerUi;

use crate::backups::{BackupKind, BackupService};
use crate::error::ApiError;
use crate::state::AppState;
use crate::workspaces::{WorkspaceManager, WorkspaceRegistry, Workspaces};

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
    let info = WorkspaceInfo {
        id: 1,
        name: "default".into(),
        script_root: state
            .config
            .scripts_dir
            .as_ref()
            .map(|root| root.to_string_lossy().into_owned())
            .unwrap_or_default(),
        is_default: true,
        created_at: chrono::Utc::now(),
    };
    let states = Workspaces::from([("default".into(), state.clone())]);
    workspace_router(
        crate::workspaces::catalog(Some("default".into()), &states, vec![info]),
        states,
        console,
        state,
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
        // 回调记录带请求头与请求体（可能含接收端密钥），只对管理员开放。
        .route(
            "/webhook-deliveries",
            get(webhook_deliveries::list).layer(middleware::from_fn(console::require_admin)),
        )
        .route(
            "/webhook-deliveries/{id}",
            get(webhook_deliveries::get_one).layer(middleware::from_fn(console::require_admin)),
        )
        .route("/scripts", get(scripts::list).post(scripts::create))
        .route("/script-directories", post(scripts::create_directory))
        .route("/script-renames", post(scripts::rename))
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

#[derive(Clone)]
struct WorkspaceDispatch {
    registry: WorkspaceRegistry,
    console: ConsoleAuth,
}

/// Serve any workspace-specific route from the current registry.
///
/// Axum cannot choose a router state from a path parameter, so the wildcard
/// handler rebuilds the small per-workspace router once per request. This is
/// what lets an administrator add a space at runtime without a restart.
async fn workspace_dispatch(
    Extension(dispatch): Extension<WorkspaceDispatch>,
    OriginalUri(original): OriginalUri,
    Path((workspace_id, _matched_path)): Path<(String, String)>,
    request: Request<axum::body::Body>,
) -> Result<axum::response::Response, ApiError> {
    dispatch_workspace(dispatch, original, workspace_id, request).await
}

async fn workspace_dispatch_root(
    Extension(dispatch): Extension<WorkspaceDispatch>,
    OriginalUri(original): OriginalUri,
    Path(workspace_id): Path<String>,
    request: Request<axum::body::Body>,
) -> Result<axum::response::Response, ApiError> {
    dispatch_workspace(dispatch, original, workspace_id, request).await
}

async fn dispatch_workspace(
    dispatch: WorkspaceDispatch,
    original: Uri,
    workspace_id: String,
    request: Request<axum::body::Body>,
) -> Result<axum::response::Response, ApiError> {
    let Some(state) = dispatch.registry.get(&workspace_id).await else {
        return Err(ApiError::not_found("工作空间不存在"));
    };
    let path = original.path();
    let marker = "/workspaces/";
    let relative = path
        .find(marker)
        .and_then(|start| {
            let rest = &path[start + marker.len()..];
            rest.find('/').map(|end| &rest[end..])
        })
        .filter(|relative| relative.starts_with('/'))
        .unwrap_or("/");
    let query = original
        .path_and_query()
        .and_then(|value| value.query())
        .map(|query| format!("?{query}"))
        .unwrap_or_default();
    let uri: Uri = format!("{relative}{query}")
        .parse()
        .map_err(|err| ApiError::internal(format!("invalid workspace request URI: {err}")))?;
    let mut request = request;
    *request.uri_mut() = uri;
    // The outer wildcard route stores its own path parameters in extensions.
    // Inner handlers expect the parameters of the rewritten URI instead.
    request.extensions_mut().clear();
    let inner = scoped_api(state, false, dispatch.console, workspace_id.clone())
        .layer(Extension(dispatch.registry.clone()));
    Ok(inner
        .oneshot(request)
        .await
        .expect("workspace router is infallible"))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/workspaces",
    tag = "Console",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "All workspaces", body = [WorkspaceInfo]))
)]
async fn list_workspaces(State(manager): State<WorkspaceManager>) -> Json<Vec<WorkspaceInfo>> {
    Json(manager.registry.infos().await)
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/workspaces",
    tag = "Console",
    security(("ConsoleSession" = [])),
    request_body = CreateWorkspaceRequest,
    responses(
        (status = 200, description = "Created workspace", body = WorkspaceInfo),
        (status = 400, description = "Invalid workspace or missing script directory"),
        (status = 409, description = "Workspace already exists")
    )
)]
async fn create_workspace(
    State(manager): State<WorkspaceManager>,
    Json(request): Json<CreateWorkspaceRequest>,
) -> Result<Json<WorkspaceInfo>, ApiError> {
    Ok(Json(manager.create(request).await?))
}

#[utoipa::path(
    put,
    path = "/api/v1/admin/workspaces/{name}",
    tag = "Console",
    security(("ConsoleSession" = [])),
    request_body = UpdateWorkspaceRequest,
    params(("name" = String, Path, description = "Current workspace name")),
    responses(
        (status = 200, description = "Updated workspace", body = WorkspaceInfo),
        (status = 400, description = "Invalid name or missing script directory"),
        (status = 404, description = "Workspace not found"),
        (status = 409, description = "Name or directory already in use")
    )
)]
async fn update_workspace(
    State(manager): State<WorkspaceManager>,
    Path(name): Path<String>,
    Json(request): Json<UpdateWorkspaceRequest>,
) -> Result<Json<WorkspaceInfo>, ApiError> {
    Ok(Json(manager.update(&name, request).await?))
}

pub fn workspace_router(
    catalog: WorkspaceCatalog,
    states: Workspaces,
    console: ConsoleAuth,
    console_state: AppState,
) -> Router {
    // Console/health/agent-auth routes run on this state. It is the default
    // workspace's state once one exists; on a fresh installation it is a
    // workspace-less state backed by the primary database.
    let default = console_state;
    let has_workspace = catalog.default_id.is_some();
    let manager = WorkspaceManager::new(default.clone(), &catalog, &states);
    let registry = manager.registry.clone();
    let states = Arc::new(states);
    let batch = agent_api::BatchState {
        default_id: catalog.default_id.clone().unwrap_or_default(),
        states: states.clone(),
        registry: registry.clone(),
    };
    // 会话 Cookie 与传输层是否匹配，所有控制台路由共用一份判断。
    let posture = security::SecurityPosture::new(&default.config);
    let account_routes = Router::new()
        .route(
            "/auth/login",
            post(console::login)
                .layer(DefaultBodyLimit::max(4096))
                // 只拦登录：这里拒绝后网页登录框能直接显示原因，其他控制台接口保持原有 401 语义。
                .layer(middleware::from_fn_with_state(
                    posture,
                    security::require_secure_login,
                )),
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
        default.clone(),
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
            "/admin/workspaces",
            get(list_workspaces)
                .merge(
                    post(create_workspace)
                        .layer(DefaultBodyLimit::max(16 * 1024))
                        .layer(middleware::from_fn(auth::require_same_origin)),
                )
                .layer(middleware::from_fn(console::require_admin))
                .with_state(manager.clone()),
        )
        .route(
            "/admin/workspaces/{name}",
            put(update_workspace)
                .layer(DefaultBodyLimit::max(16 * 1024))
                .layer(middleware::from_fn(auth::require_same_origin))
                .layer(middleware::from_fn(console::require_admin))
                .with_state(manager.clone()),
        )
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
        .layer(Extension(registry.clone()));
    let mut api = Router::new()
        .merge(console_routes)
        .merge(account_routes)
        .route("/health", get(health).with_state(default.clone()))
        // 公开：登录页要靠它说明"为什么登录不生效"，且它本身不属于会话接口。
        .route("/security", get(security::status).with_state(posture));
    if has_workspace {
        // 未带空间前缀的 legacy 业务路由都指向默认空间，只在启动时存在默认空间的情况下注册。
        // Agent 的 legacy 单空间接口不在这里，它们按请求解析默认空间（见下），
        // 所以在空安装上创建空间后 agent 无需重启即可注册。
        api = api.merge(
            scoped_api(
                default.clone(),
                false,
                console.clone(),
                batch.default_id.clone(),
            )
            .layer(Extension(registry.clone())),
        );
    }
    // Agent 批量协议与 legacy 单空间接口始终注册：它们按请求从 registry 取当前空间，
    // 空安装上创建空间后无需重启服务端；还没有空间时返回 409 而不是 404。
    api = api.merge(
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
    api = api.merge(
        Router::new()
            .route("/agent/register", post(agent_api::legacy_register))
            .route("/agent/heartbeat", post(agent_api::legacy_heartbeat))
            .route("/agent/poll", post(agent_api::legacy_poll))
            .route("/agent/runs/result", post(agent_api::legacy_submit_result))
            .route_layer(middleware::from_fn_with_state(
                default.clone(),
                auth::require_agent_token,
            ))
            .with_state(agent_api::LegacyState {
                registry: registry.clone(),
            }),
    );
    let dispatch = WorkspaceDispatch {
        registry: registry.clone(),
        console: console.clone(),
    };
    api = api
        .route(
            "/workspaces/{workspace_id}",
            any(workspace_dispatch_root).layer(Extension(dispatch.clone())),
        )
        .route(
            "/workspaces/{workspace_id}/{*path}",
            any(workspace_dispatch).layer(Extension(dispatch)),
        );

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
        //
        // `/assets/*` is deliberately excluded from that fallback: when a build
        // artifact is missing, serving `index.html` makes the browser receive
        // HTML for a `<script type="module">` request, which fails strict MIME
        // checking and surfaces as "Failed to fetch dynamically imported
        // module". Returning a real 404 keeps the failure diagnosable.
        app = app
            .route_service(
                "/assets/{*path}",
                ServiceBuilder::new()
                    .layer(middleware::from_fn(hashed_asset_cache))
                    .service(ServeDir::new(&default.config.web_dir)),
            )
            .fallback_service(
                ServiceBuilder::new()
                    .layer(middleware::from_fn(spa_cache))
                    .service(
                        ServeDir::new(&default.config.web_dir).fallback(ServeFile::new(index)),
                    ),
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

/// Vite writes content-hashed filenames under `/assets`, so a given URL never
/// changes content and can be cached indefinitely.
async fn hashed_asset_cache(request: Request<axum::body::Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    // Never let a transient miss stick: only successful responses are immutable.
    if response.status().is_success() {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
    }
    response
}

/// `index.html` must be revalidated on every navigation. Without an explicit
/// header the browser caches it heuristically and keeps requesting chunks from
/// an older build that the server has already replaced.
async fn spa_cache(request: Request<axum::body::Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    if response.status().is_success() {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    response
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
