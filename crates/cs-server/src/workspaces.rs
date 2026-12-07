use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use cs_core::api::{
    valid_workspace_name, CreateWorkspaceRequest, ScriptVersionSource, UpdateWorkspaceRequest,
    WorkspaceCatalog, WorkspaceInfo,
};
use sqlx::sqlite::SqliteConnectOptions;
use tokio::sync::RwLock;
use tokio::task::JoinHandle;

use crate::error::ApiError;
use crate::{state::AppState, store::Store, Config};

pub type Workspaces = BTreeMap<String, AppState>;

pub(crate) fn catalog(
    default_id: Option<String>,
    states: &Workspaces,
    infos: Vec<WorkspaceInfo>,
) -> WorkspaceCatalog {
    WorkspaceCatalog {
        default_id,
        ids: states.keys().cloned().collect(),
        git_repositories: states
            .iter()
            .map(|(id, state)| {
                (
                    id.clone(),
                    Some(matches!(state.script_source, ScriptVersionSource::Git)),
                )
            })
            .collect(),
        infos,
    }
}

fn configured_dirs(value: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let text = value
        .to_str()
        .context("the workspaces setting must be UTF-8")?;
    // Only a JSON object is accepted: `{"default":"scripts","ops":"/srv/ops"}`.
    // This is a first-run bootstrap; afterwards the database is authoritative.
    // Keys are workspace names — the same identifier used in scoped API paths.
    if !text.trim_start().starts_with('{') {
        anyhow::bail!(
            "--scripts-dir must be a JSON object mapping workspace names to directories, \
             e.g. {{\"default\":\"scripts\"}}"
        );
    }
    struct Directories;
    impl<'de> serde::de::Visitor<'de> for Directories {
        type Value = BTreeMap<String, PathBuf>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON object mapping workspace names to script directories")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> Result<Self::Value, M::Error> {
            let mut dirs = BTreeMap::new();
            while let Some((raw, path)) = map.next_entry::<String, PathBuf>()? {
                let name = raw.trim().to_owned();
                if !valid_workspace_name(&name) || path.as_os_str().is_empty() {
                    return Err(serde::de::Error::custom(format!(
                        "invalid workspace entry `{raw}`"
                    )));
                }
                if dirs.insert(name, path).is_some() {
                    return Err(serde::de::Error::custom("duplicate workspace name"));
                }
            }
            Ok(dirs)
        }
    }
    use serde::Deserializer;
    let mut parser = serde_json::Deserializer::from_str(text);
    let dirs = parser
        .deserialize_map(Directories)
        .context("invalid --scripts-dir value")?;
    parser.end()?;
    anyhow::ensure!(!dirs.is_empty(), "configure at least one workspace");
    Ok(dirs)
}

fn ensure_private_storage(
    path: &Path,
    roots: &BTreeMap<String, PathBuf>,
    web: Option<&Path>,
) -> Result<()> {
    let resolved = path
        .ancestors()
        .find_map(|ancestor| {
            let canonical = std::fs::canonicalize(ancestor).ok()?;
            Some(canonical.join(path.strip_prefix(ancestor).ok()?))
        })
        .context("could not resolve workspace storage path")?;
    anyhow::ensure!(
        !roots
            .values()
            .any(|root| resolved.starts_with(root) || root.starts_with(&resolved)),
        "workspace databases and logs must be outside all script directories"
    );
    anyhow::ensure!(
        !web.is_some_and(|web| resolved.starts_with(web) || web.starts_with(&resolved)),
        "workspace databases and logs must not overlap the web directory"
    );
    Ok(())
}

/// Database file of a workspace.
///
/// Kept for the one-time upgrade path: databases created by older versions are
/// named after the workspace and are merged into the primary database at
/// startup. New workspaces never get a file of their own.
fn workspace_db_path(storage: &Path, info: &WorkspaceInfo) -> PathBuf {
    storage.join(format!("{}.sqlite", info.id))
}

/// Tables whose rows belong to exactly one workspace. `script_*` tables are
/// absent: they are keyed by `scope`/`commit_id` and merged as-is.
const WORKSPACE_TABLES: &[&str] = &[
    "jobs",
    "job_runs",
    "job_groups",
    "workflows",
    "workflow_steps",
    "workflow_runs",
    "workflow_run_steps",
    "webhook_outbox",
    "webhook_deliveries",
    "workspace_agent_releases",
];

/// Tables that are already global and may collide with a row the primary
/// database holds for another workspace, so they merge with `INSERT OR IGNORE`.
const SHARED_TABLES: &[&str] = &["expired_run_logs", "script_releases"];

/// One-time upgrade: fold every per-workspace database into the primary one.
///
/// The default workspace always lived in the primary database, so only the
/// others need merging. A merged file is renamed to `<name>.merged` rather than
/// deleted, so an operator can still recover it if something looks wrong.
async fn adopt_legacy_databases(
    primary: &Store,
    storage: &Path,
    infos: &[WorkspaceInfo],
    default_name: &str,
) -> Result<()> {
    for info in infos {
        if info.name == default_name {
            continue;
        }
        // Current id-based name first, then the older name-based one.
        let mut candidates = vec![workspace_db_path(storage, info)];
        let legacy = storage.join(format!("{}.sqlite", info.name));
        if legacy != candidates[0] {
            candidates.push(legacy);
        }
        for path in candidates {
            if !path.is_file() {
                continue;
            }
            merge_workspace_database(primary, &path, info)
                .await
                .with_context(|| {
                    format!(
                        "workspace `{}` database `{}` could not be merged into the primary database",
                        info.name,
                        path.display()
                    )
                })?;
            let merged = PathBuf::from(format!("{}.merged", path.display()));
            tokio::fs::rename(&path, &merged).await?;
            tracing::info!(
                workspace = %info.name,
                from = %path.display(),
                "legacy workspace database merged into the primary database"
            );
        }
    }
    Ok(())
}

/// Copy every table of one legacy database into the primary database.
async fn merge_workspace_database(
    primary: &Store,
    path: &Path,
    info: &WorkspaceInfo,
) -> Result<()> {
    // Run the embedded migrations first so both sides expose the same columns.
    let legacy = Store::connect_workspace(path).await?;
    legacy.pool.close().await;

    let mut conn = primary.pool.acquire().await?;
    sqlx::query("ATTACH DATABASE ? AS legacy")
        .bind(
            path.to_str()
                .context("legacy database path must be UTF-8")?,
        )
        .execute(&mut *conn)
        .await?;

    let outcome: Result<()> = async {
        for table in WORKSPACE_TABLES {
            sqlx::query(&format!(
                "INSERT INTO main.{table} SELECT * FROM legacy.{table}"
            ))
            .execute(&mut *conn)
            .await?;
            // Rows arrive with the schema default 0; stamp the owning workspace.
            sqlx::query(&format!(
                "UPDATE main.{table} SET workspace_id = ? WHERE workspace_id = 0"
            ))
            .bind(info.id)
            .execute(&mut *conn)
            .await?;
        }
        for table in SHARED_TABLES {
            sqlx::query(&format!(
                "INSERT OR IGNORE INTO main.{table} SELECT * FROM legacy.{table}"
            ))
            .execute(&mut *conn)
            .await?;
        }
        // Both carry an autoincrement key that may collide across databases, so
        // the key is left to the primary database.
        sqlx::query(
            "INSERT OR IGNORE INTO main.script_snapshots
                 (scope, version_id, manifest, message, changes)
             SELECT scope, version_id, manifest, message, changes FROM legacy.script_snapshots",
        )
        .execute(&mut *conn)
        .await?;
        sqlx::query(
            "INSERT INTO main.script_publications (commit_id, published_at, scope)
             SELECT commit_id, published_at, scope FROM legacy.script_publications",
        )
        .execute(&mut *conn)
        .await?;
        anyhow::Ok(())
    }
    .await;

    let detached = sqlx::query("DETACH DATABASE legacy")
        .execute(&mut *conn)
        .await;
    outcome?;
    detached?;
    Ok(())
}

fn roots_from_infos(infos: &[WorkspaceInfo]) -> BTreeMap<String, PathBuf> {
    infos
        .iter()
        .filter_map(|info| {
            std::fs::canonicalize(&info.script_root)
                .ok()
                .map(|root| (info.name.clone(), root))
        })
        .collect()
}

/// Shared, mutable view of the workspaces served by this process.
///
/// The initial set comes from the database at startup. Administrators can add
/// more spaces at runtime, so every consumer that needs the current list goes
/// through this registry instead of holding a static map.
#[derive(Clone)]
pub struct WorkspaceRegistry {
    inner: Arc<RegistryInner>,
}

struct RegistryInner {
    /// `None` until the first workspace is created.
    default_name: RwLock<Option<String>>,
    states: RwLock<Workspaces>,
    infos: RwLock<BTreeMap<String, WorkspaceInfo>>,
}

impl WorkspaceRegistry {
    fn new(default_name: Option<String>, states: Workspaces, infos: Vec<WorkspaceInfo>) -> Self {
        let infos = infos
            .into_iter()
            .map(|info| (info.name.clone(), info))
            .collect();
        Self {
            inner: Arc::new(RegistryInner {
                default_name: RwLock::new(default_name),
                states: RwLock::new(states),
                infos: RwLock::new(infos),
            }),
        }
    }

    /// Name of the default workspace (the catalog's `defaultId`), `None` before
    /// the first workspace exists.
    pub async fn default_name(&self) -> Option<String> {
        self.inner.default_name.read().await.clone()
    }

    pub async fn default_state(&self) -> Option<AppState> {
        let name = self.default_name().await?;
        self.inner.states.read().await.get(&name).cloned()
    }

    pub async fn get(&self, name: &str) -> Option<AppState> {
        self.inner.states.read().await.get(name).cloned()
    }

    pub async fn snapshot(&self) -> Workspaces {
        self.inner.states.read().await.clone()
    }

    pub async fn keys(&self) -> Vec<String> {
        self.inner.states.read().await.keys().cloned().collect()
    }

    pub async fn len(&self) -> usize {
        self.inner.states.read().await.len()
    }

    pub async fn is_empty(&self) -> bool {
        self.inner.states.read().await.is_empty()
    }

    pub async fn infos(&self) -> Vec<WorkspaceInfo> {
        self.inner.infos.read().await.values().cloned().collect()
    }

    pub async fn catalog(&self) -> WorkspaceCatalog {
        let default_id = self.default_name().await;
        let states = self.snapshot().await;
        let infos = self.infos().await;
        catalog(default_id, &states, infos)
    }

    async fn insert(&self, info: WorkspaceInfo, state: AppState) {
        let name = info.name.clone();
        if info.is_default {
            *self.inner.default_name.write().await = Some(name.clone());
        }
        self.inner.states.write().await.insert(name.clone(), state);
        self.inner.infos.write().await.insert(name, info);
    }

    /// Swap a live workspace for its updated state, moving every key that is
    /// derived from the (editable) name.
    async fn replace(&self, old_name: &str, info: WorkspaceInfo, state: AppState) {
        let new_name = info.name.clone();
        {
            let mut states = self.inner.states.write().await;
            states.remove(old_name);
            states.insert(new_name.clone(), state);
        }
        {
            let mut infos = self.inner.infos.write().await;
            infos.remove(old_name);
            infos.insert(new_name.clone(), info);
        }
        let mut default = self.inner.default_name.write().await;
        if default.as_deref() == Some(old_name) {
            *default = Some(new_name);
        }
    }
}

/// Runtime state needed to turn an administrator's form submission into a
/// fully wired workspace (database, scripts root, scheduler and webhooks).
#[derive(Clone)]
pub struct WorkspaceManager {
    pub registry: WorkspaceRegistry,
    config: Arc<Config>,
    runtime_config: crate::runtime_settings::RuntimeConfig,
    primary_store: Store,
    /// Console state shared by the whole process: it provides the primary
    /// database and the shared notification plumbing. Before the first
    /// workspace exists it is a workspace-less state; afterwards it is the
    /// default workspace's state.
    console_state: AppState,
    storage: Option<PathBuf>,
    primary_db: Option<PathBuf>,
    web: Option<PathBuf>,
    release_dir: PathBuf,
    backup_dir: PathBuf,
    /// Background loops per workspace (scheduler, offline check, webhook
    /// delivery). Kept so an edit can restart them against the new state;
    /// they capture their `AppState` by value, so a stale one would keep
    /// triggering the previous script directory.
    tasks: Arc<Mutex<HashMap<String, Vec<JoinHandle<()>>>>>,
}

impl WorkspaceManager {
    pub fn new(console_state: AppState, catalog: &WorkspaceCatalog, states: &Workspaces) -> Self {
        let config = console_state.config.as_ref().clone();
        let backup_dir = config.backup_dir.clone();
        let release_dir = config.script_release_dir();
        let web = std::fs::canonicalize(&config.web_dir).ok();
        let database_url = config.database_url();
        let db_options =
            SqliteConnectOptions::from_str(&database_url).expect("validated database URL");
        let primary_path = db_options.get_filename();
        let memory = primary_path == Path::new(":memory:");
        let primary_db = if memory {
            None
        } else {
            Some(std::path::absolute(primary_path).expect("absolute database path"))
        };
        let storage = primary_db.as_ref().map(|path| {
            let mut bytes = path.as_os_str().to_owned();
            bytes.push(".workspaces");
            PathBuf::from(bytes)
        });
        let manager = Self {
            registry: WorkspaceRegistry::new(
                catalog.default_id.clone(),
                states.clone(),
                catalog.infos.clone(),
            ),
            config: Arc::new(config),
            runtime_config: console_state.runtime_config.clone(),
            primary_store: console_state.primary_store.clone(),
            console_state,
            storage,
            primary_db,
            web,
            release_dir,
            backup_dir,
            tasks: Arc::new(Mutex::new(HashMap::new())),
        };
        for (name, state) in states {
            manager.start_tasks(name, state.clone());
        }
        manager
    }

    /// Start the per-workspace background loops and remember their handles.
    fn start_tasks(&self, name: &str, state: AppState) {
        let handles = vec![
            crate::scheduler::Scheduler::spawn(state.clone()),
            crate::scheduler::Scheduler::spawn_agent_offline_check(state.clone()),
            crate::webhooks::spawn(state, name.to_owned()),
        ];
        self.tasks
            .lock()
            .expect("workspace task registry poisoned")
            .insert(name.to_owned(), handles);
    }

    /// Stop the loops of a workspace that is being replaced. Aborting is the
    /// only way to retire them: each loop owns a cloned `AppState`.
    fn stop_tasks(&self, name: &str) {
        let handles = self
            .tasks
            .lock()
            .expect("workspace task registry poisoned")
            .remove(name);
        for handle in handles.into_iter().flatten() {
            handle.abort();
        }
    }

    /// Validate and create a workspace, then make it live without a restart.
    pub async fn create(&self, request: CreateWorkspaceRequest) -> Result<WorkspaceInfo, ApiError> {
        let name = request.name.trim().to_owned();
        let raw_root = request.script_root.trim().to_owned();
        if !valid_workspace_name(&name) {
            return Err(ApiError::bad_request(
                "空间名称不能为空，不能以 . 开头，不能包含 /、\\ 或控制字符，最长 64 个字符",
            ));
        }
        if raw_root.is_empty() {
            return Err(ApiError::bad_request("请填写脚本目录"));
        }
        if self.registry.get(&name).await.is_some() {
            return Err(ApiError::conflict("空间名称已存在"));
        }

        // The user explicitly asked for this check at confirmation time: a
        // path the server cannot see must fail before anything is persisted.
        let root = tokio::fs::canonicalize(&raw_root)
            .await
            .map_err(|err| {
                ApiError::bad_request(format!(
                    "脚本目录不存在或无法访问：{raw_root}（{err}）。请先在服务器上创建该目录，并确认服务进程有读写权限。"
                ))
            })?;
        if !root.is_dir() {
            return Err(ApiError::bad_request(format!(
                "脚本路径不是目录：{}",
                root.display()
            )));
        }
        let root_text = root
            .to_str()
            .context("script directory must be UTF-8")
            .map_err(internal)?;
        let infos = self.registry.infos().await;
        let mut roots = roots_from_infos(&infos);
        if roots.values().any(|other| other == &root) {
            return Err(ApiError::conflict("脚本目录已被其他空间使用"));
        }
        if let Some((owner, other)) = roots
            .iter()
            .find(|(_, other)| other.starts_with(&root) || root.starts_with(other.as_path()))
        {
            return Err(ApiError::conflict(format!(
                "脚本目录与空间 `{owner}` 的目录重叠：{}",
                other.display()
            )));
        }
        roots.insert(name.clone(), root.clone());
        let protected = [self.release_dir.clone(), self.backup_dir.clone()];
        for path in protected {
            ensure_private_storage(&path, &roots, self.web.as_deref()).map_err(internal)?;
        }
        if let Some(storage) = &self.storage {
            ensure_private_storage(storage, &roots, self.web.as_deref()).map_err(internal)?;
        }
        if let Some(primary) = &self.primary_db {
            for path in [primary.clone(), crate::run_logs::directory(primary)] {
                ensure_private_storage(&path, &roots, self.web.as_deref()).map_err(internal)?;
            }
        }

        // The first workspace created on an empty installation becomes the
        // default one and takes over the primary database, exactly like the
        // workspace a fresh install used to get implicitly.
        let first = self.registry.default_name().await.is_none();
        let info = self
            .primary_store
            .create_workspace(
                &CreateWorkspaceRequest {
                    name: name.clone(),
                    script_root: root_text.to_owned(),
                },
                first,
            )
            .await
            .map_err(ApiError::from)?;

        let state = self.build_state(&info, &root).await?;
        self.registry.insert(info.clone(), state.clone()).await;
        self.start_tasks(&name, state);
        tracing::info!(workspace = %name, root = %root.display(), "workspace created");
        Ok(info)
    }

    /// Validate and apply an edit to a live workspace: rename it, move it to
    /// another script directory, or both.
    ///
    /// The default flag is intentionally not editable: the default workspace is
    /// the one stored in the primary database, so flipping it would swap the
    /// contents of two databases instead of renaming anything.
    pub async fn update(
        &self,
        current_name: &str,
        request: UpdateWorkspaceRequest,
    ) -> Result<WorkspaceInfo, ApiError> {
        let infos = self.registry.infos().await;
        let existing = infos
            .iter()
            .find(|info| info.name == current_name)
            .cloned()
            .ok_or_else(|| ApiError::not_found("工作空间不存在"))?;

        let name = request
            .name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| existing.name.clone());
        if !valid_workspace_name(&name) {
            return Err(ApiError::bad_request(
                "空间名称不能为空，不能以 . 开头，不能包含 /、\\ 或控制字符，最长 64 个字符",
            ));
        }
        if name != existing.name && self.registry.get(&name).await.is_some() {
            return Err(ApiError::conflict("空间名称已存在"));
        }

        let requested_root = request
            .script_root
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let root = match requested_root {
            None => PathBuf::from(&existing.script_root),
            Some(raw) => {
                let root = tokio::fs::canonicalize(&raw).await.map_err(|err| {
                    ApiError::bad_request(format!(
                        "脚本目录不存在或无法访问：{raw}（{err}）。请先在服务器上创建该目录，并确认服务进程有读写权限。"
                    ))
                })?;
                if !root.is_dir() {
                    return Err(ApiError::bad_request(format!(
                        "脚本路径不是目录：{}",
                        root.display()
                    )));
                }
                root
            }
        };
        let root_text = root
            .to_str()
            .context("script directory must be UTF-8")
            .map_err(internal)?
            .to_owned();

        // Overlap checks run against the other workspaces only: the edited one
        // is about to point somewhere else.
        let mut roots = BTreeMap::new();
        for info in &infos {
            if info.name != existing.name {
                if let Ok(other) = std::fs::canonicalize(&info.script_root) {
                    roots.insert(info.name.clone(), other);
                }
            }
        }
        if roots.values().any(|other| other == &root) {
            return Err(ApiError::conflict("脚本目录已被其他空间使用"));
        }
        if let Some((owner, other)) = roots
            .iter()
            .find(|(_, other)| other.starts_with(&root) || root.starts_with(other.as_path()))
        {
            return Err(ApiError::conflict(format!(
                "脚本目录与空间 `{owner}` 的目录重叠：{}",
                other.display()
            )));
        }
        roots.insert(name.clone(), root.clone());
        for path in [self.release_dir.clone(), self.backup_dir.clone()] {
            ensure_private_storage(&path, &roots, self.web.as_deref()).map_err(internal)?;
        }
        if let Some(storage) = &self.storage {
            ensure_private_storage(storage, &roots, self.web.as_deref()).map_err(internal)?;
        }
        if let Some(primary) = &self.primary_db {
            for path in [primary.clone(), crate::run_logs::directory(primary)] {
                ensure_private_storage(&path, &roots, self.web.as_deref()).map_err(internal)?;
            }
        }

        let info = self
            .primary_store
            .update_workspace(&existing.name, &name, &root_text)
            .await
            .map_err(ApiError::from)?;

        // Rebuild the runtime state so the new script root, scope and name take
        // effect, then retire the loops that still hold the old state.
        let state = self.build_state(&info, &root).await?;
        self.stop_tasks(&existing.name);
        self.registry
            .replace(&existing.name, info.clone(), state.clone())
            .await;
        self.start_tasks(&name, state);
        tracing::info!(
            workspace = %name,
            previous = %existing.name,
            root = %root.display(),
            "workspace updated"
        );
        Ok(info)
    }

    async fn build_state(&self, info: &WorkspaceInfo, root: &Path) -> Result<AppState, ApiError> {
        let name = info.name.as_str();
        // Every workspace shares the primary database; the handle only narrows
        // which rows the workspace-owned tables see.
        let mut store = self.primary_store.clone().with_workspace(info.id);
        store.share_auto_disable_limit(self.runtime_config.failure_guard());
        let mut scoped = (*self.config).clone();
        scoped.scripts_dir = Some(root.to_path_buf());
        let mut state = AppState::new(store, scoped, self.runtime_config.clone())
            .map_err(|err| ApiError::internal(err.to_string()))?;
        state.primary_store = self.primary_store.clone();
        state.release_files = Arc::clone(&self.console_state.release_files);
        state.queue_notify = Arc::clone(&self.console_state.queue_notify);
        state.agent_logs = self.console_state.agent_logs.clone();
        state.log_watches = self.console_state.log_watches.clone();
        state.run_log_streams = self.console_state.run_log_streams.clone();
        state.workspace_name = name.to_owned();
        Ok(state)
    }
}

fn internal(err: impl std::fmt::Display) -> ApiError {
    ApiError::internal(err.to_string())
}

/// Load the workspaces served by this process.
///
/// Returns the catalog, the per-workspace states, and the console state that
/// console/health/agent-auth routes run on. On a fresh installation there is no
/// workspace at all: the returned catalog has `defaultId = null`, `states` is
/// empty, and the console state carries no script root. Nothing is created
/// implicitly — the administrator creates the first workspace in the console
/// (or explicitly via `--scripts-dir` on first start).
pub async fn load(config: Config) -> Result<(WorkspaceCatalog, Workspaces, AppState)> {
    anyhow::ensure!(
        config.agent_token != "dev-agent-token-change-me" && config.agent_token.len() >= 16,
        "agent_token must be non-default and at least 16 characters"
    );
    let bootstrap = match config.scripts_dir.as_deref() {
        Some(value) => configured_dirs(value)?,
        None => BTreeMap::new(),
    };
    let database_url = config.database_url();
    let db_options = SqliteConnectOptions::from_str(&database_url)?;
    let primary_path = db_options.get_filename();
    let memory = primary_path == Path::new(":memory:");

    // The database decides which spaces exist and where their scripts live.
    let primary = Store::connect(&database_url).await?;
    let mut bootstrap_roots = BTreeMap::new();
    for (id, dir) in &bootstrap {
        let root = if bootstrap.len() == 1 {
            tokio::fs::create_dir_all(dir).await.map_err(|err| {
                crate::fs_hint::error(dir, "create the workspace script directory", &err)
            })?;
            tokio::fs::canonicalize(dir).await.with_context(|| {
                format!(
                    "workspace `{id}` script directory `{}` must exist",
                    dir.display()
                )
            })?
        } else {
            tokio::fs::canonicalize(dir).await.with_context(|| {
                format!(
                    "workspace `{id}` script directory `{}` must exist",
                    dir.display()
                )
            })?
        };
        anyhow::ensure!(root.is_dir(), "workspace `{id}` must point to a directory");
        bootstrap_roots.insert(id.clone(), root.to_string_lossy().into_owned());
    }
    let infos = primary.load_workspaces(&bootstrap_roots).await?;
    let default_id = infos
        .iter()
        .find(|info| info.is_default)
        .map(|info| info.name.clone());
    anyhow::ensure!(
        infos.is_empty() || default_id.is_some(),
        "no default workspace in the database"
    );

    let mut roots = BTreeMap::new();
    for info in &infos {
        let root = tokio::fs::canonicalize(&info.script_root)
            .await
            .with_context(|| {
                format!(
                    "workspace `{}` script directory `{}` must exist",
                    info.name, info.script_root
                )
            })?;
        anyhow::ensure!(
            root.is_dir(),
            "workspace `{}` must point to a directory",
            info.name
        );
        if let Some((other, other_root)) = roots.iter().find(|(_, other): &(&String, &PathBuf)| {
            other.starts_with(&root) || root.starts_with(other.as_path())
        }) {
            anyhow::bail!(
                "workspace `{}` script directory overlaps `{}`: {}",
                info.name,
                other,
                other_root.display()
            );
        }
        roots.insert(info.name.clone(), root);
    }

    let release_dir = config.script_release_dir();
    tokio::fs::create_dir_all(&release_dir)
        .await
        .map_err(|err| {
            crate::fs_hint::error(&release_dir, "create the script release directory", &err)
        })?;
    let releases = tokio::fs::canonicalize(&release_dir).await.map_err(|err| {
        crate::fs_hint::error(&release_dir, "resolve the script release directory", &err)
    })?;
    anyhow::ensure!(
        !roots.values().any(|root| releases.starts_with(root)),
        "data_dir must be outside all script directories"
    );
    tokio::fs::create_dir_all(&config.backup_dir)
        .await
        .map_err(|err| {
            crate::fs_hint::error(&config.backup_dir, "create the backup directory", &err)
        })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&config.backup_dir, std::fs::Permissions::from_mode(0o700))
            .await
            .map_err(|err| {
                crate::fs_hint::error(
                    &config.backup_dir,
                    "restrict permissions on the backup directory",
                    &err,
                )
            })?;
    }
    let backups = tokio::fs::canonicalize(&config.backup_dir).await?;
    anyhow::ensure!(
        !roots
            .values()
            .any(|root| backups.starts_with(root) || root.starts_with(&backups)),
        "backup_dir must be outside all script directories"
    );
    anyhow::ensure!(
        !backups.starts_with(&releases) && !releases.starts_with(&backups),
        "backup_dir must not overlap data_dir"
    );
    if let Ok(web) = tokio::fs::canonicalize(&config.web_dir).await {
        anyhow::ensure!(
            !releases.starts_with(&web),
            "data_dir must not be served as static content"
        );
        anyhow::ensure!(
            !backups.starts_with(&web) && !web.starts_with(&backups),
            "backup_dir must not be served as static content"
        );
    }
    let web = std::fs::canonicalize(&config.web_dir).ok();
    let storage = if !memory {
        let primary_path = std::path::absolute(primary_path)?;
        let mut storage = primary_path.as_os_str().to_owned();
        storage.push(".workspaces");
        let storage = PathBuf::from(storage);
        for path in [
            primary_path.as_path(),
            storage.as_path(),
            &crate::run_logs::directory(&primary_path),
        ] {
            ensure_private_storage(path, &roots, web.as_deref())?;
        }
        Some(storage)
    } else {
        None
    };
    if !memory {
        let primary_path = std::path::absolute(primary_path)?;
        let run_logs = crate::run_logs::directory(&primary_path);
        anyhow::ensure!(
            !backups.starts_with(&primary_path) && !primary_path.starts_with(&backups),
            "backup_dir must not overlap the primary database"
        );
        anyhow::ensure!(
            !backups.starts_with(&run_logs) && !run_logs.starts_with(&backups),
            "backup_dir must not overlap run logs"
        );
        if let Some(storage) = &storage {
            anyhow::ensure!(
                !backups.starts_with(storage) && !storage.starts_with(&backups),
                "backup_dir must not overlap workspace databases"
            );
        }
    }

    let runtime_config = crate::runtime_settings::RuntimeConfig::load(primary.clone()).await?;
    if infos.is_empty() {
        // Fresh installation: no workspace yet. The console state keeps the
        // primary database (console users, runtime settings, backups) usable so
        // the administrator can create the first workspace from the web UI.
        let console = AppState::new(primary, config, runtime_config)?;
        let states = Workspaces::new();
        return Ok((catalog(None, &states, Vec::new()), states, console));
    }
    let default_id = default_id.expect("checked above");
    if let Some(storage) = &storage {
        // One-time upgrade from the per-workspace database layout.
        adopt_legacy_databases(&primary, storage, &infos, &default_id).await?;
    }
    let mut states = Workspaces::new();
    let release_files = std::sync::Arc::default();
    let queue_notify = std::sync::Arc::default();
    let agent_logs = crate::agent_logs::AgentLogs::new();
    let log_watches = crate::agent_logs::LogWatches::default();
    let run_log_streams = crate::run_log_streams::RunLogStreams::default();
    for info in &infos {
        let name = &info.name;
        let root = &roots[name];
        let mut store = primary.clone().with_workspace(info.id);
        store.share_auto_disable_limit(runtime_config.failure_guard());
        let mut scoped = config.clone();
        scoped.scripts_dir = Some(root.clone());
        let mut state = AppState::new(store, scoped, runtime_config.clone())?;
        state.primary_store = primary.clone();
        state.release_files = std::sync::Arc::clone(&release_files);
        state.queue_notify = std::sync::Arc::clone(&queue_notify);
        state.agent_logs = agent_logs.clone();
        state.log_watches = log_watches.clone();
        state.run_log_streams = run_log_streams.clone();
        state.workspace_name = name.clone();
        states.insert(name.clone(), state);
    }
    let console = states[&default_id].clone();
    Ok((catalog(Some(default_id), &states, infos), states, console))
}
