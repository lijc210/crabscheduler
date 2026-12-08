//! Filesystem-backed script library exposed by the web UI.
//!
//! Only regular files and directories under `[workspaces]` roots are exposed.
//! Hidden entries and symbolic links are not traversed.

use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use cs_core::api::{ScriptDetail, ScriptListResponse, ScriptSummary};
use cs_core::{CsError, CsResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Scripts larger than this are rejected to keep API responses bounded.
pub const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;
const MAX_NAME_CHARS: usize = 128;
const MAX_PATH_DEPTH: usize = 16;

/// Cheaply cloneable handle to the configured scripts directory.
#[derive(Debug, Clone)]
pub struct ScriptStore {
    root: PathBuf,
}

impl ScriptStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Absolute directory shown in the UI, even before it has been created.
    pub fn display_root(&self) -> String {
        std::fs::canonicalize(&self.root)
            .or_else(|_| std::env::current_dir().map(|cwd| cwd.join(&self.root)))
            .unwrap_or_else(|_| self.root.clone())
            .display()
            .to_string()
    }

    pub async fn list(&self) -> CsResult<ScriptListResponse> {
        let mut result = ScriptListResponse {
            dir: self.display_root(),
            items: Vec::new(),
            directories: Vec::new(),
            release_enabled: false,
            version_source: None,
            released_version: None,
            released_scripts: Vec::new(),
            released_files: Vec::new(),
            hidden_count: 0,
        };
        let mut pending = vec![(self.root.clone(), String::new(), 0)];
        while let Some((path, parent, depth)) = pending.pop() {
            let mut entries = match tokio::fs::read_dir(path).await {
                Ok(entries) => entries,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(io_error("读取脚本目录失败", err)),
            };
            while let Some(entry) = entries
                .next_entry()
                .await
                .map_err(|err| io_error("读取脚本目录失败", err))?
            {
                let file_name = entry.file_name();
                let Some(component) = file_name.to_str() else {
                    continue;
                };
                if normalize_name(component).as_deref().ok() != Some(component) {
                    continue;
                }
                let name = if parent.is_empty() {
                    component.to_owned()
                } else {
                    format!("{parent}/{component}")
                };
                // DirEntry metadata does not follow symbolic links.
                let metadata = match entry.metadata().await {
                    Ok(metadata) => metadata,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                    Err(err) => return Err(io_error("读取脚本信息失败", err)),
                };
                if metadata.is_dir() {
                    result.directories.push(name.clone());
                    if depth + 1 < MAX_PATH_DEPTH {
                        pending.push((entry.path(), name, depth + 1));
                    }
                } else if metadata.is_file() {
                    result.items.push(ScriptSummary {
                        name,
                        size: metadata.len() as i64,
                        modified_at: modified_at(&metadata),
                    });
                }
            }
        }
        result.directories.sort();
        result
            .items
            .sort_by_cached_key(|script| script.name.to_lowercase());
        Ok(result)
    }

    /// Read one script as UTF-8 text.
    pub async fn read(&self, name: &str) -> CsResult<ScriptDetail> {
        let name = normalize_path(name)?;
        let path = self.resolve_path(&name).await?;

        let metadata = match tokio::fs::symlink_metadata(&path).await {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(CsError::not_found(format!("脚本 {name} 不存在")));
            }
            Err(err) => return Err(io_error("读取脚本失败", err)),
        };
        if metadata.is_symlink() || !metadata.is_file() {
            return Err(CsError::validation(format!("{name} 不是普通文件")));
        }
        if metadata.len() > MAX_SCRIPT_BYTES {
            return Err(CsError::validation(format!(
                "{name} 超过 {} KiB 上限",
                MAX_SCRIPT_BYTES / 1024
            )));
        }

        let file = tokio::fs::File::open(&path)
            .await
            .map_err(|err| io_error("读取脚本失败", err))?;
        let mut bytes = Vec::new();
        file.take(MAX_SCRIPT_BYTES + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|err| io_error("读取脚本失败", err))?;
        if bytes.len() as u64 > MAX_SCRIPT_BYTES {
            return Err(CsError::validation(format!(
                "{name} 超过 {} KiB 上限",
                MAX_SCRIPT_BYTES / 1024
            )));
        }
        let content = String::from_utf8(bytes).map_err(|_| {
            CsError::validation(format!("{name} 不是 UTF-8 文本，无法在编辑器中打开"))
        })?;

        Ok(ScriptDetail {
            name,
            content,
            size: metadata.len() as i64,
            modified_at: modified_at(&metadata),
        })
    }

    /// Create or overwrite one script. Only the configured root is created on demand.
    pub async fn write(&self, name: &str, content: &str) -> CsResult<ScriptDetail> {
        self.write_script(name, content, false).await
    }

    pub async fn create(&self, name: &str) -> CsResult<ScriptDetail> {
        self.write_script(name, "", true).await
    }

    pub async fn create_directory(&self, name: &str) -> CsResult<String> {
        let name = normalize_path(name)?;
        self.ensure_root().await?;
        let path = self.resolve_path(&name).await?;
        tokio::fs::create_dir(path)
            .await
            .map_err(|err| creation_error(&name, "创建目录失败", err))?;
        Ok(name)
    }

    /// Rename a script or a directory, or move either into another directory of
    /// the same root.
    ///
    /// Directories move with their contents. The destination must not exist and
    /// its parent has to be a real directory: `resolve_path` checks every parent
    /// of both sides without following links, so a symlinked parent cannot be
    /// used to escape the root.
    pub async fn rename(&self, from: &str, to: &str) -> CsResult<String> {
        let from = normalize_path(from)?;
        let to = normalize_path(to)?;
        if from == to {
            return Ok(to);
        }
        // A directory cannot become its own descendant; `rename(2)` would fail
        // with a confusing EINVAL instead.
        if to.starts_with(&format!("{from}/")) {
            return Err(CsError::validation("不能把目录移动到它自己里面"));
        }
        let source = self.resolve_path(&from).await?;
        let metadata = match tokio::fs::symlink_metadata(&source).await {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(CsError::not_found(format!("{from} 不存在")));
            }
            Err(err) => return Err(io_error("读取脚本信息失败", err)),
        };
        if metadata.is_symlink() || !(metadata.is_file() || metadata.is_dir()) {
            return Err(CsError::validation(format!("{from} 不是普通文件或目录")));
        }
        let target = match self.resolve_path(&to).await {
            Ok(target) => target,
            // A missing parent is the operator's mistake, not a 404 on the
            // source they asked to rename.
            Err(CsError::NotFound(_)) => {
                return Err(CsError::validation(format!(
                    "{} 不存在，无法重命名到该位置",
                    parent_of(&to)
                )));
            }
            Err(err) => return Err(err),
        };
        match tokio::fs::symlink_metadata(&target).await {
            Ok(_) => return Err(CsError::conflict(format!("{to} 已存在"))),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(io_error("读取脚本信息失败", err)),
        }
        tokio::fs::rename(&source, &target)
            .await
            .map_err(|err| io_error("重命名失败", err))?;
        Ok(to)
    }

    /// Delete one regular script. Symlinks and directories are never followed.
    pub async fn delete(&self, name: &str) -> CsResult<()> {
        let name = normalize_path(name)?;
        let path = self.resolve_path(&name).await?;
        let metadata = match tokio::fs::symlink_metadata(&path).await {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(CsError::not_found(format!("脚本 {name} 不存在")));
            }
            Err(err) => return Err(io_error("读取脚本信息失败", err)),
        };
        if metadata.is_symlink() || !metadata.is_file() {
            return Err(CsError::validation(format!("{name} 不是普通文件")));
        }
        tokio::fs::remove_file(&path)
            .await
            .map_err(|err| io_error("删除脚本失败", err))
    }

    /// Delete a script directory and everything below it. The leaf itself and
    /// every parent are checked without following links; `remove_dir_all`
    /// removes nested symlinks themselves, never their targets.
    pub async fn delete_directory(&self, name: &str) -> CsResult<()> {
        let name = normalize_path(name)?;
        let path = self.resolve_path(&name).await?;
        let metadata = match tokio::fs::symlink_metadata(&path).await {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(CsError::not_found(format!("目录 {name} 不存在")));
            }
            Err(err) => return Err(io_error("读取目录信息失败", err)),
        };
        if metadata.is_symlink() || !metadata.is_dir() {
            return Err(CsError::validation(format!("{name} 不是普通目录")));
        }
        tokio::fs::remove_dir_all(&path)
            .await
            .map_err(|err| io_error("删除目录失败", err))
    }

    async fn write_script(&self, name: &str, content: &str, new: bool) -> CsResult<ScriptDetail> {
        let name = normalize_path(name)?;
        if content.len() as u64 > MAX_SCRIPT_BYTES {
            return Err(CsError::validation(format!(
                "脚本内容超过 {} KiB 上限",
                MAX_SCRIPT_BYTES / 1024
            )));
        }

        self.ensure_root().await?;
        let path = self.resolve_path(&name).await?;
        match tokio::fs::symlink_metadata(&path).await {
            Ok(_) if new => return Err(CsError::conflict(format!("{name} 已存在"))),
            Ok(metadata) if !metadata.is_file() => {
                return Err(CsError::validation(format!("{name} 不是普通文件")));
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(io_error("读取脚本信息失败", err)),
        }

        let mut options = tokio::fs::OpenOptions::new();
        options.write(true);
        if new {
            options.create_new(true);
        } else {
            options.create(true).truncate(true);
        }
        let mut file = options
            .open(&path)
            .await
            .map_err(|err| creation_error(&name, "保存脚本失败", err))?;
        file.write_all(content.as_bytes())
            .await
            .map_err(|err| io_error("保存脚本失败", err))?;
        file.flush()
            .await
            .map_err(|err| io_error("保存脚本失败", err))?;

        // Jobs execute the script path directly, so keep the file executable.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(err) = file
                .set_permissions(std::fs::Permissions::from_mode(0o755))
                .await
            {
                tracing::warn!(script = %name, %err, "failed to mark script executable");
            }
        }

        let metadata = file
            .metadata()
            .await
            .map_err(|err| io_error("保存脚本失败", err))?;

        Ok(ScriptDetail {
            name,
            content: content.to_owned(),
            size: metadata.len() as i64,
            modified_at: modified_at(&metadata),
        })
    }

    async fn ensure_root(&self) -> CsResult<()> {
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(|err| io_error("创建脚本目录失败", err))
    }

    /// Check each existing parent without following links; the caller checks the leaf.
    async fn resolve_path(&self, name: &str) -> CsResult<PathBuf> {
        let mut path = self.root.clone();
        let mut components = name.split('/').peekable();
        while let Some(component) = components.next() {
            path.push(component);
            if components.peek().is_some() {
                let metadata = tokio::fs::symlink_metadata(&path)
                    .await
                    .map_err(|err| io_error("上级脚本目录不可用", err))?;
                if !metadata.is_dir() {
                    return Err(CsError::validation(format!(
                        "{name} 的上级路径不是普通目录"
                    )));
                }
            }
        }
        Ok(path)
    }
}

fn normalize_path(path: &str) -> CsResult<String> {
    let components = path
        .split('/')
        .map(normalize_name)
        .collect::<CsResult<Vec<_>>>()?;
    if components.len() > MAX_PATH_DEPTH {
        return Err(CsError::validation(format!(
            "脚本路径不能超过 {MAX_PATH_DEPTH} 层"
        )));
    }
    Ok(components.join("/"))
}

/// Trim and validate a single script or directory name.
///
/// Names must be a single path component: no separators, no leading dot and no
/// control characters. This is the only gate between the API and the
/// filesystem, so keep it strict.
fn normalize_name(name: &str) -> CsResult<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CsError::validation("脚本名不能为空"));
    }
    if trimmed.chars().count() > MAX_NAME_CHARS {
        return Err(CsError::validation(format!(
            "脚本名不能超过 {MAX_NAME_CHARS} 个字符"
        )));
    }
    if trimmed.starts_with('.') {
        return Err(CsError::validation("脚本名不能以 . 开头"));
    }
    if trimmed.contains(['/', '\\', ':']) {
        return Err(CsError::validation("名称不能包含路径分隔符或冒号"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(CsError::validation("脚本名不能包含控制字符"));
    }
    Ok(trimmed.to_owned())
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or(".", |(parent, _)| parent)
}

fn modified_at(metadata: &std::fs::Metadata) -> DateTime<Utc> {
    metadata
        .modified()
        .map(DateTime::<Utc>::from)
        .unwrap_or_else(|_| Utc::now())
}

fn io_error(context: &str, err: io::Error) -> CsError {
    match err.kind() {
        io::ErrorKind::NotFound => CsError::not_found(context.to_string()),
        _ => CsError::internal(format!("{context}: {err}")),
    }
}

fn creation_error(name: &str, context: &str, err: io::Error) -> CsError {
    if err.kind() == io::ErrorKind::AlreadyExists {
        CsError::conflict(format!("{name} 已存在"))
    } else {
        io_error(context, err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("crabscheduler-scripts-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn accepts_plain_names_and_trims_whitespace() {
        assert_eq!(normalize_name("deploy.sh").unwrap(), "deploy.sh");
        assert_eq!(normalize_name("  清理日志.sh  ").unwrap(), "清理日志.sh");
    }

    #[test]
    fn rejects_path_traversal_and_hidden_names() {
        for name in [
            "",
            "   ",
            "../evil.sh",
            "nested/evil.sh",
            "nested\\evil.sh",
            ".hidden",
            "bad\nname",
        ] {
            assert!(normalize_name(name).is_err(), "{name:?} should be rejected");
        }
    }

    #[tokio::test]
    async fn write_list_read_round_trip() {
        let root = temp_dir();
        let store = ScriptStore::new(&root);

        let empty = store.list().await.unwrap();
        assert!(empty.items.is_empty() && empty.directories.is_empty());

        let saved = store
            .write("deploy.sh", "#!/bin/sh\necho hi\n")
            .await
            .unwrap();
        assert_eq!(saved.name, "deploy.sh");
        assert_eq!(saved.size, 18);

        let listed = store.list().await.unwrap();
        assert_eq!(listed.items.len(), 1);
        assert_eq!(listed.items[0].name, "deploy.sh");

        let read = store.read("deploy.sh").await.unwrap();
        assert_eq!(read.content, "#!/bin/sh\necho hi\n");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(root.join("deploy.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o755, "saved scripts must be executable");
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn deletes_scripts_and_non_empty_directories() {
        let root = temp_dir();
        let store = ScriptStore::new(&root);
        store.create_directory("部署").await.unwrap();
        store.create_directory("部署/子目录").await.unwrap();
        store.create("部署/一.sh").await.unwrap();
        store.create("部署/子目录/二.sh").await.unwrap();

        store.delete("部署/一.sh").await.unwrap();
        assert!(matches!(
            store.read("部署/一.sh").await,
            Err(CsError::NotFound(_))
        ));
        assert!(matches!(
            store.delete("部署/一.sh").await,
            Err(CsError::NotFound(_))
        ));

        assert!(matches!(
            store.delete("部署").await,
            Err(CsError::Validation(_))
        ));

        store.delete_directory("部署").await.unwrap();
        let listed = store.list().await.unwrap();
        assert!(listed.items.is_empty() && listed.directories.is_empty());
        assert!(matches!(
            store.delete_directory("部署").await,
            Err(CsError::NotFound(_))
        ));

        for path in ["", "/", "..", "部署/../一.sh"] {
            assert!(store.delete(path).await.is_err(), "must reject {path:?}");
            assert!(
                store.delete_directory(path).await.is_err(),
                "must reject {path:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn missing_script_is_not_found() {
        let root = temp_dir();
        let store = ScriptStore::new(&root);
        assert!(matches!(
            store.read("missing.sh").await,
            Err(CsError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn lists_empty_and_nested_directories_and_edits_nested_scripts() {
        let root = temp_dir();
        let store = ScriptStore::new(&root);
        store.create_directory("部署").await.unwrap();
        store.create_directory("部署/空目录").await.unwrap();
        store.create("部署/部署脚本.sh").await.unwrap();
        store.write("部署/部署脚本.sh", "echo hi").await.unwrap();
        assert!(matches!(
            store.create("部署/部署脚本.sh").await,
            Err(CsError::Conflict(_))
        ));
        assert!(matches!(
            store.create_directory("部署/部署脚本.sh").await,
            Err(CsError::Conflict(_))
        ));
        assert_eq!(
            store.read("部署/部署脚本.sh").await.unwrap().content,
            "echo hi"
        );

        let listed = store.list().await.unwrap();
        assert_eq!(listed.directories, ["部署", "部署/空目录"]);
        assert_eq!(listed.items[0].name, "部署/部署脚本.sh");
        for path in ["/tmp/a", "部署/../a", "部署//a", "部署/.hidden/a", "C:/a"] {
            assert!(
                store.write(path, "bad").await.is_err(),
                "must reject {path}"
            );
        }
        assert!(store.create_directory("missing/child").await.is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn renames_scripts_and_directories_in_place() {
        let root = temp_dir();
        let store = ScriptStore::new(&root);
        store.create("deploy.sh").await.unwrap();
        store
            .write("deploy.sh", "#!/bin/sh\necho hi\n")
            .await
            .unwrap();
        store.create_directory("部署").await.unwrap();
        store.create("部署/一.sh").await.unwrap();

        // A plain rename keeps contents and stays in the same parent.
        store.rename("deploy.sh", "release.sh").await.unwrap();
        assert_eq!(
            store.read("release.sh").await.unwrap().content,
            "#!/bin/sh\necho hi\n"
        );
        assert!(matches!(
            store.read("deploy.sh").await,
            Err(CsError::NotFound(_))
        ));

        // Moving into another directory, and renaming that directory, both work.
        store.rename("release.sh", "部署/发布.sh").await.unwrap();
        store.rename("部署", "发布").await.unwrap();
        let listed = store.list().await.unwrap();
        assert_eq!(listed.directories, ["发布"]);
        assert_eq!(
            store.read("发布/发布.sh").await.unwrap().content,
            "#!/bin/sh\necho hi\n"
        );
        assert_eq!(store.read("发布/一.sh").await.unwrap().name, "发布/一.sh");

        // Duplicate targets, missing parents and self-nesting are refused.
        store.create("other.sh").await.unwrap();
        assert!(matches!(
            store.rename("other.sh", "发布/发布.sh").await,
            Err(CsError::Conflict(_))
        ));
        assert!(matches!(
            store.rename("other.sh", "missing/inner.sh").await,
            Err(CsError::Validation(_))
        ));
        assert!(matches!(
            store.rename("发布", "发布/子目录").await,
            Err(CsError::Validation(_))
        ));
        assert!(matches!(
            store.rename("absent.sh", "renamed.sh").await,
            Err(CsError::NotFound(_))
        ));
        // Names still go through the same validation as creation.
        assert!(store.rename("other.sh", "../escape.sh").await.is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn refuses_symlink_files_and_parent_directories() {
        use std::os::unix::fs::symlink;

        let root = temp_dir();
        let scripts = root.join("scripts");
        let outside = root.join("outside");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("run.sh"), "original").unwrap();
        symlink(&outside, scripts.join("linked-dir")).unwrap();
        symlink(outside.join("run.sh"), scripts.join("linked.sh")).unwrap();

        let store = ScriptStore::new(&scripts);
        let listing = store.list().await.unwrap();
        assert!(listing.items.is_empty() && listing.directories.is_empty());
        for name in ["linked-dir/run.sh", "linked.sh"] {
            assert!(store.read(name).await.is_err());
            assert!(store.write(name, "changed").await.is_err());
            assert!(store.delete(name).await.is_err());
        }
        assert!(store.delete_directory("linked-dir").await.is_err());
        assert!(store.create_directory("linked-dir/new").await.is_err());
        assert!(!outside.join("new").exists());
        assert_eq!(
            std::fs::read_to_string(outside.join("run.sh")).unwrap(),
            "original"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
