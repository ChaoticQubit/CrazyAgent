use std::borrow::Cow;

use tauri::http::{HeaderValue, Request, Response, header::CONTENT_SECURITY_POLICY};
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{Manager, WebviewWindowBuilder, Wry};

/// Whether a webview may load a URL: the app's own pages only, and the dev server in a
/// debug build. Takes the URL. Returns the answer.
pub fn app_page(url: &tauri::Url) -> bool {
    (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
        || (url.scheme() == "http" && url.host_str() == Some("tauri.localhost"))
        || (cfg!(debug_assertions)
            && url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port() == Some(1420))
}

/// The rules every app window shares: the plugin worker policy on responses, the app-page
/// navigation rule, a deny for every new window its page asks for (nothing is opened), and a
/// page load that clears the window's own terminal views. Input: the window's builder.
/// Output: the builder with the rules.
pub fn guarded<'a, M: Manager<Wry>>(
    builder: WebviewWindowBuilder<'a, Wry, M>,
) -> WebviewWindowBuilder<'a, Wry, M> {
    builder
        .on_web_resource_request(secure)
        .on_navigation(app_page)
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_page_load(|window, payload| {
            if matches!(payload.event(), PageLoadEvent::Started) {
                #[cfg(any(target_os = "macos", windows))]
                crate::native_term::host::window_gone(window.app_handle(), window.label());
                window
                    .state::<crate::TerminalState>()
                    .0
                    .page_started(window.label());
            }
        })
}

/// The policy every UI plugin worker runs under: its own script from the app and nothing
/// else, so it reaches no network (the IPC endpoint included), evaluates no strings and
/// starts no worker. The app's page policy does not reach a worker, which takes the policy
/// of its own response.
pub const PLUGIN_WORKER_CSP: &str =
    "default-src 'none'; script-src 'self'; connect-src 'none'; worker-src 'none'; base-uri 'none'";

/// The shortest content hash a built plugin worker's file name carries.
const HASH_CHARS_MIN: usize = 8;
/// The marker between a plugin worker's name and its hash.
const MARKER: &str = ".plugin-worker-";

/// The file a request path is served as: the path percent-decoded once (an escape that is
/// not two hex digits stays as it is, bad UTF-8 becomes U+FFFD), split on `/` and `\`, the
/// last segment that is neither empty nor `.`. Tauri decodes the same way before its asset
/// lookup, drops a trailing `/`, and on Windows also splits on `\` and skips `.`. Input:
/// the request path. Output: the file name, empty when there is none.
pub fn served_file(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escape = bytes[at] == b'%'
            && at + 2 < bytes.len()
            && bytes[at + 1].is_ascii_hexdigit()
            && bytes[at + 2].is_ascii_hexdigit();
        if escape {
            let pair = std::str::from_utf8(&bytes[at + 1..at + 3]).expect("hex digits are ASCII");
            decoded.push(u8::from_str_radix(pair, 16).expect("two hex digits are one byte"));
            at += 3;
        } else {
            decoded.push(bytes[at]);
            at += 1;
        }
    }
    assert!(decoded.len() <= bytes.len());
    let text = String::from_utf8_lossy(&decoded);
    let file = text
        .split(['/', '\\'])
        .rfind(|segment| !segment.is_empty() && *segment != ".")
        .unwrap_or_default();
    file.to_owned()
}

/// Whether a request path is served as a built plugin worker: its [`served_file`] is
/// `<name>.plugin-worker-<hash>.js`, the name lower-case letters, digits and dashes, the
/// hash at least eight letters, digits, `_` or `-`. The query and fragment are not part of
/// the path. The desktop host's `isPluginWorkerPath` reads the same cases. Input: the
/// path. Output: the answer.
pub fn is_plugin_worker(path: &str) -> bool {
    let file = served_file(path);
    let Some(stem) = file.strip_suffix(".js") else {
        return false;
    };
    let Some((name, hash)) = stem.split_once(MARKER) else {
        return false;
    };
    let named = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    let hashed = hash.len() >= HASH_CHARS_MIN
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    named && hashed
}

/// Sets the plugin worker policy on the response to a plugin worker request, replacing any
/// policy it had; any other response is left as it is. Inputs: the request and its
/// response. Output: none.
pub fn secure(request: Request<Vec<u8>>, response: &mut Response<Cow<'static, [u8]>>) {
    if !is_plugin_worker(request.uri().path()) {
        return;
    }
    let policy = HeaderValue::from_static(PLUGIN_WORKER_CSP);
    response
        .headers_mut()
        .insert(CONTENT_SECURITY_POLICY, policy);
    assert_eq!(
        response
            .headers()
            .get_all(CONTENT_SECURITY_POLICY)
            .iter()
            .count(),
        1,
        "a plugin worker carries exactly one policy"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The response the handler leaves for a request to this URL, starting from a response
    /// with the page's own policy. Input: the URL. Output: the response.
    fn served(url: &str) -> Response<Cow<'static, [u8]>> {
        let request = Request::builder().uri(url).body(Vec::new()).unwrap();
        let mut response = Response::builder()
            .header(CONTENT_SECURITY_POLICY, "default-src 'self'")
            .body(Cow::Borrowed(&b"export {}"[..]))
            .unwrap();
        secure(request, &mut response);
        response
    }

    #[test]
    fn a_served_plugin_worker_carries_exactly_the_plugin_worker_csp() {
        for url in [
            "tauri://localhost/assets/keys-help.plugin-worker-AbC_12-x.js",
            "http://tauri.localhost/assets/probe.plugin-worker-0123456789.js?v=1",
            "tauri://localhost/assets/keys-help.plugin-worker-AbC_12-x.js?a=b#frag",
            "tauri://localhost/assets/keys-help.plugin-worker-AbC12345.js?x",
        ] {
            let response = served(url);
            let all: Vec<_> = response
                .headers()
                .get_all(CONTENT_SECURITY_POLICY)
                .iter()
                .collect();
            assert_eq!(all, [PLUGIN_WORKER_CSP], "{url}");
        }
    }

    #[test]
    fn the_rust_and_host_worker_matchers_agree_on_every_shared_case() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../test/plugin-worker-names.json")).unwrap();
        let cases = cases["cases"].as_array().unwrap();
        assert!(cases.len() >= 20);
        let mut served_count = 0;
        for case in cases {
            let path = case["path"].as_str().unwrap();
            let worker = case["worker"].as_bool().unwrap();
            assert_eq!(is_plugin_worker(path), worker, "{path}");
            let url = format!("tauri://localhost{path}");
            let Ok(uri) = url.parse::<tauri::http::Uri>() else {
                continue;
            };
            served_count += 1;
            let response = served(&url);
            let policy = response.headers().get(CONTENT_SECURITY_POLICY).unwrap();
            let served_worker = is_plugin_worker(uri.path());
            assert_eq!(policy == PLUGIN_WORKER_CSP, served_worker, "{path}");
        }
        assert!(
            served_count * 10 >= cases.len() * 8,
            "most cases reach the handler"
        );
    }

    #[test]
    fn any_other_response_keeps_its_own_policy() {
        for url in [
            "tauri://localhost/index.html",
            "tauri://localhost/assets/index-AbC12345.js",
            "tauri://localhost/assets/keys-help.plugin-worker-short.js",
            "tauri://localhost/assets/Keys.plugin-worker-AbC12345.js",
            "tauri://localhost/assets/keys-help.plugin-worker-AbC12345.js/x",
            "tauri://localhost/assets/keys-help.plugin-worker-AbC12345.mjs",
            "tauri://localhost/assets/.plugin-worker-AbC12345.js",
        ] {
            let response = served(url);
            let policy = response.headers().get(CONTENT_SECURITY_POLICY).unwrap();
            assert_eq!(policy, "default-src 'self'", "{url}");
        }
    }

    #[test]
    fn the_plugin_worker_csp_refuses_every_reach_out_of_the_worker() {
        for directive in [
            "default-src 'none'",
            "connect-src 'none'",
            "worker-src 'none'",
            "base-uri 'none'",
            "script-src 'self'",
        ] {
            assert!(
                PLUGIN_WORKER_CSP.split("; ").any(|part| part == directive),
                "{directive}"
            );
        }
        assert!(!PLUGIN_WORKER_CSP.contains("unsafe-eval"));
        assert!(!PLUGIN_WORKER_CSP.contains("ipc"));
    }
}
