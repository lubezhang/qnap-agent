use anyhow::{Context, Result};
use clap::Parser;
use qnap_agent::compose_app;
use qnap_agent::config::{AppConfig, CliArgs};
use qnap_agent::routes::build_router;
use std::io::IsTerminal;
use std::net::SocketAddr;
use std::time::{Duration, SystemTime};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

const LOG_RETENTION_DAYS: u64 = 7;
const ORPHAN_UPLOAD_RETENTION_DAYS: u64 = 7;
const PROMPT_SPLIT_MAX_FILES: usize = 200;

fn prune_old_log_files(logs_dir: &std::path::Path) {
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(LOG_RETENTION_DAYS * 86_400))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let Ok(entries) = std::fs::read_dir(logs_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !name.starts_with("qnap-agent.log.") {
            continue;
        }
        if let Ok(meta) = p.metadata()
            && let Ok(modified) = meta.modified()
            && modified < cutoff
        {
            let _ = std::fs::remove_file(&p);
        }
    }
}

fn prune_prompt_split_cache(dir: &std::path::Path) {
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(LOG_RETENTION_DAYS * 86_400))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::path::PathBuf, SystemTime)> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let modified = p
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if modified < cutoff {
            let _ = std::fs::remove_file(&p);
        } else {
            files.push((p, modified));
        }
    }
    if files.len() > PROMPT_SPLIT_MAX_FILES {
        files.sort_by_key(|(_, m)| *m);
        let to_drop = files.len() - PROMPT_SPLIT_MAX_FILES;
        for (p, _) in files.into_iter().take(to_drop) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

fn prune_orphan_uploads(
    uploads_dir: &std::path::Path,
    storage: &qnap_agent::storage::Storage,
) {
    let Ok(referenced) = storage.with_messages_read(qnap_agent::storage::messages_repo::list_referenced_upload_ids) else {
        return;
    };
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(ORPHAN_UPLOAD_RETENTION_DAYS * 86_400))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let Ok(entries) = std::fs::read_dir(uploads_dir) else {
        return;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if referenced.contains(name) {
            continue;
        }
        if let Ok(meta) = p.metadata()
            && let Ok(modified) = meta.modified()
            && modified < cutoff
            && std::fs::remove_file(&p).is_ok()
        {
            removed += 1;
        }
    }
    if removed > 0 {
        tracing::info!(removed, "Cleaned up expired orphan upload files");
    }
}

fn main() -> Result<()> {
    let args = CliArgs::parse();
    let cfg = AppConfig::from_args(args)?;
    cfg.ensure_layout()?;
    prune_old_log_files(&cfg.logs_dir());

    // Rolling file log strictly inside ${DATA_DIR}/logs/ (zero /tmp writes).
    // Avoid duplicating every line into QnapAgent.sh's redirected `service.log` when non-TTY unless explicitly enabled.
    let file_appender = tracing_appender::rolling::daily(cfg.logs_dir(), "qnap-agent.log");
    let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("qnap_agent=info,tower_http=warn"));
    let log_to_stdout = std::io::stdout().is_terminal()
        || std::env::var("QNAP_AGENT_STDOUT_LOG")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let stdout_layer =
        log_to_stdout.then(|| tracing_subscriber::fmt::layer().with_writer(std::io::stdout));
    tracing_subscriber::registry()
        .with(filter)
        .with(stdout_layer)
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

        let ckpt_handle = handles.state.storage.spawn_checkpoint_worker();
        let delta_handle = handles.state.bus.spawn_delta_flusher();
        let pressure_handle = handles.state.pressure.spawn_sampler();
        let updater_handle = handles.state.updater.spawn_worker();
        let routines_handle = handles.state.routines.spawn_worker();
        let quick_tags_handle = handles.state.quick_tags.spawn_worker();
        let telegram_handle = handles.state.telegram.spawn_worker();
        let gc_cfg = cfg.clone();
        let gc_storage = std::sync::Arc::clone(&handles.state.storage);
        let gc_handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(24 * 3600));
            loop {
                interval.tick().await;
                let logs = gc_cfg.logs_dir();
                let split = gc_cfg.prompt_split_dir();
                let uploads = gc_cfg.uploads_dir();
                let st = std::sync::Arc::clone(&gc_storage);
                let _ = tokio::task::spawn_blocking(move || {
                    prune_old_log_files(&logs);
                    prune_prompt_split_cache(&split);
                    prune_orphan_uploads(&uploads, &st);
                })
                .await;
            }
        });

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

        tracing::info!("QnapAgent shutting down gracefully, stopping background workers and flushing WAL...");
        routines_handle.abort();
        telegram_handle.abort();
        quick_tags_handle.abort();
        gc_handle.abort();
        updater_handle.abort();
        pressure_handle.abort();
        delta_handle.abort();
        ckpt_handle.abort();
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
