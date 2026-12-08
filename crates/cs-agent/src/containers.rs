//! Containers a run leaves behind.
//!
//! `docker run -d` — or a container started through `nohup … &` — outlives the
//! process the agent waits for: dockerd owns it, so the process-group sweep in
//! [`crate::executor`] cannot see it, and the run reports success while the work
//! goes on. The static guard rejects the obvious spellings before a script is
//! even saved, but a script can assemble the command from variables, call
//! another script, or use a language SDK. So the run is also watched from the
//! other side: a `docker` wrapper placed first on `PATH` tags every container
//! the run starts with `cs.run=<run id>`, and once the run is over that tag says
//! exactly which containers it left running.
//!
//! The tag is what makes this usable on a shared node: a snapshot of `docker ps`
//! cannot tell one run's containers from another's, but a label can.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use uuid::Uuid;

/// The label the wrapper puts on containers, so a leftover can be traced back to
/// the run that started it even when several runs share a node.
pub const LABEL: &str = "cs.run";

/// A daemon that does not answer must not hold a finished run open.
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);

/// The `docker` wrapper of one run: installed into its own directory, first on
/// the task's `PATH`, removed when the run is over.
pub struct Shim {
    dir: PathBuf,
    marker: PathBuf,
    run_id: Uuid,
}

impl Shim {
    /// Install the wrapper for one run.
    ///
    /// `None` when this node has no `docker` CLI (the normal case — only the
    /// `agent-with-docker` variant ships it) or the platform has no `PATH`
    /// shim: there is nothing to tag, and nothing to look for afterwards.
    pub fn install(run_id: Uuid) -> Option<Self> {
        let real = find_docker()?;
        let dir = std::env::temp_dir().join(format!("cs-docker-{run_id}"));
        std::fs::create_dir_all(&dir).ok()?;
        let marker = dir.join("used");
        let shim = Self {
            dir,
            marker,
            run_id,
        };
        std::fs::write(shim.dir.join("docker"), shim.script(&real)).ok()?;
        set_executable(&shim.dir.join("docker")).ok()?;
        Some(shim)
    }

    /// `PATH` with the wrapper first, so `docker` in a script resolves to it.
    ///
    /// `base` is the `PATH` the task would otherwise see: an explicitly
    /// configured one wins over the agent's own.
    pub fn path(&self, base: Option<&str>) -> OsString {
        let base = base
            .map(OsString::from)
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let mut path = self.dir.clone().into_os_string();
        path.push(":");
        path.push(base);
        path
    }

    /// Containers this run started that are still running: removed, and
    /// described for the error message.
    ///
    /// `None` means nothing was left behind — including "this run never called
    /// `docker`", which the marker file answers without asking the daemon. A
    /// daemon that cannot be reached is also `None`: the run's own output
    /// already carries that failure, and guessing here would fail the wrong run.
    pub async fn kill_leftovers(&self) -> Option<String> {
        if !self.marker.exists() {
            return None;
        }
        let filter = format!("label={LABEL}={}", self.run_id);
        let listed = query(&["ps", "--filter", &filter, "--format", "{{.ID}} {{.Names}}"]).await?;
        let containers = describe(&listed);
        if containers.is_empty() {
            return None;
        }
        let ids: Vec<&str> = listed
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        let mut remove = vec!["rm", "-f"];
        remove.extend(&ids);
        // Best effort: the report is what matters, a container that survives
        // `rm -f` is already broken.
        let _ = query(&remove).await;
        Some(containers.join(", "))
    }

    /// The wrapper itself. Kept as a function so a test can run it against a
    /// stand-in CLI and read the arguments it would forward.
    fn script(&self, real: &std::path::Path) -> String {
        let used = self.marker.display();
        let real = real.display();
        let label = format!("{LABEL}={}", self.run_id);
        format!(
            r#"#!/bin/sh
# crabscheduler: this run's `docker`. Tags what it starts so containers left
# running after the task exits can be found, and nothing else changes.
: > '{used}'
sub=${{1:-}}
if [ $# -gt 0 ]; then shift; fi
case "$sub" in
  container)
    noun=${{1:-}}
    if [ $# -gt 0 ]; then shift; fi
    case "$noun" in
      run|create) exec '{real}' container "$noun" --label '{label}' "$@" ;;
      "") exec '{real}' container ;;
      *) exec '{real}' container "$noun" "$@" ;;
    esac
    ;;
  run|create) exec '{real}' "$sub" --label '{label}' "$@" ;;
  "") exec '{real}' ;;
  *) exec '{real}' "$sub" "$@" ;;
esac
"#
        )
    }
}

impl Drop for Shim {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `id name` lines as `id (name)`, skipping what the daemon printed empty.
fn describe(listed: &str) -> Vec<String> {
    listed
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let id = fields.next()?;
            let name = fields.next();
            Some(match name {
                Some(name) => format!("{id} ({name})"),
                None => id.to_owned(),
            })
        })
        .collect()
}

/// Ask the CLI something, `None` when it cannot answer in time.
async fn query(args: &[&str]) -> Option<String> {
    let output = tokio::time::timeout(
        QUERY_TIMEOUT,
        tokio::process::Command::new("docker").args(args).output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        tracing::debug!(
            ?args,
            stderr = %String::from_utf8_lossy(&output.stderr).trim(),
            "docker query failed"
        );
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The real CLI, resolved before the wrapper exists so the wrapper can call it
/// by path and never re-enter itself.
fn find_docker() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("docker"))
        .find(|candidate| is_executable(candidate))
}

#[cfg(unix)]
fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(_path: &std::path::Path) -> bool {
    false
}

#[cfg(unix)]
fn set_executable(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn set_executable(_path: &std::path::Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{describe, Shim, LABEL};
    use std::process::Command;
    use uuid::Uuid;

    /// The wrapper forwards everything, adding only the label — and only where
    /// docker accepts one (before the image, and for `container run|create`).
    #[cfg(unix)]
    #[test]
    fn the_wrapper_tags_what_it_starts() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real-docker");
        std::fs::write(&real, "#!/bin/sh\necho \"$@\"\n").unwrap();
        super::set_executable(&real).unwrap();
        let shim = Shim {
            dir: dir.path().to_path_buf(),
            marker: dir.path().join("used"),
            run_id: Uuid::nil(),
        };
        let script = dir.path().join("docker");
        std::fs::write(&script, shim.script(&real)).unwrap();
        super::set_executable(&script).unwrap();

        let run = |args: &[&str]| {
            let output = Command::new("sh").arg(&script).args(args).output().unwrap();
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        };
        assert_eq!(
            run(&["run", "--rm", "alpine:3", "echo", "hi"]),
            format!(
                "run --label {LABEL}=00000000-0000-0000-0000-000000000000 --rm alpine:3 echo hi"
            )
        );
        assert_eq!(
            run(&["container", "create", "alpine:3"]),
            format!(
                "container create --label {LABEL}=00000000-0000-0000-0000-000000000000 alpine:3"
            )
        );
        // Everything else is passed through untouched.
        assert_eq!(run(&["ps", "-a"]), "ps -a");
        assert_eq!(run(&["compose", "up", "-d"]), "compose up -d");
        // The marker tells the agent whether this run used docker at all.
        assert!(shim.marker.exists());
    }

    /// The error message names the container, not just its id.
    #[test]
    fn leftovers_are_described_by_id_and_name() {
        assert_eq!(
            describe("3f2a1b4c5d6e api\n0a1b2c3d4e5f\n\n"),
            vec!["3f2a1b4c5d6e (api)", "0a1b2c3d4e5f"]
        );
        assert!(describe("").is_empty());
    }

    /// The wrapper comes first, and an explicitly configured `PATH` is kept
    /// behind it instead of the agent's own.
    #[test]
    fn the_wrapper_is_first_on_path() {
        let shim = Shim {
            dir: std::path::PathBuf::from("/tmp/cs-docker-x"),
            marker: std::path::PathBuf::from("/tmp/cs-docker-x/used"),
            run_id: Uuid::nil(),
        };
        let path = shim.path(Some("/opt/bin:/usr/bin")).into_string().unwrap();
        assert_eq!(path, "/tmp/cs-docker-x:/opt/bin:/usr/bin");
    }
}
