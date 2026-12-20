//! Wakes the native tick in `main.rs` when something it polls has changed, so an idle app
//! sleeps instead of polling ten times a second.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

static SENDER: OnceLock<UnboundedSender<()>> = OnceLock::new();
// Coalesces wakes: at most one is queued however often state changes.
static PENDING: AtomicBool = AtomicBool::new(false);

/// The tick's end of the channel. Only the first caller gets one.
pub fn receiver() -> Option<UnboundedReceiver<()>> {
    let (sender, receiver) = unbounded();
    SENDER.set(sender).ok().map(|()| receiver)
}

/// Asks the tick to run now. Callable from any thread.
pub fn wake() {
    if let Some(sender) = SENDER.get()
        && !PENDING.swap(true, Ordering::AcqRel)
    {
        let _ = sender.unbounded_send(());
    }
}

/// Called by the tick before it reads state, so a change made after this wakes it again.
/// Drains first: a wake landing between the two steps is then either drained (and its change
/// read by this tick) or sent fresh, never left as a stale PENDING that mutes later wakes.
pub fn clear(receiver: &mut UnboundedReceiver<()>) {
    while receiver.try_recv().is_ok() {}
    PENDING.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use futures::StreamExt;

    use super::*;

    #[test]
    fn wakes_coalesce_and_rearm_after_clear() {
        let mut receiver = receiver().expect("first receiver");
        assert!(super::receiver().is_none());
        wake();
        wake();
        wake();
        assert_eq!(receiver.try_recv().ok(), Some(()));
        assert!(
            receiver.try_recv().is_err(),
            "three wakes queue one message"
        );
        clear(&mut receiver);
        wake();
        assert_eq!(futures::executor::block_on(receiver.next()), Some(()));
    }
}
