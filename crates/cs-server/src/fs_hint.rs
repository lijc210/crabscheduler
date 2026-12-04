//! Friendly filesystem errors.
//!
//! Startup failures used to surface as a bare `Error: Permission denied (os error 13)`:
//! no path, no hint which side of a bind mount is wrong. Everything the server creates
//! at startup goes through here, so the message names the path, what was being
//! attempted, and — for permission problems — the uid/gid the process runs as plus the
//! owner of the nearest existing ancestor. That makes "container runs as 1000, host
//! directory belongs to root" obvious instead of a guessing game.

use std::path::Path;

/// Message for a failed filesystem operation, with an ownership note when the
/// failure is a permission problem.
pub(crate) fn message(path: &Path, action: &str, detail: &std::io::Error) -> String {
    let mut text = format!("cannot {action} `{}`: {detail}", path.display());
    if detail.kind() == std::io::ErrorKind::PermissionDenied {
        text.push_str(&ownership_note(path));
    }
    text
}

/// Same as [`message`], for failures that only carry a message rather than an
/// [`std::io::Error`] — SQLite reports an unwritable directory as
/// "unable to open database file", with no path and no errno.
pub(crate) fn message_with_note(
    path: &Path,
    action: &str,
    detail: impl std::fmt::Display,
) -> String {
    format!(
        "cannot {action} `{}`: {detail}{}",
        path.display(),
        ownership_note(path)
    )
}

/// [`message`] as a boxed error, for `?` in startup paths.
pub(crate) fn error(path: &Path, action: &str, detail: &std::io::Error) -> anyhow::Error {
    anyhow::anyhow!(message(path, action, detail))
}

fn ownership_note(path: &Path) -> String {
    #[cfg(unix)]
    {
        let (uid, gid) = process_ids();
        let mut note = format!("\n  the process runs as {uid}:{gid}");
        if let Some((existing, owner)) = nearest_owner(path) {
            note.push_str(&format!(
                ", and `{}` (nearest existing path) is owned by {owner}",
                existing.display()
            ));
        }
        note.push_str(&format!(
            "\n  fix: run the container as the directory owner (compose `user:` or CS_UID/CS_GID), \
             or on the host `chown -R {uid}:{gid} <directory>`"
        ));
        note
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        String::new()
    }
}

#[cfg(unix)]
fn process_ids() -> (u32, u32) {
    (
        rustix::process::geteuid().as_raw(),
        rustix::process::getegid().as_raw(),
    )
}

/// Owner of the closest ancestor that exists, as `uid:gid`. The failing path
/// itself usually does not exist yet, and the missing permission is on a parent.
#[cfg(unix)]
fn nearest_owner(path: &Path) -> Option<(&Path, String)> {
    use std::os::unix::fs::MetadataExt;
    path.ancestors().find_map(|candidate| {
        let meta = std::fs::metadata(candidate).ok()?;
        Some((candidate, format!("{}:{}", meta.uid(), meta.gid())))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    #[test]
    fn names_the_path_and_the_operation() {
        let path = std::env::temp_dir()
            .join("crabscheduler-missing")
            .join("deeper");
        let text = message(
            &path,
            "create the release directory",
            &Error::from(ErrorKind::PermissionDenied),
        );
        assert!(text.contains("create the release directory"), "{text}");
        assert!(text.contains(&path.display().to_string()), "{text}");
        #[cfg(unix)]
        {
            assert!(text.contains("the process runs as"), "{text}");
            assert!(text.contains("owned by"), "{text}");
            assert!(text.contains("chown -R"), "{text}");
        }
    }

    #[test]
    fn other_kinds_keep_the_message_short() {
        let text = message(
            Path::new("/tmp/x"),
            "read the file",
            &Error::from(ErrorKind::NotFound),
        );
        assert_eq!(text, "cannot read the file `/tmp/x`: entity not found");
        assert!(!text.contains("chown"));
    }

    #[test]
    fn database_style_messages_always_carry_the_note() {
        let text = message_with_note(
            Path::new("/data/crabscheduler-server/crabscheduler.db"),
            "open the SQLite database",
            "unable to open database file",
        );
        assert!(text.contains("unable to open database file"), "{text}");
        #[cfg(unix)]
        assert!(text.contains("the process runs as"), "{text}");
    }
}
