use anyhow::{Context, Result};
use clap::Parser;
use qnap_agent::compose_app;
use qnap_agent::config::{AppConfig, CliArgs};
use qnap_agent::routes::build_router;
use std::net::SocketAddr;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

fn main() -> Result<()> {
    let args = CliArgs::parse();
    let cfg = AppConfig::from_args(args)?;
    cfg.ensure_layout()?;

    // Rolling file log strictly inside ${DATA_DIR}/logs/ (zero /tmp writes)
    let file_appender = tracing_appender::rolling::daily(cfg.logs_dir(), "qnap-agent.log");
    let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("qnap_agent=info,tower_http=warn"));
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stdout))
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(non_blocking),
        )
        .init();

    // Explicit worker_threads(2) matching TS-428 4-core Cortex-A53 low-memory budget
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("build tokio runtime (worker_threads=2)")?;

    rt.block_on(async move {
        let handles = compose_app(cfg.clone(), None)?;

        if let Some(code) = handles.pairing_code {
            tracing::info!("==========================================================");
            tracing::info!("  QnapAgent 首次启动配对码（一次性有效）: {}", code);
            tracing::info!("  请访问 http://<NAS-IP>:{} 完成管理员初始化", cfg.port);
            tracing::info!("==========================================================");
        }

        let _ckpt_handle = handles.state.storage.spawn_checkpoint_worker();
        let _delta_handle = handles.state.bus.spawn_delta_flusher();
        let _pressure_handle = handles.state.pressure.spawn_sampler();
        let _updater_handle = handles.state.updater.spawn_worker();
        let _routines_handle = handles.state.routines.spawn_worker();
        let _quick_tags_handle = handles.state.quick_tags.spawn_worker();
        let _telegram_handle = handles.state.telegram.spawn_worker();

        let router = build_router(handles.state.clone());
        let addr: SocketAddr = format!("{}:{}", cfg.bind, cfg.port)
            .parse()
            .context("parse bind socket address")?;
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .with_context(|| format!("bind {addr}"))?;

        tracing::info!(
            bind = %addr,
            data_dir = %cfg.data_dir.display(),
            "QnapAgent listening"
        );

        axum::serve(listener, router)
            .with_graceful_shutdown(shutdown_signal())
            .await
            .context("serve HTTP")?;

        tracing::info!("QnapAgent shutting down gracefully, flushing pending WAL...");
        handles.state.bus.flush_deltas();
        handles.state.storage.notify_shutdown();
        let _ = handles.state.storage.checkpoint_if_dirty();
        Ok(())
    })
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
