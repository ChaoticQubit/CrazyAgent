mod link;

use std::path::PathBuf;
use std::sync::Mutex;

use tauri::{Manager, RunEvent};

/// The host daemon the shell owns, taken out and stopped when the app exits.
struct Host(Mutex<Option<link::Sidecar>>);

/// The host's endpoint, the only address the shell's commands reach the host through.
struct Endpoint(PathBuf);

/// Reports whether the host answers over the link.
/// Output: true when the host answers. The page never receives the endpoint or a socket.
#[tauri::command]
async fn shell_status(endpoint: tauri::State<'_, Endpoint>) -> Result<bool, String> {
    Ok(link::connected(&endpoint.0).await)
}

/// Starts the host daemon as a sidecar, opens the window, and stops the host when the app exits.
/// Output: the process exit code; a host that does not start ends the shell with its reason.
fn main() {
    let app = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![shell_status])
        .setup(|app| {
            let exe = std::env::current_exe()?;
            let sidecar = link::Sidecar::start(&link::host_program_for(&exe)?)?;
            app.manage(Endpoint(sidecar.endpoint().to_path_buf()));
            app.manage(Host(Mutex::new(Some(sidecar))));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the shell builds");
    app.run(|handle, event| {
        if let (RunEvent::Exit, Some(host)) = (event, handle.try_state::<Host>()) {
            drop(host.0.lock().expect("the host slot is not poisoned").take());
        }
    });
}
