//! What a web view of the app lets its page do by itself.

use std::ffi::c_void;

use objc2::msg_send;
use objc2::runtime::AnyObject;

/// Stops the scripts of a web view from opening windows and links that no press asked for.
/// Input: the `WKWebView`, as Tauri hands it over on the main thread; null changes nothing.
///
/// # Safety
///
/// `view` is null or a live `WKWebView`, and the call is on the main thread.
pub unsafe fn only_pressed_links(view: *mut c_void) {
    let view: *mut AnyObject = view.cast();
    // SAFETY: the caller hands over a live web view on the main thread. Its configuration and
    // the preferences in it are never nil, a message to nil does nothing, and the preferences
    // are the view's own, though the configuration around them is a copy.
    unsafe {
        let configuration: *mut AnyObject = msg_send![view, configuration];
        let preferences: *mut AnyObject = msg_send![configuration, preferences];
        let () = msg_send![preferences, setJavaScriptCanOpenWindowsAutomatically: false];
    }
}
