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
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::watch;
use uuid::Uuid;

// Both streams of one run must fit in a single batch, even with many escaped
// characters. Leave room for result metadata and truncation markers.
const MAX_STREAM_WIRE_BYTES: usize = (MAX_AGENT_BATCH_RESULT_BYTES - 64 * 1024) / 2;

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
                "required script version is not installed".to_owned(),
            );
        };
        Some((root, &script.path))
    } else {
        None
    };
    let mut command = if let Some(id) = task
        .execution
        .as_ref()
        .and_then(|options| options.runtime_id.as_ref())
    {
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
        } else if let Some(dir) = &task.working_dir {
            command.current_dir(dir);
        }
        if let Some(execution) = &task.execution {
            command.args(&execution.args);
        }
        command
    } else if let Some((root, path)) = released {
        let mut command = Command::new(root.join(path));
        command.current_dir(root);
        command
    } else {
        let mut command = build_command(&task.command);
        if let Some(working_dir) = &task.working_dir {
            command.current_dir(working_dir);
        }
        command
    };
    if let Some(execution) = &task.execution {
        command.envs(&execution.env);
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

    tracing::info!(run = %task.run_id, job = %task.job_name, command = %task.command, release = ?task.released_script, "starting run");

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            return failure(
                agent_id,
                task,
                started,
                if let Some(runtime) = &task.runtime {
                    format!(
                        "failed to start runtime `{}` ({}): {err}",
                        runtime.name, runtime.program
                    )
                } else {
                    format!("failed to spawn command: {err}")
                },
            )
        }
    };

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
    let (status, exit_code, error) = match wait_result {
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
            let _ = child.kill().await;
            let _ = child.wait().await;
            (
                RunStatus::Timeout,
                None,
                Some(format!("command timed out after {}s", task.timeout_secs)),
            )
        }
    };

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

/// Execute a resident assignment under a local restart supervisor.
///
/// Failed starts/exits use exponential backoff. A clean exit completes the run;
/// the server will not start it again unless the job is re-enabled or triggered.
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

    let started = Instant::now();
    let mut backoff = Duration::from_secs(1);
    loop {
        if *stop.borrow() {
            return stopped_result(agent_id, task, started);
        }

        let result = tokio::select! {
            result = execute(agent_id, task, release, log_capture, tap.clone()) => result,
            _ = stop.changed() => return stopped_result(agent_id, task, started),
        };

        if !matches!(result.status, RunStatus::Failed | RunStatus::Timeout) {
            return TaskResultRequest {
                duration_ms: Some(started.elapsed().as_millis() as i64),
                ..result
            };
        }

        tracing::warn!(
            run = %task.run_id,
            error = ?result.error,
            retry_in_secs = backoff.as_secs(),
            "resident task failed; restarting"
        );
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {}
            _ = stop.changed() => return stopped_result(agent_id, task, started),
        }
        backoff = (backoff * 2).min(Duration::from_secs(60));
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

fn build_command(script: &str) -> Command {
    #[cfg(windows)]
    {
        let mut command = Command::new("cmd");
        command.arg("/C").arg(script);
        command
    }

    #[cfg(not(windows))]
    {
        let mut command = Command::new("sh");
        command.arg("-c").arg(script);
        command
    }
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
            text.push_str(&format!("… [省略 {omitted} 行]\n"));
        }
        if !tail.is_empty() && !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(tail);
        if self.bytes_truncated {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str("… [达到字节上限，部分内容已截断]");
        }
        if wire_truncated {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str("… [达到回传大小上限，部分内容已截断]");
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
    use super::*;

    fn capture(policy: LogCapturePolicy, bytes: usize, chunks: &[&[u8]]) -> String {
        let mut capture = StreamCapture::new(policy, bytes);
        for chunk in chunks {
            capture.push(chunk);
        }
        capture.finish()
    }

    fn resident_task(command: String) -> TaskAssignment {
        TaskAssignment {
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
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resident_restarts_failed_process_and_stops_after_clean_exit() {
        let root = tempfile::tempdir().unwrap();
        let counter = root.path().join("starts");
        let command = format!(
            "n=$(cat '{}' 2>/dev/null || echo 0); n=$((n + 1)); \
             printf '%s' \"$n\" > '{}'; \
             if [ \"$n\" -lt 2 ]; then exit 7; fi; echo started; exit 0",
            counter.display(),
            counter.display(),
        );
        let task = resident_task(command);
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
        assert_eq!(result.status, RunStatus::Succeeded);
        assert_eq!(std::fs::read_to_string(counter).unwrap(), "2");
        assert!(result.duration_ms.unwrap() >= 1_000);
        assert_eq!(result.output.as_deref(), Some("started\n"));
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
            "A\r\n… [省略 1 行]\nC\nD"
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
            "… [省略 1 行]\nlast"
        );
        let head_only = LogCapturePolicy {
            head_lines: 1,
            ..disabled
        };
        assert_eq!(
            capture(head_only, 64, &[b"first\nlast"]),
            "first\n… [省略 1 行]\n"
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
        assert!(long.contains("TAIL!\n… [达到字节上限"));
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
        assert!(!full.contains("达到回传大小上限"));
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
        assert!(output.contains("end\n… [达到回传大小上限"));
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
            assert_eq!(lines[100], "… [省略 100 行]");
            assert_eq!(lines[101], format!("{stream}:201"));
            assert_eq!(lines[1100], format!("{stream}:1200"));
        }
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn execution_returns_distinct_streams_and_failure_diagnostic() {
        let task = TaskAssignment {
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
        assert_eq!(result.output.as_deref(), Some("a1\n… [省略 1 行]\na3\n"));
        assert_eq!(result.stderr.as_deref(), Some("b1\n… [省略 1 行]\nb3\n"));
        assert_eq!(result.status, RunStatus::Failed);
        assert_eq!(result.exit_code, Some(5));
        assert!(result.error.is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn configured_runtime_receives_literal_arguments_and_job_environment_overrides() {
        use cs_core::{api::ExecutionRuntime, model::JobExecution, release::ReleasedScript};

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
