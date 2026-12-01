use std::borrow::Cow;

use tauri::http::{HeaderValue, Request, Response, header::CONTENT_SECURITY_POLICY};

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

/// Whether a request path names a built plugin worker: a last segment of the form
/// `<name>.plugin-worker-<hash>.js`, the name in lower-case letters, digits and dashes, the
/// hash at least eight letters, digits, `_` or `-`. The query and fragment are not part of
/// the path. Input: the path. Output: the answer.
pub fn is_plugin_worker(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or_default();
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
