use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use cs_core::api::{ScriptChange, ScriptChangeKind};
use cs_core::release::{
    sha256, valid_path, ReleaseFile, MAX_FILE_BYTES, MAX_RELEASE_BYTES, MAX_RELEASE_FILES,
};
use cs_core::{CsError, CsResult};

use crate::script_releases::store_blob;

pub fn scan(root: &Path, blobs: Option<&Path>) -> CsResult<Vec<ReleaseFile>> {
    let root =
        Dir::open_ambient_dir(root, cap_std::ambient_authority()).map_err(CsError::internal)?;
    let mut scan = Scan {
        files: Vec::new(),
        total: 0,
        entries: 0,
        blobs,
    };
    scan.directory(&root, "", 0)?;
    scan.files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(scan.files)
}

struct Scan<'a> {
    files: Vec<ReleaseFile>,
    total: u64,
    entries: usize,
    blobs: Option<&'a Path>,
}

impl Scan<'_> {
    fn directory(&mut self, dir: &Dir, prefix: &str, depth: usize) -> CsResult<()> {
        for entry in dir.entries().map_err(CsError::internal)? {
            self.entries += 1;
            if self.entries > MAX_RELEASE_FILES * 4 || depth >= 64 {
                return Err(CsError::validation("目录快照超出目录深度或条目数量上限"));
            }
            let entry = entry.map_err(CsError::internal)?;
            let name = entry.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| CsError::validation("快照路径必须为 UTF-8"))?;
            if name.eq_ignore_ascii_case(".git") {
                return Err(CsError::validation(
                    "目录快照不支持嵌套 Git 仓库；如目录类型已变更，请重启服务",
                ));
            }
            if name.starts_with('.') {
                continue;
            }
            let path = format!("{prefix}{name}");
            if !valid_path(&path) {
                return Err(CsError::validation(format!("无效的快照路径: {path}")));
            }
            let kind = entry.file_type().map_err(CsError::internal)?;
            if kind.is_dir() {
                let child = dir.open_dir_nofollow(name).map_err(CsError::internal)?;
                self.directory(&child, &format!("{path}/"), depth + 1)?;
            } else if kind.is_file() {
                self.file(dir, name, path)?;
            } else {
                return Err(CsError::validation(format!(
                    "目录快照不支持符号链接或特殊文件: {path}"
                )));
            }
        }
        Ok(())
    }

    fn file(&mut self, dir: &Dir, name: &str, path: String) -> CsResult<()> {
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let mut file = dir.open_with(name, &options).map_err(CsError::internal)?;
        let before = file.metadata().map_err(CsError::internal)?;
        if !before.is_file() {
            return Err(CsError::conflict(format!("快照文件已变化: {path}")));
        }
        let limit = (MAX_FILE_BYTES as u64).min(MAX_RELEASE_BYTES - self.total);
        if before.len() > limit || self.files.len() >= MAX_RELEASE_FILES {
            return Err(CsError::validation(format!(
                "快照超出文件数量或大小上限: {path}"
            )));
        }
        let mut bytes = Vec::with_capacity(before.len() as usize);
        (&mut file)
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(CsError::internal)?;
        let after = file.metadata().map_err(CsError::internal)?;
        let size = bytes.len() as u64;
        if size != before.len()
            || size != after.len()
            || before.modified().ok() != after.modified().ok()
            || before.permissions() != after.permissions()
        {
            return Err(CsError::conflict(format!("快照文件已变化: {path}")));
        }
        if bytes.starts_with(b"version https://git-lfs.github.com/spec/v1\n") {
            return Err(CsError::validation(format!(
                "快照不支持 Git LFS 指针: {path}"
            )));
        }
        let sha256 = sha256(&bytes);
        #[cfg(unix)]
        let executable = {
            use cap_std::fs::PermissionsExt;
            before.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let executable = bytes.starts_with(b"#!");
        if let Some(blobs) = self.blobs {
            store_blob(blobs, &sha256, &bytes)?;
        }
        self.total += size;
        self.files.push(ReleaseFile {
            path,
            sha256,
            size,
            executable,
        });
        Ok(())
    }
}

pub fn diff(previous: &[ReleaseFile], current: &[ReleaseFile]) -> Vec<ScriptChange> {
    let mut entries = BTreeMap::new();
    for file in previous {
        entries.insert(file.path.as_str(), (Some(file), None));
    }
    for file in current {
        entries.entry(file.path.as_str()).or_default().1 = Some(file);
    }
    entries
        .into_iter()
        .filter_map(|(path, (before, after))| {
            let kind = match (before, after) {
                (None, Some(_)) => ScriptChangeKind::Added,
                (Some(_), None) => ScriptChangeKind::Deleted,
                (Some(a), Some(b)) if a != b => ScriptChangeKind::Modified,
                _ => return None,
            };
            Some(ScriptChange {
                path: path.to_owned(),
                kind,
            })
        })
        .collect()
}

pub fn revision(root: &Path, parent: Option<&str>, files: &[ReleaseFile]) -> CsResult<String> {
    let json = serde_json::to_vec(&(root.as_os_str().as_encoded_bytes(), parent, files))
        .map_err(CsError::internal)?;
    Ok(sha256(&json))
}
