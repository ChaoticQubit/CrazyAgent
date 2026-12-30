use super::remote::Scheme;

/// The longest address.
const ADDRESS_BYTES_MAX: usize = 2048;
/// The longest name of a server.
const SERVER_BYTES_MAX: usize = 253;
/// What the name before a server may hold beside letters and digits: for ssh, and for https,
/// where a password may follow it.
const SSH_USER: &[u8] = b"._-";
const HTTPS_USER: &[u8] = b"._-~!$&'()*+,;=:%";
/// What a path may hold beside letters and digits.
const PATH: &[u8] = b"/._-~!$&'()*+,;=:@%";

/// The sentence for an address that is no `https` and no `ssh` one.
const OTHER_WAY: &str = "The editor reaches a remote over https or ssh only, never through a \
     program, a folder or an open connection. Use your own terminal.";
/// The sentence for an address with more in it than its plain form has.
const NOT_PLAIN: &str = "This remote's address is not written in a plain way, so the editor \
     cannot be sure which server it names. Write it as https://server/path, \
     ssh://user@server/path or user@server:path, or use your own terminal.";

/// Where a remote is, as this host read it. git is given what [`Self::given`] writes from these
/// parts and never the text they were read from, so the server the owner is shown is the one
/// that is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Address {
    scheme: Scheme,
    /// The name before the server, with a password when an https one has it.
    user: Option<String>,
    server: String,
    port: Option<u16>,
    path: String,
    /// Whether it is written `user@server:path`.
    short: bool,
}

/// Whether a text is of letters, digits and these bytes, and each percent sign in it starts the
/// two digits of a byte that prints.
fn plain(text: &str, more: &[u8]) -> bool {
    let known = |byte: u8| byte.is_ascii_alphanumeric() || more.contains(&byte);
    let coded = |rest: &str| {
        let digits = rest.get(..2).filter(|two| two.is_ascii());
        let byte = digits.and_then(|two| u8::from_str_radix(two, 16).ok());
        byte.is_some_and(|byte| byte >= b' ' && byte != 0x7f)
    };
    text.bytes().all(known) && text.split('%').skip(1).all(coded)
}

/// Whether a text is one server's name: words of letters, digits, `-` and `_` with dots between.
fn is_server(text: &str) -> bool {
    let word = |word: &str| !word.is_empty() && !word.starts_with('-') && plain(word, b"-_");
    text.len() <= SERVER_BYTES_MAX && text.split('.').all(word)
}

/// Whether a path is a plain one that no part of leads back up.
fn is_path(path: &str) -> bool {
    let dots = |part: &str| {
        matches!(
            part.to_ascii_lowercase().replace("%2e", ".").as_str(),
            "." | ".."
        )
    };
    plain(path, PATH) && !path.split('/').any(dots)
}

/// Reads a remote's address in one of three forms: `https://[user@]server[:port]/path`,
/// `ssh://[user@]server[:port]/path` or `[user@]server:path`. Output: the address, or the
/// sentence that says why the editor does not use it.
pub(crate) fn address(text: &str) -> Result<Address, String> {
    if text.is_empty() || text.len() > ADDRESS_BYTES_MAX {
        return Err("This remote has an address the editor cannot use.".to_owned());
    }
    let (scheme, short, server, path) = match text.split_once("://") {
        Some((word, rest)) => {
            let scheme = match word {
                "https" => Scheme::Https,
                "ssh" => Scheme::Ssh,
                _ => return Err(OTHER_WAY.to_owned()),
            };
            let at = rest.find('/').ok_or(NOT_PLAIN)?;
            (scheme, false, &rest[..at], &rest[at..])
        }
        None => match text.split_once(':') {
            Some((server, path)) if !server.contains('/') && !path.starts_with(':') => {
                (Scheme::Ssh, true, server, path)
            }
            _ => return Err(OTHER_WAY.to_owned()),
        },
    };
    let (user, server) = match server.split_once('@') {
        Some((user, server)) => (Some(user), server),
        None => (None, server),
    };
    let (server, port) = match server.split_once(':') {
        Some((server, port)) => {
            let number = port.bytes().all(|byte| byte.is_ascii_digit());
            let port = port.parse().ok().filter(|port| number && *port != 0_u16);
            (server, Some(port.ok_or(NOT_PLAIN)?))
        }
        None => (server, None),
    };
    let users = match scheme {
        Scheme::Https => HTTPS_USER,
        Scheme::Ssh => SSH_USER,
    };
    let named = user
        .is_none_or(|user| !user.is_empty() && !user.starts_with(['-', '.']) && plain(user, users));
    let leads = path.len() > 1 && !path.starts_with('-') && is_path(path);
    if !named || !leads || !is_server(server) {
        return Err(NOT_PLAIN.to_owned());
    }
    Ok(Address {
        scheme,
        user: user.map(str::to_owned),
        server: server.to_owned(),
        port,
        path: path.to_owned(),
        short,
    })
}

impl Address {
    pub(crate) fn scheme(&self) -> Scheme {
        self.scheme
    }

    fn written(&self, user: Option<&str>) -> String {
        let user = user.map(|user| format!("{user}@")).unwrap_or_default();
        let Self { server, path, .. } = self;
        if self.short {
            return format!("{user}{server}:{path}");
        }
        let port = self.port.map(|port| format!(":{port}")).unwrap_or_default();
        format!("{}://{user}{server}{port}{path}", self.scheme.word())
    }

    /// The server's name alone.
    pub(crate) fn server(&self) -> &str {
        &self.server
    }

    /// The address git is given.
    pub(crate) fn given(&self) -> String {
        self.written(self.user.as_deref())
    }

    /// The address as the owner and the editor see it: with ssh's name, and without the name and
    /// password of an https one.
    pub(crate) fn shown(&self) -> String {
        let user = self.user.as_deref();
        self.written(user.filter(|_| self.scheme == Scheme::Ssh))
    }
}
