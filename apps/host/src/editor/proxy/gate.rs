use subtle::ConstantTimeEq;

use super::head::{Field, Head};
use super::reply::Reply;

pub const BAD_REQUEST: &str = "400 Bad Request";
const FORBIDDEN: &str = "403 Forbidden";
pub const NOT_FOUND: &str = "404 Not Found";
const NOT_ALLOWED: &str = "405 Method Not Allowed";
const LENGTH_REQUIRED: &str = "411 Length Required";
const TOO_LARGE: &str = "413 Content Too Large";

/// The cookie the editor server itself reads its token from.
const SERVER_COOKIE: &str = "vscode-tkn";
/// Where a page asks for this launch's half of the key it seals its secrets with, the same for
/// every editor because a browser sends a cookie to every port.
const KEY_PATH: &str = "/crazyagent-page-key";
/// The cookie the page's own script reads [`KEY_PATH`] from.
const KEY_COOKIE: &str = "vscode-secret-key-path";
/// The characters of a webview's own host label.
const LABEL_CHARS: usize = 52;
const BODY_BYTES_MAX: u64 = 64 * 1024 * 1024;

/// The files a webview host is served, with their types; it is served nothing else.
const WEBVIEW_FILES: [(&str, &str); 3] = [
    ("/index.html", "text/html; charset=utf-8"),
    ("/fake.html", "text/html; charset=utf-8"),
    ("/service-worker.js", "text/javascript; charset=utf-8"),
];

/// Fields that speak of one connection only.
const HOP_FIELDS: [&str; 7] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];
/// Fields that could make the page come encoded, cut or not at all.
const WHOLE_PAGE_FIELDS: [&str; 5] = [
    "accept-encoding",
    "if-modified-since",
    "if-none-match",
    "if-range",
    "range",
];

/// Where a request that may pass goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// One of the webview files: its path and type.
    Webview(&'static str, &'static str),
    /// Back to the browser, to sign in and open the workspace.
    SignIn,
    /// The workbench page.
    Page,
    /// The launch's half of the key the page seals its secrets with.
    Key,
    /// A websocket.
    Socket,
    /// Anything else, with this many body bytes.
    Pass(u64),
}

/// Who may come through one editor's port, and with what.
pub struct Gate {
    hosts: [String; 2],
    webviews: String,
    cookie: String,
    token: String,
    workspace: String,
}

impl Gate {
    /// The gate of one launch. Inputs: the proxy's port, the launch's token and the only
    /// workspace its page opens.
    pub fn new(port: u16, token: &str, workspace: &str) -> Self {
        Self {
            hosts: ["127.0.0.1", "localhost"].map(|name| format!("{name}:{port}")),
            webviews: format!("localhost:{port}"),
            cookie: format!("{SERVER_COOKIE}-{port}"),
            token: token.to_owned(),
            workspace: workspace.to_owned(),
        }
    }

    /// Where a request goes. Input: its head. Output: its way, or the status it is refused
    /// with.
    pub fn way(&self, head: &Head) -> Result<Way, &'static str> {
        let &[host] = head.all("host").as_slice() else {
            return Err(BAD_REQUEST);
        };
        if self.names_a_webview(host) {
            return webview_file(head);
        }
        if !self.hosts.iter().any(|own| own == host) || !self.signed_in(head) {
            return Err(FORBIDDEN);
        }
        let body = body_bytes(head)?;
        let socket = |value: &&str| value.eq_ignore_ascii_case("websocket");
        if head.all("upgrade").iter().any(socket) {
            return self.socket(head, body);
        }
        let (path, query) = head.place();
        match (head.method.as_str(), path) {
            ("GET", "/") if body != 0 => Err(BAD_REQUEST),
            ("GET", "/") if self.opens_the_workspace(query) => Ok(Way::Page),
            ("GET", "/") => Ok(Way::SignIn),
            (_, "/") => Err(NOT_ALLOWED),
            ("POST", KEY_PATH) if body != 0 => Err(BAD_REQUEST),
            ("POST", KEY_PATH) if self.our_page_sent(head) => Ok(Way::Key),
            ("POST", KEY_PATH) => Err(FORBIDDEN),
            (_, KEY_PATH) => Err(NOT_ALLOWED),
            _ if path.ends_with('/') => Err(NOT_FOUND),
            _ => Ok(Way::Pass(body)),
        }
    }

    fn names_a_webview(&self, host: &str) -> bool {
        host.split_once('.').is_some_and(|(label, above)| {
            above == self.webviews
                && label.len() == LABEL_CHARS
                && label.chars().all(|at| matches!(at, '0'..='9' | 'a'..='v'))
        })
    }

    /// Whether the address or this port's cookie holds the token. Every candidate is compared
    /// whole, so the time says nothing about a near miss.
    fn signed_in(&self, head: &Head) -> bool {
        let (_, query) = head.place();
        let addressed = query.split('&').map(|pair| ("tkn", pair));
        let kept = head.cookies().map(|pair| (self.cookie.as_str(), pair));
        addressed.chain(kept).fold(false, |known, (name, pair)| {
            let held = pair.split_once('=').is_some_and(|(sent, value)| {
                sent == name && value.as_bytes().ct_eq(self.token.as_bytes()).into()
            });
            known | held
        })
    }

    /// Whether a page's query is the workspace and nothing else.
    fn opens_the_workspace(&self, query: &str) -> bool {
        let wanted = [("workspace".into(), self.workspace.as_str().into())];
        url::form_urlencoded::parse(query.as_bytes()).eq(wanted)
    }

    /// Lets a websocket through that no other site's page opened.
    fn socket(&self, head: &Head, body: u64) -> Result<Way, &'static str> {
        if head.method != "GET" || body != 0 {
            return Err(BAD_REQUEST);
        }
        match head.all("origin").into_iter().all(|from| self.ours(from)) {
            true => Ok(Way::Socket),
            false => Err(FORBIDDEN),
        }
    }

    /// Whether an origin is the page's own.
    fn ours(&self, origin: &str) -> bool {
        self.hosts
            .iter()
            .any(|own| origin == format!("http://{own}"))
    }

    /// Whether a request says once that a page of this editor made it, which a browser says of
    /// every `POST`.
    fn our_page_sent(&self, head: &Head) -> bool {
        matches!(head.all("origin").as_slice(), [from] if self.ours(from))
    }

    /// Sends the browser to the workspace with the token in a cookie of this port, which no
    /// page's script can read and which leaves another editor's alone.
    pub fn sign_in(&self) -> Reply {
        let mut query = url::form_urlencoded::Serializer::for_suffix("/?".to_owned(), 2);
        query.append_pair("workspace", &self.workspace);
        let cookie = format!(
            "{}={}; Path=/; HttpOnly; SameSite=Lax",
            self.cookie, self.token
        );
        Reply::empty("302 Found")
            .with("location", query.finish())
            .with("set-cookie", cookie)
    }

    /// A request as the server gets it: this connection's fields and every editor's token
    /// left out, this launch's token in the cookie the server reads. Inputs: the head and its
    /// way.
    pub fn onward(&self, head: &Head, way: Way) -> Head {
        let others = head
            .cookies()
            .filter(|pair| !pair.is_empty() && !pair.starts_with(SERVER_COOKIE))
            .map(str::to_owned);
        let own = format!("{SERVER_COOKIE}={}", self.token);
        let cookies: Vec<String> = others.chain([own]).collect();
        let mut sent = head.clone();
        sent.fields.retain(|field| {
            let name = field.name.as_str();
            name != "cookie"
                && !HOP_FIELDS.contains(&name)
                && (way != Way::Page || !WHOLE_PAGE_FIELDS.contains(&name))
        });
        sent.fields.push(Field::new("cookie", cookies.join("; ")));
        if way == Way::Socket {
            sent.fields.push(Field::new("upgrade", "websocket"));
            sent.fields.push(Field::new("connection", "Upgrade"));
        } else {
            sent.fields.push(Field::new("connection", "close"));
        }
        if way == Way::Page {
            sent.version = "HTTP/1.0".to_owned();
        }
        sent
    }
}

/// The cookie that has the page keep its secrets sealed in its own storage, where they outlive
/// a reload, and says where it gets the launch's half of the key. The page's script reads it.
pub fn key_cookie() -> String {
    format!("{KEY_COOKIE}={KEY_PATH}; Path=/; SameSite=Strict")
}

fn webview_file(head: &Head) -> Result<Way, &'static str> {
    if head.method != "GET" && head.method != "HEAD" {
        return Err(NOT_ALLOWED);
    }
    let (path, _) = head.place();
    let mut listed = WEBVIEW_FILES.into_iter();
    let (file, kind) = listed.find(|(file, _)| *file == path).ok_or(NOT_FOUND)?;
    Ok(Way::Webview(file, kind))
}

/// The length of a request's body: none stated is none, and only one plain number is a
/// length.
fn body_bytes(head: &Head) -> Result<u64, &'static str> {
    if !head.all("transfer-encoding").is_empty() {
        return Err(LENGTH_REQUIRED);
    }
    match head.all("content-length").as_slice() {
        [] => Ok(0),
        [stated] if !stated.is_empty() && stated.chars().all(|at| at.is_ascii_digit()) => {
            let length = stated.parse().unwrap_or(u64::MAX);
            (length <= BODY_BYTES_MAX)
                .then_some(length)
                .ok_or(TOO_LARGE)
        }
        _ => Err(BAD_REQUEST),
    }
}
