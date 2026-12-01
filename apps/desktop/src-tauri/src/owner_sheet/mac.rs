use block2::RcBlock;
use crazyagent::engine::owner::Prompted;
use kernel_security::secret::Zeroizing;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSModalResponse, NSSecureTextField, NSWindow,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use std::cell::Cell;
use tokio::sync::oneshot;

/// The password sheet's title.
const TITLE: &str = "Turn on Advanced features?";

/// Shows the password sheet attached to the window on the main thread and waits for the
/// owner. A window that cannot take the sheet, or a sheet that never answers, is a cancel.
/// Input: the window. Output: what the owner typed, or a cancel.
pub(super) async fn prompt(window: tauri::Window) -> Prompted {
    let (answer, answered) = oneshot::channel();
    let host = window.clone();
    if host
        .run_on_main_thread(move || show(&window, answer))
        .is_err()
    {
        return Prompted::Cancelled;
    }
    answered.await.unwrap_or(Prompted::Cancelled)
}

/// Builds the sheet: the reason, a secure field and Turn on and Cancel. On Turn on, the
/// field's text is copied once into zeroed-on-drop bytes and the field is cleared before the
/// sheet closes; AppKit's own string copies are freed, not zeroed. Safety contract of its
/// unsafe call: the window pointer is the live NSWindow tauri hands out for this window,
/// read on the main thread while the window exists. Inputs: the window and the answer
/// channel. Output: none; the answer goes over the channel.
#[allow(unsafe_code)]
fn show(window: &tauri::Window, answer: oneshot::Sender<Prompted>) {
    let Some(mtm) = MainThreadMarker::new() else {
        let _ = answer.send(Prompted::Cancelled);
        return;
    };
    let Ok(pointer) = window.ns_window() else {
        let _ = answer.send(Prompted::Cancelled);
        return;
    };
    assert!(!pointer.is_null(), "tauri hands out a live NSWindow");
    let host: &NSWindow = unsafe { &*pointer.cast::<NSWindow>() };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(TITLE));
    alert.setInformativeText(&NSString::from_str(&format!(
        "Enter your account password to {}.",
        kernel_security::owner_proof::REASON
    )));
    alert.addButtonWithTitle(&NSString::from_str("Turn on"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    let field: Retained<NSSecureTextField> = NSSecureTextField::initWithFrame(
        NSSecureTextField::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(260.0, 24.0)),
    );
    alert.setAccessoryView(Some(&field));
    alert.window().setInitialFirstResponder(Some(&field));
    let answer = Cell::new(Some(answer));
    let typed = field.clone();
    let handler = RcBlock::new(move |response: NSModalResponse| {
        let given = if response == NSAlertFirstButtonReturn {
            Prompted::Typed(Zeroizing::new(typed.stringValue().to_string().into_bytes()))
        } else {
            Prompted::Cancelled
        };
        typed.setStringValue(&NSString::from_str(""));
        if let Some(answer) = answer.take() {
            let _ = answer.send(given);
        }
    });
    alert.beginSheetModalForWindow_completionHandler(host, Some(&handler));
}
