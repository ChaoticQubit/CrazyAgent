use serde_json::{Map, Value, json};

use super::head::{Field, Malformed, fields, lines};

/// The page's configuration attribute the proxy adds to.
const CONFIGURATION: &str = "id=\"vscode-workbench-web-configuration\" data-settings=\"";

/// The characters an HTML attribute spells with a reference.
const REFERENCES: [(char, &str); 5] = [
    ('&', "&amp;"),
    ('"', "&quot;"),
    ('\'', "&#39;"),
    ('<', "&lt;"),
    ('>', "&gt;"),
];

/// The content policy of a reply that is no page of the editor: a frame that shows it loads
/// nothing, runs nothing and is of no page's origin.
const CLOSED: &str = "default-src 'none'; sandbox";

/// A reply the proxy writes itself. It is held to [`CLOSED`] until [`Reply::under`] names
/// another policy.
pub struct Reply {
    status: String,
    fields: Vec<Field>,
    policy: Option<String>,
    body: Vec<u8>,
}

impl Reply {
    /// A reply with no body that nothing may keep. Input: the status.
    pub fn empty(status: &str) -> Self {
        Self::of(status, Vec::new()).with("cache-control", "no-store")
    }

    /// A reply with a body. Inputs: the status and the body.
    pub fn of(status: &str, body: Vec<u8>) -> Self {
        Self {
            status: status.to_owned(),
            fields: Vec::new(),
            policy: Some(CLOSED.to_owned()),
            body,
        }
    }

    /// The reply under a content policy of its own, or under none.
    pub fn under(mut self, policy: Option<String>) -> Self {
        self.policy = policy;
        self
    }

    /// The reply with one more field.
    pub fn with(mut self, name: &str, value: impl Into<String>) -> Self {
        self.fields.push(Field::new(name, value));
        self
    }

    /// The reply's bytes, which close the connection. Input: whether the body itself stays
    /// out, as for a `HEAD`.
    pub fn wire(mut self, bodiless: bool) -> Vec<u8> {
        let length = self.body.len().to_string();
        if let Some(policy) = self.policy.take() {
            self = self.with("content-security-policy", policy);
        }
        self = self
            .with("content-length", length)
            .with("connection", "close");
        let head = format!("HTTP/1.1 {}\r\n{}\r\n", self.status, lines(&self.fields));
        let body = if bodiless { Vec::new() } else { self.body };
        [head.into_bytes(), body].concat()
    }
}

/// A server's reply head, which says that nothing may keep the reply when it sets a cookie
/// or `held` is set, and is otherwise as it came. Inputs: the head without its blank line and
/// whether the reply is known to hold the token. Output: the head with its blank line.
pub fn guarded(head: &[u8], held: bool) -> Vec<u8> {
    let names = |line: &[u8], name: &[u8]| {
        line.get(..name.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(name))
    };
    let lines = || {
        head.split(|byte| *byte == b'\n')
            .map(<[u8]>::trim_ascii_end)
    };
    let held = held || lines().any(|line| names(line, b"set-cookie:"));
    let mut kept: Vec<&[u8]> = lines()
        .filter(|line| !(held && names(line, b"cache-control:")))
        .collect();
    if held {
        kept.push(b"cache-control: no-store");
    }
    [kept.join(&b"\r\n"[..]).as_slice(), super::BLANK_LINE].concat()
}

/// What the workbench page gets on its way to the browser.
pub struct Dress<'a> {
    /// The proxy's port, where the webview hosts are.
    pub port: u16,
    /// The host the page was asked for at.
    pub host: &'a str,
    /// The launch's token, which the page's own script connects with.
    pub token: &'a str,
    /// The settings the page starts from.
    pub defaults: &'a Value,
}

impl Dress<'_> {
    /// Dresses the server's whole reply: an HTML page gets its settings, a tighter policy and
    /// its new length, and any other reply passes as it came. One that holds the token or
    /// sets a cookie says that nothing may keep it. Input: the reply's bytes.
    ///
    /// # Errors
    ///
    /// For a page that is encoded, holds no single configuration or is no HTTP at all.
    pub fn on(&self, raw: Vec<u8>) -> Result<Vec<u8>, Malformed> {
        let end = super::blank_line(&raw).ok_or(Malformed)?;
        let head = std::str::from_utf8(&raw[..end]).map_err(|_| Malformed)?;
        let (start, below) = head.split_once("\r\n").unwrap_or((head, ""));
        let fields = fields(below)?;
        let page = fields.iter().any(|field| {
            field.name == "content-type"
                && field.value.to_ascii_lowercase().starts_with("text/html")
        });
        let (_, status) = start.split_once(' ').ok_or(Malformed)?;
        if !page || !status.starts_with("200") {
            let token = self.token.as_bytes();
            let held = raw.windows(token.len()).any(|span| span == token);
            let body = &raw[end + super::BLANK_LINE.len()..];
            return Ok([guarded(&raw[..end], held).as_slice(), body].concat());
        }
        let encoded = ["transfer-encoding", "content-encoding"];
        if fields
            .iter()
            .any(|field| encoded.contains(&field.name.as_str()))
        {
            return Err(Malformed);
        }
        let body =
            std::str::from_utf8(&raw[end + super::BLANK_LINE.len()..]).map_err(|_| Malformed)?;
        let mut reply = Reply::of(status, self.configured(body)?.into_bytes());
        let mut policy = String::new();
        for field in fields {
            match field.name.as_str() {
                "content-length" | "connection" | "keep-alive" | "cache-control" => {}
                "content-security-policy" => policy = policy + &field.value + ";",
                _ => reply.fields.push(field),
            }
        }
        let policy = self.tightened(&policy);
        Ok(reply
            .under(Some(policy))
            .with("set-cookie", super::gate::key_cookie())
            .with("cache-control", "no-store")
            .wire(false))
    }

    /// The page with the webview address, the token and the starting settings among its
    /// configuration's own members, over any it has of the same name.
    fn configured(&self, page: &str) -> Result<String, Malformed> {
        let (before, after) = page.split_once(CONFIGURATION).ok_or(Malformed)?;
        let (settings, after) = after.split_once('"').ok_or(Malformed)?;
        if after.contains(CONFIGURATION) {
            return Err(Malformed);
        }
        let mut members: Map<String, Value> =
            serde_json::from_str(&unescaped(settings)).map_err(|_| Malformed)?;
        let webviews = format!("http://{{{{uuid}}}}.localhost:{}/", self.port);
        members.insert("webviewEndpoint".to_owned(), json!(webviews));
        members.insert("connectionToken".to_owned(), json!(self.token));
        members.insert("configurationDefaults".to_owned(), self.defaults.clone());
        let settings = escaped(&Value::Object(members).to_string());
        Ok([before, CONFIGURATION, &settings, "\"", after].concat())
    }

    /// The page's content policy with frames from the webview hosts only, images from the
    /// page and inline data, and connections to the page only; its other directives stay.
    fn tightened(&self, policy: &str) -> String {
        let (port, host) = (self.port, self.host);
        let ours = [
            (
                "frame-src",
                format!("'self' http://*.localhost:{port} data:"),
            ),
            ("img-src", "'self' data: blob:".to_owned()),
            ("connect-src", format!("'self' ws://{host}")),
        ];
        let mut directives: Vec<String> = policy
            .split(';')
            .map(|directive| directive.trim().to_owned())
            .filter(|directive| {
                let name = directive
                    .split_ascii_whitespace()
                    .next()
                    .unwrap_or_default();
                !name.is_empty() && !ours.iter().any(|(own, _)| name.eq_ignore_ascii_case(own))
            })
            .collect();
        directives.extend(ours.map(|(name, sources)| format!("{name} {sources}")));
        directives.join("; ")
    }
}

/// An attribute's text as the browser reads it.
fn unescaped(attribute: &str) -> String {
    let mut pieces = attribute.split('&');
    let mut text = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        let spelled = REFERENCES
            .iter()
            .find_map(|(plain, reference)| Some((plain, piece.strip_prefix(&reference[1..])?)));
        let (plain, rest) = spelled.unwrap_or((&'&', piece));
        text.push(*plain);
        text.push_str(rest);
    }
    text
}

/// A text as an attribute holds it.
fn escaped(text: &str) -> String {
    let mut attribute = String::with_capacity(text.len());
    for plain in text.chars() {
        match REFERENCES.iter().find(|(known, _)| *known == plain) {
            Some((_, reference)) => attribute.push_str(reference),
            None => attribute.push(plain),
        }
    }
    attribute
}
