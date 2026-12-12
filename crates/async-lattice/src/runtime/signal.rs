//! Repeatable broadcast change notifications for predicate-based waits.

use std::sync::{Arc, Mutex, PoisonError};

use super::completion::Completion;

/// Notifies listeners that a separately owned state may have changed.
///
/// Take a listener **before** checking the state, then wait on it if the
/// predicate is still false. A notification between the check and the wait
/// is retained by that listener. Notifications do not accumulate for future
/// listeners; this is neither a semaphore nor a counting channel.
///
/// No worker, timer or runtime is created. Multiple consumers may listen
/// independently, and dropping a listener does not affect the others.
pub struct ChangeSignal {
    generation: Mutex<Arc<Completion<()>>>,
}

impl Default for ChangeSignal {
    fn default() -> Self {
        Self::new()
    }
}

impl ChangeSignal {
    /// Creates a signal with no pending change.
    pub fn new() -> Self {
        Self {
            generation: Mutex::new(Arc::new(Completion::new())),
        }
    }

    /// Snapshots the current generation. Call this before reading the
    /// predicate guarded by the signal.
    pub fn listen(&self) -> ChangeListener {
        let generation = self
            .generation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        ChangeListener {
            generation: Arc::clone(&generation),
        }
    }

    /// Marks all current listeners ready, leaving later listeners pending.
    ///
    /// Publish the associated state change before calling this method.
    /// No foreign waker is invoked while the generation mutex is held.
    /// When no listener exists, this method does not allocate.
    pub fn notify(&self) {
        let previous = {
            let mut generation = self
                .generation
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if Arc::strong_count(&generation) == 1 {
                return;
            }
            std::mem::replace(&mut *generation, Arc::new(Completion::new()))
        };
        let _ = previous.complete(());
    }
}

/// A snapshot of one notification generation.
///
/// A listener may outlive its signal. It is not automatically notified by
/// dropping the signal; the owner of the predicate controls shutdown.
pub struct ChangeListener {
    generation: Arc<Completion<()>>,
}

impl ChangeListener {
    /// Returns whether this generation has been notified.
    pub fn is_notified(&self) -> bool {
        self.generation.get().is_some()
    }

    /// Waits until a change is published for this generation.
    ///
    /// Dropping this future cancels only its own wait registration.
    pub async fn wait(&self) {
        self.generation.wait().await;
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "signal/tests.rs"]
mod tests;
