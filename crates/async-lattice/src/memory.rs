//! Executor-neutral backpressure for initialized Materia storage.
//!
//! The slab is exclusively managed here: each checked-out slot has one
//! semaphore credit, returned only after the slot itself has been released.
//! No worker or timer is required, and no packet storage is copied.

use std::{
    alloc::Layout,
    sync::{Arc, Mutex, PoisonError},
};

pub use mem_materia_core::PoolError;
use mem_materia_backend_native::{BorrowedPoolLease, PoolLease, SlabPool};

use crate::runtime::semaphore::{OwnedPermit, Permit, Semaphore};

/// One bounded Materia slab with FIFO asynchronous admission.
///
/// Construction is explicit. No outside slab handle is exposed, so every
/// outstanding reservation is accounted for by the same semaphore.
/// Checkout clears bytes according to Materia's initialization policy.
pub struct AsyncSlabPool {
    slab: SlabPool,
    admission: Arc<Semaphore>,
    checkout: Mutex<()>,
}

impl AsyncSlabPool {
    /// Allocates a fixed slab. Empty slots or zero capacity are rejected.
    pub fn new(layout: Layout, capacity: usize) -> Result<Self, PoolError> {
        if layout.size() == 0 {
            return Err(PoolError::EmptySlot);
        }
        if capacity == 0 {
            return Err(PoolError::EmptyPool);
        }
        Ok(Self {
            slab: SlabPool::new(layout, capacity)?,
            admission: Semaphore::new(capacity),
            checkout: Mutex::new(()),
        })
    }

    /// Layout of one initialized slot.
    pub fn layout(&self) -> Layout {
        self.slab.layout()
    }

    /// Maximum number of concurrent leases.
    pub fn capacity(&self) -> usize {
        self.slab.capacity()
    }

    /// Number of free admission credits, which queued waiters may have
    /// priority to claim. It is not a promise of immediate admission.
    pub fn available(&self) -> usize {
        self.admission.available_permits()
    }

    /// Waits for a slot without allocating packet storage or cloning its owner.
    /// The returned lease borrows this pool; no Arc count is incremented
    /// for the lease. Cancellation removes the queued admission.
    pub async fn borrow(&self) -> Result<BorrowedLease<'_>, PoolError> {
        let permit = self
            .admission
            .acquire()
            .await
            .map_err(|_| PoolError::Exhausted)?;
        self.borrow_with(permit)
    }

    /// Attempts the borrowed fast path without waiting or bypassing FIFO.
    pub fn try_borrow(&self) -> Result<BorrowedLease<'_>, PoolError> {
        let permit = self
            .admission
            .try_acquire()
            .map_err(|_| PoolError::Exhausted)?;
        self.borrow_with(permit)
    }

    fn borrow_with<'a>(&'a self, permit: Permit<'a>) -> Result<BorrowedLease<'a>, PoolError> {
        // Serialize claims only. Otherwise a concurrently migrating free
        // bit can evade a bounded bitmap scan despite an admitted credit.
        let slot = {
            let _guard = self.checkout.lock().unwrap_or_else(PoisonError::into_inner);
            self.slab.try_borrow()
        }?;
        Ok(BorrowedLease {
            slot,
            _permit: permit,
        })
    }

    /// Waits for an independent owner which can outlive the pool handle.
    /// Only storage and admission metadata are reference counted, not bytes.
    pub async fn acquire(&self) -> Result<OwnedLease, PoolError> {
        let permit = self
            .admission
            .acquire_owned()
            .await
            .map_err(|_| PoolError::Exhausted)?;
        self.acquire_with(permit)
    }

    /// Attempts independent ownership without waiting or bypassing FIFO.
    pub fn try_acquire(&self) -> Result<OwnedLease, PoolError> {
        let permit = self
            .admission
            .try_acquire_owned()
            .map_err(|_| PoolError::Exhausted)?;
        self.acquire_with(permit)
    }

    fn acquire_with(&self, permit: OwnedPermit) -> Result<OwnedLease, PoolError> {
        let slot = {
            let _guard = self.checkout.lock().unwrap_or_else(PoisonError::into_inner);
            self.slab.try_acquire()
        }?;
        Ok(OwnedLease {
            slot,
            _permit: permit,
        })
    }
}

/// Exclusive initialized storage borrowed from an asynchronous slab.
/// Can be moved into a canonical Materia `Buffer` without copying.
pub struct BorrowedLease<'a> {
    // Rust drops fields in declaration order. The slot MUST return before
    // the permit releases and potentially wakes a reentrant consumer.
    slot: BorrowedPoolLease<'a>,
    _permit: Permit<'a>,
}

impl AsRef<[u8]> for BorrowedLease<'_> {
    fn as_ref(&self) -> &[u8] {
        self.slot.as_ref()
    }
}

impl AsMut<[u8]> for BorrowedLease<'_> {
    fn as_mut(&mut self) -> &mut [u8] {
        self.slot.as_mut()
    }
}

/// Move-only independent slot owner with its admission credit.
/// Dropping the owner releases the original bytes before waking a waiter.
pub struct OwnedLease {
    slot: PoolLease,
    _permit: OwnedPermit,
}

impl AsRef<[u8]> for OwnedLease {
    fn as_ref(&self) -> &[u8] {
        self.slot.as_ref()
    }
}

impl AsMut<[u8]> for OwnedLease {
    fn as_mut(&mut self) -> &mut [u8] {
        self.slot.as_mut()
    }
}

#[cfg(test)]
mod tests;
