use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Wake},
    time::Instant,
};

use async_lattice_core::runtime::{timer::Clock, waiters::drop_guarded};

use crate::Reactor;

/// A cancellation-safe timer in the reactor's shared deadline queue.
///
/// No dedicated file descriptor or thread is allocated for a timer. The
/// explicit reactor driver waits until the next deadline or I/O event.
#[must_use = "timers do nothing until polled"]
pub struct SleepUntil<'a> {
    reactor: &'a Reactor,
    deadline: Instant,
    token: Option<u64>,
}

impl Reactor {
    /// Creates a lazy timer using the system monotonic clock.
    pub fn sleep_until(&self, deadline: Instant) -> SleepUntil<'_> {
        SleepUntil {
            reactor: self,
            deadline,
            token: None,
        }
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

impl SleepUntil<'_> {
    fn remove(&mut self) {
        if let Some(token) = self.token.take() {
            let old = self.reactor.0.lock().timers.remove(&(self.deadline, token));
            if let Some(old) = old {
                drop_guarded(old);
            }
        }
    }
}

impl Future for SleepUntil<'_> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if Instant::now() >= self.deadline {
            self.remove();
            return Poll::Ready(());
        }
        let owner = self.reactor;
        let reactor = &owner.0;
        let deadline = self.deadline;
        if let Some(token) = self.token {
            let state = reactor.lock();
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
            drop(state);
            drop_guarded(waker);
            self.remove();
            return Poll::Ready(());
        }
        let token = match self.token {
            Some(token) => token,
            None => {
                let token = state.next_timer;
                state.next_timer = token.checked_add(1).expect("timer token space exhausted");
                token
            }
        };
        let earlier = state
            .timers
            .first_key_value()
            .is_none_or(|(key, _)| (deadline, token) < *key);
        let old = state.timers.insert((deadline, token), waker);
        drop(state);
        self.token = Some(token);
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

impl Drop for SleepUntil<'_> {
    fn drop(&mut self) {
        self.remove();
    }
}
