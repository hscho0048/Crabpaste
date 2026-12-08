use super::AppRuntime;
use crate::clipboard::{fingerprint_item, ClipboardCommand, ClipboardObserved};
use crate::types::{ClipboardMessage, WsEnvelope};
use crate::util::now_epoch_s;
use anyhow::{anyhow, Result};

impl AppRuntime {
    pub async fn handle_local_clipboard_observed(&self, event: ClipboardObserved) {
        tracing::debug!(fingerprint = %event.fingerprint, "observed local clipboard change");
        if !self.can_share_clipboard().await {
            return;
        }

        let message = ClipboardMessage {
            message_id: uuid::Uuid::new_v4().to_string(),
            origin_device_id: self.local_id().await,
            created_at_epoch_s: now_epoch_s(),
            item: event.item,
        };
        self.remember_message_id(&message.message_id).await;
        self.broadcast(WsEnvelope::Clipboard { message }, None)
            .await;
    }

    pub async fn handle_received_clipboard(
        &self,
        source_peer_id: &str,
        message: ClipboardMessage,
    ) -> Result<()> {
        if message.origin_device_id == self.local_id().await {
            return Ok(());
        }

        if !self.is_trusted_peer(source_peer_id).await {
            return Ok(());
        }

        if !self.can_share_clipboard().await {
            return Ok(());
        }

        let peer_settings = self.peer_share_settings(source_peer_id).await;
        if peer_settings.pause_all || !peer_settings.share_clipboard {
            return Ok(());
        }

        if !self.remember_message_id(&message.message_id).await {
            return Ok(());
        }

        let fingerprint = fingerprint_item(&message.item);
        tracing::debug!(
            from = %source_peer_id,
            message_id = %message.message_id,
            fingerprint = %fingerprint,
            "received clipboard payload"
        );
        self.inner
            .clipboard_tx
            .send(ClipboardCommand::Apply {
                item: message.item.clone(),
            })
            .map_err(|_| anyhow!("clipboard worker is not running"))?;

        self.broadcast(WsEnvelope::Clipboard { message }, Some(source_peer_id))
            .await;
        Ok(())
    }

    async fn remember_message_id(&self, message_id: &str) -> bool {
        let now = now_epoch_s();
        let mut guard = self.inner.recent_message_ids.lock().await;
        guard.retain(|_, seen_at| now.saturating_sub(*seen_at) <= 600);
        if guard.contains_key(message_id) {
            false
        } else {
            guard.insert(message_id.to_string(), now);
            true
        }
    }

    async fn can_share_clipboard(&self) -> bool {
        let settings = self.share_settings().await;
        !settings.pause_all && settings.share_clipboard
    }
}
