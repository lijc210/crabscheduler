use clap::Parser;
use cs_server::{http, scheduler::Scheduler, state::AppState, store::Store, Config};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let config = Config::parse();
    init_tracing(&config.log);

    let store = Store::connect(&config.database_url).await?;
    let state = AppState::new(store, config);

    let _scheduler = Scheduler::spawn(state.clone());

    let listener = tokio::net::TcpListener::bind(&state.config.bind)
        .await
        .map_err(|err| anyhow::anyhow!("failed to bind {}: {err}", state.config.bind))?;
    let addr = listener.local_addr()?;
    tracing::info!(%addr, "crabscheduler server listening");

    if !state.config.web_dir.join("index.html").is_file() {
        tracing::warn!(
            path = %state.config.web_dir.display(),
            "web UI bundle not found; run `npm run build` in web/ to serve the dashboard"
        );
    }

    axum::serve(listener, http::router(state))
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
