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
//!
//! Only docker's own argument list is scanned: `-d` means a detached container
//! right after `run`, but the very same flag means "database" to `psql` or
//! "data" to `curl`, so a command like `docker exec … psql -d postgres` — and
//! the flags of whatever runs inside the container — stay savable.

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

/// `-d` / `--detach` passed to `docker run` / `docker create` / `docker compose
/// up`: the container outlives the run that started it. Only docker's argument
/// list counts, and it ends at the image name, so `docker run --rm alpine psql
/// -d postgres` (a flag of the process inside the container) is not confused
/// with a detach.
fn detached_container(command: &str) -> bool {
    let tokens = shell_tokens(command);
    tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| is_docker(token))
        .any(|(index, _)| invocation_detaches(&tokens[index + 1..]))
}

/// Nouns that group docker's verbs (`docker container run`, `docker compose up`).
const NOUNS: &[&str] = &[
    "container",
    "image",
    "network",
    "volume",
    "compose",
    "service",
    "stack",
    "system",
    "secret",
    "config",
    "plugin",
    "buildx",
    "node",
    "swarm",
];

/// `docker [global flags] [noun [flags]] verb [flags]`: does this start a
/// container that outlives the run?
///
/// The noun matters: `docker container create -d` detaches, while the `-d` of
/// `docker volume create -d local` is `--driver`.
fn invocation_detaches(args: &[String]) -> bool {
    let mut index = skip_flags(args, 0);
    let noun = args
        .get(index)
        .filter(|token| NOUNS.contains(&token.as_str()))
        .map(String::as_str);
    if noun.is_some() {
        // A noun has flags of its own: `docker compose -f stack.yml up -d`.
        index = skip_flags(args, index + 1);
    }
    let detaching = match (noun, args.get(index).map(String::as_str)) {
        (None | Some("container"), Some("run" | "create")) => true,
        (Some("service"), Some("create")) => true,
        // `docker compose up -d api`, `docker compose run -d api`.
        (Some("compose"), Some("up" | "start" | "run")) => true,
        _ => false,
    };
    detaching && has_detach(&args[index + 1..])
}

/// Skip docker's own flags, so the verb is not taken for a flag value.
fn skip_flags(args: &[String], mut index: usize) -> usize {
    while args.get(index).is_some_and(|token| token.starts_with('-')) {
        index += if takes_value(&args[index]) { 2 } else { 1 };
    }
    index
}

/// Docker's own flags that take a separate value. Without them `docker run
/// --name api -d api:latest` would stop scanning at `api` (taken for the image)
/// and miss the `-d` behind it.
const FLAGS_WITH_VALUE: &[&str] = &[
    "-a",
    "--attach",
    "-c",
    "--cpu-shares",
    "--cap-add",
    "--cap-drop",
    "--cidfile",
    "--cpus",
    "--dns",
    "--entrypoint",
    "-e",
    "--env",
    "--env-file",
    "--gpus",
    "-h",
    "--hostname",
    "-l",
    "--label",
    "--label-file",
    "--log-driver",
    "--log-opt",
    "-m",
    "--memory",
    "--mount",
    "--name",
    "--network",
    "--net",
    "-p",
    "--publish",
    "--platform",
    "--restart",
    "--stop-signal",
    "--stop-timeout",
    "--shm-size",
    "--tmpfs",
    "-u",
    "--user",
    "-v",
    "--volume",
    "-w",
    "--workdir",
    "--ulimit",
    "--add-host",
    "--device",
    "--health-cmd",
    "--ipc",
    "--pid",
    "--pull",
    "--build-arg",
    "--profile",
    "--env-file",
    "--project-name",
    "--project-directory",
    "--ansi",
    "--progress",
    "--parallel",
    "-f",
    "--file",
    "--target",
    "--context",
    "--host",
    "-H",
    "--config",
];

/// The flags of one docker argument list, up to the image / container name (the
/// first word that is neither a flag nor the value of one).
fn has_detach(args: &[String]) -> bool {
    let mut index = 0;
    while let Some(token) = args.get(index) {
        if !token.starts_with('-') {
            break;
        }
        if is_detach(token) {
            return true;
        }
        index += if takes_value(token) { 2 } else { 1 };
    }
    false
}

fn is_docker(token: &str) -> bool {
    token == "docker" || token.ends_with("/docker")
}

/// `--flag=value` carries its value inline; a separate one has to be skipped.
fn takes_value(flag: &str) -> bool {
    !flag.contains('=') && FLAGS_WITH_VALUE.contains(&flag)
}

/// Short flags cluster (`-itd`), so the `d` is looked for inside one.
fn is_detach(flag: &str) -> bool {
    if flag == "--detach" || flag.starts_with("--detach=") {
        return true;
    }
    let short = flag.strip_prefix('-').unwrap_or_default();
    !flag.starts_with("--")
        && !short.is_empty()
        && short.chars().all(|ch| ch.is_ascii_alphabetic())
        && short.contains('d')
}

/// A command as words and separators: quotes are dropped (a command tucked into
/// `sh -c "docker run -d api"` is still scanned word by word), and `;`, `&&`,
/// `||`, `|`, `&`, `(`, `)` each end a word, so `$(docker …)` starts a fresh
/// command.
fn shell_tokens(command: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut escaped = false;
    for ch in command.chars() {
        if escaped {
            word.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' | '\'' => {}
            ' ' | '\t' => flush_word(&mut tokens, &mut word),
            ';' | '|' | '&' | '(' | ')' => {
                flush_word(&mut tokens, &mut word);
                tokens.push(ch.to_string());
            }
            _ => word.push(ch),
        }
    }
    flush_word(&mut tokens, &mut word);
    tokens
}

fn flush_word(tokens: &mut Vec<String>, word: &mut String) {
    if !word.is_empty() {
        tokens.push(std::mem::take(word));
    }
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
            ("docker run --detach=true api:latest\n", 1, "docker run -d"),
            // Clustered short flags (`-itd`) and a flag whose value ends up in
            // front of the `-d`.
            ("docker run -itd api:latest\n", 1, "docker run -d"),
            (
                "docker run --name api -p 8080:80 -d api:latest\n",
                1,
                "docker run -d",
            ),
            (
                "docker create -d --name api api:latest\n",
                1,
                "docker run -d",
            ),
            // A global flag between `docker` and the subcommand.
            (
                "docker -H tcp://127.0.0.1:2375 run --rm -d api:latest\n",
                1,
                "docker run -d",
            ),
            ("docker compose up --detach\n", 1, "docker run -d"),
            ("docker compose up -d api\n", 1, "docker run -d"),
            // The verb is not the first word after `docker`, and compose flags
            // sit in between.
            ("docker container run -d api:latest\n", 1, "docker run -d"),
            ("docker service create -d api:latest\n", 1, "docker run -d"),
            ("docker compose run -d api\n", 1, "docker run -d"),
            (
                "docker compose -f stack.yml --profile prod up -d api\n",
                1,
                "docker run -d",
            ),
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

    /// `-d` is only a detach flag for docker; psql, curl and friends use it for
    /// other things, and the flags of the process inside a container are not
    /// docker's business.
    #[test]
    fn accepts_flags_that_are_not_detaches() {
        let cases = [
            // `docker exec … psql -d postgres` — the flag belongs to psql.
            "docker exec -e PGPASSWORD=\"$DB_PASSWORD\" \"$CONTAINER\" psql -U \"$DB_USER\" -d postgres -Atc 'SELECT 1'\n",
            // Split across lines exactly like docker/backup_postgres.sh.
            "DATABASES=$(docker exec -e PGPASSWORD=\"${DB_PASSWORD}\" \"${CONTAINER}\" \\\npsql -U \"${DB_USER}\" -d postgres -Atc \\\n\"SELECT datname FROM pg_database WHERE datallowconn AND NOT datistemplate\")\n",
            // The image marks the end of docker's flags; `-d` after it is psql's.
            "docker run --rm --network host postgres:17 psql -U postgres -d postgres -c 'SELECT 1'\n",
            "docker exec -it pg psql -d postgres\n",
            // psql reached through a shell inside the container.
            "docker exec pg sh -c \"psql -d postgres -c 'select 1'\"\n",
            // `-d` after the image is the container's own command: docker
            // would try to exec `-d` inside the container, never detach.
            "docker run --rm alpine:3 echo -d\n",
            "docker run --rm alpine:3 -d\n",
            // `-d` is `--driver` for these two.
            "docker volume create -d local pgdata\n",
            "docker network create -d bridge backnet\n",
            "docker image ls -a\n",
        ];
        for content in cases {
            assert_eq!(find(content), None, "wrongly rejected: {content:?}");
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
