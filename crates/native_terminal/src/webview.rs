//! What a web view of the app lets its page do by itself.

use std::ffi::c_void;

use objc2::msg_send;
use objc2::runtime::AnyObject;
use objc2_app_kit::NSView;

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

/// Lets a web view fill its window below the title bar, or all of it in full screen. Input: the
/// `WKWebView`, as Tauri hands it over on the main thread; null and a view in no window change
/// nothing.
///
/// # Safety
///
/// `view` is null or a live `WKWebView`, and the call is on the main thread.
pub unsafe fn fill_window(view: *mut c_void) {
    // SAFETY: the caller hands over a live web view, which is an `NSView`, or null, on the main
    // thread.
    let Some(view) = (unsafe { view.cast::<NSView>().as_ref() }) else {
        return;
    };
    // SAFETY: the view is alive and this is the main thread, where its superview may be read.
    if let (Some(window), Some(around)) = (view.window(), unsafe { view.superview() }) {
        view.setFrame(around.convertRect_fromView(window.contentLayoutRect(), None));
    }
}
