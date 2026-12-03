use std::fs;
use std::io::{self, Write};
use std::path::Path;

use chrono::{DateTime, Utc};
use cs_core::api::{ScriptChange, ScriptChangeKind, ScriptChanges, ScriptVersionSource};
use cs_core::release::{
    is_hex, sha256, valid_path, GitVersion, ReleaseFile, ReleaseManifest, MAX_FILE_BYTES,
    MAX_RELEASE_BYTES, MAX_RELEASE_FILES,
};
use cs_core::{CsError, CsResult};
use git2::{
    Commit, ErrorCode, Oid, Repository, RepositoryOpenFlags, RepositoryState, Sort, Status,
    StatusOptions, Tree,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn repository(root: &Path) -> CsResult<Repository> {
    let repo = Repository::open_ext(root, RepositoryOpenFlags::NO_SEARCH, Vec::<&Path>::new())
        .map_err(|err| CsError::validation(format!("无法打开脚本 Git 工作区: {err}")))?;
    require_worktree(&repo, root)?;
    Ok(repo)
}

fn require_worktree(repo: &Repository, root: &Path) -> CsResult<()> {
    if repo.workdir().and_then(|p| p.canonicalize().ok()) != root.canonicalize().ok()
        || repo.is_bare()
    {
        return Err(CsError::validation(
            "[workspaces] 中的目录必须指向仓库工作区根目录",
        ));
    }
    Ok(())
}

pub(crate) fn source(root: &Path) -> CsResult<ScriptVersionSource> {
    match Repository::open_ext(root, RepositoryOpenFlags::NO_SEARCH, Vec::<&Path>::new()) {
        Ok(repo) => {
            require_worktree(&repo, root)?;
            Ok(ScriptVersionSource::Git)
        }
        Err(err) if err.code() == ErrorCode::NotFound => {
            match fs::symlink_metadata(root.join(".git")) {
                Err(io) if io.kind() == std::io::ErrorKind::NotFound => {
                    Ok(ScriptVersionSource::Snapshot)
                }
                Err(io) => Err(CsError::internal(io)),
                Ok(_) => Err(CsError::validation(format!(
                    "无法打开脚本 Git 工作区: {err}"
                ))),
            }
        }
        Err(err) => Err(CsError::validation(format!(
            "无法打开脚本 Git 工作区: {err}"
        ))),
    }
}

pub fn checked_message(message: &str) -> CsResult<&str> {
    let message = message.trim();
    if message.is_empty() || message.len() > 4096 || message.contains('\0') {
        return Err(CsError::validation(
            "请输入非空的提交说明（最多 4096 字节）",
        ));
    }
    Ok(message)
}

fn version(commit: &Commit<'_>) -> CsResult<GitVersion> {
    Ok(GitVersion {
        id: commit.id().to_string(),
        summary: String::from_utf8_lossy(commit.summary_bytes().unwrap_or_default())
            .chars()
            .take(500)
            .collect(),
        author: String::from_utf8_lossy(commit.author().name_bytes())
            .chars()
            .take(200)
            .collect(),
        committed_at: DateTime::<Utc>::from_timestamp(commit.time().seconds(), 0)
            .ok_or_else(|| CsError::validation("Git 提交时间无效"))?,
    })
}

fn changes(repo: &Repository) -> CsResult<Vec<(String, Status)>> {
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_unreadable(true);
    let statuses = repo
        .statuses(Some(&mut options))
        .map_err(CsError::internal)?;
    let mut entries = statuses
        .iter()
        .map(|entry| {
            let path = entry
                .path()
                .ok_or_else(|| CsError::validation("Git 改动含非 UTF-8 路径，请在宿主机提交"))?;
            Ok((path.to_owned(), entry.status()))
        })
        .collect::<CsResult<Vec<_>>>()?;
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}

pub fn preview(root: &Path) -> CsResult<ScriptChanges> {
    let repo = repository(root)?;
    let head = parent(&repo)?;
    let tree = head
        .as_ref()
        .map(Commit::tree)
        .transpose()
        .map_err(CsError::internal)?;
    let index = repo.index().map_err(CsError::internal)?;
    let entries = changes(&repo)?;
    review(root, head.as_ref(), tree.as_ref(), &index, &entries)
}

const WORKTREE_FILE: Status = Status::WT_NEW
    .union(Status::WT_MODIFIED)
    .union(Status::WT_TYPECHANGE);

fn parent(repo: &Repository) -> CsResult<Option<Commit<'_>>> {
    match repo.head() {
        Ok(reference) => reference
            .peel_to_commit()
            .map(Some)
            .map_err(CsError::internal),
        Err(err) if err.code() == ErrorCode::UnbornBranch => Ok(None),
        Err(err) => Err(CsError::internal(err)),
    }
}

fn review(
    root: &Path,
    parent: Option<&Commit<'_>>,
    tree: Option<&Tree<'_>>,
    index: &git2::Index,
    entries: &[(String, Status)],
) -> CsResult<ScriptChanges> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
    use cap_std::fs::{Dir, OpenOptions};
    let dir =
        Dir::open_ambient_dir(root, cap_std::ambient_authority()).map_err(CsError::internal)?;
    let mut details = Vec::new();
    let mut inputs = Vec::new();
    for (path, status) in entries {
        if status.intersects(Status::WT_UNREADABLE | Status::CONFLICTED) {
            return Err(CsError::validation(format!("无法提交 Git 改动：{path}")));
        }
        let staged = index
            .get_path(Path::new(path), 0)
            .map(|e| (e.id.to_string(), e.mode));
        let before = tree
            .and_then(|tree| tree.get_path(Path::new(path)).ok())
            .is_some_and(|entry| entry.filemode() != 0o040000);
        let worktree = if status.intersects(WORKTREE_FILE) && !status.contains(Status::WT_DELETED) {
            let mut options = OpenOptions::new();
            options.read(true).follow(FollowSymlinks::No);
            #[cfg(unix)]
            {
                use cap_std::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NONBLOCK);
            }
            let invalid = || CsError::validation(format!("无法读取普通 Git 文件：{path}"));
            if !dir
                .symlink_metadata(path)
                .is_ok_and(|metadata| metadata.is_file())
            {
                return Err(invalid());
            }
            let mut file = dir.open_with(path, &options).map_err(|_| invalid())?;
            let metadata = file.metadata().map_err(CsError::internal)?;
            if !metadata.is_file() {
                return Err(invalid());
            }
            let mut hash = Sha256::new();
            io::copy(&mut file, &mut hash).map_err(CsError::internal)?;
            #[cfg(unix)]
            let executable = {
                use cap_std::fs::PermissionsExt;
                metadata.permissions().mode() & 0o100 != 0
            };
            #[cfg(not(unix))]
            let executable = false;
            Some((format!("{:x}", hash.finalize()), executable))
        } else {
            None
        };
        let after =
            worktree.is_some() || (staged.is_some() && !status.contains(Status::WT_DELETED));
        let kind = match (before, after) {
            (false, true) => ScriptChangeKind::Added,
            (true, false) => ScriptChangeKind::Deleted,
            (true, true) => ScriptChangeKind::Modified,
            (false, false) => continue,
        };
        details.push(ScriptChange {
            path: path.clone(),
            kind,
        });
        inputs.push((path, status.bits(), staged, worktree));
    }
    let payload = serde_json::to_vec(&(
        "git",
        root.as_os_str().as_encoded_bytes(),
        parent.map(|p| p.id().to_string()),
        inputs,
    ))
    .map_err(CsError::internal)?;
    Ok(ScriptChanges {
        paths: details.iter().map(|change| change.path.clone()).collect(),
        changes: Some(details),
        revision: Some(sha256(&payload)),
    })
}

pub fn commit_changes(
    root: &Path,
    request: &cs_core::api::ScriptCommitRequest,
) -> CsResult<GitVersion> {
    let message = checked_message(&request.message)?;
    let repo = repository(root)?;
    let mut transaction = repo.transaction().map_err(CsError::internal)?;
    transaction.lock_ref("HEAD").map_err(git_lock_error)?;
    if repo.state() != RepositoryState::Clean {
        return Err(CsError::conflict(
            "请先在宿主机完成合并、变基或其他 Git 操作",
        ));
    }
    let head = repo.find_reference("HEAD").map_err(CsError::internal)?;
    let branch = head
        .symbolic_target()
        .filter(|target| target.starts_with("refs/heads/"))
        .ok_or_else(|| CsError::conflict("请先在宿主机切换到 Git 分支"))?;
    transaction.lock_ref(branch).map_err(git_lock_error)?;
    let parent = parent(&repo)?;
    let previous_tree = parent
        .as_ref()
        .map(Commit::tree)
        .transpose()
        .map_err(CsError::internal)?;
    let mut index = repo.index().map_err(CsError::internal)?;
    if index.has_conflicts() {
        return Err(CsError::conflict("Git 暂存区有冲突，请先在宿主机解决"));
    }
    let entries = changes(&repo)?;
    let stale = || CsError::conflict("待提交内容已变化，请重新检查清单");
    let reviewed = review(
        root,
        parent.as_ref(),
        previous_tree.as_ref(),
        &index,
        &entries,
    )?;
    if request.revision != reviewed.revision || request.paths != reviewed.paths {
        return Err(stale());
    }
    if reviewed.paths.is_empty() {
        return Err(CsError::conflict("没有可提交的改动"));
    }
    for (path, status) in &entries {
        if status.contains(Status::WT_DELETED) {
            index
                .remove_path(Path::new(path))
                .map_err(CsError::internal)?;
        }
    }
    for (path, status) in &entries {
        if status.contains(Status::WT_UNREADABLE) {
            return Err(CsError::validation(format!("无法读取 Git 改动：{path}")));
        }
        let path = Path::new(path);
        if status.intersects(WORKTREE_FILE) && !status.contains(Status::WT_DELETED) {
            if !fs::symlink_metadata(root.join(path)).is_ok_and(|meta| meta.is_file()) {
                return Err(CsError::validation(format!(
                    "不是普通文件，请在宿主机提交：{}",
                    path.display()
                )));
            }
            index.add_path(path).map_err(CsError::validation)?;
        }
        if index
            .get_path(path, 0)
            .is_some_and(|entry| !matches!(entry.mode, 0o100644 | 0o100755))
        {
            return Err(CsError::validation(format!(
                "不是普通文件，请在宿主机提交：{}",
                path.display()
            )));
        }
    }
    let fresh_repo = repository(root)?;
    let original_index = fresh_repo.index().map_err(CsError::internal)?;
    let current = review(
        root,
        parent.as_ref(),
        previous_tree.as_ref(),
        &original_index,
        &changes(&fresh_repo)?,
    )?;
    if current.revision != reviewed.revision {
        return Err(stale());
    }
    let tree_id = index.write_tree_to(&repo).map_err(CsError::internal)?;
    if previous_tree
        .as_ref()
        .is_some_and(|tree| tree.id() == tree_id)
    {
        return Err(CsError::conflict("没有可提交的改动"));
    }
    let signature = repo
        .signature()
        .map_err(|_| CsError::validation("请先为管理端 Git 配置 user.name 和 user.email"))?;
    let tree = repo.find_tree(tree_id).map_err(CsError::internal)?;
    let parents: Vec<_> = parent.iter().collect();
    let id = repo
        .commit(None, &signature, &signature, message, &tree, &parents)
        .map_err(CsError::internal)?;
    let result = version(&repo.find_commit(id).map_err(CsError::internal)?)?;
    transaction
        .set_target(branch, id, Some(&signature), "commit: script editor")
        .map_err(CsError::internal)?;
    index.write().map_err(git_lock_error)?;
    transaction.commit().map_err(|err| {
        CsError::internal(format!(
            "无法更新 Git 分支，脚本可能已暂存，请在宿主机检查: {err}"
        ))
    })?;
    Ok(result)
}

fn git_lock_error(err: git2::Error) -> CsError {
    if err.code() == ErrorCode::Locked {
        CsError::conflict("Git 仓库正被其他操作使用，请稍后重试")
    } else {
        CsError::internal(err)
    }
}

pub fn history(root: &Path, path: Option<&str>) -> CsResult<(Option<String>, Vec<GitVersion>)> {
    if path.is_some_and(|p| !valid_path(p)) {
        return Err(CsError::validation("无效的脚本路径"));
    }
    let repo = repository(root)?;
    let head = match repo.head() {
        Ok(head) => head,
        Err(err) if err.code() == ErrorCode::UnbornBranch => return Ok((None, Vec::new())),
        Err(err) => return Err(CsError::internal(err)),
    };
    let branch = head
        .is_branch()
        .then(|| head.shorthand().unwrap_or_default().to_owned());
    let mut walk = repo.revwalk().map_err(CsError::internal)?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
        .map_err(CsError::internal)?;
    walk.simplify_first_parent().map_err(CsError::internal)?;
    walk.push_head().map_err(CsError::internal)?;
    let mut versions = Vec::new();
    for id in walk.take(if path.is_some() { 2000 } else { 100 }) {
        let commit = repo
            .find_commit(id.map_err(CsError::internal)?)
            .map_err(CsError::internal)?;
        if let Some(path) = path {
            let slot = |tree: &Tree<'_>| -> Option<(Oid, i32)> {
                tree.get_path(Path::new(path))
                    .ok()
                    .map(|entry| (entry.id(), entry.filemode()))
            };
            let previous = commit
                .parent(0)
                .ok()
                .and_then(|p| p.tree().ok())
                .as_ref()
                .and_then(slot);
            if slot(&commit.tree().map_err(CsError::internal)?) == previous {
                continue;
            }
        }
        versions.push(version(&commit)?);
        if versions.len() == 100 {
            break;
        }
    }
    Ok((branch, versions))
}

pub fn snapshot(root: &Path, blobs: &Path, id: &str) -> CsResult<ReleaseManifest> {
    if !is_hex(id, 40) {
        return Err(CsError::validation("需要完整的 Git 提交哈希"));
    }
    let repo = repository(root)?;
    let commit = repo
        .find_commit(Oid::from_str(id).map_err(CsError::validation)?)
        .map_err(|_| CsError::not_found("Git 提交不存在"))?;
    fs::create_dir_all(blobs).map_err(CsError::internal)?;
    let mut files = Vec::new();
    let mut total = 0;
    let mut trees = vec![(String::new(), commit.tree().map_err(CsError::internal)?)];
    let odb = repo.odb().map_err(CsError::internal)?;
    while let Some((prefix, tree)) = trees.pop() {
        for entry in tree.iter() {
            let name = entry
                .name()
                .ok_or_else(|| CsError::validation("发布路径必须为 UTF-8"))?;
            let path = format!("{prefix}{name}");
            if !valid_path(&path) {
                return Err(CsError::validation(format!("无效的发布路径: {path}")));
            }
            match entry.filemode() {
                0o040000 => trees.push((
                    format!("{path}/"),
                    repo.find_tree(entry.id()).map_err(CsError::internal)?,
                )),
                mode @ (0o100644 | 0o100755) => {
                    let (size, _) = odb.read_header(entry.id()).map_err(CsError::internal)?;
                    total += size as u64;
                    if size > MAX_FILE_BYTES
                        || total > MAX_RELEASE_BYTES
                        || files.len() == MAX_RELEASE_FILES
                    {
                        return Err(CsError::validation(format!(
                            "发布超出文件数量或大小上限: {path}"
                        )));
                    }
                    let blob = repo.find_blob(entry.id()).map_err(CsError::internal)?;
                    if blob
                        .content()
                        .starts_with(b"version https://git-lfs.github.com/spec/v1\n")
                    {
                        return Err(CsError::validation(format!(
                            "暂不支持发布 Git LFS 文件: {path}"
                        )));
                    }
                    let hash = sha256(blob.content());
                    store_blob(blobs, &hash, blob.content())?;
                    files.push(ReleaseFile {
                        path,
                        sha256: hash,
                        size: size as u64,
                        executable: mode == 0o100755,
                    });
                }
                _ => {
                    return Err(CsError::validation(format!(
                        "发布不支持符号链接、子模块或特殊文件: {path}"
                    )))
                }
            }
        }
    }
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(ReleaseManifest {
        version: version(&commit)?,
        files,
    })
}

pub(crate) fn store_blob(dir: &Path, hash: &str, bytes: &[u8]) -> CsResult<()> {
    let target = dir.join(hash);
    if fs::read(&target).is_ok_and(|existing| existing == bytes) {
        return Ok(());
    }
    let temp = dir.join(format!(".{}", Uuid::new_v4()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temp, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result.map_err(CsError::internal)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use git2::Signature;
    use std::os::unix::fs::PermissionsExt;

    fn request(root: &Path, message: &str) -> cs_core::api::ScriptCommitRequest {
        let preview = preview(root).unwrap();
        cs_core::api::ScriptCommitRequest {
            paths: preview.paths,
            revision: preview.revision,
            message: message.to_owned(),
        }
    }

    #[test]
    fn commits_all_reviewed_changes_and_leaves_ignored_files_out() {
        let root = std::env::temp_dir().join(format!("cs-git-commit-{}", Uuid::new_v4()));
        let repo = Repository::init(&root).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Tester").unwrap();
        config.set_str("user.email", "test@example.org").unwrap();
        fs::write(root.join(".gitignore"), "*.tmp\n").unwrap();
        fs::write(root.join("local.tmp"), "ignored").unwrap();
        fs::write(root.join("run.sh"), "first").unwrap();
        fs::write(root.join("remove.sh"), "to be removed").unwrap();
        let first_request = request(&root, "First version");
        assert_eq!(first_request.paths, [".gitignore", "remove.sh", "run.sh"]);
        let first = commit_changes(&root, &first_request).unwrap();
        assert!(preview(&root).unwrap().paths.is_empty());
        assert!(matches!(
            commit_changes(&root, &request(&root, "No changes")),
            Err(CsError::Conflict(_))
        ));

        fs::write(root.join("run.sh"), "staged").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("run.sh")).unwrap();
        index.write().unwrap();
        fs::write(root.join("run.sh"), "latest").unwrap();
        fs::remove_file(root.join("remove.sh")).unwrap();
        let outdated = request(&root, "Second version");
        fs::create_dir(root.join("lib")).unwrap();
        fs::write(root.join("lib/new.sh"), "untracked").unwrap();
        assert!(matches!(
            commit_changes(&root, &outdated),
            Err(CsError::Conflict(_))
        ));
        assert_eq!(repo.head().unwrap().target().unwrap().to_string(), first.id);
        assert!(repo
            .status_file(Path::new("run.sh"))
            .unwrap()
            .is_index_modified());

        let second_request = request(&root, "Second version");
        assert_eq!(second_request.paths, ["lib/new.sh", "remove.sh", "run.sh"]);
        commit_changes(&root, &second_request).unwrap();
        let tree = repo.head().unwrap().peel_to_tree().unwrap();
        assert!(tree.get_name("remove.sh").is_none());
        assert!(tree.get_name("local.tmp").is_none());
        assert!(tree.get_path(Path::new("lib/new.sh")).is_ok());
        let blob = repo
            .find_blob(tree.get_name("run.sh").unwrap().id())
            .unwrap();
        assert_eq!(blob.content(), b"latest");
        assert!(preview(&root).unwrap().paths.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn publishes_only_committed_files_and_deduplicates_shared_dependencies() {
        let dir = std::env::temp_dir().join(format!("cs-git-{}", Uuid::new_v4()));
        let root = dir.join("repo");
        let blobs = dir.join("blobs");
        fs::create_dir_all(&root).unwrap();
        let repo = Repository::init(&root).unwrap();
        let entry = root.join("run.sh");
        fs::write(&entry, "#!/bin/sh\necho first\n").unwrap();
        fs::set_permissions(&entry, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(root.join("dep.txt"), "shared").unwrap();
        let sig = Signature::now("tester", "test@example.org").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("run.sh")).unwrap();
        index.add_path(Path::new("dep.txt")).unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let first = repo
            .commit(Some("HEAD"), &sig, &sig, "first", &tree, &[])
            .unwrap();
        fs::write(&entry, "#!/bin/sh\necho second\n").unwrap();
        index.add_path(Path::new("run.sh")).unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let parent = repo.find_commit(first).unwrap();
        let second = repo
            .commit(Some("HEAD"), &sig, &sig, "second", &tree, &[&parent])
            .unwrap();
        fs::write(&entry, "dirty worktree").unwrap();
        fs::write(root.join("untracked"), "ignored by publication").unwrap();

        let a = snapshot(&root, &blobs, &first.to_string()).unwrap();
        let b = snapshot(&root, &blobs, &second.to_string()).unwrap();
        assert_eq!(a.files.len(), 2);
        assert_eq!(a.files[0].sha256, b.files[0].sha256);
        assert!(b.files[1].executable);
        assert_eq!(
            fs::read_to_string(blobs.join(&b.files[1].sha256)).unwrap(),
            "#!/bin/sh\necho second\n"
        );
        assert_eq!(fs::read_dir(&blobs).unwrap().count(), 3);
        assert_eq!(history(&root, Some("dep.txt")).unwrap().1.len(), 1);
        assert_eq!(history(&root, Some("run.sh")).unwrap().1.len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }
}
