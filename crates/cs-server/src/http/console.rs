use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::{Path, Request, State};
use axum::http::{header, uri::Authority, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use cs_core::api::{
    AgentAccessOption, AgentAccessOptions, AgentLabelGrant, ConsoleIdentity, ConsoleUser,
};
use cs_core::{release::sha256, CsError};
use serde::Deserialize;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::workspaces::WorkspaceRegistry;
use crate::{error::ApiError, Store};

const COOKIE: &str = "cs_session";
const SESSION_SECS: u64 = 8 * 60 * 60;
const MAX_SESSIONS: usize = 4096;
const LOGIN_WINDOW: Duration = Duration::from_secs(60);
const LOGIN_LIMIT: usize = 30;

#[derive(Clone)]
pub struct ConsoleAuth(Arc<Inner>);

struct Inner {
    admin: String,
    admin_hash: Option<String>,
    secure_cookie: bool,
    /// Dev mode only: the listener is off loopback, so any literal address is a
    /// valid Host. Domain names stay rejected to block DNS rebinding.
    dev_allow_lan: bool,
    store: Store,
    sessions: Mutex<HashMap<String, Session>>,
    // Serialize credential changes with login so a reset or deletion cannot race a new session.
    credentials: Mutex<VecDeque<Instant>>,
}

struct Session {
    identity: ConsoleIdentity,
    expires: Instant,
}

#[derive(Clone)]
pub(super) struct Access {
    identity: ConsoleIdentity,
    workspace_ids: Vec<String>,
    agent_ids: Vec<String>,
    agent_labels: Vec<AgentLabelGrant>,
}

impl Access {
    fn allows(&self, id: &str) -> bool {
        self.identity.is_admin || self.workspace_ids.iter().any(|allowed| allowed == id)
    }

    pub(super) fn allows_agent(&self, agent: &cs_core::model::Agent) -> bool {
        self.identity.is_admin
            || (self.agent_ids.is_empty() && self.agent_labels.is_empty())
            || self.agent_ids.iter().any(|id| id == &agent.id.to_string())
            || self.agent_labels.iter().any(|grant| {
                agent
                    .labels
                    .get(&grant.key)
                    .is_some_and(|value| value == &grant.value)
            })
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(super) struct Credentials {
    username: String,
    password: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct UserUpdate {
    password: Option<String>,
    enabled: Option<bool>,
    can_write: Option<bool>,
    workspace_ids: Option<Vec<String>>,
    agent_ids: Option<Vec<String>>,
    agent_labels: Option<Vec<AgentLabelGrant>>,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct UserCreate {
    #[serde(flatten)]
    credentials: Credentials,
    #[serde(default)]
    can_write: bool,
    #[serde(default)]
    workspace_ids: Vec<String>,
    #[serde(default)]
    agent_ids: Vec<String>,
    #[serde(default)]
    agent_labels: Vec<AgentLabelGrant>,
}

impl ConsoleAuth {
    pub async fn new(
        store: Store,
        admin: &str,
        password: String,
        secure_cookie: bool,
    ) -> anyhow::Result<Self> {
        let Some(admin) = username(admin) else {
            anyhow::bail!(
                "the admin username must contain 1–64 letters, digits, dots, underscores or hyphens"
            );
        };
        anyhow::ensure!(
            valid_password(&password),
            "the admin password must be 12–256 bytes"
        );
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM console_users WHERE username = ?)")
                .bind(&admin)
                .fetch_one(&store.pool)
                .await?;
        anyhow::ensure!(
            !exists,
            "the admin username conflicts with an existing console user"
        );
        let admin_hash = tokio::task::spawn_blocking(move || hash_password(&password))
            .await?
            .map_err(|error| {
                anyhow::anyhow!("unable to initialize console authentication: {error}")
            })?;
        Ok(Self::with_admin(
            store,
            admin,
            Some(admin_hash),
            secure_cookie,
            false,
        ))
    }

    /// Dev mode disables login entirely. Pass `allow_lan` when the server was
    /// bound off loopback: literal IP Host headers are then accepted, while
    /// domain names stay rejected so a rebinding page cannot drive the console.
    pub fn local_development(store: Store, admin: &str, allow_lan: bool) -> anyhow::Result<Self> {
        let admin = username(admin).ok_or_else(|| anyhow::anyhow!("invalid admin username"))?;
        Ok(Self::with_admin(store, admin, None, false, allow_lan))
    }

    fn with_admin(
        store: Store,
        admin: String,
        admin_hash: Option<String>,
        secure_cookie: bool,
        dev_allow_lan: bool,
    ) -> Self {
        Self(Arc::new(Inner {
            admin,
            admin_hash,
            secure_cookie,
            dev_allow_lan,
            store,
            sessions: Mutex::default(),
            credentials: Mutex::default(),
        }))
    }

    fn development_identity(
        &self,
        headers: &HeaderMap,
    ) -> Result<Option<ConsoleIdentity>, ApiError> {
        if self.0.admin_hash.is_some() {
            return Ok(None);
        }
        // Check Host as well as the listener to reject browser DNS rebinding.
        let mut hosts = headers.get_all(header::HOST).iter();
        let is_local = hosts
            .next()
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<Authority>().ok())
            .is_some_and(|authority| {
                let host = authority.host();
                let ip = host
                    .strip_prefix('[')
                    .and_then(|value| value.strip_suffix(']'))
                    .unwrap_or(host);
                // A rebinding page always arrives with its own domain as Host, so
                // only literal addresses and `localhost` are accepted here.
                match ip.parse::<IpAddr>() {
                    Ok(addr) => addr.is_loopback() || self.0.dev_allow_lan,
                    Err(_) => host.eq_ignore_ascii_case("localhost"),
                }
            });
        if !is_local || hosts.next().is_some() {
            let reason = if self.0.dev_allow_lan {
                "开发模式仅接受 localhost 或 IP 地址形式的 Host"
            } else {
                "开发模式仅允许通过 localhost 或回环地址访问"
            };
            return Err(ApiError::new(StatusCode::FORBIDDEN, "forbidden", reason));
        }
        Ok(Some(ConsoleIdentity {
            username: self.0.admin.clone(),
            is_admin: true,
            can_write: true,
            dev_mode: true,
        }))
    }

    async fn access(&self, headers: &HeaderMap) -> Result<Access, ApiError> {
        if let Some(identity) = self.development_identity(headers)? {
            return Ok(Access {
                identity,
                workspace_ids: Vec::new(),
                agent_ids: Vec::new(),
                agent_labels: Vec::new(),
            });
        }
        let token = session_key(headers).ok_or_else(login_required)?;
        let mut identity = {
            let mut sessions = self.0.sessions.lock().await;
            match sessions.get(&token) {
                Some(session) if session.expires > Instant::now() => session.identity.clone(),
                _ => {
                    sessions.remove(&token);
                    return Err(login_required());
                }
            }
        };
        let workspace_ids = if identity.is_admin {
            Vec::new()
        } else {
            // Look up current grants on each request; sessions cannot retain stale access.
            let (can_write, ids, agent_ids, agent_labels) = sqlx::query_as::<_, (bool, String, String, String)>(
                "SELECT can_write, workspace_ids, agent_ids, agent_labels FROM console_users WHERE username = ? AND enabled = 1",
            )
            .bind(&identity.username)
            .fetch_optional(&self.0.store.pool)
            .await
            .map_err(internal)?
            .ok_or_else(login_required)?;
            identity.can_write = can_write;
            let workspaces = serde_json::from_str(&ids).map_err(internal)?;
            let agents = serde_json::from_str(&agent_ids).map_err(internal)?;
            let labels = serde_json::from_str(&agent_labels).map_err(internal)?;
            return Ok(Access {
                identity,
                workspace_ids: workspaces,
                agent_ids: agents,
                agent_labels: labels,
            });
        };
        Ok(Access {
            identity,
            workspace_ids,
            agent_ids: Vec::new(),
            agent_labels: Vec::new(),
        })
    }

    fn managed_name(&self, raw: &str) -> Result<String, ApiError> {
        let name = username(raw).ok_or_else(|| {
            ApiError::bad_request("用户名须为 1–64 个字母、数字、点、下划线或连字符")
        })?;
        if name == self.0.admin {
            return Err(ApiError::bad_request("内置管理员只能通过环境变量配置"));
        }
        Ok(name)
    }

    fn cookie(&self, value: &str, age: u64) -> HeaderValue {
        let secure = if self.0.secure_cookie { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{COOKIE}={value}; Path=/; Max-Age={age}; HttpOnly; SameSite=Strict{secure}"
        ))
        .expect("generated session cookie is valid")
    }

    pub(crate) async fn revoke(&self, username: &str) {
        self.0.sessions.lock().await.retain(|_, session| {
            session.identity.is_admin || session.identity.username != username
        });
    }
}

fn username(raw: &str) -> Option<String> {
    let raw = raw.trim();
    (!raw.is_empty()
        && raw.len() <= 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
    .then(|| raw.to_ascii_lowercase())
}

fn valid_password(value: &str) -> bool {
    (12..=256).contains(&value.len()) && !value.trim().is_empty()
}

fn hash_password(password: &str) -> Result<String, argon2::password_hash::Error> {
    let salt = SaltString::encode_b64(Uuid::new_v4().as_bytes())?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
}

async fn new_hash(password: String) -> Result<String, ApiError> {
    if !valid_password(&password) {
        return Err(ApiError::bad_request(
            "密码长度须为 12–256 字节，且不能全为空白",
        ));
    }
    tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(internal)?
        .map_err(internal)
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    ApiError::from(CsError::internal(error))
}

fn session_key(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .find(|(name, value)| {
            *name == COOKIE && value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
        })
        .map(|(_, token)| sha256(token.as_bytes()))
}

fn login_required() -> ApiError {
    ApiError::unauthorized("请先登录")
}

fn forbidden() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "forbidden", "此操作仅限管理员")
}

fn too_many() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "too_many_requests",
        "登录请求过多，请稍后重试",
    )
}

fn no_cache(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub(super) async fn require_console(
    State(auth): State<ConsoleAuth>,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let access = auth.access(request.headers()).await?;
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        super::auth::ensure_same_origin(&request)?;
        if !access.identity.is_admin {
            return Err(forbidden());
        }
    }
    request.extensions_mut().insert(access);
    Ok(no_cache(next.run(request).await))
}

pub(super) async fn require_admin(
    Extension(access): Extension<Access>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if !access.identity.is_admin {
        return Err(forbidden());
    }
    Ok(next.run(request).await)
}

pub(super) async fn require_workspace(
    State((auth, id)): State<(ConsoleAuth, String)>,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let access = auth.access(request.headers()).await?;
    if !access.allows(&id) {
        return Err(super::api_not_found().await);
    }
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        super::auth::ensure_same_origin(&request)?;
        if !access.identity.can_write {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "forbidden",
                "此工作空间为只读",
            ));
        }
    }
    request.extensions_mut().insert(access);
    Ok(no_cache(next.run(request).await))
}

#[utoipa::path(
    get,
    path = "/api/v1/workspaces",
    tag = "Console",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Workspace IDs visible to this user", body = serde_json::Value))
)]
pub(super) async fn workspaces(
    Extension(registry): Extension<WorkspaceRegistry>,
    Extension(access): Extension<Access>,
) -> Json<serde_json::Value> {
    let catalog = registry.catalog().await;
    let ids: Vec<&String> = catalog.ids.iter().filter(|id| access.allows(id)).collect();
    let default = match &catalog.default_id {
        Some(id) if access.allows(id) => Some(id),
        // 还没有空间、或当前用户无权访问默认空间时，退回第一个可见空间。
        _ => ids.first().copied(),
    };
    let git: std::collections::BTreeMap<_, _> = catalog
        .git_repositories
        .iter()
        .filter(|(id, _)| access.allows(id))
        .collect();
    Json(serde_json::json!({ "defaultId": default, "ids": ids, "gitRepositories": git }))
}

#[utoipa::path(
    get,
    path = "/api/v1/user-agent-options",
    tag = "Console",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Nodes and task labels available for user grants", body = AgentAccessOptions))
)]
pub(super) async fn agent_access_options(
    Extension(registry): Extension<WorkspaceRegistry>,
) -> Result<Json<AgentAccessOptions>, ApiError> {
    let mut agents = Vec::new();
    let mut labels = std::collections::BTreeSet::new();
    let states = registry.snapshot().await;
    let state = states
        .values()
        .next()
        .ok_or_else(|| internal("no workspaces configured"))?;
    for overview in state.primary_store.list_agents().await? {
        for (key, value) in &overview.agent.labels {
            labels.insert(AgentLabelGrant {
                key: key.clone(),
                value: value.clone(),
            });
        }
        agents.push(AgentAccessOption {
            id: overview.agent.id.to_string(),
            name: overview.agent.name,
            hostname: overview.agent.hostname,
        });
    }
    agents.sort_by(|left, right| (&left.name, &left.hostname).cmp(&(&right.name, &right.hostname)));
    Ok(Json(AgentAccessOptions {
        agents,
        labels: labels.into_iter().collect(),
    }))
}

async fn valid_grants(
    registry: &WorkspaceRegistry,
    mut ids: Vec<String>,
) -> Result<String, ApiError> {
    let catalog = registry.catalog().await;
    ids.sort_unstable();
    ids.dedup();
    if !ids.iter().all(|id| catalog.ids.contains(id)) {
        return Err(ApiError::bad_request("包含不存在的工作空间"));
    }
    serde_json::to_string(&ids).map_err(internal)
}

async fn valid_agent_ids(
    registry: &WorkspaceRegistry,
    mut ids: Vec<String>,
) -> Result<String, ApiError> {
    ids.sort_unstable();
    ids.dedup();
    let requested = ids
        .iter()
        .cloned()
        .collect::<std::collections::HashSet<_>>();
    let mut found = std::collections::HashSet::new();
    let states = registry.snapshot().await;
    let state = states
        .values()
        .next()
        .ok_or_else(|| internal("no workspaces configured"))?;
    for agent in state.primary_store.list_agents().await? {
        let id = agent.agent.id.to_string();
        if requested.contains(&id) {
            found.insert(id);
        }
    }
    if found.len() != ids.len() {
        return Err(ApiError::bad_request("包含不存在的执行节点"));
    }
    serde_json::to_string(&ids).map_err(internal)
}

fn valid_agent_labels(mut labels: Vec<AgentLabelGrant>) -> Result<String, ApiError> {
    for label in &labels {
        if label.key.trim().is_empty()
            || label.key.len() > 128
            || label.value.len() > 256
            || label.key.trim() != label.key
        {
            return Err(ApiError::bad_request("Agent 标签无效"));
        }
    }
    labels.sort_by(|left, right| (&left.key, &left.value).cmp(&(&right.key, &right.value)));
    labels.dedup();
    serde_json::to_string(&labels).map_err(internal)
}

fn user_summary(
    username: String,
    enabled: bool,
    can_write: bool,
    ids: String,
    agent_ids: String,
    agent_labels: String,
) -> Result<ConsoleUser, ApiError> {
    Ok(ConsoleUser {
        username,
        enabled,
        can_write,
        workspace_ids: serde_json::from_str(&ids).map_err(internal)?,
        agent_ids: serde_json::from_str(&agent_ids).map_err(internal)?,
        agent_labels: serde_json::from_str(&agent_labels).map_err(internal)?,
    })
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    tag = "Console",
    request_body = Credentials,
    responses((status = 200, description = "Session established; session cookie is set", body = cs_core::api::ConsoleIdentity), (status = 401, description = "Invalid credentials"))
)]
pub(super) async fn login(
    State(auth): State<ConsoleAuth>,
    headers: HeaderMap,
    Json(input): Json<Credentials>,
) -> Result<Response, ApiError> {
    if let Some(identity) = auth.development_identity(&headers)? {
        return Ok(no_cache(Json(identity).into_response()));
    }
    let admin_hash = auth.0.admin_hash.as_ref().ok_or_else(login_required)?;
    let mut attempts = auth.0.credentials.try_lock().map_err(|_| too_many())?;
    let now = Instant::now();
    while attempts
        .front()
        .is_some_and(|instant| now.duration_since(*instant) >= LOGIN_WINDOW)
    {
        attempts.pop_front();
    }
    if attempts.len() >= LOGIN_LIMIT {
        return Err(too_many());
    }
    attempts.push_back(now);
    let invalid = || ApiError::unauthorized("用户名或密码错误，或账号已停用");
    let name = username(&input.username).ok_or_else(invalid)?;
    if !valid_password(&input.password) {
        return Err(invalid());
    }
    let is_admin = name == auth.0.admin;
    let row = if is_admin {
        Some((admin_hash.clone(), true, true))
    } else {
        sqlx::query_as::<_, (String, bool, bool)>(
            "SELECT password_hash, enabled, can_write FROM console_users WHERE username = ?",
        )
        .bind(&name)
        .fetch_optional(&auth.0.store.pool)
        .await
        .map_err(internal)?
    };
    let (hash, enabled, can_write) = row.unwrap_or_else(|| (admin_hash.clone(), false, false));
    let correct = tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash).is_ok_and(|hash| {
            Argon2::default()
                .verify_password(input.password.as_bytes(), &hash)
                .is_ok()
        })
    })
    .await
    .map_err(internal)?;
    if !correct || !enabled {
        return Err(invalid());
    }
    let identity = ConsoleIdentity {
        username: name,
        is_admin,
        can_write,
        dev_mode: false,
    };
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let now = Instant::now();
    let mut sessions = auth.0.sessions.lock().await;
    sessions.retain(|_, session| session.expires > now);
    if let Some(old) = session_key(&headers) {
        sessions.remove(&old);
    }
    if sessions.len() >= MAX_SESSIONS {
        return Err(too_many());
    }
    sessions.insert(
        sha256(token.as_bytes()),
        Session {
            identity: identity.clone(),
            expires: now + Duration::from_secs(SESSION_SECS),
        },
    );
    Ok(no_cache(
        (
            [(header::SET_COOKIE, auth.cookie(&token, SESSION_SECS))],
            Json(identity),
        )
            .into_response(),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/auth/me",
    tag = "Console",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Current console identity", body = cs_core::api::ConsoleIdentity), (status = 401, description = "Login required"))
)]
pub(super) async fn me(
    State(auth): State<ConsoleAuth>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    Ok(no_cache(
        Json(auth.access(&headers).await?.identity).into_response(),
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    tag = "Console",
    security(("ConsoleSession" = [])),
    responses((status = 204, description = "Session revoked and cookie cleared"))
)]
pub(super) async fn logout(State(auth): State<ConsoleAuth>, headers: HeaderMap) -> Response {
    if let Some(key) = session_key(&headers) {
        auth.0.sessions.lock().await.remove(&key);
    }
    no_cache(
        (
            StatusCode::NO_CONTENT,
            [(header::SET_COOKIE, auth.cookie("", 0))],
        )
            .into_response(),
    )
}

#[utoipa::path(
    get,
    path = "/api/v1/users",
    tag = "Console",
    security(("ConsoleSession" = [])),
    responses((status = 200, description = "Console users", body = [cs_core::api::ConsoleUser]))
)]
pub(super) async fn users(
    State(auth): State<ConsoleAuth>,
) -> Result<Json<Vec<ConsoleUser>>, ApiError> {
    let rows = sqlx::query_as::<_, (String, bool, bool, String, String, String)>(
        "SELECT username, enabled, can_write, workspace_ids, agent_ids, agent_labels FROM console_users ORDER BY username",
    )
    .fetch_all(&auth.0.store.pool)
    .await
    .map_err(internal)?;
    Ok(Json(
        rows.into_iter()
            .map(
                |(username, enabled, can_write, ids, agent_ids, agent_labels)| {
                    user_summary(username, enabled, can_write, ids, agent_ids, agent_labels)
                },
            )
            .collect::<Result<_, _>>()?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/users",
    tag = "Console",
    security(("ConsoleSession" = [])),
    request_body = UserCreate,
    responses((status = 201, description = "Created console user", body = cs_core::api::ConsoleUser), (status = 409, description = "Username already exists"))
)]
pub(super) async fn create(
    State(auth): State<ConsoleAuth>,
    Extension(registry): Extension<WorkspaceRegistry>,
    Json(input): Json<UserCreate>,
) -> Result<(StatusCode, Json<ConsoleUser>), ApiError> {
    let name = auth.managed_name(&input.credentials.username)?;
    let ids = valid_grants(&registry, input.workspace_ids).await?;
    let agent_ids = valid_agent_ids(&registry, input.agent_ids).await?;
    let agent_labels = valid_agent_labels(input.agent_labels)?;
    let _guard = auth.0.credentials.lock().await;
    let hash = new_hash(input.credentials.password).await?;
    let affected = sqlx::query("INSERT INTO console_users (username, password_hash, can_write, workspace_ids, agent_ids, agent_labels) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(username) DO NOTHING")
        .bind(&name).bind(hash).bind(input.can_write).bind(&ids).bind(&agent_ids).bind(&agent_labels).execute(&auth.0.store.pool).await.map_err(internal)?.rows_affected();
    if affected == 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            "用户名已存在",
        ));
    }
    Ok((
        StatusCode::CREATED,
        Json(user_summary(
            name,
            true,
            input.can_write,
            ids,
            agent_ids,
            agent_labels,
        )?),
    ))
}

#[utoipa::path(
    patch,
    path = "/api/v1/users/{username}",
    tag = "Console",
    security(("ConsoleSession" = [])),
    params(("username" = String, Path, description = "Console username")),
    request_body = UserUpdate,
    responses((status = 200, description = "Updated console user", body = cs_core::api::ConsoleUser), (status = 404, description = "User not found"))
)]
pub(super) async fn update(
    State(auth): State<ConsoleAuth>,
    Extension(registry): Extension<WorkspaceRegistry>,
    Path(name): Path<String>,
    Json(input): Json<UserUpdate>,
) -> Result<Json<ConsoleUser>, ApiError> {
    let name = auth.managed_name(&name)?;
    let grants = match input.workspace_ids {
        Some(ids) => Some(valid_grants(&registry, ids).await?),
        None => None,
    };
    let agent_grants = match input.agent_ids {
        Some(ids) => Some(valid_agent_ids(&registry, ids).await?),
        None => None,
    };
    let label_grants = input.agent_labels.map(valid_agent_labels).transpose()?;
    let _guard = auth.0.credentials.lock().await;
    let hash = match input.password {
        Some(password) => Some(new_hash(password).await?),
        None => None,
    };
    let (enabled, can_write, ids, agent_ids, agent_labels) = sqlx::query_as::<_, (bool, bool, String, String, String)>(
        "UPDATE console_users SET password_hash = COALESCE(?, password_hash), enabled = COALESCE(?, enabled), \
         can_write = COALESCE(?, can_write), workspace_ids = COALESCE(?, workspace_ids), \
         agent_ids = COALESCE(?, agent_ids), agent_labels = COALESCE(?, agent_labels) WHERE username = ? \
         RETURNING enabled, can_write, workspace_ids, agent_ids, agent_labels")
        .bind(&hash).bind(input.enabled).bind(input.can_write).bind(&grants).bind(&agent_grants).bind(&label_grants).bind(&name)
        .fetch_optional(&auth.0.store.pool).await.map_err(internal)?
        .ok_or_else(|| ApiError::not_found("用户不存在"))?;
    if hash.is_some()
        || !enabled
        || input.can_write.is_some()
        || grants.is_some()
        || agent_grants.is_some()
        || label_grants.is_some()
    {
        auth.revoke(&name).await;
    }
    Ok(Json(user_summary(
        name,
        enabled,
        can_write,
        ids,
        agent_ids,
        agent_labels,
    )?))
}

#[utoipa::path(
    delete,
    path = "/api/v1/users/{username}",
    tag = "Console",
    security(("ConsoleSession" = [])),
    params(("username" = String, Path, description = "Console username")),
    responses((status = 204, description = "User deleted"), (status = 404, description = "User not found"))
)]
pub(super) async fn remove(
    State(auth): State<ConsoleAuth>,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    let name = auth.managed_name(&name)?;
    let _guard = auth.0.credentials.lock().await;
    let affected = sqlx::query("DELETE FROM console_users WHERE username = ?")
        .bind(&name)
        .execute(&auth.0.store.pool)
        .await
        .map_err(internal)?
        .rows_affected();
    if affected == 0 {
        return Err(ApiError::not_found("用户不存在"));
    }
    auth.revoke(&name).await;
    Ok(StatusCode::NO_CONTENT)
}
