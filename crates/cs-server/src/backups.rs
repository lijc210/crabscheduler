use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use cs_core::api::{ExecutionRuntime, RuntimeSettings, ScriptFilters};
use cs_core::model::{Job, JobExecutionMode, JobGroup, WebhookDefaults, Workflow, WorkflowStep};
use cs_core::{CsError, CsResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::Row;
use tokio::sync::Mutex;
use tokio::time::MissedTickBehavior;
use uuid::Uuid;

use crate::http::ConsoleAuth;
use crate::state::AppState;
use crate::store::Store;
use crate::webhooks::{self, Webhook};
use crate::workspaces::WorkspaceRegistry;

const API_VERSION: &str = "crabscheduler.io/backup/v1";
const MAX_INTERVAL_HOURS: u32 = 8_760;
const MAX_KEEP_COUNT: u32 = 100;

#[derive(Clone)]
pub struct BackupService {
    /// Workspace registry: each export/restore takes a fresh snapshot, so
    /// workspaces created after startup are included too.
    registry: WorkspaceRegistry,
    /// Console state: available before the first workspace exists, so the
    /// policy endpoints keep working on a fresh installation.
    console: AppState,
    primary: Store,
    auth: ConsoleAuth,
    directory: Arc<PathBuf>,
    lock: Arc<Mutex<()>>,
    /// Built-in administrator, skipped when restoring users.
    admin_name: Arc<str>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupPolicy {
    pub enabled: bool,
    pub interval_hours: u32,
    pub keep_count: u32,
    #[serde(default)]
    pub last_backup_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupEntry {
    pub id: String,
    pub kind: String,
    pub created_at: String,
    pub size_bytes: u64,
    pub file_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupFile {
    pub file_name: String,
    pub content: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreRequest {
    pub document: Value,
    #[serde(default)]
    pub workspace_ids: Vec<String>,
    pub mode: RestoreMode,
    /// `tasks` only: restore scheduled jobs, resident ones, or both (empty).
    ///
    /// The two kinds share one file because they share every field except
    /// `resident`, so splitting the document would duplicate the export; the
    /// console shows them as separate categories and picks here.
    #[serde(default)]
    pub task_kinds: Vec<TaskKind>,
}

/// Which half of the `tasks` category a restore asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    /// Triggered by a schedule, one run per trigger.
    Scheduled,
    /// Kept alive as a single long-running execution.
    Resident,
}

impl TaskKind {
    const fn of(job: &Job) -> Self {
        if job.resident {
            Self::Resident
        } else {
            Self::Scheduled
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreMode {
    #[default]
    Merge,
    Overwrite,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreResult {
    pub imported: usize,
    pub skipped: usize,
    pub workspaces: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    Tasks,
    Workflows,
    Settings,
    Users,
}

impl BackupKind {
    pub const ALL: [Self; 4] = [Self::Tasks, Self::Workflows, Self::Settings, Self::Users];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tasks => "tasks",
            Self::Workflows => "workflows",
            Self::Settings => "settings",
            Self::Users => "users",
        }
    }
}

impl std::str::FromStr for BackupKind {
    type Err = CsError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "tasks" => Ok(Self::Tasks),
            "workflows" => Ok(Self::Workflows),
            "settings" => Ok(Self::Settings),
            "users" => Ok(Self::Users),
            _ => Err(CsError::validation("未知的备份类型")),
        }
    }
}

impl BackupService {
    /// `console` is the state console routes run on: its primary store holds the
    /// backup policy and console users, and it stays usable before the first
    /// workspace exists.
    pub fn new(
        registry: WorkspaceRegistry,
        console: AppState,
        directory: PathBuf,
        auth: ConsoleAuth,
    ) -> Self {
        let primary = console.primary_store.clone();
        // The built-in administrator comes from the configuration now, so read
        // it from the console state instead of the environment.
        let admin_name: Arc<str> = console
            .config
            .admin_username
            .clone()
            .unwrap_or_else(|| "admin".to_owned())
            .into();
        Self {
            registry,
            console,
            primary,
            auth,
            directory: Arc::new(directory),
            lock: Arc::default(),
            admin_name,
        }
    }

    pub fn spawn(&self) -> tokio::task::JoinHandle<()> {
        let backups = self.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(60));
            ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                match backups.policy().await {
                    Ok(policy) if policy.enabled => {
                        // 一次备份就是一份包含全部分类的 bundle 文件，所以到期
                        // 判断与创建都只针对这一份。
                        let due = match backups.list().await {
                            Ok(entries) => entries.first().is_none_or(|latest| {
                                DateTime::parse_from_rfc3339(&latest.created_at)
                                    .map(|last| {
                                        Utc::now().signed_duration_since(last).num_hours()
                                            >= i64::from(policy.interval_hours)
                                    })
                                    .unwrap_or(true)
                            }),
                            Err(error) => {
                                tracing::error!(%error, "could not inspect scheduled backups");
                                false
                            }
                        };
                        if due {
                            if let Err(error) = backups.create().await {
                                tracing::error!(%error, "scheduled backup failed");
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(error) => tracing::error!(%error, "could not read backup policy"),
                }
            }
        })
    }

    pub async fn policy(&self) -> CsResult<BackupPolicy> {
        let row = sqlx::query(
            "SELECT enabled, interval_hours, keep_count, last_backup_at FROM backup_settings WHERE id = 1",
        )
        .fetch_one(&self.primary.pool)
        .await
        .map_err(CsError::internal)?;
        Ok(BackupPolicy {
            enabled: row
                .try_get::<i64, _>("enabled")
                .map_err(CsError::internal)?
                != 0,
            interval_hours: row
                .try_get::<i64, _>("interval_hours")
                .map_err(CsError::internal)? as u32,
            keep_count: row
                .try_get::<i64, _>("keep_count")
                .map_err(CsError::internal)? as u32,
            last_backup_at: row.try_get("last_backup_at").map_err(CsError::internal)?,
        })
    }

    pub async fn save_policy(&self, policy: BackupPolicy) -> CsResult<BackupPolicy> {
        if !(1..=MAX_INTERVAL_HOURS).contains(&policy.interval_hours) {
            return Err(CsError::validation(format!(
                "备份间隔须为 1 到 {MAX_INTERVAL_HOURS} 小时"
            )));
        }
        if !(1..=MAX_KEEP_COUNT).contains(&policy.keep_count) {
            return Err(CsError::validation(format!(
                "备份保留数须为 1 到 {MAX_KEEP_COUNT}"
            )));
        }
        sqlx::query(
            "UPDATE backup_settings SET enabled = ?, interval_hours = ?, keep_count = ? WHERE id = 1",
        )
        .bind(i64::from(policy.enabled))
        .bind(i64::from(policy.interval_hours))
        .bind(i64::from(policy.keep_count))
        .execute(&self.primary.pool)
        .await
        .map_err(CsError::internal)?;
        self.prune(policy.keep_count as usize).await?;
        self.policy().await
    }

    /// Every stored backup: today's all-in-one `bundle-*.yaml` files plus any
    /// legacy per-category files (`tasks-*.yaml` …) left by older versions, so
    /// existing history stays restorable.
    pub async fn list(&self) -> CsResult<Vec<BackupEntry>> {
        let mut entries = Vec::new();
        let mut dir = match tokio::fs::read_dir(self.directory.as_path()).await {
            Ok(dir) => dir,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(entries),
            Err(error) => return Err(CsError::internal(error)),
        };
        while let Some(item) = dir.next_entry().await.map_err(CsError::internal)? {
            let file_name = item.file_name().to_string_lossy().into_owned();
            let Some(stem) = file_name.strip_suffix(".yaml") else {
                continue;
            };
            // `{kind}-{timestamp}-{id}.yaml`: the kind is one of the backup
            // categories or `bundle`, the timestamp is fixed-width, and the id
            // is a UUID.
            let Some((kind, rest)) = stem.split_once('-') else {
                continue;
            };
            if kind != "bundle" && !matches!(kind, "tasks" | "workflows" | "settings" | "users") {
                continue;
            }
            let Some((timestamp, id)) = rest.split_once('-') else {
                continue;
            };
            if timestamp.len() != 16 || !timestamp.ends_with('Z') || Uuid::parse_str(id).is_err() {
                continue;
            }
            let metadata = item.metadata().await.map_err(CsError::internal)?;
            let created_at = metadata
                .modified()
                .map(DateTime::<Utc>::from)
                .unwrap_or_else(|_| Utc::now())
                .to_rfc3339();
            entries.push(BackupEntry {
                id: id.to_owned(),
                kind: kind.to_owned(),
                created_at,
                size_bytes: metadata.len(),
                file_name,
            });
        }
        entries.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(entries)
    }

    pub async fn read(&self, id: &str) -> CsResult<BackupFile> {
        let id = Uuid::parse_str(id).map_err(|_| CsError::validation("无效的备份 ID"))?;
        let entry = self
            .list()
            .await?
            .into_iter()
            .find(|entry| entry.id == id.to_string())
            .ok_or_else(|| CsError::not_found("备份文件不存在"))?;
        let content = tokio::fs::read_to_string(self.directory.join(&entry.file_name))
            .await
            .map_err(CsError::internal)?;
        Ok(BackupFile {
            file_name: entry.file_name,
            content,
        })
    }

    /// One backup run stores a single bundle file containing every category,
    /// exactly like the exported YAML, so restoring from a server backup and
    /// restoring from a file share the same document shape.
    pub async fn create(&self) -> CsResult<BackupEntry> {
        let _guard = self.lock.lock().await;
        let content = self.bundle_document().await?;
        let id = Uuid::new_v4();
        let timestamp = Utc::now().format("%Y%m%dT%H%M%SZ");
        let file_name = format!("bundle-{timestamp}-{id}.yaml");
        let target = self.directory.join(&file_name);
        let temporary = self.directory.join(format!(".{file_name}.tmp"));
        write_private_file(&temporary, &content).await?;
        tokio::fs::rename(&temporary, &target)
            .await
            .map_err(CsError::internal)?;

        let policy = self.policy().await?;
        self.prune(policy.keep_count as usize).await?;
        let now = Utc::now().to_rfc3339();
        sqlx::query("UPDATE backup_settings SET last_backup_at = ? WHERE id = 1")
            .bind(&now)
            .execute(&self.primary.pool)
            .await
            .map_err(CsError::internal)?;
        let size_bytes = content.len() as u64;
        Ok(BackupEntry {
            id: id.to_string(),
            kind: "bundle".to_owned(),
            created_at: now,
            size_bytes,
            file_name,
        })
    }

    /// The bundle stored by `create` and served by the export endpoint share
    /// one builder so the two files never drift apart.
    async fn bundle_document(&self) -> CsResult<String> {
        let mut categories = serde_json::Map::new();
        for kind in BackupKind::ALL {
            categories.insert(kind.as_str().to_owned(), self.document_value(kind).await?);
        }
        let bundle = json!({
            "apiVersion": "crabscheduler.io/backup-bundle/v1",
            "kind": "backup-bundle",
            "createdAt": Utc::now().to_rfc3339(),
            "categories": categories,
        });
        let mut content = String::new();
        write_yaml(&bundle, 0, &mut content)?;
        Ok(content)
    }

    pub async fn bundle(&self) -> CsResult<BackupFile> {
        let content = self.bundle_document().await?;
        let timestamp = Utc::now().format("%Y%m%dT%H%M%SZ");
        Ok(BackupFile {
            file_name: format!("crabscheduler-backup-{timestamp}.yaml"),
            content,
        })
    }

    async fn document_value(&self, kind: BackupKind) -> CsResult<Value> {
        let created_at = Utc::now().to_rfc3339();
        let mut document = json!({
            "apiVersion": API_VERSION,
            "kind": kind.as_str(),
            "createdAt": created_at,
        });
        let states = self.registry.snapshot().await;
        match kind {
            BackupKind::Tasks => {
                let mut spaces = Vec::with_capacity(states.len());
                for (id, state) in states.iter() {
                    // Environment variables are part of the definition: a task
                    // restored without them runs with a different configuration.
                    let jobs = state.store.list_jobs(None, None).await?;
                    let groups = state
                        .store
                        .list_job_groups()
                        .await?
                        .into_iter()
                        .map(|view| view.group)
                        .collect::<Vec<_>>();
                    spaces.push(json!({ "id": id, "groups": groups, "items": jobs }));
                }
                document["workspaces"] = Value::Array(spaces);
                document["notes"] = json!([
                    "任务环境变量和回调配置随任务一起导出；文件可能包含凭据，请妥善保管。",
                    "任务分组随任务一起导出；恢复时按名称合并。",
                    "恢复时可按“定时任务”“常驻任务”分别导入。"
                ]);
            }
            BackupKind::Workflows => {
                let mut spaces = Vec::with_capacity(states.len());
                for (id, state) in states.iter() {
                    let workflows = state.store.list_workflows().await?;
                    let items = workflows
                        .into_iter()
                        .map(|workflow| json!({ "workflow": workflow }))
                        .collect::<Vec<_>>();
                    spaces.push(json!({ "id": id, "items": items }));
                }
                document["workspaces"] = Value::Array(spaces);
                document["notes"] = json!(
                    "工作流步骤的环境变量和回调配置随工作流一起导出；文件可能包含凭据，请妥善保管。"
                );
            }
            BackupKind::Settings => {
                let default = &self.console;
                let execution_runtimes = self.primary.execution_runtimes().await?;
                let webhooks = crate::webhooks::list(&self.primary)
                    .await
                    .map_err(CsError::internal)?;
                let webhook_defaults: String = sqlx::query_scalar(
                    "SELECT webhook_defaults FROM runtime_settings WHERE id = 1",
                )
                .fetch_one(&self.primary.pool)
                .await
                .map_err(CsError::internal)?;
                let webhook_defaults: Value =
                    serde_json::from_str(&webhook_defaults).map_err(CsError::internal)?;
                document["data"] = json!({
                    "runtimeSettings": default.runtime_config.get(),
                    "scriptFilters": default.runtime_config.script_filters(),
                    "executionRuntimes": execution_runtimes,
                    "webhooks": webhooks,
                    "webhookDefaults": webhook_defaults,
                });
                document["notes"] = json!([
                    "此文件包含 Webhook 地址和请求头等敏感信息，请妥善保管。",
                    "恢复时回调保留原标识，任务和工作流的回调配置因此仍然有效；请先恢复本分类，再恢复任务与工作流。"
                ]);
            }
            BackupKind::Users => {
                let users = sqlx::query(
                    "SELECT username, enabled, can_write, workspace_ids, agent_ids, agent_labels FROM console_users ORDER BY username",
                )
                .fetch_all(&self.primary.pool)
                .await
                .map_err(CsError::internal)?;
                let mut items = Vec::with_capacity(users.len());
                for row in users {
                    let workspace_ids: String =
                        row.try_get("workspace_ids").map_err(CsError::internal)?;
                    let workspace_ids: Vec<String> =
                        serde_json::from_str(&workspace_ids).map_err(CsError::internal)?;
                    let agent_ids: String = row.try_get("agent_ids").map_err(CsError::internal)?;
                    let agent_ids: Vec<String> =
                        serde_json::from_str(&agent_ids).map_err(CsError::internal)?;
                    let agent_labels: String =
                        row.try_get("agent_labels").map_err(CsError::internal)?;
                    let agent_labels: Value =
                        serde_json::from_str(&agent_labels).map_err(CsError::internal)?;
                    items.push(json!({
                        "username": row.try_get::<String, _>("username").map_err(CsError::internal)?,
                        "enabled": row.try_get::<bool, _>("enabled").map_err(CsError::internal)?,
                        "canWrite": row.try_get::<bool, _>("can_write").map_err(CsError::internal)?,
                        "workspaceIds": workspace_ids,
                        "agentIds": agent_ids,
                        "agentLabels": agent_labels,
                    }));
                }
                document["data"] = json!({ "users": items });
                document["notes"] =
                    json!(["不包含密码哈希；新恢复的用户需要由管理员重置密码后启用。"]);
            }
        }
        Ok(document)
    }

    pub async fn restore(
        &self,
        kind: BackupKind,
        request: RestoreRequest,
    ) -> CsResult<RestoreResult> {
        let document = &request.document;
        if document.get("apiVersion").and_then(Value::as_str) != Some(API_VERSION)
            || document.get("kind").and_then(Value::as_str) != Some(kind.as_str())
        {
            return Err(CsError::validation(
                "YAML 的 apiVersion 或 kind 与所选备份类型不符",
            ));
        }
        if matches!(kind, BackupKind::Settings) {
            return self.restore_settings(document, request.mode).await;
        }
        if matches!(kind, BackupKind::Users) {
            return self.restore_users(document, request.mode).await;
        }
        let selected = request
            .workspace_ids
            .iter()
            .cloned()
            .collect::<std::collections::HashSet<_>>();
        if selected.is_empty() {
            return Err(CsError::validation("至少选择一个目标工作空间"));
        }
        let states = self.registry.snapshot().await;
        if let Some(id) = selected.iter().find(|id| !states.contains_key(*id)) {
            return Err(CsError::validation(format!("未知工作空间：{id}")));
        }
        let spaces = document
            .get("workspaces")
            .and_then(Value::as_array)
            .ok_or_else(|| CsError::validation("YAML 缺少 workspaces 数组"))?;
        for id in &selected {
            if !spaces
                .iter()
                .any(|source| source.get("id").and_then(Value::as_str) == Some(id))
            {
                return Err(CsError::validation(format!(
                    "所选空间在 YAML 中不存在：{id}"
                )));
            }
        }
        let mut imported = 0;
        let mut skipped = 0;
        let mut restored_spaces = Vec::new();
        // Empty means "both": a caller that predates the split keeps the old
        // behaviour of restoring every job in the file.
        let wanted_kinds: Option<std::collections::HashSet<TaskKind>> =
            if request.task_kinds.is_empty() {
                None
            } else {
                Some(request.task_kinds.iter().copied().collect())
            };
        for source in spaces {
            let source_id = source
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| CsError::validation("工作空间条目缺少 id"))?;
            if !selected.contains(source_id) {
                continue;
            }
            let state = self
                .registry
                .get(source_id)
                .await
                .ok_or_else(|| CsError::validation(format!("未知工作空间：{source_id}")))?;
            let items = source
                .get("items")
                .and_then(Value::as_array)
                .ok_or_else(|| CsError::validation("工作空间条目缺少 items 数组"))?;
            match kind {
                BackupKind::Tasks => {
                    // Groups are restored before jobs so `jobs.group_id` keeps a
                    // valid reference. Names are matched case-insensitively, so a
                    // group that already exists under another id is reused.
                    let mut group_map: std::collections::HashMap<Uuid, Uuid> =
                        std::collections::HashMap::new();
                    if let Some(groups) = source.get("groups").and_then(Value::as_array) {
                        for item in groups {
                            let group: JobGroup =
                                serde_json::from_value(item.clone()).map_err(|error| {
                                    CsError::validation(format!("分组格式无效：{error}"))
                                })?;
                            let name = crate::http::job_groups::normalize_group_name(&group.name)?;
                            let exists_by_id: bool = sqlx::query_scalar(
                                "SELECT EXISTS(SELECT 1 FROM job_groups WHERE id = ?)",
                            )
                            .bind(group.id.to_string())
                            .fetch_one(&state.store.pool)
                            .await
                            .map_err(CsError::internal)?;
                            if exists_by_id {
                                if matches!(request.mode, RestoreMode::Overwrite) {
                                    let mut updated = group.clone();
                                    updated.name = name;
                                    updated.updated_at = Utc::now();
                                    state.store.save_job_group(&updated).await?;
                                }
                                group_map.insert(group.id, group.id);
                                continue;
                            }
                            if let Some(existing) =
                                state.store.find_job_group_by_name(&name).await?
                            {
                                group_map.insert(group.id, existing.id);
                                continue;
                            }
                            let mut created = group.clone();
                            created.name = name;
                            state.store.insert_job_group(&created).await?;
                            group_map.insert(group.id, group.id);
                        }
                    }
                    let mut seen = std::collections::HashSet::new();
                    let mut imported_jobs = Vec::with_capacity(items.len());
                    for item in items {
                        let mut job: Job =
                            serde_json::from_value(item.clone()).map_err(|error| {
                                CsError::validation(format!("任务格式无效：{error}"))
                            })?;
                        // Drop references to groups that are missing from the
                        // file. Legacy backups have no `groups` array at all, so
                        // a group that still exists in the workspace is kept.
                        if let Some(group_id) = job.group_id {
                            job.group_id = match group_map.get(&group_id).copied() {
                                Some(mapped) => Some(mapped),
                                None => state
                                    .store
                                    .get_job_group(group_id)
                                    .await
                                    .ok()
                                    .map(|group| group.id),
                            };
                        }
                        if !seen.insert(job.id) {
                            return Err(CsError::validation("YAML 中存在重复任务 ID"));
                        }
                        // Restoring only one of the two categories is how an
                        // operator keeps, say, all resident workers untouched
                        // while re-importing the scheduled ones.
                        if wanted_kinds
                            .as_ref()
                            .is_some_and(|kinds| !kinds.contains(&TaskKind::of(&job)))
                        {
                            skipped += 1;
                            continue;
                        }
                        // Environment variables are part of the definition and
                        // are validated by `normalized_execution` below.
                        job.execution =
                            crate::http::jobs::normalized_execution(&state, job.execution.take())
                                .await
                                .map_err(|error| {
                                    CsError::validation(format!(
                                        "任务 {} 缺少可用的执行运行时（{}）；备份来自运行时可选或内置的旧版本，请先在旧版本中为它选择运行时再备份",
                                        job.name,
                                        error
                                    ))
                                })?;
                        if let Some(notification) = &job.notification {
                            crate::http::webhook_settings::validate_job_notification(
                                &state,
                                notification,
                            )
                            .await
                            .map_err(|error| {
                                CsError::validation(format!(
                                    "任务 {} 的回调不可用（{}）；请先恢复“参数配置”分类，或在控制台重新选择回调",
                                    job.name,
                                    error.message()
                                ))
                            })?;
                        }
                        crate::http::jobs::validate_job(&job)?;
                        // A restored definition may be edited by hand; only a
                        // disabled task keeps a server-side disable reason.
                        job.disable_reason = job.disable_reason.filter(|_| !job.enabled);
                        let exists: bool =
                            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM jobs WHERE id = ?)")
                                .bind(job.id.to_string())
                                .fetch_one(&state.store.pool)
                                .await
                                .map_err(CsError::internal)?;
                        if exists && matches!(request.mode, RestoreMode::Overwrite) {
                            let running: bool = sqlx::query_scalar(
                                "SELECT EXISTS(SELECT 1 FROM job_runs WHERE job_id = ? AND status IN ('queued', 'running'))",
                            )
                            .bind(job.id.to_string())
                            .fetch_one(&state.store.pool)
                            .await
                            .map_err(CsError::internal)?;
                            if running {
                                return Err(CsError::conflict(format!(
                                    "任务 {} 有排队或运行中的实例，不能覆盖",
                                    job.name
                                )));
                            }
                        }
                        let deleted: bool = sqlx::query_scalar(
                            "SELECT EXISTS(SELECT 1 FROM jobs WHERE id = ? AND deleted_at IS NOT NULL)",
                        )
                        .bind(job.id.to_string())
                        .fetch_one(&state.store.pool)
                        .await
                        .map_err(CsError::internal)?;
                        imported_jobs.push((job, exists, deleted));
                    }
                    for (mut job, exists, deleted) in imported_jobs {
                        if deleted {
                            // A deleted job still owns its row, so it has to be
                            // revived instead of inserted, and the restored
                            // definition has to overwrite the tombstone.
                            sqlx::query("UPDATE jobs SET deleted_at = NULL WHERE id = ?")
                                .bind(job.id.to_string())
                                .execute(&state.store.pool)
                                .await
                                .map_err(CsError::internal)?;
                            job.updated_at = Utc::now();
                            state.store.save_job(&job).await?;
                            imported += 1;
                        } else if exists && matches!(request.mode, RestoreMode::Merge) {
                            skipped += 1;
                        } else if exists {
                            job.updated_at = Utc::now();
                            state.store.save_job(&job).await?;
                            imported += 1;
                        } else {
                            state.store.insert_job(&job).await?;
                            imported += 1;
                        }
                    }
                }
                BackupKind::Workflows => {
                    let mut seen = std::collections::HashSet::new();
                    for item in items {
                        // Workflows written before step DAGs have no `dependsOn` key at all;
                        // their steps only ever ran as a chain, so restore them that way
                        // instead of turning every step into a parallel entry point.
                        let declares_dependencies = item
                            .get("workflow")
                            .and_then(|workflow| workflow.get("steps"))
                            .and_then(Value::as_array)
                            .is_some_and(|steps| {
                                steps.iter().any(|step| step.get("dependsOn").is_some())
                            });
                        let mut workflow: Workflow = serde_json::from_value(
                            item.get("workflow").cloned().ok_or_else(|| {
                                CsError::validation("工作流条目缺少 workflow 对象")
                            })?,
                        )
                        .map_err(|error| CsError::validation(format!("工作流格式无效：{error}")))?;
                        // Backups created before independent workflow steps stored Jobs in a
                        // sibling `steps` array. Import them as copied step definitions so the
                        // restored workflow no longer owns or hides those standalone tasks.
                        if workflow.steps.is_empty() {
                            if let Some(legacy_steps) = item.get("steps").and_then(Value::as_array)
                            {
                                let mut previous: Option<Uuid> = None;
                                for legacy in legacy_steps {
                                    let job: Job = serde_json::from_value(legacy.clone()).map_err(
                                        |error| {
                                            CsError::validation(format!(
                                                "旧版工作流步骤格式无效：{error}"
                                            ))
                                        },
                                    )?;
                                    if workflow.notification.is_none() {
                                        workflow.notification = job.notification.clone();
                                    }
                                    let id = Uuid::new_v4();
                                    workflow.steps.push(WorkflowStep {
                                        id,
                                        name: job.name,
                                        description: job.description,
                                        command: job.command,
                                        script_path: job.script_path,
                                        working_dir: job.working_dir,
                                        execution_mode: job.execution_mode,
                                        max_concurrency: job.max_concurrency,
                                        timeout_secs: job.timeout_secs,
                                        labels: job.labels,
                                        // Legacy steps kept their own node targets.
                                        agent_ids: job.agent_ids,
                                        execution: job.execution,
                                        retry_policy: job.retry_policy,
                                        // Old workflows ran as a chain.
                                        depends_on: previous.into_iter().collect(),
                                    });
                                    previous = Some(id);
                                }
                            }
                        }
                        if !declares_dependencies {
                            let mut previous: Option<Uuid> = None;
                            for step in &mut workflow.steps {
                                step.depends_on = previous.into_iter().collect();
                                previous = Some(step.id);
                            }
                        }
                        if workflow.steps.is_empty()
                            || workflow.steps.len() > 32
                            || workflow.name.trim().is_empty()
                            || workflow.name.trim().len() > 120
                            || !seen.insert(workflow.id)
                        {
                            return Err(CsError::validation("工作流步骤为空或存在重复工作流 ID"));
                        }
                        cs_core::schedule::validate(
                            workflow.schedule_kind,
                            workflow.schedule_expr.trim(),
                        )?;
                        let workflow_exists: bool = sqlx::query_scalar(
                            "SELECT EXISTS(SELECT 1 FROM workflows WHERE id = ?)",
                        )
                        .bind(workflow.id.to_string())
                        .fetch_one(&state.store.pool)
                        .await
                        .map_err(CsError::internal)?;
                        if workflow_exists && matches!(request.mode, RestoreMode::Merge) {
                            skipped += 1;
                            continue;
                        }
                        if workflow_exists {
                            let active: bool = sqlx::query_scalar(
                                "SELECT EXISTS(SELECT 1 FROM workflow_runs WHERE workflow_id = ? AND status IN ('queued', 'running'))",
                            )
                            .bind(workflow.id.to_string())
                            .fetch_one(&state.store.pool)
                            .await
                            .map_err(CsError::internal)?;
                            if active {
                                return Err(CsError::conflict(format!(
                                    "工作流 {} 有排队或运行中的实例，不能覆盖",
                                    workflow.name
                                )));
                            }
                        }
                        let mut step_ids = std::collections::HashSet::new();
                        if let Some(notification) = &workflow.notification {
                            crate::http::webhook_settings::validate_job_notification(
                                &state,
                                notification,
                            )
                            .await
                            .map_err(|error| {
                                CsError::validation(format!(
                                    "工作流 {} 的回调不可用（{}）；请先恢复“参数配置”分类，或在控制台重新选择回调",
                                    workflow.name,
                                    error.message()
                                ))
                            })?;
                        }
                        for step in &mut workflow.steps {
                            if !step_ids.insert(step.id) {
                                return Err(CsError::validation("工作流步骤 ID 重复"));
                            }
                            // Step environment variables come from the file and
                            // are validated like a task's.
                            step.execution = crate::http::jobs::normalized_execution(
                                &state,
                                step.execution.take(),
                            )
                            .await?;
                            if step
                                .script_path
                                .as_deref()
                                .is_some_and(|path| !cs_core::release::valid_path(path))
                            {
                                return Err(CsError::validation(format!(
                                    "工作流步骤 {} 的脚本路径无效",
                                    step.name
                                )));
                            }
                            if step.script_path.is_some() {
                                step.working_dir = None;
                            }
                            if step.name.trim().is_empty()
                                || step.name.trim().len() > 120
                                || !(1..=cs_core::api::MAX_TASK_TIMEOUT_SECS)
                                    .contains(&step.timeout_secs)
                                || step.execution_mode == JobExecutionMode::All
                                || step.max_concurrency < 1
                                || (step.script_path.is_none() && step.command.trim().is_empty())
                                || crate::http::jobs::configured_runtime_id(step.execution.as_ref())
                                    .is_none()
                            {
                                return Err(CsError::validation(format!(
                                    "工作流 {} 的步骤 {} 配置无效（缺少脚本/命令或执行运行时）；请先在旧版本中补全再备份",
                                    workflow.name, step.name
                                )));
                            }
                        }
                        let step_order = cs_core::model::order_workflow_steps(&workflow.steps)
                            .map_err(|error| match error {
                                cs_core::model::StepGraphError::UnknownDependency(_) => {
                                    CsError::validation(format!(
                                        "工作流 {} 的步骤依赖了不存在的前置步骤",
                                        workflow.name
                                    ))
                                }
                                cs_core::model::StepGraphError::Cycle(_) => CsError::validation(
                                    format!("工作流 {} 的步骤依赖形成了循环", workflow.name),
                                ),
                            })?;
                        let mut steps_by_id = workflow
                            .steps
                            .drain(..)
                            .map(|step| (step.id, step))
                            .collect::<std::collections::HashMap<_, _>>();
                        workflow.steps = step_order
                            .into_iter()
                            .filter_map(|id| steps_by_id.remove(&id))
                            .collect();
                        workflow.disable_reason =
                            workflow.disable_reason.filter(|_| !workflow.enabled);
                        workflow.updated_at = Utc::now();
                        state.store.save_workflow(&workflow).await?;
                        imported += 1;
                    }
                }
                BackupKind::Settings | BackupKind::Users => unreachable!(),
            }
            restored_spaces.push(source_id.to_owned());
        }
        Ok(RestoreResult {
            imported,
            skipped,
            workspaces: restored_spaces,
            warnings: vec![
                "环境变量和回调配置已随任务、工作流一起恢复；来源文件可能包含凭据，请确认其存放位置。"
                    .to_owned(),
            ],
        })
    }

    /// Restore the global settings category: runtimes, callbacks and the
    /// policies around them.
    ///
    /// Callbacks keep their identifiers. Tasks and workflows reference
    /// webhook ids inside `notification.webhooks`, so regenerating ids would
    /// leave every restored task subscribed to nothing — the console's own
    /// webhook endpoint assigns ids to new destinations only.
    async fn restore_settings(
        &self,
        document: &Value,
        mode: RestoreMode,
    ) -> CsResult<RestoreResult> {
        let data = document
            .get("data")
            .ok_or_else(|| CsError::validation("YAML 缺少 data 对象"))?;
        let mut imported = 0usize;
        let mut warnings = Vec::new();

        if let Some(raw) = data.get("executionRuntimes") {
            let mut runtimes: Vec<ExecutionRuntime> = serde_json::from_value(raw.clone())
                .map_err(|error| CsError::validation(format!("运行时配置格式无效：{error}")))?;
            let mut seen = std::collections::HashSet::new();
            for runtime in &mut runtimes {
                runtime.name = runtime.name.trim().to_owned();
                runtime.program = runtime.program.trim().to_owned();
                if !crate::http::execution_runtimes::valid_runtime_id(&runtime.id) {
                    return Err(CsError::validation(format!(
                        "运行时标识 `{}` 无效：须以小写字母开头，最多 48 个小写字母、数字、连字符或下划线",
                        runtime.id
                    )));
                }
                if !seen.insert(runtime.id.clone()) {
                    return Err(CsError::validation(format!(
                        "运行时标识重复：{}",
                        runtime.id
                    )));
                }
                if runtime.name.is_empty()
                    || runtime.program.is_empty()
                    || runtime.program.contains('\0')
                {
                    return Err(CsError::validation(format!(
                        "运行时 {} 缺少名称或有效的可执行文件",
                        runtime.id
                    )));
                }
                crate::http::execution_runtimes::validate_process_options(
                    &runtime.args,
                    &runtime.env,
                )?;
            }
            let restored = runtimes.len();
            let existing = self.primary.execution_runtimes().await?;
            let saved = match mode {
                RestoreMode::Overwrite => {
                    let kept = runtimes
                        .iter()
                        .map(|runtime| runtime.id.as_str())
                        .collect::<std::collections::HashSet<_>>();
                    let used = self.used_runtime_ids().await?;
                    if let Some(dropped) = existing.iter().find(|runtime| {
                        !kept.contains(runtime.id.as_str()) && used.contains(&runtime.id)
                    }) {
                        return Err(CsError::conflict(format!(
                            "运行时 {} 仍被任务或工作流使用，不能通过覆盖删除",
                            dropped.name
                        )));
                    }
                    runtimes
                }
                RestoreMode::Merge => {
                    let mut merged = existing;
                    for runtime in runtimes {
                        match merged.iter_mut().find(|saved| saved.id == runtime.id) {
                            Some(slot) => *slot = runtime,
                            None => merged.push(runtime),
                        }
                    }
                    merged
                }
            };
            self.primary.save_execution_runtimes(&saved).await?;
            imported += restored;
        }

        let hooks = match data.get("webhooks") {
            Some(raw) => {
                let mut hooks: Vec<Webhook> = serde_json::from_value(raw.clone())
                    .map_err(|error| CsError::validation(format!("回调配置格式无效：{error}")))?;
                if hooks.len() > 50 {
                    return Err(CsError::validation("单个备份最多恢复 50 个回调"));
                }
                let mut seen = std::collections::HashSet::new();
                for hook in &mut hooks {
                    hook.name = hook.name.trim().to_owned();
                    hook.url = hook.url.trim().to_owned();
                    if hook.name.is_empty()
                        || hook.name.chars().count() > 100
                        || hook.url.len() > 4096
                        || webhooks::validate_url(&hook.url).is_err()
                    {
                        return Err(CsError::validation(format!(
                            "回调“{}”的名称或地址无效（需要公网 HTTP(S) 且不含凭据）",
                            hook.name
                        )));
                    }
                    hook.headers = crate::http::webhook_settings::validate_headers(&hook.headers)
                        .map_err(|error| {
                        CsError::validation(format!(
                            "回调“{}”的请求头无效：{}",
                            hook.name,
                            error.message()
                        ))
                    })?;
                    hook.body = crate::http::webhook_settings::normalize_body(
                        hook.body.take(),
                        hook.content_type,
                    )
                    .map_err(|error| {
                        CsError::validation(format!(
                            "回调“{}”的请求体无效：{}",
                            hook.name,
                            error.message()
                        ))
                    })?;
                    if !seen.insert(hook.id) {
                        return Err(CsError::validation("回调标识重复，无法恢复"));
                    }
                }
                Some(hooks)
            }
            None => None,
        };
        let restore_defaults = match data.get("webhookDefaults") {
            Some(raw) => {
                let defaults: WebhookDefaults = serde_json::from_value(raw.clone())
                    .map_err(|error| CsError::validation(format!("默认回调格式无效：{error}")))?;
                for target in &defaults.webhooks {
                    let events = target
                        .events
                        .iter()
                        .collect::<std::collections::HashSet<_>>();
                    if events.is_empty() || events.len() != target.events.len() {
                        return Err(CsError::validation(
                            "默认回调的事件须至少选择一个且不能重复",
                        ));
                    }
                }
                Some(defaults)
            }
            None => None,
        };
        if hooks.is_some() || restore_defaults.is_some() {
            let mut tx = self.primary.pool.begin().await.map_err(CsError::internal)?;
            let stored: String =
                sqlx::query_scalar("SELECT webhook_defaults FROM runtime_settings WHERE id = 1")
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(CsError::internal)?;
            let mut final_defaults: WebhookDefaults =
                serde_json::from_str(&stored).map_err(CsError::internal)?;
            let mut final_hooks = webhooks::list(&self.primary)
                .await
                .map_err(CsError::internal)?;
            let restored_hooks = hooks.as_ref().map_or(0, Vec::len);
            if let Some(hooks) = hooks {
                final_hooks = match mode {
                    RestoreMode::Overwrite => {
                        let kept = hooks
                            .iter()
                            .map(|hook| hook.id)
                            .collect::<std::collections::HashSet<_>>();
                        let used = self.used_webhook_ids().await?;
                        if let Some(dropped) = final_hooks
                            .iter()
                            .find(|hook| !kept.contains(&hook.id) && used.contains(&hook.id))
                        {
                            return Err(CsError::conflict(format!(
                                "回调“{}”仍被任务或工作流使用，不能通过覆盖删除",
                                dropped.name
                            )));
                        }
                        hooks
                    }
                    RestoreMode::Merge => {
                        let mut merged = final_hooks;
                        for hook in hooks {
                            match merged.iter_mut().find(|saved| saved.id == hook.id) {
                                Some(slot) => *slot = hook,
                                None => merged.push(hook),
                            }
                        }
                        merged
                    }
                };
            }
            if let Some(defaults) = restore_defaults {
                final_defaults = defaults;
            }
            let kept_ids: std::collections::HashSet<_> =
                final_hooks.iter().map(|hook| hook.id).collect();
            let dropped_count = final_defaults
                .webhooks
                .iter()
                .filter(|target| !kept_ids.contains(&target.webhook_id))
                .count();
            if dropped_count > 0 {
                final_defaults
                    .webhooks
                    .retain(|target| kept_ids.contains(&target.webhook_id));
                warnings.push(
                    "部分默认回调指向的 Webhook 不在本次恢复内容中，已从默认通知里移除。"
                        .to_owned(),
                );
            }
            sqlx::query(
                "UPDATE runtime_settings SET webhooks = ?, webhook_defaults = ? WHERE id = 1",
            )
            .bind(serde_json::to_string(&final_hooks).map_err(CsError::internal)?)
            .bind(serde_json::to_string(&final_defaults).map_err(CsError::internal)?)
            .execute(&mut *tx)
            .await
            .map_err(CsError::internal)?;
            tx.commit().await.map_err(CsError::internal)?;
            imported += restored_hooks;
            warnings.push(
                "参数配置包含回调地址与请求头，请确认备份文件的存放位置与访问权限。".to_owned(),
            );
        }

        if let Some(raw) = data.get("scriptFilters") {
            let filters: ScriptFilters = serde_json::from_value(raw.clone())
                .map_err(|error| CsError::validation(format!("脚本隐藏规则格式无效：{error}")))?;
            self.console
                .runtime_config
                .update_script_filters(filters.hide_patterns)
                .await?;
            imported += 1;
        }

        if let Some(raw) = data.get("runtimeSettings") {
            let settings: RuntimeSettings = serde_json::from_value(raw.clone())
                .map_err(|error| CsError::validation(format!("运行参数格式无效：{error}")))?;
            let config = &self.console.runtime_config;
            config.update(settings.agent_heartbeat).await?;
            config
                .update_log_capture(
                    settings.log_capture.head_lines,
                    settings.log_capture.tail_lines,
                    Some(settings.log_capture.max_stream_kib),
                )
                .await?;
            config.update_retention(settings.retention).await?;
            config
                .update_failure_guard(settings.auto_disable_after_failures)
                .await?;
            imported += 1;
        }

        Ok(RestoreResult {
            imported,
            skipped: 0,
            workspaces: Vec::new(),
            warnings,
        })
    }

    /// Runtime identifiers referenced by tasks and workflow steps, so an
    /// overwrite cannot delete one that is still in use.
    async fn used_runtime_ids(&self) -> CsResult<std::collections::HashSet<String>> {
        let mut used = std::collections::HashSet::new();
        let states = self.registry.snapshot().await;
        for (_, state) in states.iter() {
            for job in state.store.list_jobs(None, None).await? {
                used.extend(
                    job.execution
                        .and_then(|execution| execution.runtime_id)
                        .into_iter(),
                );
            }
            for workflow in state.store.list_workflows().await? {
                for step in workflow.steps {
                    used.extend(
                        step.execution
                            .and_then(|execution| execution.runtime_id)
                            .into_iter(),
                    );
                }
            }
        }
        Ok(used)
    }

    /// Callbacks referenced by tasks and workflows, for the same reason.
    async fn used_webhook_ids(&self) -> CsResult<std::collections::HashSet<Uuid>> {
        let mut used = std::collections::HashSet::new();
        let states = self.registry.snapshot().await;
        for (_, state) in states.iter() {
            for job in state.store.list_jobs(None, None).await? {
                if let Some(notification) = job.notification {
                    used.extend(notification.webhooks.iter().map(|target| target.webhook_id));
                }
            }
            for workflow in state.store.list_workflows().await? {
                if let Some(notification) = workflow.notification {
                    used.extend(notification.webhooks.iter().map(|target| target.webhook_id));
                }
            }
        }
        Ok(used)
    }

    async fn restore_users(&self, document: &Value, mode: RestoreMode) -> CsResult<RestoreResult> {
        let users = document
            .get("data")
            .and_then(|data| data.get("users"))
            .and_then(Value::as_array)
            .ok_or_else(|| CsError::validation("YAML 缺少 data.users 数组"))?;
        if users.len() > 1_000 {
            return Err(CsError::validation("单个用户备份最多支持 1000 个账号"));
        }
        let admin_name = self.admin_name.to_ascii_lowercase();
        let states = self.registry.snapshot().await;
        let workspace_ids = states
            .keys()
            .cloned()
            .collect::<std::collections::HashSet<_>>();
        let mut imported = 0;
        let mut skipped = 0;
        let mut seen = std::collections::HashSet::new();
        let password_hash = tokio::task::spawn_blocking(unusable_password_hash)
            .await
            .map_err(CsError::internal)??;
        for user in users {
            let username = user
                .get("username")
                .and_then(Value::as_str)
                .ok_or_else(|| CsError::validation("用户条目缺少 username"))?
                .trim()
                .to_ascii_lowercase();
            if username.is_empty()
                || username.len() > 64
                || !username
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                || username == admin_name
                || !seen.insert(username.clone())
            {
                return Err(CsError::validation(format!(
                    "无效或重复的用户名：{username}"
                )));
            }
            let can_write = user
                .get("canWrite")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let raw_grants = user
                .get("workspaceIds")
                .and_then(Value::as_array)
                .ok_or_else(|| CsError::validation(format!("用户 {username} 缺少 workspaceIds")))?;
            let mut grants = Vec::new();
            for grant in raw_grants {
                let id = grant
                    .as_str()
                    .ok_or_else(|| CsError::validation("workspaceIds 必须是字符串数组"))?;
                if !workspace_ids.contains(id) || grants.iter().any(|saved| saved == id) {
                    return Err(CsError::validation(format!(
                        "用户 {username} 的工作空间授权无效"
                    )));
                }
                grants.push(id.to_owned());
            }
            let agent_ids = user
                .get("agentIds")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut validated_agent_ids = Vec::new();
            for grant in agent_ids {
                let id = grant
                    .as_str()
                    .ok_or_else(|| CsError::validation("agentIds 必须是字符串数组"))?;
                Uuid::parse_str(id).map_err(|_| CsError::validation("Agent ID 无效"))?;
                if validated_agent_ids.iter().any(|saved| saved == id) {
                    return Err(CsError::validation("agentIds 不能重复"));
                }
                validated_agent_ids.push(id.to_owned());
            }
            let agent_labels = user
                .get("agentLabels")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for label in &agent_labels {
                if label
                    .get("key")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                    || label.get("value").and_then(Value::as_str).is_none()
                {
                    return Err(CsError::validation("agentLabels 条目无效"));
                }
            }
            let agent_labels = serde_json::to_string(&agent_labels).map_err(CsError::internal)?;
            let agent_ids =
                serde_json::to_string(&validated_agent_ids).map_err(CsError::internal)?;
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM console_users WHERE username = ?)")
                    .bind(&username)
                    .fetch_one(&self.primary.pool)
                    .await
                    .map_err(CsError::internal)?;
            if exists && matches!(mode, RestoreMode::Merge) {
                skipped += 1;
                continue;
            }
            if exists {
                sqlx::query(
                    "UPDATE console_users SET enabled = 0, can_write = ?, workspace_ids = ?, agent_ids = ?, agent_labels = ? WHERE username = ?",
                )
                .bind(can_write)
                .bind(serde_json::to_string(&grants).map_err(CsError::internal)?)
                .bind(&agent_ids)
                .bind(&agent_labels)
                .bind(&username)
                .execute(&self.primary.pool)
                .await
                .map_err(CsError::internal)?;
            } else {
                sqlx::query(
                    "INSERT INTO console_users (username, password_hash, enabled, can_write, workspace_ids, agent_ids, agent_labels) VALUES (?, ?, 0, ?, ?, ?, ?)",
                )
                .bind(&username)
                .bind(&password_hash)
                .bind(can_write)
                .bind(serde_json::to_string(&grants).map_err(CsError::internal)?)
                .bind(&agent_ids)
                .bind(&agent_labels)
                .execute(&self.primary.pool)
                .await
                .map_err(CsError::internal)?;
            }
            self.auth.revoke(&username).await;
            imported += 1;
        }
        Ok(RestoreResult {
            imported,
            skipped,
            workspaces: Vec::new(),
            warnings: vec![
                "恢复的账号均为停用状态且不含密码；管理员须重置密码后再启用。".to_owned(),
            ],
        })
    }

    /// Prune only today's bundle files; legacy per-category files stay so no
    /// existing backup history is lost.
    async fn prune(&self, keep: usize) -> CsResult<()> {
        let entries = self.list().await?;
        for old in entries
            .into_iter()
            .filter(|entry| entry.kind == "bundle")
            .skip(keep)
        {
            tokio::fs::remove_file(self.directory.join(old.file_name))
                .await
                .map_err(CsError::internal)?;
        }
        Ok(())
    }
}

fn unusable_password_hash() -> CsResult<String> {
    use argon2::password_hash::{PasswordHasher, SaltString};
    use argon2::Argon2;
    let password = format!("{}{}", Uuid::new_v4(), Uuid::new_v4());
    let salt = SaltString::encode_b64(Uuid::new_v4().as_bytes()).map_err(CsError::internal)?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(CsError::internal)
}

pub fn spawn(backups: &BackupService) -> tokio::task::JoinHandle<()> {
    backups.spawn()
}

async fn write_private_file(path: &Path, content: &str) -> CsResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let path = path.to_owned();
        let content = content.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?;
            std::io::Write::write_all(&mut file, content.as_bytes())?;
            file.sync_all()
        })
        .await
        .map_err(CsError::internal)?
        .map_err(CsError::internal)
    }
    #[cfg(not(unix))]
    {
        tokio::fs::write(path, content)
            .await
            .map_err(CsError::internal)
    }
}

fn write_yaml(value: &Value, indent: usize, output: &mut String) -> CsResult<()> {
    match value {
        Value::Object(map) if map.is_empty() => output.push_str("{}"),
        Value::Object(map) => {
            for (index, (key, value)) in map.iter().enumerate() {
                if index > 0 {
                    output.push('\n');
                }
                write_indent(output, indent);
                output.push_str(&serde_json::to_string(key).map_err(CsError::internal)?);
                output.push(':');
                write_yaml_child(value, indent, output)?;
            }
        }
        Value::Array(items) if items.is_empty() => output.push_str("[]"),
        Value::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                if index > 0 {
                    output.push('\n');
                }
                write_indent(output, indent);
                output.push('-');
                write_yaml_child(value, indent, output)?;
            }
        }
        scalar => output.push_str(&yaml_scalar(scalar)?),
    }
    Ok(())
}

fn write_yaml_child(value: &Value, indent: usize, output: &mut String) -> CsResult<()> {
    match value {
        Value::Object(map) if map.is_empty() => output.push_str(" {}"),
        Value::Array(items) if items.is_empty() => output.push_str(" []"),
        Value::Object(_) | Value::Array(_) => {
            output.push('\n');
            write_yaml(value, indent + 2, output)?;
        }
        scalar => {
            output.push(' ');
            output.push_str(&yaml_scalar(scalar)?);
        }
    }
    Ok(())
}

fn yaml_scalar(value: &Value) -> CsResult<String> {
    match value {
        Value::String(value) => serde_json::to_string(value).map_err(CsError::internal),
        Value::Null => Ok("null".to_owned()),
        Value::Bool(value) => Ok(value.to_string()),
        Value::Number(value) => Ok(value.to_string()),
        Value::Array(_) | Value::Object(_) => unreachable!("container scalar"),
    }
}

fn write_indent(output: &mut String, indent: usize) {
    output.extend(std::iter::repeat_n(' ', indent));
}
