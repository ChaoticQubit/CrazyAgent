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
    /// Whether git takes a sign-in setting for this address, by the address the setting is for:
    /// a whole one, whose path may be the start of this one's and whose server may have `*` for
    /// a word, or a part of one, whose server and path are the same as here. Input: the
    /// setting's address, from `credential.<address>.helper`. Output: the answer, true where a
    /// percent sign, a dotted path or a doubled slash in a whole address leaves it open.
    pub(crate) fn signs_in_by(&self, setting: &str) -> bool {
        if self.scheme != Scheme::Https {
            return false;
        }
        let (scheme, rest) = match setting.split_once("://") {
            Some((scheme, rest)) => (Some(scheme), rest),
            None => (None, setting),
        };
        if scheme.is_some_and(|scheme| !scheme.eq_ignore_ascii_case("https")) {
            return false;
        }
        let (place, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (user, server) = match place.rsplit_once('@') {
            Some((user, server)) => (user.split(':').next(), server),
            None => (None, place),
        };
        let own = self.user.as_deref().and_then(|user| user.split(':').next());
        let open = |text: &str| text.contains('%');
        let same_user =
            user.is_none_or(|user| own == Some(user) || open(user)) || own.is_some_and(open);
        let (path, own) = (path.trim_matches('/'), self.path.trim_matches('/'));
        let within = own.strip_prefix(path).is_some_and(|rest| {
            path.is_empty() || rest.is_empty() || (scheme.is_some() && rest.starts_with('/'))
        });
        let below = within || open(path) || open(own) || format!("/{path}").contains("/.");
        let here = server.is_empty() || open(server) || self.is_at(server, scheme.is_some());
        same_user && below && here
    }

    /// Whether a server a setting names is this one. Inputs: the server with its port, and
    /// whether git reads it as a part of a whole address or compares it as it is written.
    fn is_at(&self, server: &str, whole: bool) -> bool {
        let own = self.port.map(|port| format!("{}:{port}", self.server));
        if own.as_deref().unwrap_or(&self.server) == server {
            return true;
        }
        let (name, port) = server.split_once(':').unwrap_or((server, ""));
        let port = Some(port).filter(|port| !port.is_empty()).unwrap_or("443");
        let mut words = name.split('.');
        let mut fits = self.server.split('.').map(|own| {
            let word = words.next();
            word.is_some_and(|word| word == "*" || word.eq_ignore_ascii_case(own))
        });
        let same = fits.all(|fits| fits);
        whole && same && words.next().is_none() && port.parse() == Ok(self.port.unwrap_or(443))
    }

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
