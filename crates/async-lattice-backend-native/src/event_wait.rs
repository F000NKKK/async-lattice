//! One-shot waits on Windows event objects, using the native thread pool.
//! Callbacks publish only a completion and wake the reactor. User wakers
//! run on the reactor driver, never on a system callback thread.

use std::{
    collections::BTreeMap,
    ffi::c_void,
    future::Future,
    io,
    os::windows::io::{AsRawHandle, BorrowedHandle, OwnedHandle},
    pin::Pin,
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicU32, Ordering},
    },
    task::{Context, Poll, Waker},
};

use crate::Reactor;

const PENDING: u32 = u32::MAX;
const WAIT_OBJECT_0: u32 = 0;

type WaitCallback = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void, u32);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateThreadpoolWait(
        callback: WaitCallback,
        context: *mut c_void,
        environment: *mut c_void,
    ) -> *mut c_void;
    fn SetThreadpoolWait(wait: *mut c_void, handle: *mut c_void, timeout: *const c_void);
    fn WaitForThreadpoolWaitCallbacks(wait: *mut c_void, cancel_pending: i32);
    fn CloseThreadpoolWait(wait: *mut c_void);
}

struct Completion {
    result: AtomicU32,
    waker: Mutex<Option<Waker>>,
}

impl Completion {
    fn new() -> Self {
        Self {
            result: AtomicU32::new(PENDING),
            waker: Mutex::new(None),
        }
    }

    fn take_waker(&self) -> Option<Waker> {
        self.waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

#[derive(Default)]
pub(crate) struct EventWaits {
    state: Mutex<(u64, BTreeMap<u64, Weak<Completion>>)>,
}

impl EventWaits {
    fn insert(&self, completion: &Arc<Completion>) -> io::Result<u64> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let token = state.0;
        state.0 = token
            .checked_add(1)
            .ok_or_else(|| io::Error::other("event wait token space exhausted"))?;
        state.1.insert(token, Arc::downgrade(completion));
        Ok(token)
    }

    fn remove(&self, token: u64) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .remove(&token);
    }

    pub(crate) fn dispatch(&self) -> usize {
        let mut completed = Vec::new();
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.1.retain(|_, weak| {
                let Some(completion) = weak.upgrade() else {
                    return false;
                };
                if completion.result.load(Ordering::Acquire) == PENDING {
                    true
                } else {
                    completed.push(completion);
                    false
                }
            });
        }
        let count = completed.len();
        for completion in completed {
            if let Some(waker) = completion.take_waker() {
                waker.wake();
            }
        }
        count
    }
}

struct CallbackContext {
    completion: Arc<Completion>,
    driver: Waker,
}

unsafe extern "system" fn completed(
    _instance: *mut c_void,
    context: *mut c_void,
    _wait: *mut c_void,
    result: u32,
) {
    // SAFETY: EventWait owns this boxed context until all callbacks have
    // finished. The native callback only accesses synchronized fields.
    let context = unsafe { &*context.cast::<CallbackContext>() };
    context.completion.result.store(result, Ordering::Release);
    // This is the reactor's private driver waker, not application code.
    context.driver.wake_by_ref();
}

/// A one-shot asynchronous wait on a Windows event object.
///
/// The event handle is duplicated and kept alive until cancellation or
/// completion. Dropping the future disarms the wait and joins any outstanding
/// native callback before freeing its context. No application future is
/// polled on the system thread pool. Use the same reactor to drive this
/// future as other I/O and timers.
///
/// An auto-reset event may be consumed concurrently with cancellation;
/// dropping a wait does not restore an already consumed signal. Consumers
/// such as packet queues must always retry the actual operation.
pub struct EventWait {
    wait: NonNull<c_void>,
    context: Box<CallbackContext>,
    reactor: Reactor,
    token: u64,
    _event: OwnedHandle,
}

// SAFETY: the OS wait object can be armed/disarmed from any thread. Its
// context contains synchronized state and the destructor synchronizes with
// callbacks before releasing the context. The duplicate handle is owned.
unsafe impl Send for EventWait {}

impl Reactor {
    /// Registers a one-shot wait for an event object's next signal.
    ///
    /// The caller can close its original handle after registration; the
    /// duplicate keeps the kernel object alive. The future must be polled
    /// by an executor that drives this reactor.
    ///
    /// # Safety
    ///
    /// `event` must refer to a real Windows event object with SYNCHRONIZE
    /// access. Passing an arbitrary HANDLE (in particular a mutex or
    /// pseudo-handle) to the Windows thread-pool wait API is not safe.
    pub unsafe fn wait_event(&self, event: BorrowedHandle<'_>) -> io::Result<EventWait> {
        let event = event.try_clone_to_owned()?;
        let completion = Arc::new(Completion::new());
        let token = self.0.event_waits.insert(&completion)?;
        let mut context = Box::new(CallbackContext {
            completion,
            driver: self.driver_waker(),
        });
        // SAFETY: the context is stable in its Box, and the callback ABI
        // matches TP_WAIT_CALLBACK. The wait is not yet armed.
        let raw =
            unsafe { CreateThreadpoolWait(completed, (&raw mut *context).cast(), ptr::null_mut()) };
        let Some(wait) = NonNull::new(raw) else {
            let error = io::Error::last_os_error();
            self.0.event_waits.remove(token);
            return Err(error);
        };
        let registration = EventWait {
            wait,
            context,
            reactor: self.clone(),
            token,
            _event: event,
        };
        // SAFETY: the caller guarantees a waitable event; the owned duplicate
        // and callback context outlive the wait. NULL timeout means infinite.
        unsafe {
            SetThreadpoolWait(
                wait.as_ptr(),
                registration._event.as_raw_handle(),
                ptr::null(),
            );
        }
        Ok(registration)
    }
}

impl Future for EventWait {
    type Output = io::Result<()>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let completion = &self.context.completion;
        let mut result = completion.result.load(Ordering::Acquire);
        if result == PENDING {
            let next = cx.waker().clone();
            let previous = completion
                .waker
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .replace(next);
            drop(previous);
            // The callback/driver may complete while the waker is installed.
            result = completion.result.load(Ordering::Acquire);
        }
        match result {
            PENDING => Poll::Pending,
            WAIT_OBJECT_0 => {
                drop(completion.take_waker());
                Poll::Ready(Ok(()))
            }
            other => {
                drop(completion.take_waker());
                Poll::Ready(Err(io::Error::other(format!(
                    "unexpected event wait result {other}"
                ))))
            }
        }
    }
}

impl Drop for EventWait {
    fn drop(&mut self) {
        // SAFETY: this is the unique owner of the wait. Disarm before joining
        // callbacks, then close; the context and duplicate remain live until
        // after this returns. Callbacks never invoke user wakers, so a user
        // waker cannot reenter this destructor from the callback itself.
        unsafe {
            SetThreadpoolWait(self.wait.as_ptr(), ptr::null_mut(), ptr::null());
            WaitForThreadpoolWaitCallbacks(self.wait.as_ptr(), 1);
            CloseThreadpoolWait(self.wait.as_ptr());
        }
        self.reactor.0.event_waits.remove(self.token);
        drop(self.context.completion.take_waker());
    }
}

#[cfg(test)]
mod tests {
    use std::{
        os::windows::io::{AsHandle, FromRawHandle},
        sync::atomic::AtomicBool,
        task::Wake,
        time::{Duration, Instant},
    };

    use super::*;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateEventW(
            attributes: *mut c_void,
            manual_reset: i32,
            initial_state: i32,
            name: *const u16,
        ) -> *mut c_void;
        fn SetEvent(event: *mut c_void) -> i32;
    }

    fn event() -> OwnedHandle {
        // SAFETY: NULL attributes/name request a new anonymous auto-reset event.
        let raw = unsafe { CreateEventW(ptr::null_mut(), 0, 0, ptr::null()) };
        assert!(!raw.is_null());
        // SAFETY: the successful call returned a fresh owned handle.
        unsafe { OwnedHandle::from_raw_handle(raw) }
    }

    fn signal(event: &OwnedHandle) {
        // SAFETY: the handle owns a live event.
        assert_ne!(unsafe { SetEvent(event.as_raw_handle()) }, 0);
    }

    #[test]
    fn event_signal_interrupts_a_blocked_reactor_wait() {
        let reactor = Reactor::new().unwrap();
        let event = event();
        // SAFETY: event() creates an event with full access.
        let wait = unsafe { reactor.wait_event(event.as_handle()) }.unwrap();
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            signal(&event);
        });
        reactor
            .block_on_until(Instant::now() + Duration::from_secs(2), wait)
            .unwrap()
            .unwrap();
        sender.join().unwrap();
    }

    #[test]
    fn timeout_cancels_wait_and_allows_rearming_the_same_event() {
        let reactor = Reactor::new().unwrap();
        let event = event();
        // SAFETY: both registrations use the live event created above.
        let wait = unsafe { reactor.wait_event(event.as_handle()) }.unwrap();
        assert_eq!(
            reactor
                .block_on_until(Instant::now() + Duration::from_millis(20), wait)
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        signal(&event);
        let wait = unsafe { reactor.wait_event(event.as_handle()) }.unwrap();
        reactor
            .block_on_until(Instant::now() + Duration::from_secs(2), wait)
            .unwrap()
            .unwrap();
        assert!(reactor.0.event_waits.state.lock().unwrap().1.is_empty());
    }

    struct Notified(AtomicBool);
    impl Wake for Notified {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[test]
    fn application_waker_is_dispatched_only_by_the_reactor() {
        let reactor = Reactor::new().unwrap();
        let event = event();
        // SAFETY: event() creates an event with full access.
        let mut wait = Box::pin(unsafe { reactor.wait_event(event.as_handle()) }.unwrap());
        let notified = Arc::new(Notified(AtomicBool::new(false)));
        let waker = Waker::from(notified.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        signal(&event);
        let deadline = Instant::now() + Duration::from_secs(2);
        while wait.context.completion.result.load(Ordering::Acquire) == PENDING {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(!notified.0.load(Ordering::Acquire));
        reactor.wait(Duration::ZERO).unwrap();
        assert!(notified.0.load(Ordering::Acquire));
        assert!(matches!(wait.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
    }
}
