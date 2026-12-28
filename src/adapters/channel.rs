//! Reserved `ChannelAdapter` anti-corruption slot for Web/PWA and future notification channels.

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelOutbound {
    pub title: String,
    pub body: String,
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub severity: String,
}

#[async_trait]
pub trait ChannelAdapter: Send + Sync {
    fn channel_id(&self) -> &'static str;
    async fn deliver(&self, msg: ChannelOutbound) -> Result<()>;
}

/// Default in-app Web/PWA channel stub (Stage 2 extends with persistent notification inbox).
pub struct WebChannelAdapter;

#[async_trait]
impl ChannelAdapter for WebChannelAdapter {
    fn channel_id(&self) -> &'static str {
        "web_pwa"
    }

    async fn deliver(&self, msg: ChannelOutbound) -> Result<()> {
        tracing::info!(
            channel = "web_pwa",
            title = %msg.title,
            severity = %msg.severity,
            "channel notification dispatched"
        );
        Ok(())
    }
}
