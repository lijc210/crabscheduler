use anyhow::Context;
use clap::Parser;
use cs_server::{http, scheduler::Scheduler, workspaces, Config};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if let Err(error) = dotenvy::from_filename(".env.server") {
        anyhow::ensure!(
            error.not_found(),
            "unable to load .env.server; check its permissions and format"
        );
    }
    let config = Config::parse();
    let dev = std::env::var("ENV").as_deref() == Ok("dev");
    let console_credentials = if dev {
        None
    } else {
        Some((
            std::env::var("CS_ADMIN_USERNAME")
                .context("set CS_ADMIN_USERNAME before starting cs-server")?,
            std::env::var("CS_ADMIN_PASSWORD")
                .context("set CS_ADMIN_PASSWORD before starting cs-server")?,
            std::env::var("CS_AUTH_COOKIE_SECURE")
                .unwrap_or_else(|_| "false".into())
                .parse::<bool>()
                .context("CS_AUTH_COOKIE_SECURE must be true or false")?,
        ))
    };
    init_tracing(&config.log);
    let listener = tokio::net::TcpListener::bind(&config.bind)
        .await
        .map_err(|err| anyhow::anyhow!("failed to bind {}: {err}", config.bind))?;
    let addr = listener.local_addr()?;
    anyhow::ensure!(
        !dev || addr.ip().is_loopback(),
        "ENV=dev requires a loopback CS_BIND (for example 127.0.0.1:8080)"
    );
    let (catalog, states) = workspaces::load(config.clone()).await?;
    let store = states[&catalog.default_id].store.clone();
    let auth = if let Some((admin, password, secure_cookie)) = console_credentials {
        http::ConsoleAuth::new(store, &admin, password, secure_cookie).await?
    } else {
        let admin = std::env::var("CS_ADMIN_USERNAME").unwrap_or_else(|_| "admin".into());
        tracing::warn!("ENV=dev: console authentication disabled on the loopback listener");
        http::ConsoleAuth::local_development(store, &admin)?
    };
    for (workspace, state) in &states {
        Scheduler::spawn(state.clone());
        Scheduler::spawn_agent_offline_check(state.clone());
        cs_server::webhooks::spawn(state.clone(), workspace.clone());
    }
    Scheduler::spawn_retention(states.clone(), catalog.default_id.clone());
    let backups = cs_server::backups::BackupService::new(
        states.clone(),
        &catalog.default_id,
        config.backup_dir.clone(),
        auth.clone(),
    );
    cs_server::backups::spawn(&backups);
    tracing::info!(%addr, "crabscheduler server listening");

    if !config.web_dir.join("index.html").is_file() {
        tracing::warn!(
            path = %config.web_dir.display(),
            "web UI bundle not found; run `npm run build` in web/ to serve the dashboard"
        );
    }

    axum::serve(listener, http::workspace_router(catalog, states, auth))
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    tracing::info!("server stopped");
    Ok(())
}

fn init_tracing(level: &str) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("shutdown signal received");
}
