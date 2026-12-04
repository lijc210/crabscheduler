use std::fs::{self, DirBuilder};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cs_core::release::sha256;
use cs_core::{CsError, CsResult};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(crate) fn directory(database: &Path) -> PathBuf {
    let mut path = database.as_os_str().to_owned();
    path.push(".run-logs");
    path.into()
}

#[derive(Clone)]
pub(crate) struct RunLogs {
    root: PathBuf,
    _temporary: Option<Arc<tempfile::TempDir>>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct RunLog<T> {
    pub output: Option<T>,
    pub error: Option<T>,
    // Omit the new field when absent to keep legacy log hashes and retries valid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr: Option<T>,
}

pub(crate) struct EncodedLog {
    pub hash: String,
    data: Vec<u8>,
}

impl EncodedLog {
    pub fn new(
        output: Option<&str>,
        error: Option<&str>,
        stderr: Option<&str>,
    ) -> CsResult<Option<Self>> {
        let output = output.filter(|text| !text.is_empty());
        let error = error.filter(|text| !text.is_empty());
        let stderr = stderr.filter(|text| !text.is_empty());
        if output.is_none() && error.is_none() && stderr.is_none() {
            return Ok(None);
        }
        let data = serde_json::to_vec(&RunLog {
            output,
            error,
            stderr,
        })
        .map_err(CsError::internal)?;
        Ok(Some(Self {
            hash: sha256(&data),
            data,
        }))
    }
}

impl RunLogs {
    pub fn new(database: &Path) -> CsResult<Self> {
        if database == Path::new(":memory:") {
            let temp = Arc::new(tempfile::tempdir().map_err(CsError::internal)?);
            return Ok(Self {
                root: temp.path().to_owned(),
                _temporary: Some(temp),
            });
        }
        let root = std::path::absolute(directory(database)).map_err(CsError::internal)?;
        let created = create_private_dir(&root).map_err(|err| {
            CsError::internal(crate::fs_hint::message(
                &root,
                "create the run log directory",
                &err,
            ))
        })?;
        if created {
            let parent = root.parent().expect("absolute log directory has a parent");
            sync_dir(parent).map_err(|err| {
                CsError::internal(crate::fs_hint::message(
                    parent,
                    "flush the run log directory entry",
                    &err,
                ))
            })?;
        }
        Ok(Self {
            root,
            _temporary: None,
        })
    }

    pub async fn write(&self, job: Uuid, run: Uuid, log: EncodedLog) -> CsResult<()> {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || -> io::Result<()> {
            let dir = root.join(job.to_string());
            if create_private_dir(&dir)? {
                sync_dir(&root)?;
            }
            let mut file = tempfile::NamedTempFile::new_in(&dir)?;
            file.write_all(&log.data)?;
            file.as_file().sync_all()?;
            file.persist(dir.join(format!("{run}-{}.json", log.hash)))?;
            sync_dir(&dir)
        })
        .await
        .map_err(CsError::internal)?
        .map_err(|err| CsError::internal(format!("could not write log for run `{run}`: {err}")))
    }

    pub async fn read(&self, job: Uuid, run: Uuid, hash: &str) -> CsResult<RunLog<String>> {
        if !cs_core::release::is_hex(hash, 64) {
            return Err(CsError::internal(format!(
                "invalid log reference for run `{run}`"
            )));
        }
        let path = self
            .root
            .join(job.to_string())
            .join(format!("{run}-{hash}.json"));
        let data = tokio::fs::read(path).await.map_err(|err| {
            CsError::internal(format!("could not read log for run `{run}`: {err}"))
        })?;
        if sha256(&data) != hash {
            return Err(CsError::internal(format!(
                "log for run `{run}` failed integrity check"
            )));
        }
        serde_json::from_slice(&data).map_err(CsError::internal)
    }

    pub async fn remove_job(&self, job: Uuid) -> io::Result<()> {
        match tokio::fs::remove_dir_all(self.root.join(job.to_string())).await {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    pub async fn remove(&self, job: Uuid, run: Uuid, hash: &str) -> CsResult<()> {
        if !cs_core::release::is_hex(hash, 64) {
            return Err(CsError::internal(format!(
                "invalid log reference for run `{run}`"
            )));
        }
        let dir = self.root.join(job.to_string());
        match tokio::fs::remove_file(dir.join(format!("{run}-{hash}.json"))).await {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            other => other.map_err(CsError::internal)?,
        }
        Ok(())
    }
}

fn create_private_dir(path: &Path) -> io::Result<bool> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            if fs::symlink_metadata(path)?.file_type().is_dir() {
                Ok(false)
            } else {
                Err(err)
            }
        }
        Err(err) => Err(err),
    }
}

#[cfg(unix)]
fn sync_dir(path: &Path) -> io::Result<()> {
    fs::File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_dir(_path: &Path) -> io::Result<()> {
    Ok(())
}
