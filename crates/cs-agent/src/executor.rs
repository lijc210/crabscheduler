use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use cs_core::api::{TaskAssignment, TaskResultRequest};
use cs_core::model::RunStatus;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use uuid::Uuid;

/// Upper bound for each captured stream so a noisy job cannot exhaust memory.
const MAX_STREAM_BYTES: usize = 256 * 1024;

/// Execute one assignment and translate the outcome into a result payload.
pub async fn execute(
    agent_id: Uuid,
    task: &TaskAssignment,
    release: Option<&Path>,
) -> TaskResultRequest {
    let started = Instant::now();
    let timeout = Duration::from_secs(task.timeout_secs.clamp(1, 86_400) as u64);

    let mut command = if let Some(script) = &task.released_script {
        let Some(root) = release.filter(|_| cs_core::release::valid_path(&script.path)) else {
            return failure(
                agent_id,
                task,
                started,
                "required script version is not installed".to_owned(),
            );
        };
        let mut command = Command::new(root.join(&script.path));
        command.current_dir(root);
        command
    } else {
        let mut command = build_command(&task.command);
        if let Some(working_dir) = &task.working_dir {
            command.current_dir(working_dir);
        }
        command
    };
    command
        .env_remove("CS_AGENT_TOKEN")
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
                format!("failed to spawn command: {err}"),
            )
        }
    };

    let stdout_task = tokio::spawn(read_stream(child.stdout.take()));
    let stderr_task = tokio::spawn(read_stream(child.stderr.take()));

    let (status, exit_code, error) = match tokio::time::timeout(timeout, child.wait()).await {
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
        output: Some(combine_output(stdout, stderr)),
        error,
        duration_ms: Some(duration_ms),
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

/// Drain a pipe completely, keeping at most [`MAX_STREAM_BYTES`] of it.
///
/// Draining matters: if we stopped reading a full pipe the child would block
/// and never hit its timeout.
async fn read_stream<R>(reader: Option<R>) -> String
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let Some(mut reader) = reader else {
        return String::new();
    };

    let mut collected = Vec::with_capacity(8 * 1024);
    let mut truncated = false;
    let mut chunk = [0u8; 8 * 1024];

    loop {
        match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(read) => {
                let remaining = MAX_STREAM_BYTES.saturating_sub(collected.len());
                if remaining == 0 {
                    truncated = true;
                    continue;
                }
                let keep = read.min(remaining);
                collected.extend_from_slice(&chunk[..keep]);
                if keep < read {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }

    let mut text = String::from_utf8_lossy(&collected).into_owned();
    if truncated {
        text.push_str("\n… [output truncated]");
    }
    text
}

fn combine_output(stdout: String, stderr: String) -> String {
    match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
        (true, true) => String::new(),
        (false, true) => stdout,
        (true, false) => stderr,
        (false, false) => format!("{stdout}\n[stderr]\n{stderr}"),
    }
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
        error: Some(error),
        duration_ms: Some(started.elapsed().as_millis() as i64),
    }
}
