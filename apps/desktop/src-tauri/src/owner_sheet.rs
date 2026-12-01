use super::{BridgeError, NativeState, lock};
use crazyagent::engine::owner::{AppPluginsPage, Prompted};

/// Turns Advanced on or off for the main window. Off needs no proof. On asks the owner in
/// this OS's own prompt attached to the window; the bridge lock is held only while the call
/// is prepared. Inputs: the window, the bridge state and the switch. Output: the page, or
/// the refusal's code.
pub(crate) async fn set_advanced(
    window: tauri::Window,
    state: &NativeState,
    on: bool,
) -> Result<AppPluginsPage, BridgeError> {
    let call = lock(state)
        .await?
        .app_plugin_set_advanced(on, move |_| prompt(window))?;
    call.await
}

/// The owner's prompt on macOS: a password sheet attached to the window. Input: the window.
/// Output: what the owner typed, or a cancel.
#[cfg(target_os = "macos")]
async fn prompt(window: tauri::Window) -> Prompted {
    mac::prompt(window).await
}

/// The owner's prompt on Windows: the system credential prompt parented to the window, run
/// off the async runtime; the packed buffer is zeroed on drop. Input: the window. Output:
/// the packed credentials, or a cancel when the owner cancelled or no prompt could show.
#[cfg(windows)]
async fn prompt(window: tauri::Window) -> Prompted {
    let Ok(hwnd) = window.hwnd() else {
        return Prompted::Cancelled;
    };
    let parent = hwnd.0 as isize;
    let asked = tokio::task::spawn_blocking(move || {
        crazyagent::engine::owner::prompt_packed(
            parent as *mut core::ffi::c_void,
            kernel_security::owner_proof::REASON,
        )
    })
    .await;
    match asked {
        Ok(Ok(packed)) => {
            Prompted::Typed(kernel_security::secret::Zeroizing::new(packed))
        }
        _ => Prompted::Cancelled,
    }
}

/// The owner's prompt on Linux: polkit asks the owner itself. Input: the window, unused.
/// Output: the polkit answer.
#[cfg(target_os = "linux")]
async fn prompt(_window: tauri::Window) -> Prompted {
    Prompted::Polkit
}

/// Any other OS has no owner prompt. Input: the window, unused. Output: a cancel.
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
async fn prompt(_window: tauri::Window) -> Prompted {
    Prompted::Cancelled
}

#[cfg(target_os = "macos")]
mod mac;
