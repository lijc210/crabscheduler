//! Startup probe for the Docker socket.
//!
//! Containerised work is a plain `docker run` line inside a script, so an agent
//! that has the CLI but cannot reach the daemon fails later, once per task, with
//! a message that never says what to fix. Probing once at startup turns that
//! into a single actionable warning next to the node's other startup lines.

use std::time::Duration;

/// Where the CLI looks for the daemon when `DOCKER_HOST` is unset.
pub const SOCKET: &str = "/var/run/docker.sock";
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// A reason container tasks will fail, ready to be logged.
pub struct Issue {
    /// The failure as the CLI reported it, cut to one line.
    pub detail: String,
    /// The socket's group, when this host exposes it.
    pub socket_gid: Option<u32>,
    /// What the operator can do about it.
    pub advice: String,
}

/// `None` means nothing to report: no CLI on this node, or it reaches the daemon.
///
/// A node without Docker is the normal case (only the `agent-with-docker`
/// variant ships the CLI), so a missing binary is silent. Anything else that
/// stops the CLI from answering is worth a warning: the run itself would fail
/// anyway, and this is the only moment where the reason is not buried in one
/// task's log.
pub async fn inspect() -> Option<Issue> {
    let probed = tokio::time::timeout(
        PROBE_TIMEOUT,
        tokio::process::Command::new("docker")
            .args(["version", "--format", "{{.Server.Version}}"])
            .output(),
    )
    .await;

    let output = match probed {
        Ok(Err(err)) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Ok(Err(err)) => return Some(issue(err.to_string())),
        Err(_) => {
            return Some(issue(format!(
                "docker version did not answer within {}s",
                PROBE_TIMEOUT.as_secs()
            )))
        }
        Ok(Ok(output)) if output.status.success() => return None,
        Ok(Ok(output)) => String::from_utf8_lossy(&output.stderr).into_owned(),
    };
    Some(issue(first_line(&output)))
}

fn issue(detail: String) -> Issue {
    let socket_gid = socket_gid();
    Issue {
        detail,
        socket_gid,
        advice: advice(socket_gid),
    }
}

/// The first non-empty line: the CLI puts the reason there and the hint after it.
fn first_line(stderr: &str) -> String {
    stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("docker version failed")
        .to_owned()
}

/// The fix depends only on the socket's group: a container has to add it
/// explicitly, a host install has to put the agent's user in it.
fn advice(socket_gid: Option<u32>) -> String {
    match socket_gid {
        Some(gid) => format!(
            "the socket is owned by group {gid}: start the agent-with-docker container with \
             CS_DOCKER_GID={gid}, or add the agent's user to that group on a host install"
        ),
        None => "give the agent process the socket's group: set CS_DOCKER_GID to the gid of \
                 /var/run/docker.sock (stat -c '%g') for the agent-with-docker container, or add \
                 the agent's user to that group on a host install"
            .to_owned(),
    }
}

#[cfg(unix)]
fn socket_gid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(SOCKET).ok().map(|meta| meta.gid())
}

#[cfg(not(unix))]
fn socket_gid() -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::{advice, first_line};

    /// The group to join is named, so the fix does not need a search.
    #[test]
    fn the_advice_names_the_group_to_join() {
        assert!(advice(Some(999)).contains("CS_DOCKER_GID=999"));
        // Desktop runtimes (Docker Desktop, OrbStack, Colima) use root:root.
        assert!(advice(Some(0)).contains("CS_DOCKER_GID=0"));
        // Without a readable socket the advice still says where to look.
        assert!(advice(None).contains("CS_DOCKER_GID"));
    }

    /// The CLI prints the reason first and its own hint afterwards.
    #[test]
    fn only_the_first_line_of_the_cli_is_reported() {
        let stderr =
            "\n  permission denied while trying to connect to the Docker daemon socket  \n\
                      See 'docker run --help'.\n";
        assert_eq!(
            first_line(stderr),
            "permission denied while trying to connect to the Docker daemon socket"
        );
        assert_eq!(first_line("   \n\n"), "docker version failed");
    }
}
