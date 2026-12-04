use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context};
use cs_core::release::{
    is_hex, sha256, valid_path, ReleaseFile, ReleaseManifest, MAX_FILE_BYTES, MAX_RELEASE_BYTES,
    MAX_RELEASE_FILES,
};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

/// Why release sync is switched off for `server_url`, or `None` when it is on.
///
/// Plain HTTP is accepted on loopback, and on any host the operator listed in
/// `allow_plaintext_release_hosts`; `"*"` trusts every host. The reason is
/// quoted verbatim in the agent log: a disabled sync used to be silent, so
/// operators only saw the console keeping the published version at "pending"
/// with no explanation.
pub fn unsupported_reason(
    server_url: &str,
    trusted_plaintext_hosts: &[String],
) -> Option<&'static str> {
    if !cfg!(unix) {
        return Some("release sync requires a unix host");
    }
    let Ok(url) = reqwest::Url::parse(server_url) else {
        return Some("server URL cannot be parsed");
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Some("server URL must not embed credentials");
    }
    match url.scheme() {
        "https" => None,
        "http" => match url.host_str() {
            Some("127.0.0.1" | "[::1]") => None,
            Some(host) if trusted(host, trusted_plaintext_hosts) => None,
            _ => Some(
                "plain HTTP is accepted only for loopback hosts or hosts listed in \
                 allow_plaintext_release_hosts, because release files and the agent token would \
                 travel unencrypted; add this server host there if the network is trusted, or put \
                 the server behind HTTPS",
            ),
        },
        _ => Some("server URL must use the https scheme"),
    }
}

pub fn supported(server_url: &str, trusted_plaintext_hosts: &[String]) -> bool {
    unsupported_reason(server_url, trusted_plaintext_hosts).is_none()
}

/// True when the agent talks to the server over plaintext HTTP.
pub fn plaintext_http(server_url: &str) -> bool {
    reqwest::Url::parse(server_url).is_ok_and(|url| url.scheme() == "http")
}

fn fetchable(server_url: &str) -> bool {
    reqwest::Url::parse(server_url).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

/// True when release sync is enabled by configuration rather than by HTTPS or
/// loopback: plaintext HTTP to a host the operator explicitly trusted. The
/// caller logs this so the trust decision is visible during an audit.
pub fn trusted_plaintext(server_url: &str, allowed: &[String]) -> bool {
    reqwest::Url::parse(server_url).is_ok_and(|url| {
        url.scheme() == "http"
            && !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
            && url.host_str().is_some_and(|host| trusted(host, allowed))
    })
}

fn trusted(host: &str, allowed: &[String]) -> bool {
    allowed.iter().any(|entry| {
        let entry = entry.trim();
        entry == "*" || entry.eq_ignore_ascii_case(host)
    })
}

pub async fn install(
    client: &reqwest::Client,
    server_url: &str,
    root: &Path,
    commit: &str,
) -> anyhow::Result<PathBuf> {
    install_in(client, server_url, root, commit, None).await
}

pub async fn install_in(
    client: &reqwest::Client,
    server_url: &str,
    root: &Path,
    commit: &str,
    workspace: Option<&str>,
) -> anyhow::Result<PathBuf> {
    install_cached(client, server_url, root, commit, workspace, false).await
}

pub async fn install_cached(
    client: &reqwest::Client,
    server_url: &str,
    root: &Path,
    commit: &str,
    workspace: Option<&str>,
    trim_blobs: bool,
) -> anyhow::Result<PathBuf> {
    // Host trust is settled by the caller through `supported`; this only keeps
    // the fetch on HTTP(S) instead of a file or data URL.
    ensure!(
        fetchable(server_url) && is_hex(commit, 40),
        "invalid release source or version"
    );
    let prefix = if let Some(id) = workspace {
        ensure!(
            cs_core::api::valid_workspace_name(id),
            "invalid workspace name"
        );
        format!("/api/v1/workspaces/{id}")
    } else {
        "/api/v1".into()
    };
    let endpoint = format!("{prefix}/agent/script-releases/{commit}");
    let bytes = crate::client::download(client, server_url, &endpoint, 8 * 1024 * 1024).await?;
    let manifest: ReleaseManifest = serde_json::from_slice(&bytes)?;
    validate(&manifest, commit)?;

    let root = {
        fs::create_dir_all(root)
            .await
            .with_context(|| format!("cannot create the release cache `{}`", root.display()))?;
        fs::canonicalize(root)
            .await
            .with_context(|| format!("cannot resolve the release cache `{}`", root.display()))?
    };
    let blobs = root.join("blobs");
    let versions = root.join("versions");
    for directory in [&blobs, &versions] {
        fs::create_dir_all(directory).await.with_context(|| {
            format!(
                "cannot create the release cache subdirectory `{}`",
                directory.display()
            )
        })?;
    }
    let destination = versions.join(commit);
    if fs::symlink_metadata(&destination).await.is_ok() {
        verify(&destination, &manifest).await.context("cached release is damaged; stop the agent and remove that version directory before retrying")?;
    } else {
        let staging = versions.join(format!(".{commit}-{}", Uuid::new_v4()));
        fs::create_dir(&staging).await?;
        let result = assemble(client, server_url, &endpoint, &blobs, &staging, &manifest).await;
        let result = match result {
            Ok(()) => fs::rename(&staging, &destination).await.map_err(Into::into),
            Err(err) => Err(err),
        };
        if result.is_err() {
            let _ = fs::remove_dir_all(staging).await;
        }
        result?;
    }
    if trim_blobs {
        let path = destination.clone();
        if let Err(err) = tokio::task::spawn_blocking(move || {
            std::fs::File::open(path)?.set_modified(std::time::SystemTime::now())
        })
        .await?
        {
            tracing::warn!(%commit, error = %err, "could not update script cache timestamp");
        }
        if let Err(err) = prune_blobs(&blobs, &manifest).await {
            tracing::warn!(%commit, error = %err, "could not trim script download cache");
        }
    }
    Ok(destination)
}

async fn prune_blobs(root: &Path, manifest: &ReleaseManifest) -> anyhow::Result<()> {
    let keep: HashSet<_> = manifest
        .files
        .iter()
        .map(|file| file.sha256.as_str())
        .collect();
    let mut entries = fs::read_dir(root).await?;
    while let Some(entry) = entries.next_entry().await? {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| is_hex(name, 64) && !keep.contains(name))
            && entry.file_type().await?.is_file()
        {
            fs::remove_file(entry.path()).await?;
        }
    }
    Ok(())
}

pub async fn excess_versions(
    root: &Path,
    keep: usize,
    protected: &HashSet<&str>,
) -> anyhow::Result<Vec<(String, PathBuf)>> {
    let mut entries = match fs::read_dir(root.join("versions")).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err.into()),
    };
    let mut protected_count = 0;
    let mut versions = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let Ok(id) = entry.file_name().into_string() else {
            continue;
        };
        if !is_hex(&id, 40) || !entry.file_type().await?.is_dir() {
            continue;
        }
        if protected.contains(id.as_str()) {
            protected_count += 1;
        } else {
            versions.push((entry.metadata().await?.modified()?, id, entry.path()));
        }
    }
    versions.sort_unstable_by(|a, b| b.cmp(a));
    Ok(versions
        .into_iter()
        .skip(keep.saturating_sub(protected_count))
        .map(|(_, id, path)| (id, path))
        .collect())
}

fn validate(manifest: &ReleaseManifest, commit: &str) -> anyhow::Result<()> {
    ensure!(
        manifest.version.id == commit && manifest.files.len() <= MAX_RELEASE_FILES,
        "unexpected release manifest"
    );
    let mut paths = HashSet::new();
    let mut total = 0;
    for file in &manifest.files {
        ensure!(
            valid_path(&file.path)
                && is_hex(&file.sha256, 64)
                && file.size <= MAX_FILE_BYTES as u64
                && paths.insert(&file.path),
            "invalid or duplicate release entry"
        );
        total += file.size;
        ensure!(
            total <= MAX_RELEASE_BYTES,
            "release exceeds total size limit"
        );
    }
    Ok(())
}

async fn verify(root: &Path, manifest: &ReleaseManifest) -> anyhow::Result<()> {
    // Compare the actual tree rather than following paths through symlinked parents.
    let expected: std::collections::HashMap<_, _> = manifest
        .files
        .iter()
        .map(|f| (root.join(&f.path), f))
        .collect();
    ensure!(
        fs::symlink_metadata(root).await?.is_dir(),
        "not a release directory"
    );
    let mut remaining = expected.len();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let mut entries = fs::read_dir(dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let kind = entry.file_type().await?;
            if kind.is_dir() {
                dirs.push(entry.path());
            } else {
                let path = entry.path();
                let file = expected
                    .get(&path)
                    .context("unexpected file in release directory")?;
                ensure!(
                    kind.is_file() && checked_bytes(&path, file).await.is_ok(),
                    "release file is invalid"
                );
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = entry.metadata().await?.permissions().mode();
                    ensure!(
                        (mode & 0o111 != 0) == file.executable,
                        "release file mode changed"
                    );
                }
                remaining -= 1;
            }
        }
    }
    ensure!(remaining == 0, "release files are missing");
    Ok(())
}

async fn assemble(
    client: &reqwest::Client,
    server_url: &str,
    endpoint: &str,
    blobs: &Path,
    staging: &Path,
    manifest: &ReleaseManifest,
) -> anyhow::Result<()> {
    for file in &manifest.files {
        let cached = blobs.join(&file.sha256);
        let bytes = match checked_bytes(&cached, file).await {
            Ok(bytes) => bytes,
            Err(_) => {
                let path = format!("{endpoint}/blobs/{}", file.sha256);
                let bytes =
                    crate::client::download(client, server_url, &path, file.size as usize).await?;
                ensure!(
                    matches_file(&bytes, file),
                    "downloaded release file failed verification: {}",
                    file.path
                );
                let temp = blobs.join(format!(".{}", Uuid::new_v4()));
                if let Err(err) = cache_bytes(&temp, &cached, &bytes).await {
                    let _ = fs::remove_file(temp).await;
                    return Err(err.into());
                }
                bytes
            }
        };
        let path = staging.join(&file.path);
        fs::create_dir_all(path.parent().context("missing release file parent")?).await?;
        let mut handle = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .await?;
        handle.write_all(&bytes).await?;
        handle.flush().await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if file.executable { 0o555 } else { 0o444 };
            handle
                .set_permissions(std::fs::Permissions::from_mode(mode))
                .await?;
        }
        handle.sync_all().await?;
    }
    Ok(())
}

async fn cache_bytes(temp: &Path, cached: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut handle = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(temp)
        .await?;
    handle.write_all(bytes).await?;
    handle.sync_all().await?;
    drop(handle);
    fs::rename(temp, cached).await
}

async fn checked_bytes(path: &Path, file: &ReleaseFile) -> anyhow::Result<Vec<u8>> {
    ensure!(
        fs::symlink_metadata(path).await?.is_file(),
        "not a regular file"
    );
    let mut bytes = Vec::new();
    fs::File::open(path)
        .await?
        .take(file.size + 1)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(matches_file(&bytes, file), "release checksum mismatch");
    Ok(bytes)
}

fn matches_file(bytes: &[u8], file: &ReleaseFile) -> bool {
    bytes.len() as u64 == file.size && sha256(bytes) == file.sha256
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn release_sync_reason_names_the_blocking_rule() {
        assert_eq!(unsupported_reason("https://cs.example.com", &[]), None);
        assert_eq!(unsupported_reason("http://127.0.0.1:8080", &[]), None);
        assert_eq!(unsupported_reason("http://[::1]:8080", &[]), None);

        let docker = unsupported_reason("http://host.docker.internal:8080", &[]).unwrap();
        assert!(docker.contains("loopback"), "{docker}");
        assert!(docker.contains("allow_plaintext_release_hosts"), "{docker}");

        assert!(unsupported_reason("http://user:pw@host:8080", &[])
            .unwrap()
            .contains("credentials"));
        assert!(unsupported_reason("not a url", &[])
            .unwrap()
            .contains("cannot be parsed"));
    }

    #[cfg(unix)]
    #[test]
    fn allow_plaintext_hosts_trusts_only_the_listed_host() {
        let docker = vec!["host.docker.internal".to_owned()];
        assert_eq!(
            unsupported_reason("http://host.docker.internal:8080", &docker),
            None
        );
        assert!(trusted_plaintext(
            "http://host.docker.internal:8080",
            &docker
        ));
        // The host is matched exactly, with the scheme and port ignored.
        assert_eq!(
            unsupported_reason("http://HOST.docker.internal:9000", &docker),
            None
        );
        assert!(unsupported_reason("http://192.168.1.8:8080", &docker).is_some());
        // An HTTPS or loopback server is not "trusted plaintext".
        assert!(!trusted_plaintext("https://host.docker.internal", &docker));
        assert!(!trusted_plaintext("http://127.0.0.1:8080", &docker));

        let any = vec!["*".to_owned()];
        assert_eq!(unsupported_reason("http://192.168.1.8:8080", &any), None);
        assert!(trusted_plaintext("http://10.0.0.5:8080", &any));
    }

    #[tokio::test]
    async fn version_retention_keeps_pinned_versions_and_uses_disk_cache_after_restart() {
        let root = std::env::temp_dir().join(format!("cs-version-retention-{}", Uuid::new_v4()));
        let current = "a".repeat(40);
        let running = "b".repeat(40);
        let old = "c".repeat(40);
        for id in [&current, &running, &old] {
            fs::create_dir_all(root.join("versions").join(id))
                .await
                .unwrap();
        }
        let unrelated = root.join("versions").join("unrelated");
        fs::create_dir(&unrelated).await.unwrap();
        let protected = HashSet::from([current.as_str(), running.as_str()]);
        let excess = excess_versions(&root, 1, &protected).await.unwrap();
        assert_eq!(excess, vec![(old.clone(), root.join("versions").join(old))]);
        fs::remove_dir_all(&excess[0].1).await.unwrap();

        let excess = excess_versions(&root, 1, &HashSet::from([current.as_str()]))
            .await
            .unwrap();
        assert_eq!(
            excess,
            vec![(running.clone(), root.join("versions").join(running))]
        );
        fs::remove_dir_all(root).await.unwrap();
    }
}
