use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};
use std::sync::mpsc;
use std::time::Duration;

/// What the system's device owner check answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerCheck {
    Passed,
    Failed,
    TimedOut,
    Unavailable,
}

/// Shows the system's device owner prompt, Touch ID or the account password, with the
/// reason after the app's name, and closes it as timed out when nobody answers within
/// `wait`. Safety contract of its unsafe calls: the context is created, used and invalidated
/// on this one thread and outlives every call; the policy is a defined constant; the reason
/// string and the reply block are retained locals that outlive the call, and the block only
/// sends on a channel. Inputs: the reason and the wait. Output: the answer.
#[allow(unsafe_code)]
pub fn owner_check(reason: &str, wait: Duration) -> OwnerCheck {
    let policy = LAPolicy::DeviceOwnerAuthentication;
    let context = unsafe { LAContext::new() };
    if unsafe { context.canEvaluatePolicy_error(policy) }.is_err() {
        return OwnerCheck::Unavailable;
    }
    let (send, receive) = mpsc::sync_channel(1);
    let reply = RcBlock::new(move |passed: Bool, _: *mut NSError| {
        let _ = send.try_send(passed.as_bool());
    });
    let reason = NSString::from_str(reason);
    unsafe { context.evaluatePolicy_localizedReason_reply(policy, &reason, &reply) };
    match receive.recv_timeout(wait) {
        Ok(true) => OwnerCheck::Passed,
        Ok(false) => OwnerCheck::Failed,
        Err(_) => {
            unsafe { context.invalidate() };
            OwnerCheck::TimedOut
        }
    }
}
