//! Rejects script content that starts a container in the background.
//!
//! A run is over when the process the agent spawned exits: its exit code decides
//! the status and its streams become the log. `docker run -d` / `docker compose
//! up -d` break that contract — the container outlives the run, so the run
//! reports success while the actual work is still going on and the log has
//! nothing to show for it. Backgrounded *shell* commands (`nohup`, `cmd &`,
//! `setsid`) are deliberately not checked here: the agent kills whatever a
//! finished run left in its process group and fails that run, which is exact and
//! independent of how the command was written.
//!
//! The guard runs on save and on publish, so a version that predates it cannot
//! be shipped either. Lines joined with a trailing backslash are checked as one
//! command and comments are ignored, because a long `docker run` is usually
//! split across lines and a note about it must not block a save.

use std::fs;
use std::path::Path;

use cs_core::release::ReleaseFile;
use cs_core::{CsError, CsResult};

/// Files larger than this are not scripts; skip them instead of reading them in.
const MAX_SCAN_BYTES: u64 = 1024 * 1024;

/// One rejected line, with what it was rejected for.
#[derive(Debug, PartialEq, Eq)]
pub struct Violation {
    pub line: usize,
    pub rule: &'static str,
}

impl Violation {
    fn message(&self, path: &str) -> String {
        format!(
            "{} 第 {} 行用了 `{}`：容器比任务活得久，运行会显示成功而实际工作还在继续，日志里也看不到。\
             请去掉 `-d`/`--detach` 用前台方式运行（通常再加 `--rm`），需要长期驻留请改用常驻任务。",
            path, self.line, self.rule
        )
    }
}

/// Reject one script body, on save.
pub fn check_content(path: &str, content: &str) -> CsResult<()> {
    match find(content) {
        Some(violation) => Err(CsError::validation(violation.message(path))),
        None => Ok(()),
    }
}

/// Reject a release, on publish: every text file of the manifest is read back
/// from the content-addressed blob store and scanned like a saved script.
///
/// A missing or unreadable blob is skipped rather than rejected: the publish is
/// not the place to fail for a file the agent would fail to sync anyway.
pub fn check_release(files: &[ReleaseFile], blobs: &Path) -> CsResult<()> {
    for file in files {
        if file.size > MAX_SCAN_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(blobs.join(&file.sha256)) else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        if let Some(violation) = find(&text) {
            return Err(CsError::validation(violation.message(&file.path)));
        }
    }
    Ok(())
}

/// The first command that detaches a container, if any.
pub fn find(content: &str) -> Option<Violation> {
    logical_lines(content)
        .into_iter()
        .find_map(|(line, command)| {
            detached_container(&command).then_some(Violation {
                line,
                rule: "docker run -d",
            })
        })
}

/// `-d` / `--detach` on the same command as `docker`: the container outlives the
/// run that started it. `docker compose up -d` counts too, it detaches the same
/// way.
fn detached_container(command: &str) -> bool {
    if !contains_word(command, "docker") {
        return false;
    }
    command
        .split(|ch: char| ch.is_whitespace() || ch == ';')
        .any(|token| token == "-d" || token.starts_with("--detach"))
}

fn contains_word(text: &str, word: &str) -> bool {
    let boundary = |ch: char| !ch.is_alphanumeric() && ch != '_' && ch != '-';
    let mut offset = 0;
    while let Some(found) = text[offset..].find(word) {
        let start = offset + found;
        let end = start + word.len();
        let left = start == 0 || boundary(text[..start].chars().next_back().unwrap_or(' '));
        let right = end == text.len() || boundary(text[end..].chars().next().unwrap_or(' '));
        if left && right {
            return true;
        }
        offset = end;
    }
    false
}

/// Commands with their comments removed, each with the line it starts on.
///
/// A trailing backslash continues the command on the next line, so the lines are
/// joined before the rule is applied; the reported line is where the command
/// starts. Comments are dropped first, so a note about `docker run -d` never
/// blocks a save.
fn logical_lines(content: &str) -> Vec<(usize, String)> {
    let mut commands = Vec::new();
    let mut current: Option<(usize, String)> = None;
    for (index, raw) in content.lines().enumerate() {
        let line = strip_comment(raw).trim_end();
        let continues = line.ends_with('\\');
        let text = if continues {
            line.trim_end_matches('\\')
        } else {
            line
        };
        let entry = current.get_or_insert((index + 1, String::new()));
        entry.1.push_str(text);
        if continues {
            entry.1.push(' ');
            continue;
        }
        if let Some(done) = current.take() {
            commands.push(done);
        }
    }
    if let Some(pending) = current {
        commands.push(pending);
    }
    commands
}

/// Drop a `#` comment: it starts a line or follows whitespace, `a#b` is a word.
fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut last_char = ' ';
    for (index, ch) in line.char_indices() {
        match quote {
            Some(mark) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' && mark == '"' {
                    escaped = true;
                } else if ch == mark {
                    quote = None;
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                } else if ch == '#' && last_char.is_whitespace() {
                    return &line[..index];
                }
            }
        }
        last_char = ch;
    }
    line
}

#[cfg(test)]
mod tests {
    use super::{check_release, find, logical_lines, strip_comment, Violation};
    use cs_core::release::ReleaseFile;

    /// A detached container is rejected wherever it appears in the command.
    #[test]
    fn rejects_detached_containers() {
        let cases = [
            ("docker run -d --name api api:latest\n", 1, "docker run -d"),
            ("docker run --rm -d api:latest\n", 1, "docker run -d"),
            ("docker run --detach api:latest\n", 1, "docker run -d"),
            ("docker compose up --detach\n", 1, "docker run -d"),
            (
                "#!/bin/sh\nset -eu\nsh -c \"docker run -d api\"\n",
                3,
                "docker run -d",
            ),
            // Split across lines with a trailing backslash.
            (
                "docker run \\\n  --rm \\\n  -d \\\n  api:latest\n",
                1,
                "docker run -d",
            ),
        ];
        for (content, line, rule) in cases {
            let violation = find(content).unwrap_or_else(|| panic!("not rejected: {content:?}"));
            assert_eq!(
                (violation.line, violation.rule),
                (line, rule),
                "{content:?}"
            );
        }
    }

    /// Everything that is not a detached container stays savable.
    #[test]
    fn accepts_everything_else() {
        let cases = [
            "#!/bin/sh\nset -eu\n./run.sh\n",
            "nohup ./server.sh > out.log 2>&1 &\n",
            "cmd &\n",
            "docker run --rm alpine:3 echo hi\n",
            "make 2>&1 | tee build.log\n",
            "# docker run -d api\n./run.sh\n",
            "curl -d '{\"a\":1}' https://example.com\n",
        ];
        for content in cases {
            assert_eq!(find(content), None, "wrongly rejected: {content:?}");
        }
    }

    /// Comments end the command, `#` inside a word does not.
    #[test]
    fn comments_are_ignored() {
        assert_eq!(strip_comment("echo a#b # docker run -d"), "echo a#b ");
        assert_eq!(
            logical_lines("echo one # note\ndocker run -d x\n"),
            vec![
                (1, "echo one".to_owned()),
                (2, "docker run -d x".to_owned())
            ]
        );
    }

    /// Publishing reads the blobs back, so a version committed before the guard
    /// existed is rejected too.
    #[test]
    fn rejects_a_release_with_a_detached_container() {
        let dir = tempfile::tempdir().unwrap();
        let content = "#!/bin/sh\ndocker run -d --name api api:latest\n";
        let digest = cs_core::release::sha256(content.as_bytes());
        std::fs::write(dir.path().join(&digest), content).unwrap();
        let files = [ReleaseFile {
            path: "bin/worker.sh".into(),
            sha256: digest.clone(),
            size: content.len() as u64,
            executable: true,
        }];
        let error = check_release(&files, dir.path()).unwrap_err().to_string();
        assert!(error.contains("bin/worker.sh"), "{error}");
        assert!(error.contains("第 2 行"), "{error}");

        // A blob that is not on disk (or not text) is skipped, never fatal.
        let missing = [ReleaseFile {
            path: "gone.sh".into(),
            sha256: "0".repeat(64),
            size: 4,
            executable: false,
        }];
        assert!(check_release(&missing, dir.path()).is_ok());
    }

    /// The message names the file and the line so the author can act on it.
    #[test]
    fn the_message_points_at_the_line() {
        let violation = Violation {
            line: 3,
            rule: "docker run -d",
        };
        let message = violation.message("deploy.sh");
        assert!(message.contains("deploy.sh 第 3 行"), "{message}");
        assert!(message.contains("--detach"), "{message}");
    }
}
