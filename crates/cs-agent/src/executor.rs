use std::collections::VecDeque;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use cs_core::api::{
    LogCapturePolicy, RunLogEntry, RunLogStreamName, TaskAssignment, TaskResultRequest,
    MAX_AGENT_BATCH_RESULT_BYTES, MAX_LOG_CAPTURE_LINES, MAX_LOG_STREAM_KIB,
    MAX_RUN_LOG_LINE_CHARS, RUN_LOG_BUFFER_LINES,
};
use cs_core::model::RunStatus;
#[cfg(unix)]
use rustix::process::{kill_process_group, Pid, Signal};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::watch;
use uuid::Uuid;

// Both streams of one run must fit in a single batch, even with many escaped
// characters. Leave room for result metadata and truncation markers.
const MAX_STREAM_WIRE_BYTES: usize = (MAX_AGENT_BATCH_RESULT_BYTES - 64 * 1024) / 2;

/// How long a helper may take to exit before it counts as left behind.
///
/// A script that starts something in the background and immediately returns can
/// leave a process that is already on its way out; the run must not fail for it.
const LEFTOVER_GRACE: Duration = Duration::from_millis(200);

/// Execute one assignment and translate the outcome into a result payload.
pub async fn execute(
    agent_id: Uuid,
    task: &TaskAssignment,
    release: Option<&Path>,
    log_capture: LogCapturePolicy,
    tap: Option<Arc<RunLogTap>>,
) -> TaskResultRequest {
    let started = Instant::now();
    let timeout = Duration::from_secs(
        task.timeout_secs
            .clamp(1, cs_core::api::MAX_TASK_TIMEOUT_SECS) as u64,
    );

    let released = if let Some(script) = &task.released_script {
        let Some(root) = release.filter(|_| cs_core::release::valid_path(&script.path)) else {
            return failure(
                agent_id,
                task,
                started,
                format!(
                    "script version {} is not installed (or not synced) on this node",
                    script.commit
                ),
            );
        };
        Some((root, &script.path))
    } else {
        None
    };
    // Every run is started by a configured runtime: there is no direct-exec or
    // implicit-shell path left. The runtime decides the program and its default
    // arguments; the job contributes one entry point (a released script path or
    // the legacy command string) and then its own arguments.
    let Some(id) = task
        .execution
        .as_ref()
        .and_then(|options| options.runtime_id.as_ref())
        .filter(|id| !id.is_empty())
    else {
        return failure(
            agent_id,
            task,
            started,
            "task has no execution runtime configured".to_owned(),
        );
    };
    let Some(runtime) = task.runtime.as_ref().filter(|runtime| runtime.id == *id) else {
        return failure(
            agent_id,
            task,
            started,
            format!("runtime `{id}` is no longer configured"),
        );
    };
    let mut command = Command::new(&runtime.program);
    command.args(&runtime.args).envs(&runtime.env);
    if let Some((root, path)) = released {
        command.current_dir(root).arg(Path::new(".").join(path));
    } else {
        if task.command.trim().is_empty() {
            return failure(
                agent_id,
                task,
                started,
                "task has neither a released script nor a command".to_owned(),
            );
        }
        if let Some(working_dir) = &task.working_dir {
            command.current_dir(working_dir);
        }
        // The legacy command field is a shell snippet, so it keeps `-c`
        // semantics: run it with the runtime program interpreted as a shell.
        command.arg("-c").arg(&task.command);
    }
    if let Some(execution) = &task.execution {
        command.args(&execution.args);
        command.envs(&execution.env);
    }
    // A `docker` wrapper first on `PATH` tags the containers this run starts, so
    // what it leaves running can be found afterwards. Set after the configured
    // environment: an explicit `PATH` is kept, just behind the wrapper.
    let shim = crate::containers::Shim::install(task.run_id);
    if let Some(shim) = &shim {
        let configured = task
            .execution
            .as_ref()
            .and_then(|execution| execution.env.get("PATH"))
            .map(String::as_str);
        command.env("PATH", shim.path(configured));
    }
    command
        .env_remove("CS_AGENT_TOKEN")
        .env_remove("CS_ADMIN_USERNAME")
        .env_remove("CS_ADMIN_PASSWORD")
        .env_remove("CS_SCRIPT_PUBLISH_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    // Run the task as its own process-group leader so a timeout or a stop can
    // end everything it started, not only the shell. See [`ProcessTree`].
    #[cfg(unix)]
    command.process_group(0);

    tracing::info!(run = %task.run_id, job = %task.job_name, command = %task.command, release = ?task.released_script, "starting run");

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            return failure(
                agent_id,
                task,
                started,
                format!(
                    "failed to start runtime `{}` ({}): {err}",
                    runtime.name, runtime.program
                ),
            )
        }
    };

    // Declared after `child` on purpose: locals drop in reverse order, so the
    // group is signalled while the child still holds its pid (no pid reuse).
    let mut tree = ProcessTree::attach(&child);

    let stdout_task = tokio::spawn(read_stream(
        child.stdout.take(),
        log_capture,
        tap.clone(),
        RunLogStreamName::Stdout,
    ));
    let stderr_task = tokio::spawn(read_stream(
        child.stderr.take(),
        log_capture,
        tap.clone(),
        RunLogStreamName::Stderr,
    ));

    let wait_result = if task.resident {
        Ok(child.wait().await)
    } else {
        tokio::time::timeout(timeout, child.wait()).await
    };
    let ended_on_its_own = matches!(&wait_result, Ok(Ok(_)));
    let (mut status, exit_code, mut error) = match wait_result {
        Ok(Ok(status)) if status.success() => (RunStatus::Succeeded, status.code(), None),
        Ok(Ok(status)) => (
            RunStatus::Failed,
            status.code(),
            Some(format!("command exited with {status}")),
        ),
        Ok(Err(err)) => (
            RunStatus::Failed,
            None,
            Some(format!("failed to wait for command: {err}")),
        ),
        Err(_) => {
            tree.kill();
            let _ = child.kill().await;
            let _ = child.wait().await;
            (
                RunStatus::Timeout,
                None,
                Some(format!("command timed out after {}s", task.timeout_secs)),
            )
        }
    };

    // A script that starts something in the background and returns leaves it
    // running: the run is over, the work is not, and none of it reaches the log,
    // so the console would report a success nobody can verify. The timeout path
    // already signalled the group; only a run that ended on its own can hide
    // leftovers. Kill them and fail the run.
    //
    // Containers are checked separately: dockerd owns them, so they are not in
    // the run's process group. The wrapper's label says which ones this run
    // started, and only this run's are touched.
    if ended_on_its_own {
        let processes = tree.kill_leftovers().await;
        let containers = match &shim {
            Some(shim) => shim.kill_leftovers().await,
            None => None,
        };
        if processes.is_some() || containers.is_some() {
            let detail = leftover_error(containers.as_deref(), processes.as_deref());
            tracing::warn!(
                run = %task.run_id,
                job = %task.job_name,
                containers = ?containers,
                processes = ?processes,
                "run left background work behind"
            );
            status = RunStatus::Failed;
            error = Some(detail);
        }
    }

    // Nothing is left to signal: the group was either empty or just killed.
    tree.disarm();

    let stdout = stdout_task.await.unwrap_or_default();
    let stderr = stderr_task.await.unwrap_or_default();
    if let Some(tap) = &tap {
        tap.close();
    }

    let duration_ms = started.elapsed().as_millis() as i64;
    tracing::info!(
        run = %task.run_id,
        status = %status,
        exit_code = ?exit_code,
        duration_ms,
        "run finished"
    );

    TaskResultRequest {
        run_id: task.run_id,
        agent_id,
        status,
        exit_code,
        output: (!stdout.is_empty()).then_some(stdout),
        stderr: (!stderr.is_empty()).then_some(stderr),
        error,
        duration_ms: Some(duration_ms),
    }
}

/// Execute a resident assignment with stop negotiation.
///
/// Restarts after failures are driven by the server's retry pipeline (shared
/// with normal jobs), not by a local supervisor loop. This function only runs
/// the process once and translates stop signals into a canceled result.
/// Without a restart limit (`resident_restart_limit`), failures restart
/// indefinitely — the historical behavior. With a limit, the task stops after
/// that many restarts and reports the final failure with `restarts_exhausted`,
/// which parks the job on the server (`resident_stopped`).
pub async fn execute_managed(
    agent_id: Uuid,
    task: &TaskAssignment,
    release: Option<&Path>,
    log_capture: LogCapturePolicy,
    tap: Option<Arc<RunLogTap>>,
    mut stop: watch::Receiver<bool>,
) -> TaskResultRequest {
    if !task.resident {
        return execute(agent_id, task, release, log_capture, tap).await;
    }

    // Resident tasks run once here; restarts after a failure are handled by
    // the server's retry pipeline (shared with normal jobs), which requeues a
    // new attempt according to the job's retry policy. This call only needs
    // to honor stop negotiation (job disabled / deleted).
    let started = Instant::now();
    if *stop.borrow() {
        return stopped_result(agent_id, task, started);
    }
    tokio::select! {
        result = execute(agent_id, task, release, log_capture, tap) => result,
        _ = stop.changed() => stopped_result(agent_id, task, started),
    }
}

fn stopped_result(agent_id: Uuid, task: &TaskAssignment, started: Instant) -> TaskResultRequest {
    TaskResultRequest {
        run_id: task.run_id,
        agent_id,
        status: RunStatus::Canceled,
        exit_code: None,
        output: None,
        stderr: None,
        error: Some("resident task stopped because it is no longer enabled".to_owned()),
        duration_ms: Some(started.elapsed().as_millis() as i64),
    }
}

/// Ends a task's whole process tree instead of only the shell that started it.
///
/// Scripts routinely start helpers (`server &`, a watcher, a child runtime).
/// [`tokio::process::Child::kill`] signals only the direct child, so those
/// helpers outlived a timeout or a stop and kept holding their ports — the next
/// resident restart then failed with `address already in use`. Every task is
/// spawned as its own process-group leader (`process_group(0)`), so signalling
/// the group reaches every descendant.
///
/// The same handle answers the other half of the question: once a task ends, its
/// group is scanned and whatever is still in it was background work the script
/// hid by returning early — it is killed and the run is failed instead of
/// reporting a success whose work is still going ([`Self::kill_leftovers`]).
///
/// The guard must be declared *after* the child: locals drop in reverse order,
/// so the group is signalled while the child still holds its pid, which rules
/// out the pid being recycled between the kill and the drop of `Child`.
struct ProcessTree {
    #[cfg(unix)]
    pid: u32,
    armed: bool,
}

impl ProcessTree {
    fn attach(child: &tokio::process::Child) -> Self {
        #[cfg(unix)]
        {
            Self {
                pid: child.id().unwrap_or_default(),
                armed: true,
            }
        }
        #[cfg(not(unix))]
        {
            let _ = child;
            Self { armed: true }
        }
    }

    /// Signal the whole group. Idempotent, so both the explicit and the drop
    /// path can call it.
    fn kill(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        #[cfg(unix)]
        {
            // 0 would mean "our own group" and 1 means "everything we may
            // signal"; neither is ever the pid of a child we spawned.
            if self.pid > 1 {
                if let Some(pid) = Pid::from_raw(self.pid as i32) {
                    let _ = kill_process_group(pid, Signal::KILL);
                }
            }
        }
    }

    /// The task ended on its own; do not touch what it left running.
    fn disarm(&mut self) {
        self.armed = false;
    }

    /// Kill whatever a finished run left in its process group, describing it.
    ///
    /// `None` means the group was empty — the usual case. A helper that is still
    /// there after [`LEFTOVER_GRACE`] is background work the script hid by
    /// returning early, so it is killed and the run is reported as failed.
    async fn kill_leftovers(&mut self) -> Option<String> {
        if self.survivors().is_empty() {
            return None;
        }
        tokio::time::sleep(LEFTOVER_GRACE).await;
        let survivors = self.survivors();
        if survivors.is_empty() {
            return None;
        }
        let description = describe_processes(&survivors);
        self.kill();
        Some(description)
    }

    /// Pids that are still in the task's process group.
    #[cfg(unix)]
    fn survivors(&self) -> Vec<i32> {
        if !self.armed || self.pid <= 1 {
            return Vec::new();
        }
        let group = self.pid as i32;
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        let mut pids: Vec<i32> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
            .filter(|pid| *pid != group)
            .filter(|pid| {
                std::fs::read_to_string(format!("/proc/{pid}/stat"))
                    .is_ok_and(|stat| process_group(&stat) == Some(group))
            })
            .collect();
        pids.sort_unstable();
        pids
    }

    #[cfg(not(unix))]
    fn survivors(&self) -> Vec<i32> {
        Vec::new()
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The process group recorded in one `/proc/<pid>/stat` line.
///
/// The command name sits in parentheses and may itself contain spaces and
/// parentheses, so the fields are counted from the last `)`: state, ppid, pgrp.
#[cfg(unix)]
fn process_group(stat: &str) -> Option<i32> {
    let rest = stat.rsplit_once(')')?.1;
    rest.split_whitespace().nth(2)?.parse().ok()
}

/// The processes a run left behind, for the failure message: pid and command
/// line, at most three of them.
fn describe_processes(pids: &[i32]) -> String {
    let mut parts: Vec<String> = pids
        .iter()
        .take(3)
        .map(|pid| {
            let command = std::fs::read_to_string(format!("/proc/{pid}/cmdline"))
                .map(|raw| raw.replace('\0', " "))
                .unwrap_or_default();
            let command = command.trim();
            if command.is_empty() {
                format!("pid {pid}")
            } else {
                format!("pid {pid} ({})", shorten(command, 60))
            }
        })
        .collect();
    if pids.len() > 3 {
        parts.push(format!("and {} more", pids.len() - 3));
    }
    parts.join(", ")
}

/// The failure a run earns when it leaves work behind: what was found, why that
/// is a failure, and what to write instead.
///
/// The run's own log cannot explain this — the work happened outside it — so the
/// message has to carry the reason and the fix on its own.
fn leftover_error(containers: Option<&str>, processes: Option<&str>) -> String {
    let mut found = Vec::new();
    if let Some(containers) = containers {
        found.push(format!("container {containers}"));
    }
    if let Some(processes) = processes {
        found.push(format!("background process {processes}"));
    }
    format!(
        "The job finished but background work was still running; all of it was terminated: {}. \
         Reason: it was still running when the job process exited — containers are managed by \
         dockerd and are not in the job's process group; processes started with nohup / & / \
         setsid also detached from the foreground. This run's log and exit code do not represent \
         their results, so reporting success would hide whether they succeeded. \
         Fix: run containers in the foreground without -d / --detach (usually adding --rm); \
         do not use nohup / & / setsid in shell commands — wait in the foreground; \
         use a resident job for long-lived containers or processes.",
        found.join("; ")
    )
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push('…');
    out
}

/// Drain a pipe completely, retaining only the configured head, tail and bytes.
///
/// Draining matters: if we stopped reading a full pipe the child would block
/// and never hit its timeout.
async fn read_stream<R>(
    reader: Option<R>,
    policy: LogCapturePolicy,
    tap: Option<Arc<RunLogTap>>,
    stream: RunLogStreamName,
) -> String
where
    R: tokio::io::AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return String::new();
    };

    let mut capture = StreamCapture::new(
        policy,
        policy.max_stream_kib.clamp(1, MAX_LOG_STREAM_KIB) as usize * 1024,
    );
    let mut chunk = [0u8; 8 * 1024];

    while let Ok(read) = reader.read(&mut chunk).await {
        if read == 0 {
            break;
        }
        capture.push(&chunk[..read]);
        if let Some(tap) = &tap {
            tap.feed(stream, &chunk[..read]);
        }
    }
    if let Some(tap) = &tap {
        tap.finish(stream);
    }
    capture.finish()
}

/// Collects the lines a running process produces so a console can follow them.
///
/// Every pipe read still goes through [`StreamCapture`] for the archived
/// result; this second consumer keeps a bounded window of complete lines. It
/// never blocks: when the window is full the oldest line is dropped and
/// counted, because a chatty task must not slow the child process down.
#[derive(Default)]
pub struct RunLogTap {
    inner: Mutex<TapState>,
}

#[derive(Default)]
struct TapState {
    entries: VecDeque<RunLogEntry>,
    next_seq: u64,
    stdout_partial: String,
    stderr_partial: String,
    dropped: u64,
    closed: bool,
}

impl RunLogTap {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Feed raw pipe bytes; complete lines are queued, partials are kept.
    pub fn feed(&self, stream: RunLogStreamName, bytes: &[u8]) {
        let mut state = self.lock();
        let mut buffer = match stream {
            RunLogStreamName::Stdout => std::mem::take(&mut state.stdout_partial),
            RunLogStreamName::Stderr => std::mem::take(&mut state.stderr_partial),
        };
        buffer.push_str(&String::from_utf8_lossy(bytes));
        let mut lines = Vec::new();
        while let Some(index) = buffer.find('\n') {
            let line: String = buffer.drain(..=index).collect();
            lines.push(line.trim_end_matches(['\n', '\r']).to_owned());
        }
        // A stream that never ends a line (progress bars) must not grow forever.
        if buffer.chars().count() > MAX_RUN_LOG_LINE_CHARS {
            lines.push(std::mem::take(&mut buffer));
        }
        match stream {
            RunLogStreamName::Stdout => state.stdout_partial = buffer,
            RunLogStreamName::Stderr => state.stderr_partial = buffer,
        }
        for line in lines {
            state.push(stream, line);
        }
    }

    /// Flush a trailing partial line once the pipe closes.
    pub fn finish(&self, stream: RunLogStreamName) {
        let mut state = self.lock();
        let rest = match stream {
            RunLogStreamName::Stdout => std::mem::take(&mut state.stdout_partial),
            RunLogStreamName::Stderr => std::mem::take(&mut state.stderr_partial),
        };
        if !rest.is_empty() {
            state.push(stream, rest);
        }
    }

    /// The process ended; the stream task sends what is left and stops.
    pub fn close(&self) {
        self.lock().closed = true;
    }

    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// Lines the window had to drop because nobody drained them in time.
    pub fn dropped(&self) -> u64 {
        self.lock().dropped
    }

    /// Lines with a sequence above `after`, oldest first.
    pub fn pending(&self, after: u64, limit: usize) -> Vec<RunLogEntry> {
        let state = self.lock();
        state
            .entries
            .iter()
            .filter(|entry| entry.seq > after)
            .take(limit)
            .cloned()
            .collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, TapState> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl TapState {
    fn push(&mut self, stream: RunLogStreamName, text: String) {
        self.next_seq += 1;
        self.entries.push_back(RunLogEntry {
            seq: self.next_seq,
            at: Utc::now(),
            stream,
            text: clamp_line(text),
        });
        while self.entries.len() > RUN_LOG_BUFFER_LINES {
            self.entries.pop_front();
            self.dropped += 1;
        }
    }
}

fn clamp_line(text: String) -> String {
    if text.chars().count() <= MAX_RUN_LOG_LINE_CHARS {
        return text;
    }
    let mut out: String = text.chars().take(MAX_RUN_LOG_LINE_CHARS).collect();
    out.push('…');
    out
}

struct StreamCapture {
    head_limit: usize,
    tail_limit: usize,
    head_bytes: usize,
    tail_bytes: usize,
    head: Vec<u8>,
    head_lines: u64,
    tail: VecDeque<Vec<u8>>,
    tail_size: usize,
    line: VecDeque<u8>,
    pending: bool,
    lines: u64,
    bytes_truncated: bool,
}

impl StreamCapture {
    fn new(policy: LogCapturePolicy, bytes: usize) -> Self {
        let head_limit = policy.head_lines.min(MAX_LOG_CAPTURE_LINES) as usize;
        let tail_limit = policy.tail_lines.min(MAX_LOG_CAPTURE_LINES) as usize;
        let head_bytes = match (head_limit, tail_limit) {
            (0, _) => 0,
            (_, 0) => bytes,
            _ => bytes / 2,
        };
        Self {
            head_limit,
            tail_limit,
            head_bytes,
            tail_bytes: bytes - head_bytes,
            head: Vec::new(),
            head_lines: 0,
            tail: VecDeque::new(),
            tail_size: 0,
            line: VecDeque::new(),
            pending: false,
            lines: 0,
            bytes_truncated: false,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        for part in bytes.split_inclusive(|&b| b == b'\n') {
            self.pending = true;
            if self.lines < self.head_limit as u64 {
                let room = self.head_bytes - self.head.len() - self.line.len();
                let keep = part.len().min(room);
                self.line.extend(&part[..keep]);
                self.bytes_truncated |= keep < part.len();
            } else if self.tail_limit > 0 {
                let part_len = part.len().min(self.tail_bytes);
                let discard = (self.line.len() + part_len).saturating_sub(self.tail_bytes);
                self.line.drain(..discard);
                self.line.extend(&part[part.len() - part_len..]);
                self.bytes_truncated |= discard > 0 || part_len < part.len();
            }
            if part.ends_with(b"\n") {
                self.end_line();
            }
        }
    }

    fn end_line(&mut self) {
        if self.lines < self.head_limit as u64 {
            if !self.line.is_empty() {
                self.head_lines += 1;
                self.head.extend(self.line.drain(..));
            }
        } else if !self.line.is_empty() {
            let size = self.line.len();
            if self.tail.len() == self.tail_limit {
                self.tail_size -= self.tail.pop_front().expect("tail is full").len();
            }
            while self.tail_size + size > self.tail_bytes {
                self.tail_size -= self
                    .tail
                    .pop_front()
                    .expect("tail exceeds byte budget")
                    .len();
                self.bytes_truncated = true;
            }
            self.tail.push_back(std::mem::take(&mut self.line).into());
            self.tail_size += size;
        }
        self.lines += 1;
        self.pending = false;
    }

    fn finish(mut self) -> String {
        if self.head_limit == 0 && self.tail_limit == 0 {
            return String::new();
        }
        if self.pending {
            self.end_line();
        }
        let tail: Vec<u8> = self.tail.iter().flatten().copied().collect();
        let head = String::from_utf8_lossy(&self.head);
        let tail = String::from_utf8_lossy(&tail);
        let (head, tail, wire_truncated) = fit_wire_budget(&head, &tail, MAX_STREAM_WIRE_BYTES);
        let mut text = head.to_owned();
        let omitted = self.lines - self.head_lines - self.tail.len() as u64;
        if omitted > 0 {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            let line_word = if omitted == 1 { "line" } else { "lines" };
            text.push_str(&format!("… [{omitted} {line_word} omitted]\n"));
        }
        if !tail.is_empty() && !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(tail);
        if self.bytes_truncated {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str("… [byte limit reached, content truncated]");
        }
        if wire_truncated {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str("… [transfer size limit reached, content truncated]");
        }
        text
    }
}

fn json_char_bytes(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        '\0'..='\u{1f}' => 6,
        _ => ch.len_utf8(),
    }
}

fn fit_wire_budget<'a>(head: &'a str, tail: &'a str, limit: usize) -> (&'a str, &'a str, bool) {
    if head.len() + tail.len() <= limit / 6 {
        return (head, tail, false);
    }
    let head_size = head.chars().map(json_char_bytes).sum::<usize>();
    let tail_size = tail.chars().map(json_char_bytes).sum::<usize>();
    if head_size + tail_size <= limit {
        return (head, tail, false);
    }
    let mut head_room = head_size.min(limit / 2);
    let tail_room = tail_size.min(limit - head_room);
    head_room = limit - tail_room;
    let edge_bytes = |chars: &mut dyn Iterator<Item = char>, mut room: usize| {
        chars
            .map_while(|ch| {
                room = room.checked_sub(json_char_bytes(ch))?;
                Some(ch.len_utf8())
            })
            .sum::<usize>()
    };
    let prefix_end = edge_bytes(&mut head.chars(), head_room);
    let suffix_start = tail.len() - edge_bytes(&mut tail.chars().rev(), tail_room);
    (&head[..prefix_end], &tail[suffix_start..], true)
}

fn failure(
    agent_id: Uuid,
    task: &TaskAssignment,
    started: Instant,
    error: String,
) -> TaskResultRequest {
    TaskResultRequest {
        run_id: task.run_id,
        agent_id,
        status: RunStatus::Failed,
        exit_code: None,
        output: None,
        stderr: None,
        error: Some(error),
        duration_ms: Some(started.elapsed().as_millis() as i64),
    }
}

#[cfg(test)]
mod tests {
    use cs_core::api::ExecutionRuntime;
    use cs_core::model::JobExecution;

    use super::*;

    /// The leftover failure has to explain itself: the run's log cannot.
    #[test]
    fn leftover_message_carries_the_reason_and_the_fix() {
        let containers = leftover_error(Some("80bea2121360 (api)"), None);
        assert!(
            containers.contains("container 80bea2121360 (api)"),
            "{containers}"
        );
        assert!(containers.contains("dockerd"), "{containers}");
        assert!(containers.contains("--detach"), "{containers}");
        assert!(containers.contains("Reason:") && containers.contains("Fix:"));
        assert!(!containers.contains("background process"), "{containers}");

        let processes = leftover_error(None, Some("pid 1234 (sleep 30)"));
        assert!(
            processes.contains("background process pid 1234 (sleep 30)"),
            "{processes}"
        );
        assert!(processes.contains("nohup"), "{processes}");
        assert!(processes.contains("Reason:") && processes.contains("Fix:"));

        // Both kinds are reported in one sentence, in a stable order.
        let both = leftover_error(Some("80bea2121360 (api)"), Some("pid 1234 (sleep 30)"));
        assert!(
            both.contains("container 80bea2121360 (api); background process pid 1234 (sleep 30)"),
            "{both}"
        );
    }

    fn capture(policy: LogCapturePolicy, bytes: usize, chunks: &[&[u8]]) -> String {
        let mut capture = StreamCapture::new(policy, bytes);
        for chunk in chunks {
            capture.push(chunk);
        }
        capture.finish()
    }

    /// A runtime that runs its entry point as a shell script. Every run needs
    /// one now, so the tests that exercise the run loop use this.
    fn shell_runtime() -> ExecutionRuntime {
        ExecutionRuntime {
            id: "shell".into(),
            name: "Shell".into(),
            program: "sh".into(),
            args: Vec::new(),
            env: Default::default(),
        }
    }

    fn with_shell(task: &mut TaskAssignment) {
        task.execution = Some(JobExecution {
            runtime_id: Some("shell".into()),
            args: Vec::new(),
            env: Default::default(),
        });
        task.runtime = Some(shell_runtime());
    }

    fn resident_task(command: String) -> TaskAssignment {
        let mut task = TaskAssignment {
            run_id: Uuid::new_v4(),
            job_id: Uuid::new_v4(),
            job_name: "resident-test".into(),
            command,
            working_dir: None,
            timeout_secs: 1,
            resident: true,
            labels: Default::default(),
            released_script: None,
            execution: None,
            runtime: None,
        };
        with_shell(&mut task);
        task
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resident_process_is_stopped_when_job_is_disabled() {
        let task = resident_task("sleep 30".into());
        let (stop_tx, stop_rx) = watch::channel(false);
        let execution = tokio::spawn(async move {
            execute_managed(
                Uuid::new_v4(),
                &task,
                None,
                LogCapturePolicy::default(),
                None,
                stop_rx,
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        stop_tx.send(true).unwrap();
        let result = execution.await.unwrap();
        assert_eq!(result.status, RunStatus::Canceled);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stopping_a_resident_task_kills_its_background_children() {
        // The script backgrounds a helper and then waits. Stopping the task must
        // end the helper too: `Child::kill` only reaches the shell, and a helper
        // that survives keeps holding its port, so the next restart fails.
        let dir = tempfile::tempdir().expect("temp dir");
        let pid_file = dir.path().join("helper.pid");
        let task = resident_task(format!("sleep 30 & echo $! > {}; wait", pid_file.display()));
        let (stop_tx, stop_rx) = watch::channel(false);
        let execution = tokio::spawn(async move {
            execute_managed(
                Uuid::new_v4(),
                &task,
                None,
                LogCapturePolicy::default(),
                None,
                stop_rx,
            )
            .await
        });

        let helper = wait_for_pid(&pid_file).await;
        assert!(process_exists(helper), "helper should be running");

        stop_tx.send(true).unwrap();
        let result = execution.await.unwrap();
        assert_eq!(result.status, RunStatus::Canceled);

        let deadline = Instant::now() + Duration::from_secs(5);
        while process_exists(helper) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            !process_exists(helper),
            "background helper survived the stop"
        );
    }

    #[cfg(unix)]
    async fn wait_for_pid(path: &std::path::Path) -> i32 {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(pid) = text.trim().parse() {
                    return pid;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("helper pid file was never written: {}", path.display());
    }

    /// A script that returns while a helper is still running reports success
    /// nobody can verify, so the run is failed and the helper killed.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_run_that_leaves_background_work_running_fails_and_kills_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let pid_file = dir.path().join("helper.pid");
        let mut task = TaskAssignment {
            run_id: Uuid::new_v4(),
            job_id: Uuid::new_v4(),
            job_name: "leak-test".into(),
            command: format!("sleep 30 & echo $! > {}; exit 0", pid_file.display()),
            working_dir: None,
            timeout_secs: 10,
            resident: false,
            labels: Default::default(),
            released_script: None,
            execution: None,
            runtime: None,
        };
        with_shell(&mut task);
        let result = execute(
            Uuid::new_v4(),
            &task,
            None,
            LogCapturePolicy::default(),
            None,
        )
        .await;
        assert_eq!(result.status, RunStatus::Failed, "{:?}", result.error);
        let error = result.error.unwrap_or_default();
        // The message has to explain itself: what was killed, why it fails the
        // run, and how to write the script instead.
        assert!(error.contains("background process"), "{error}");
        assert!(error.contains("sleep 30"), "{error}");
        assert!(
            error.contains("Reason:") && error.contains("Fix:"),
            "{error}"
        );

        let helper = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while process_exists(helper) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!process_exists(helper), "the leftover helper survived");
    }

    /// A script that waits for its helpers leaves nothing behind.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_run_that_waits_for_its_helpers_still_succeeds() {
        let mut task = TaskAssignment {
            run_id: Uuid::new_v4(),
            job_id: Uuid::new_v4(),
            job_name: "wait-test".into(),
            command: "sleep 0.1 & wait; exit 0".into(),
            working_dir: None,
            timeout_secs: 10,
            resident: false,
            labels: Default::default(),
            released_script: None,
            execution: None,
            runtime: None,
        };
        with_shell(&mut task);
        let result = execute(
            Uuid::new_v4(),
            &task,
            None,
            LogCapturePolicy::default(),
            None,
        )
        .await;
        assert_eq!(result.status, RunStatus::Succeeded, "{:?}", result.error);
    }

    /// The process group is read from the stat line, after the (possibly nested)
    /// command name.
    #[cfg(unix)]
    #[test]
    fn the_process_group_is_read_from_the_stat_line() {
        assert_eq!(process_group("4321 (sh) S 1 4321 4321 0 -1"), Some(4321));
        assert_eq!(process_group("9 (a b) (c) R 1 77 77 0"), Some(77));
        assert_eq!(process_group("garbage"), None);
    }

    /// `kill -0` succeeds for any process we may signal, zombies included.
    #[cfg(unix)]
    fn process_exists(pid: i32) -> bool {
        std::process::Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resident_task_failure_is_reported_without_local_restart() {
        // Restarts are driven by the server's retry pipeline; the agent runs
        // the process once and reports the failure.
        let task = resident_task("exit 9".into());
        let (_stop_tx, stop_rx) = watch::channel(false);
        let result = execute_managed(
            Uuid::new_v4(),
            &task,
            None,
            LogCapturePolicy::default(),
            None,
            stop_rx,
        )
        .await;
        assert_eq!(result.status, RunStatus::Failed);
    }

    #[test]
    fn tap_splits_lines_across_reads_and_flushes_the_tail() {
        let tap = RunLogTap::new();
        tap.feed(RunLogStreamName::Stdout, b"first\nsec");
        tap.feed(RunLogStreamName::Stdout, b"ond\n");
        tap.feed(RunLogStreamName::Stderr, b"oops");
        tap.finish(RunLogStreamName::Stderr);

        let lines = tap.pending(0, 10);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text, "first");
        assert_eq!(lines[1].text, "second");
        assert_eq!(lines[2].stream, RunLogStreamName::Stderr);
        assert_eq!(lines[2].text, "oops");
        assert_eq!(lines[2].seq, 3);
    }

    #[test]
    fn tap_keeps_a_bounded_window_and_counts_drops() {
        let tap = RunLogTap::new();
        for _ in 0..RUN_LOG_BUFFER_LINES + 3 {
            tap.feed(RunLogStreamName::Stdout, b"line\n");
        }
        let lines = tap.pending(0, RUN_LOG_BUFFER_LINES + 10);
        assert_eq!(lines.len(), RUN_LOG_BUFFER_LINES);
        assert_eq!(tap.dropped(), 3);
        assert_eq!(lines.last().unwrap().seq, RUN_LOG_BUFFER_LINES as u64 + 3);
    }

    #[test]
    fn tap_breaks_a_line_that_never_ends() {
        let tap = RunLogTap::new();
        let huge = vec![b'x'; MAX_RUN_LOG_LINE_CHARS + 10];
        tap.feed(RunLogStreamName::Stdout, &huge);
        let lines = tap.pending(0, 10);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].text.ends_with('…'));
    }

    #[test]
    fn tap_pending_starts_after_the_cursor_and_reports_close() {
        let tap = RunLogTap::new();
        tap.feed(RunLogStreamName::Stdout, b"a\nb\nc\n");
        assert!(tap.pending(2, 10).iter().all(|entry| entry.seq > 2));
        assert_eq!(tap.pending(2, 10).len(), 1);
        assert!(!tap.is_closed());
        tap.close();
        assert!(tap.is_closed());
    }

    #[test]
    fn head_and_tail_do_not_overlap_and_keep_incomplete_final_line() {
        let policy = LogCapturePolicy {
            head_lines: 1,
            tail_lines: 2,
            ..LogCapturePolicy::default()
        };
        assert_eq!(capture(policy, 1024, &[b"A\nB\nC"]), "A\nB\nC");
        assert_eq!(
            capture(policy, 1024, &[b"A\r", b"\n\nC\n", b"D"]),
            "A\r\n… [1 line omitted]\nC\nD"
        );
    }

    #[test]
    fn supports_disabling_either_end_and_keeps_both_ends_of_large_output() {
        let disabled = LogCapturePolicy {
            head_lines: 0,
            tail_lines: 0,
            ..LogCapturePolicy::default()
        };
        assert_eq!(capture(disabled, 64, &[b"line\n"]), "");
        let tail_only = LogCapturePolicy {
            tail_lines: 1,
            ..disabled
        };
        assert_eq!(
            capture(tail_only, 64, &[b"first\nlast"]),
            "… [1 line omitted]\nlast"
        );
        let head_only = LogCapturePolicy {
            head_lines: 1,
            ..disabled
        };
        assert_eq!(
            capture(head_only, 64, &[b"first\nlast"]),
            "first\n… [1 line omitted]\n"
        );
        let long = capture(
            LogCapturePolicy {
                head_lines: 1,
                tail_lines: 1,
                ..LogCapturePolicy::default()
            },
            16,
            &[
                b"head01234567890\n",
                b"abcdefghijklmnopqrstuvwxyz",
                b"TAIL!\n",
            ],
        );
        assert!(long.starts_with("head0123\n"));
        assert!(long.contains("TAIL!\n… [byte limit reached"));
    }

    #[tokio::test]
    async fn stream_limit_defaults_to_256_kib_and_accepts_ten_mib() {
        let max_bytes = 10 * 1024 * 1024;
        let log = "a".repeat(max_bytes + 100);
        let policy = LogCapturePolicy {
            tail_lines: 0,
            ..LogCapturePolicy::default()
        };
        let output =
            read_stream(Some(log.as_bytes()), policy, None, RunLogStreamName::Stdout).await;
        assert_eq!(output.lines().next().unwrap().len(), 256 * 1024);
        let full = read_stream(
            Some(log.as_bytes()),
            LogCapturePolicy {
                max_stream_kib: 10240,
                ..policy
            },
            None,
            RunLogStreamName::Stdout,
        )
        .await;
        assert_eq!(full.lines().next().unwrap().len(), max_bytes);
        assert!(!full.contains("transfer size limit reached"));
        let data = serde_json::to_vec(&[&full, &full]).unwrap();
        assert!(data.len() < MAX_AGENT_BATCH_RESULT_BYTES);
    }

    #[tokio::test]
    async fn escape_heavy_streams_still_fit_in_a_single_result() {
        let log = format!(
            "head{}\ntail{}end",
            "\0".repeat(2_100_000),
            "\0".repeat(2_100_000)
        );
        let policy = LogCapturePolicy {
            head_lines: 1,
            tail_lines: 1,
            max_stream_kib: MAX_LOG_STREAM_KIB,
        };
        let output =
            read_stream(Some(log.as_bytes()), policy, None, RunLogStreamName::Stdout).await;
        assert!(output.starts_with("head"));
        assert!(output.contains("end\n… [transfer size limit reached"));
        let data = serde_json::to_vec(&[&output, &output]).unwrap();
        assert!(data.len() < MAX_AGENT_BATCH_RESULT_BYTES - 1024);
    }

    #[tokio::test]
    async fn each_stream_captures_its_own_default_head_and_tail() {
        let source = |stream| {
            (1..=1200)
                .map(|line| format!("{stream}:{line}\n"))
                .collect::<String>()
        };
        let (stdout, stderr) = (source("out"), source("err"));
        let policy = LogCapturePolicy::default();
        let (out, err) = tokio::join!(
            read_stream(
                Some(stdout.as_bytes()),
                policy,
                None,
                RunLogStreamName::Stdout
            ),
            read_stream(
                Some(stderr.as_bytes()),
                policy,
                None,
                RunLogStreamName::Stderr
            )
        );
        for (text, stream) in [(out, "out"), (err, "err")] {
            let lines = text.lines().collect::<Vec<_>>();
            assert_eq!(lines.len(), 1101);
            assert_eq!(lines[99], format!("{stream}:100"));
            assert_eq!(lines[100], "… [100 lines omitted]");
            assert_eq!(lines[101], format!("{stream}:201"));
            assert_eq!(lines[1100], format!("{stream}:1200"));
        }
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn execution_returns_distinct_streams_and_failure_diagnostic() {
        let mut task = TaskAssignment {
            execution: None,
            runtime: None,
            run_id: Uuid::new_v4(),
            job_id: Uuid::new_v4(),
            job_name: "test".into(),
            command: "printf 'a1\\na2\\na3\\n'; printf 'b1\\nb2\\nb3\\n' >&2; exit 5".into(),
            working_dir: None,
            timeout_secs: 5,
            resident: false,
            labels: Default::default(),
            released_script: None,
        };
        with_shell(&mut task);
        let result = execute(
            Uuid::new_v4(),
            &task,
            None,
            LogCapturePolicy {
                head_lines: 1,
                tail_lines: 1,
                ..LogCapturePolicy::default()
            },
            None,
        )
        .await;
        assert_eq!(
            result.output.as_deref(),
            Some("a1\n… [1 line omitted]\na3\n")
        );
        assert_eq!(
            result.stderr.as_deref(),
            Some("b1\n… [1 line omitted]\nb3\n")
        );
        assert_eq!(result.status, RunStatus::Failed);
        assert_eq!(result.exit_code, Some(5));
        assert!(result.error.is_some());
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn a_task_without_a_runtime_is_refused_instead_of_running_itself() {
        // The old direct-exec path is gone: without a runtime there is nothing
        // to start the entry point with, so the run fails with a message the
        // operator can act on rather than guessing an interpreter.
        let release = tempfile::tempdir().unwrap();
        std::fs::write(release.path().join("run.sh"), "exit 0").unwrap();
        let mut task = TaskAssignment {
            execution: None,
            runtime: None,
            run_id: Uuid::new_v4(),
            job_id: Uuid::new_v4(),
            job_name: "no-runtime".into(),
            command: "exit 0".into(),
            working_dir: None,
            timeout_secs: 5,
            resident: false,
            labels: Default::default(),
            released_script: None,
        };
        let by_command = execute(
            Uuid::new_v4(),
            &task,
            Some(release.path()),
            LogCapturePolicy::default(),
            None,
        )
        .await;
        assert_eq!(by_command.status, RunStatus::Failed);
        assert!(by_command
            .error
            .unwrap()
            .contains("no execution runtime configured"));

        task.released_script = Some(cs_core::release::ReleasedScript {
            commit: "test".into(),
            path: "run.sh".into(),
        });
        let by_script = execute(
            Uuid::new_v4(),
            &task,
            Some(release.path()),
            LogCapturePolicy::default(),
            None,
        )
        .await;
        assert_eq!(by_script.status, RunStatus::Failed);
        assert!(by_script
            .error
            .unwrap()
            .contains("no execution runtime configured"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn configured_runtime_receives_literal_arguments_and_job_environment_overrides() {
        use cs_core::release::ReleasedScript;

        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("script with space.txt"),
            "printf '%s|%s|%s' \"$MODE\" \"$INHERITED\" \"$1\"",
        )
        .unwrap();
        let mut task = TaskAssignment {
            run_id: Uuid::new_v4(),
            job_id: Uuid::new_v4(),
            job_name: "test".into(),
            command: String::new(),
            working_dir: None,
            timeout_secs: 5,
            resident: false,
            labels: Default::default(),
            released_script: Some(ReleasedScript {
                commit: "test".into(),
                path: "script with space.txt".into(),
            }),
            execution: Some(JobExecution {
                runtime_id: Some("test".into()),
                args: vec!["literal value; $?".into()],
                env: [("MODE".into(), "job".into())].into(),
            }),
            runtime: Some(ExecutionRuntime {
                id: "test".into(),
                name: "Test Runtime".into(),
                program: "/bin/sh".into(),
                args: vec!["-e".into()],
                env: [
                    ("MODE".into(), "runtime".into()),
                    ("INHERITED".into(), "yes".into()),
                ]
                .into(),
            }),
        };
        let agent = Uuid::new_v4();
        let policy = LogCapturePolicy::default();
        let success = execute(agent, &task, Some(root.path()), policy, None).await;
        assert_eq!(success.status, RunStatus::Succeeded);
        assert_eq!(success.output.as_deref(), Some("job|yes|literal value; $?"));

        task.runtime.as_mut().unwrap().program = root.path().join("missing").display().to_string();
        let failed = execute(agent, &task, Some(root.path()), policy, None).await;
        assert_eq!(failed.status, RunStatus::Failed);
        assert!(failed
            .error
            .unwrap()
            .contains("failed to start runtime `Test Runtime`"));

        task.runtime = None;
        let failed = execute(agent, &task, Some(root.path()), policy, None).await;
        assert_eq!(failed.status, RunStatus::Failed);
        assert!(failed.error.unwrap().contains("no longer configured"));
    }
}
