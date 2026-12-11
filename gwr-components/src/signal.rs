// Copyright (c) 2026 Graphcore Ltd. All rights reserved.

use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

/// A signal which can be used to issue notifications to up to one active
/// waiter.
///
/// Waiters reserve the signal until the next notification, and then
/// release it.
///
/// Notifications with no active waiters are discarded.
#[derive(Default)]
pub(crate) struct Signal {
    state: Cell<State>,
    waiter: Cell<Option<Waker>>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum State {
    /// There are no active waiters.
    #[default]
    Idle,
    /// The signal is reserved by a waiter which is awaiting the next
    /// notification.
    Waiting,
    /// The signal is reserved by a waiter which has been notified.
    ///
    /// The waiter will unregister itself and reset the signal state to Idle
    /// when it is next polled.
    Notified,
}

impl Signal {
    pub(crate) fn wait(&self) -> impl Future<Output = ()> + '_ {
        Wait {
            signal: self,
            registered: false,
        }
    }

    pub(crate) fn notify(&self) {
        if let Some(waiter) = self.waiter.take() {
            self.state.set(State::Notified);
            waiter.wake();
        }
    }
}

struct Wait<'a> {
    signal: &'a Signal,
    registered: bool,
}

impl Future for Wait<'_> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let signal = this.signal;

        // If this wait is inactive, attempt to claim the signal and register
        // the given waker.
        if !this.registered {
            let waiter = cx.waker().clone();
            assert!(
                signal.state.get() == State::Idle,
                "signal already has an active waiter"
            );

            signal.waiter.set(Some(waiter));
            signal.state.set(State::Waiting);
            this.registered = true;

            return Poll::Pending;
        }

        // The wait is active, so check whether there's been a notification.
        match signal.state.get() {
            State::Waiting => {
                // No notification: Ensure the registered waker is up to date
                // and wait for the next poll.
                let waiter = cx.waker().clone();
                // This check should be redundant, but cloning a waker could
                // theoretically do anything - e.g. including calling notify().
                if signal.state.get() == State::Waiting {
                    signal.waiter.set(Some(waiter));
                    return Poll::Pending;
                }
            }
            State::Notified => {}
            State::Idle => unreachable!("registered waiter has an idle signal"),
        }

        // A notification has occurred: Release the signal.
        signal.state.set(State::Idle);
        this.registered = false;
        Poll::Ready(())
    }
}

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        if self.registered {
            let waiter = self.signal.waiter.take();
            self.signal.state.set(State::Idle);
            drop(waiter);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::pin::pin;
    use std::task::Waker;

    use super::*;

    #[test]
    fn waits_for_next_notification_and_clears_cancelled_registration() {
        let signal = Signal::default();
        let mut cx = Context::from_waker(Waker::noop());

        signal.notify();
        {
            let mut wait = pin!(signal.wait());
            assert!(wait.as_mut().poll(&mut cx).is_pending());
            assert!(wait.as_mut().poll(&mut cx).is_pending());
        }
        assert!(signal.state.get() == State::Idle);

        let mut wait = pin!(signal.wait());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        signal.notify();
        assert!(wait.as_mut().poll(&mut cx).is_ready());
    }

    #[test]
    #[should_panic(expected = "signal already has an active waiter")]
    fn rejects_second_waiter_after_notification() {
        let signal = Signal::default();
        let mut cx = Context::from_waker(Waker::noop());

        let mut first = pin!(signal.wait());
        assert!(first.as_mut().poll(&mut cx).is_pending());
        signal.notify();

        let mut second = pin!(signal.wait());
        let _ = second.as_mut().poll(&mut cx);
    }
}
