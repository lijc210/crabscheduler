use anyhow::Context;
use cs_server::{http, scheduler::Scheduler, server_logs, workspaces, Config};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Config::load()?;
    let dev = config.env.is_dev();
    let console_credentials = if dev {
        None
    } else {
        Some((
            config.admin_username.clone().context(
                "set the `CS_ADMIN_USERNAME` environment variable (or pass --admin-username)",
            )?,
            config.admin_password.clone().context(
                "set the `CS_ADMIN_PASSWORD` environment variable (or pass --admin-password)",
            )?,
            config.cookie_secure,
        ))
    };
    server_logs::install(&config.log);
    if !dev && !config.cookie_secure {
        tracing::warn!(
            "CS_ENV=production with CS_COOKIE_SECURE=false: the console session cookie is sent over \
             plaintext HTTP, so anyone on the path can reuse it. Put an HTTPS reverse proxy in front \
             and set CS_COOKIE_SECURE=true; the console shows the same warning."
        );
    }
    let listener = tokio::net::TcpListener::bind(&config.bind)
        .await
        .map_err(|err| anyhow::anyhow!("failed to bind {}: {err}", config.bind))?;
    let addr = listener.local_addr()?;
    let dev_allow_lan = !addr.ip().is_loopback();
    if dev && dev_allow_lan {
        tracing::warn!(
            %addr,
            "env = \"dev\" disables console login on a non-loopback listener: anyone who can reach \
             this address controls every workspace"
        );
    }
    let (catalog, states, console_state) = workspaces::load(config.clone()).await?;
    let store = console_state.store.clone();
    let auth = if let Some((admin, password, secure_cookie)) = console_credentials {
        http::ConsoleAuth::new(store, &admin, password, secure_cookie).await?
    } else {
        let admin = config
            .admin_username
            .clone()
            .unwrap_or_else(|| "admin".into());
        tracing::warn!(%addr, "env = \"dev\": console authentication disabled");
        http::ConsoleAuth::local_development(store, &admin, dev_allow_lan)?
    };
    // Per-workspace loops (scheduler, offline check, webhook delivery) are
    // started by `WorkspaceManager` when the router is built, so an edited
    // workspace can restart them against its new state.
    Scheduler::spawn_retention(states.clone(), console_state.clone());
    let (app, registry) =
        http::workspace_router(catalog, states, auth.clone(), console_state.clone());
    // 定时备份从注册表取最新快照，运行时新建的工作空间也会被备份。
    let backups = cs_server::backups::BackupService::new(
        registry,
        console_state.clone(),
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

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    tracing::info!("server stopped");
    Ok(())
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
