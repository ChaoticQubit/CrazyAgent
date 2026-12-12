mod link;

use std::borrow::Cow;
use std::sync::Mutex;

use tauri::http::header::{CONTENT_SECURITY_POLICY, CONTENT_TYPE};
use tauri::http::{HeaderValue, Request, Response};
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

/// The policy the plugin worker's script is served under: its own script from the app and
/// nothing else, so the worker reaches no network (the IPC endpoint included), starts no
/// worker and evaluates no string. A worker takes the policy of its own response, not the page's.
const PLUGIN_WORKER_CSP: &str =
    "default-src 'none'; script-src 'self'; connect-src 'none'; worker-src 'none'; base-uri 'none'";

/// The host daemon the shell owns, taken out and stopped when the app exits.
struct Host(Mutex<Option<link::Sidecar>>);

/// Reports the host link's status to the page.
/// Output: an object with `connected` and `failure`. The page never receives the endpoint or a
/// socket.
#[tauri::command]
async fn shell_status(link: tauri::State<'_, link::Link>) -> Result<serde_json::Value, String> {
    Ok(link.status().await)
}

/// Sets the plugin worker policy on every response that is not the HTML page, replacing any
/// policy it had. The page keeps the policy of its own response. Inputs: the request and its
/// response. Output: none.
fn secure(_request: Request<Vec<u8>>, response: &mut Response<Cow<'static, [u8]>>) {
    let page = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"));
    if page {
        return;
    }
    response.headers_mut().insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(PLUGIN_WORKER_CSP),
    );
    assert_eq!(
        response
            .headers()
            .get_all(CONTENT_SECURITY_POLICY)
            .iter()
            .count(),
        1,
        "a served script carries exactly one policy"
    );
}

/// Starts the host daemon as a sidecar, then opens the window, and stops the host when the app
/// exits. A host that does not start does not end the shell: the window opens and its page shows
/// the reason through the status command.
/// Output: the process exit code.
fn main() {
    let app = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![shell_status])
        .setup(|app| {
            let (sidecar, link) = link::open(std::env::current_exe());
            if sidecar.is_some() {
                app.manage(Host(Mutex::new(sidecar)));
            }
            app.manage(link);
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("CrazyAgent")
                .inner_size(900.0, 640.0)
                .on_web_resource_request(secure)
                .build()?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn served(content_type: &str) -> Response<Cow<'static, [u8]>> {
        let request = Request::builder()
            .uri("tauri://localhost/x")
            .body(Vec::new())
            .unwrap();
        let mut response = Response::builder()
            .header(CONTENT_TYPE, content_type)
            .header(CONTENT_SECURITY_POLICY, "default-src 'self'")
            .body(Cow::Borrowed(&b""[..]))
            .unwrap();
        secure(request, &mut response);
        response
    }

    fn policies(response: &Response<Cow<'static, [u8]>>) -> Vec<String> {
        response
            .headers()
            .get_all(CONTENT_SECURITY_POLICY)
            .iter()
            .map(|value| value.to_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_served_script_carries_exactly_the_plugin_worker_policy() {
        for kind in [
            "text/javascript",
            "application/javascript",
            "application/octet-stream",
        ] {
            assert_eq!(policies(&served(kind)), [PLUGIN_WORKER_CSP], "{kind}");
        }
    }

    #[test]
    fn the_page_keeps_its_own_policy() {
        assert_eq!(
            policies(&served("text/html; charset=utf-8")),
            ["default-src 'self'"]
        );
    }

    #[test]
    fn the_worker_policy_refuses_every_reach_out_of_the_worker() {
        for directive in [
            "default-src 'none'",
            "connect-src 'none'",
            "worker-src 'none'",
            "script-src 'self'",
        ] {
            assert!(PLUGIN_WORKER_CSP.split("; ").any(|part| part == directive));
        }
        assert!(!PLUGIN_WORKER_CSP.contains("ipc"));
        assert!(!PLUGIN_WORKER_CSP.contains("unsafe"));
    }
}
