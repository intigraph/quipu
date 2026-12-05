//! A bounded WAL reader used only by replication producers.
use std::sync::Arc;

use parking_lot::FairMutex;

use crate::base::AppError;

pub(crate) struct Lane {
    reader: Arc<FairMutex<quipu::Store>>,
    admission: Arc<tokio::sync::Semaphore>,
}

impl Lane {
    pub(crate) fn reader(&self) -> &FairMutex<quipu::Store> {
        &self.reader
    }

    pub(crate) fn new(reader: FairMutex<quipu::Store>) -> Self {
        Self {
            reader: Arc::new(reader),
            admission: Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }

    pub(crate) async fn run<T, F>(&self, f: F) -> Result<T, AppError>
    where
        T: Send + 'static,
        F: FnOnce(&quipu::Store) -> Result<T, AppError> + Send + 'static,
    {
        // Queue asynchronously, before occupying an uncancellable thread.
        let permit = self.admission.clone().acquire_owned().await.unwrap();
        let reader = self.reader.clone();
        crate::base::blocking(move || {
            let _permit = permit;
            let mut read = reader.lock();
            // Refuse an incomplete composition; never fall back to the writer.
            read.sync_frozen_attachments().map_err(AppError::from)?;
            f(&read)
        })
        .await
    }

    pub(crate) fn lock(&self) -> parking_lot::FairMutexGuard<'_, quipu::Store> {
        self.reader.lock()
    }
}
