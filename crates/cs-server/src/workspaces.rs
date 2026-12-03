use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result};
use cs_core::api::{valid_workspace_id, ScriptVersionSource, WorkspaceCatalog};
use sqlx::sqlite::SqliteConnectOptions;

use crate::{state::AppState, store::Store, Config};

pub type Workspaces = BTreeMap<String, AppState>;

pub(crate) fn catalog(default_id: String, states: &Workspaces) -> WorkspaceCatalog {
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
    }
}

fn configured_dirs(value: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let text = value
        .to_str()
        .context("`[workspaces]` in cs-server.toml must be UTF-8")?;
    // Only a JSON object is accepted: `{"default":"scripts","ops":"/srv/ops-scripts"}`.
    // A bare path such as `scripts` is rejected so workspace IDs are always explicit.
    if !text.trim_start().starts_with('{') {
        anyhow::bail!(
            "--scripts-dir / --workspaces must be a JSON object mapping workspace IDs to \
             directories, e.g. {{\"default\":\"scripts\"}}"
        );
    }
    // Visit entries directly so duplicate IDs are rejected instead of silently overwritten.
    struct Directories;
    impl<'de> serde::de::Visitor<'de> for Directories {
        type Value = BTreeMap<String, PathBuf>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a JSON object mapping workspace IDs to script directories")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> Result<Self::Value, M::Error> {
            let mut dirs = BTreeMap::new();
            while let Some((id, path)) = map.next_entry::<String, PathBuf>()? {
                if !valid_workspace_id(&id) || path.as_os_str().is_empty() {
                    return Err(serde::de::Error::custom(format!(
                        "invalid workspace entry `{id}`"
                    )));
                }
                if dirs.insert(id, path).is_some() {
                    return Err(serde::de::Error::custom("duplicate workspace ID"));
                }
            }
            Ok(dirs)
        }
    }
    use serde::Deserializer;
    let mut parser = serde_json::Deserializer::from_str(text);
    let dirs = parser
        .deserialize_map(Directories)
        .context("invalid --scripts-dir / --workspaces value")?;
    parser.end()?;
    anyhow::ensure!(!dirs.is_empty(), "configure at least one workspace");
    Ok(dirs)
}

fn ensure_private_storage(
    path: &Path,
    roots: &BTreeMap<String, PathBuf>,
    web: Option<&Path>,
) -> Result<()> {
    // Resolve existing symlinks even when the target file or directory is not created yet.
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

pub async fn load(config: Config) -> Result<(WorkspaceCatalog, Workspaces)> {
    let dirs = configured_dirs(&config.scripts_dir)?;
    anyhow::ensure!(
        config.agent_token != "dev-agent-token-change-me" && config.agent_token.len() >= 16,
        "agent_token must be non-default and at least 16 characters"
    );
    let mut roots = BTreeMap::new();
    for (id, dir) in &dirs {
        if dirs.len() == 1 {
            tokio::fs::create_dir_all(dir).await?;
        }
        let root = tokio::fs::canonicalize(dir).await.with_context(|| {
            format!(
                "workspace `{id}` script directory `{}` must exist",
                dir.display()
            )
        })?;
        anyhow::ensure!(root.is_dir(), "workspace `{id}` must point to a directory");
        anyhow::ensure!(
            !roots
                .values()
                .any(|other: &PathBuf| other.starts_with(&root) || root.starts_with(other)),
            "workspace `{id}` overlaps another script directory"
        );
        roots.insert(id.clone(), root);
    }
    let release_dir = config.script_release_dir();
    tokio::fs::create_dir_all(&release_dir).await?;
    let releases = tokio::fs::canonicalize(&release_dir).await?;
    anyhow::ensure!(
        !roots.values().any(|root| releases.starts_with(root)),
        "data_dir must be outside all script directories"
    );
    tokio::fs::create_dir_all(&config.backup_dir).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&config.backup_dir, std::fs::Permissions::from_mode(0o700))
            .await?;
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
    let database_url = config.database_url();
    let db_options = SqliteConnectOptions::from_str(&database_url)?;
    let primary_path = db_options.get_filename();
    let memory = primary_path == Path::new(":memory:");
    let web = std::fs::canonicalize(&config.web_dir).ok();
    let storage = if !memory {
        let primary_path = std::path::absolute(primary_path)?;
        let mut storage = primary_path.as_os_str().to_owned();
        storage.push(".workspaces");
        let storage = PathBuf::from(storage);
        for path in [
            &primary_path,
            &storage,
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

    let mut paths = BTreeMap::new();
    for (id, root) in &roots {
        paths.insert(
            id.clone(),
            root.to_str()
                .context("script directory must be UTF-8")?
                .to_owned(),
        );
    }
    let primary = Store::connect(&database_url).await?;
    let default_id = primary.bind_workspaces(&paths).await?;
    let runtime_config = crate::runtime_settings::RuntimeConfig::load(primary.clone()).await?;
    let mut states = Workspaces::new();
    let release_files = std::sync::Arc::default();
    let queue_notify = std::sync::Arc::default();
    let agent_logs = crate::agent_logs::AgentLogs::new();
    let log_watches = crate::agent_logs::LogWatches::default();
    let run_log_streams = crate::run_log_streams::RunLogStreams::default();
    let mut workspace_stores = Vec::with_capacity(roots.len());
    for (id, root) in &roots {
        let mut store = if id == &default_id {
            primary.clone()
        } else if let Some(storage) = &storage {
            let db = storage.join(format!("{id}.sqlite"));
            ensure_private_storage(&db, &roots, web.as_deref())?;
            ensure_private_storage(&crate::run_logs::directory(&db), &roots, web.as_deref())?;
            tokio::fs::create_dir_all(storage).await?;
            Store::connect_workspace(&db).await?
        } else {
            Store::connect("sqlite::memory:").await?
        };
        // The failure guard is a console setting: every workspace reads the
        // same threshold, so edits apply without a restart.
        store.share_auto_disable_limit(runtime_config.failure_guard());
        if id != &default_id {
            store.migrate_workspace_agents(&primary).await?;
        }
        workspace_stores.push(store.clone());
        let mut scoped = config.clone();
        scoped.scripts_dir = root.clone();
        let mut state = AppState::new(store, scoped, runtime_config.clone())?;
        state.primary_store = primary.clone();
        state.release_files = std::sync::Arc::clone(&release_files);
        state.queue_notify = std::sync::Arc::clone(&queue_notify);
        state.agent_logs = agent_logs.clone();
        state.log_watches = log_watches.clone();
        state.run_log_streams = run_log_streams.clone();
        state.workspace_count = roots.len();
        states.insert(id.clone(), state);
    }
    // Agent identity is the node name alone; older databases may still hold one
    // row per hostname. Merge them before the server starts leasing work.
    primary.merge_agents_by_name(&workspace_stores).await?;
    Ok((catalog(default_id, &states), states))
}
