//! Update supervision shared by frontends without the legacy notification UI.
use crate::telegram::Telegram;
use anyhow::Result;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

/// Keep the notification queue drained while preserving the core update/reconnect loop.
pub async fn run(client: Arc<Telegram>, stop: watch::Receiver<bool>) -> Result<()> {
    let (incoming, mut notifications) = mpsc::channel(32);
    let listener = client.listen(stop, incoming);
    tokio::pin!(listener);
    loop {
        tokio::select! {
            result = &mut listener => return result,
            notification = notifications.recv() => {
                if notification.is_none() { return listener.await; }
            }
        }
    }
}
