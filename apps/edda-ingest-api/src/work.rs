//! Capacity stays owned by durable work even after its caller disconnects.
pub(crate) struct UploadPermit {
    pub(crate) _permit: tokio::sync::OwnedSemaphorePermit,
}
