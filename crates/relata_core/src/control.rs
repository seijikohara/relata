//! Cancels an operation from another thread.

use tokio_util::sync::CancellationToken;

/// Cancels the operations that received a clone of this value.
#[derive(Clone, Debug, Default)]
pub struct Control(CancellationToken);

impl Control {
    /// Ends the operation as soon as possible. A statement also ends on the
    /// server.
    pub fn cancel(&self) {
        self.0.cancel();
    }

    /// Returns whether [`Self::cancel`] was called.
    pub fn is_canceled(&self) -> bool {
        self.0.is_cancelled()
    }

    /// Waits until [`Self::cancel`] is called.
    pub(crate) async fn canceled(&self) {
        self.0.cancelled().await;
    }
}
