//! The control socket: the messages the client sends the phone, in order.

use tokio::io::AsyncWriteExt;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::mpsc;

use crate::scrcpy::control::{ControlMessage, EncodeError};

/// Control messages queued beyond which pointer moves are dropped instead of queued.
pub(crate) const MAX_PENDING_CONTROLS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    Sent,
    /// A pointer move dropped because the device is behind; the next one supersedes it.
    Dropped,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ControlError {
    #[error(transparent)]
    Encode(#[from] EncodeError),
    #[error("the control connection is closed")]
    Closed,
}

/// Sends control messages to the phone in the order they arrive.
#[derive(Debug, Clone)]
pub struct ControlHandle {
    pub(super) tx: mpsc::Sender<Vec<u8>>,
}

impl ControlHandle {
    /// Pointer moves are dropped when [`MAX_PENDING_CONTROLS`] messages already wait, so a slow
    /// device cannot build an unbounded backlog. Presses, releases and typing always wait their turn.
    pub async fn send(&self, message: &ControlMessage) -> Result<SendOutcome, ControlError> {
        let bytes = message.encode()?;
        if message.is_touch_move() {
            return match self.tx.try_send(bytes) {
                Ok(()) => Ok(SendOutcome::Sent),
                Err(mpsc::error::TrySendError::Full(_)) => Ok(SendOutcome::Dropped),
                Err(mpsc::error::TrySendError::Closed(_)) => Err(ControlError::Closed),
            };
        }
        self.tx
            .send(bytes)
            .await
            .map_err(|_| ControlError::Closed)?;
        Ok(SendOutcome::Sent)
    }
}

pub(super) async fn write_controls(
    mut socket: OwnedWriteHalf,
    mut messages: mpsc::Receiver<Vec<u8>>,
) {
    while let Some(bytes) = messages.recv().await {
        if socket.write_all(&bytes).await.is_err() {
            return;
        }
    }
}
