use std::{
    io,
    path::PathBuf,
    process::{ExitStatus, Stdio},
};

use anyhow::{Context, Result};
use tokio::process::{Child, Command};

enum ExitReason {
    Signal,
    Server(io::Result<ExitStatus>),
    Agent(io::Result<ExitStatus>),
}

#[tokio::main]
async fn main() -> Result<()> {
    let executable_dir = std::env::current_exe()
        .context("could not locate crabscheduler executable")?
        .parent()
        .map(PathBuf::from)
        .context("crabscheduler executable has no parent directory")?;
    let suffix = std::env::consts::EXE_SUFFIX;
    let server_path = executable_dir.join(format!("crabscheduler-server{suffix}"));
    let agent_path = executable_dir.join(format!("crabscheduler-agent{suffix}"));

    let mut server = Command::new(&server_path)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| format!("failed to start {}", server_path.display()))?;
    let mut agent = match Command::new(&agent_path)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(agent) => agent,
        Err(error) => {
            stop(&mut server).await;
            return Err(error).with_context(|| format!("failed to start {}", agent_path.display()));
        }
    };

    print_starting(&server_path, &agent_path);
    let reason = tokio::select! {
        status = server.wait() => ExitReason::Server(status),
        status = agent.wait() => ExitReason::Agent(status),
        result = shutdown_signal() => {
            result.context("failed to listen for shutdown signal")?;
            ExitReason::Signal
        }
    };

    match reason {
        ExitReason::Signal => {
            stop(&mut server).await;
            stop(&mut agent).await;
            Ok(())
        }
        ExitReason::Server(status) => {
            stop(&mut agent).await;
            ensure_success("server", status?)
        }
        ExitReason::Agent(status) => {
            stop(&mut server).await;
            ensure_success("agent", status?)
        }
    }
}

fn print_starting(server: &std::path::Path, agent: &std::path::Path) {
    eprintln!(
        "Starting Crabscheduler server ({}) and agent ({})",
        server.display(),
        agent.display()
    );
}

fn ensure_success(component: &str, status: ExitStatus) -> Result<()> {
    if status.success() {
        Ok(())
    } else {
        anyhow::bail!("Crabscheduler {component} exited with {status}");
    }
}

async fn stop(child: &mut Child) {
    let _ = child.kill().await;
    let _ = child.wait().await;
}

#[cfg(unix)]
async fn shutdown_signal() -> io::Result<()> {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = terminate.recv() => Ok(()),
    }
}

#[cfg(windows)]
async fn shutdown_signal() -> io::Result<()> {
    tokio::signal::ctrl_c().await
}
