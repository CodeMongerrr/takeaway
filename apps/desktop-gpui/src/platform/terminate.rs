//! A quit macOS asks for (AppleScript, the Dock, logout, shutdown) goes straight to
//! `NSApp terminate:`, and GPUI then shuts the app down without the drain. Its app delegate has
//! no `applicationShouldTerminate:`, so this adds one that holds the terminate until the drain
//! answers it.

use futures::channel::mpsc::UnboundedReceiver;

/// Answers a held terminate: go on with it, or cancel it so the app stays open. `false` when
/// none was held.
pub fn reply(terminate: bool) -> bool {
    imp::reply(terminate)
}

/// Whether a terminate is waiting on the drain.
pub fn pending() -> bool {
    imp::pending()
}

/// The drain finished, so the terminate it sends next goes through at once.
pub fn drained() {
    imp::drained()
}

/// Starts holding system quits; each one arrives on the receiver for the drain. `None` where
/// the platform quits through the app already, or when GPUI answers the delegate call itself.
pub fn install() -> Option<UnboundedReceiver<()>> {
    imp::install()
}

/// `NSTerminateNow` once drained or with nobody to drain, otherwise `NSTerminateLater`.
#[cfg(any(target_os = "macos", test))]
fn answer(drained: bool, held: bool) -> usize {
    const TERMINATE_NOW: usize = 1;
    const TERMINATE_LATER: usize = 2;
    if !drained && held {
        TERMINATE_LATER
    } else {
        TERMINATE_NOW
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    };

    use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
    use objc2::{
        class, msg_send,
        runtime::{AnyClass, AnyObject, Bool, Imp, Sel},
        sel,
    };

    static SENDER: OnceLock<UnboundedSender<()>> = OnceLock::new();
    static DRAINED: AtomicBool = AtomicBool::new(false);
    static PENDING: AtomicBool = AtomicBool::new(false);

    // Never hold a terminate gpui sent for `cx.quit()`: it arrives inside a main-queue block,
    // and no reply can run until that block returns. So every `cx.quit()` follows `drained()`.
    extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> usize {
        let drained = DRAINED.load(Ordering::SeqCst);
        // One drain answers every terminate asked while it runs.
        let held = !drained
            && (PENDING.swap(true, Ordering::SeqCst)
                || SENDER
                    .get()
                    .is_some_and(|sender| sender.unbounded_send(()).is_ok()));
        if !held {
            PENDING.store(false, Ordering::SeqCst);
        }
        super::answer(drained, held)
    }

    pub fn install() -> Option<UnboundedReceiver<()>> {
        let class = AnyClass::get(c"GPUIApplicationDelegate")?;
        let (sender, receiver) = unbounded();
        SENDER.set(sender).ok()?;
        type ShouldTerminate = extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize;
        // SAFETY: the signature matches `-applicationShouldTerminate:`, which returns an
        // NSUInteger, and the class outlives the process.
        let added = unsafe {
            objc2::ffi::class_addMethod(
                class as *const AnyClass as *mut AnyClass,
                sel!(applicationShouldTerminate:),
                std::mem::transmute::<ShouldTerminate, Imp>(should_terminate),
                c"Q@:@".as_ptr(),
            )
        };
        added.as_bool().then_some(receiver)
    }

    pub fn reply(terminate: bool) -> bool {
        if !PENDING.swap(false, Ordering::SeqCst) {
            return false;
        }
        if terminate {
            DRAINED.store(true, Ordering::SeqCst);
        }
        // SAFETY: a held terminate means AppKit is running and waits for this answer.
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let _: () = msg_send![app, replyToApplicationShouldTerminate: Bool::new(terminate)];
        }
        true
    }

    pub fn pending() -> bool {
        PENDING.load(Ordering::SeqCst)
    }

    pub fn drained() {
        DRAINED.store(true, Ordering::SeqCst);
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use futures::channel::mpsc::UnboundedReceiver;

    pub fn install() -> Option<UnboundedReceiver<()>> {
        None
    }

    pub fn reply(_: bool) -> bool {
        false
    }

    pub fn pending() -> bool {
        false
    }

    pub fn drained() {}
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_terminate_waits_only_while_a_drain_can_answer_it() {
        assert_eq!(super::answer(false, true), 2);
        assert_eq!(super::answer(true, true), 1);
        assert_eq!(super::answer(false, false), 1);
        assert!(!super::pending() && !super::reply(true));
    }
}
