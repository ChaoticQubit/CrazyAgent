//! What a web view of the app lets its page do by itself.

use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, sel};
use objc2_app_kit::NSView;
use objc2_foundation::{NSArray, NSString};

/// WebKit's names for what a page may do past its content policy.
const UNGOVERNED: [&str; 2] = ["LinkPreconnect", "PeerConnectionEnabled"];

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

/// Turns off the ways out that no content policy of a page governs: calls to other computers,
/// and connections opened ahead of a request. It holds for every page loaded after it. Input:
/// the `WKWebView`, as Tauri hands it over on the main thread. Output: whether all of them are
/// off, which they are not for null or on a macOS whose WebKit does not know them.
///
/// # Safety
///
/// `view` is null or a live `WKWebView`, and the call is on the main thread.
#[must_use]
pub unsafe fn only_governed_requests(view: *mut c_void) -> bool {
    let view: *mut AnyObject = view.cast();
    let Some(class) = AnyClass::get(c"WKPreferences") else {
        return false;
    };
    // SAFETY: as in `only_pressed_links`. Each selector is one the receiver says it answers, and
    // WebKit declares them with these types: a list of features, a feature's key as a string,
    // and a switch that takes a flag and one of those features.
    unsafe {
        let configuration: *mut AnyObject = msg_send![view, configuration];
        let preferences: *mut AnyObject = msg_send![configuration, preferences];
        let listed: bool = msg_send![class, respondsToSelector: sel!(_features)];
        let switched: bool =
            msg_send![preferences, respondsToSelector: sel!(_setEnabled:forFeature:)];
        if !listed || !switched {
            return false;
        }
        let features: Retained<NSArray<AnyObject>> = msg_send![class, _features];
        let ungoverned = features.iter().filter(|feature| {
            let key: Retained<NSString> = msg_send![&**feature, key];
            UNGOVERNED.contains(&key.to_string().as_str())
        });
        let mut off = 0;
        for feature in ungoverned {
            let () = msg_send![preferences, _setEnabled: false, forFeature: &*feature];
            off += 1;
        }
        off == UNGOVERNED.len()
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
