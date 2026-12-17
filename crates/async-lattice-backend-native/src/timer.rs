use std::{
    borrow::Borrow,
    future::Future,
    pin::Pin,
    task::{Context, Poll, Wake},
    time::Instant,
};

use async_lattice_core::runtime::{timer::Clock, waiters::drop_guarded};

use crate::Reactor;

/// A cancellation-safe timer in the reactor's shared deadline queue.
///
/// A borrowed timer does not clone the reactor. A timer erased at the executor
/// boundary owns a reactor handle, but not a task spawner.
/// No dedicated file descriptor or thread is allocated for a timer. The
/// explicit reactor driver waits until the next deadline or I/O event.
#[must_use = "timers do nothing until polled"]
pub struct SleepUntil<R: Borrow<Reactor>> {
    reactor: R,
    deadline: Instant,
    token: Option<u64>,
}

impl Reactor {
    /// Creates a lazy timer using the system monotonic clock.
    pub fn sleep_until(&self, deadline: Instant) -> SleepUntil<&Self> {
        SleepUntil::new(self, deadline)
    }
}

impl Clock for Reactor {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep_until(&self, deadline: Instant) -> impl Future<Output = ()> + Send + '_ {
        Reactor::sleep_until(self, deadline)
    }
}

impl<R: Borrow<Reactor>> SleepUntil<R> {
    pub(crate) fn new(reactor: R, deadline: Instant) -> Self {
        Self {
            reactor,
            deadline,
            token: None,
        }
    }

    fn take_registration(
        token: &mut Option<u64>,
        deadline: Instant,
        state: &mut crate::reactor::State,
    ) -> Option<std::task::Waker> {
        token
            .take()
            .and_then(|token| state.timers.remove(&(deadline, token)))
    }

    fn remove(&mut self) {
        if let Some(token) = self.token.take() {
            let old = self
                .reactor
                .borrow()
                .0
                .lock()
                .timers
                .remove(&(self.deadline, token));
            if let Some(old) = old {
                drop_guarded(old);
            }
        }
    }
}

impl<R: Borrow<Reactor> + Unpin> Future for SleepUntil<R> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if Instant::now() >= this.deadline {
            this.remove();
            return Poll::Ready(());
        }
        let owner = this.reactor.borrow();
        let reactor = &owner.0;
        let deadline = this.deadline;
        if let Some(token) = this.token {
            let mut state = reactor.lock();
            // The deadline can elapse while acquiring the queue lock.
            if Instant::now() >= deadline {
                let old = Self::take_registration(&mut this.token, deadline, &mut state);
                drop(state);
                if let Some(old) = old {
                    drop_guarded(old);
                }
                return Poll::Ready(());
            }
            if state
                .timers
                .get(&(deadline, token))
                .is_some_and(|old| old.will_wake(cx.waker()))
            {
                return Poll::Pending;
            }
        }
        // Clone before taking the lock; a Waker can invoke foreign code.
        let waker = cx.waker().clone();
        let mut state = reactor.lock();
        if Instant::now() >= deadline {
            let old = Self::take_registration(&mut this.token, deadline, &mut state);
            drop(state);
            drop_guarded(waker);
            if let Some(old) = old {
                drop_guarded(old);
            }
            return Poll::Ready(());
        }
        let token = match this.token {
            Some(token) => token,
            None => {
                let token = state.next_timer;
                state.next_timer = token.checked_add(1).expect("timer token space exhausted");
                token
            }
        };
        let key = (deadline, token);
        let old = state.timers.insert(key, waker);
        // Replacing a registration cannot change the earliest deadline.
        let earlier = old.is_none()
            && state
                .timers
                .first_key_value()
                .is_some_and(|(first, _)| *first == key);
        drop(state);
        this.token = Some(token);
        if let Some(old) = old {
            drop_guarded(old);
        }
        // Interrupt a native wait based on the previous earliest deadline.
        if earlier {
            reactor.wake_by_ref();
        }
        Poll::Pending
    }
}

impl<R: Borrow<Reactor>> Drop for SleepUntil<R> {
    fn drop(&mut self) {
        self.remove();
    }
}
