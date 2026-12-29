//! Lets the app answer when macOS asks it to quit, by its menu, the Dock or a logout.

use std::ffi::c_char;
use std::sync::OnceLock;

use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};

const FAILED: &str = "quit_question_unset";

type Ask = Box<dyn Fn() -> bool + Send + Sync>;

static ASK: OnceLock<Ask> = OnceLock::new();

/// The reply to a quit: at once when nothing asks, else after [`answer`].
fn reply(now: bool) -> NSApplicationTerminateReply {
    match now {
        true => NSApplicationTerminateReply::TerminateNow,
        false => NSApplicationTerminateReply::TerminateLater,
    }
}

extern "C-unwind" fn should_terminate(
    _: *mut AnyObject,
    _: Sel,
    _: *mut AnyObject,
) -> NSApplicationTerminateReply {
    reply(ASK.get().is_none_or(|ask| ask()))
}

/// Calls `ask` on the main thread at every quit. An `ask` that returns true lets the app quit
/// now; after false the quit waits for [`answer`], which must follow. Call it once, on the main
/// thread, when the app has its delegate.
///
/// # Errors
///
/// `quit_question_unset` off the main thread, without a delegate, on a second call or when the
/// delegate answers quits itself.
pub fn hold(ask: impl Fn() -> bool + Send + Sync + 'static) -> Result<(), &'static str> {
    let main = MainThreadMarker::new().ok_or(FAILED)?;
    let delegate = NSApplication::sharedApplication(main)
        .delegate()
        .ok_or(FAILED)?;
    ASK.set(Box::new(ask)).map_err(|_| FAILED)?;
    let object: &AnyObject = (*delegate).as_ref();
    let class: *const AnyClass = object.class();
    // SAFETY: the function has the C ABI and the arguments of `applicationShouldTerminate:`,
    // whose encoding is given, and `Imp` is the untyped form every method is registered as.
    let method = unsafe {
        std::mem::transmute::<
            extern "C-unwind" fn(
                *mut AnyObject,
                Sel,
                *mut AnyObject,
            ) -> NSApplicationTerminateReply,
            Imp,
        >(should_terminate)
    };
    let types: *const c_char = c"Q@:@".as_ptr();
    // SAFETY: the class is registered and lives as long as the app, adding a method to it is
    // allowed at any time, and the call refuses a selector the class already has.
    let added = unsafe {
        class_addMethod(
            class.cast_mut(),
            sel!(applicationShouldTerminate:),
            method,
            types,
        )
    };
    added.as_bool().then_some(()).ok_or(FAILED)
}

/// Answers the quit that waits. Does nothing off the main thread. Input: whether to quit.
pub fn answer(quit: bool) {
    if let Some(main) = MainThreadMarker::new() {
        NSApplication::sharedApplication(main).replyToApplicationShouldTerminate(quit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quit_waits_only_when_the_app_has_a_question() {
        assert_eq!(reply(true), NSApplicationTerminateReply::TerminateNow);
        assert_eq!(reply(false), NSApplicationTerminateReply::TerminateLater);
        assert_eq!(
            should_terminate(
                std::ptr::null_mut(),
                sel!(applicationShouldTerminate:),
                std::ptr::null_mut()
            ),
            NSApplicationTerminateReply::TerminateNow
        );
    }

    #[test]
    fn a_thread_that_is_not_the_main_one_sets_no_question() {
        let set = std::thread::spawn(|| hold(|| false)).join().unwrap();
        assert_eq!(set, Err(FAILED));
    }
}
