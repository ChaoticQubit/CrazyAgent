/// The longest address.
const ADDRESS_BYTES_MAX: usize = 2048;

/// The settings of one remote that name a program or another way there.
const REMOTE_WAYS: [&str; 5] = [
    "vcs",
    "uploadpack",
    "receivepack",
    "proxy",
    "proxyauthmethod",
];
/// The settings that decide where an address leads or who signs in. They are taken from the
/// owner's own git settings alone.
const WAYS: [&str; 9] = [
    "url.",
    "http.",
    "credential.",
    "protocol.",
    "ssh.",
    "core.sshcommand",
    "core.askpass",
    "core.gitproxy",
    "core.gitproxycommand",
];

/// The keys and values of a git config, in order, section and key in lower case.
pub(crate) type Settings = [(String, Option<String>)];

/// The transports the host uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scheme {
    Https,
    Ssh,
}

impl Scheme {
    /// Its name, as git's list of allowed protocols spells it.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Https => "https",
            Self::Ssh => "ssh",
        }
    }
}

/// The transport of an address the host may use: `https`, `ssh` or `user@host:path`. A program,
/// a folder of this Mac, a link without encryption and an address that could be read as an
/// option or as another server are refused. Output: the transport, or the sentence that says why not.
pub(crate) fn scheme(address: &str) -> Result<Scheme, String> {
    let odd = |each: char| each.is_control() || each.is_whitespace();
    if address.is_empty() || address.len() > ADDRESS_BYTES_MAX || address.contains(odd) {
        return Err("This remote has an address the editor cannot use.".to_owned());
    }
    let (scheme, rest) = match address.split_once("://") {
        Some(("https", rest)) => (Scheme::Https, rest),
        Some(("ssh", rest)) => (Scheme::Ssh, rest),
        Some(_) => return Err(OTHER_WAY.to_owned()),
        None => {
            return copied(address)
                .then_some(Scheme::Ssh)
                .ok_or(OTHER_WAY.to_owned());
        }
    };
    let server = rest.split('/').next().unwrap_or_default();
    let host = server.rsplit('@').next().unwrap_or_default();
    let two_ways = server.contains(['?', '#', '\\']) || server.matches('@').count() > 1;
    match two_ways || host.is_empty() || server.starts_with('-') || host.starts_with('-') {
        true => Err(OTHER_WAY.to_owned()),
        false => Ok(scheme),
    }
}

/// The sentence for an address that is no `https` and no `ssh` one.
const OTHER_WAY: &str = "The editor reaches a remote over https or ssh only, never through a \
     program, a folder or an open connection. Use your own terminal.";

/// Whether an address is the short `user@host:path` form of ssh, and no helper's name.
fn copied(address: &str) -> bool {
    let Some((server, path)) = address.split_once(':') else {
        return false;
    };
    let plain = |part: &str| {
        !part.is_empty()
            && !part.starts_with(['-', '.'])
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    };
    let named = match server.split_once('@') {
        Some((user, host)) => plain(user) && plain(host),
        None => plain(server),
    };
    named && !path.is_empty() && !path.starts_with([':', '-'])
}

/// A remote of the project as its own config names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Remote {
    pub name: String,
    /// Where it is fetched from and pushed to, before the owner's own rewriting.
    pub from: String,
    pub to: String,
    /// The branches that are fetched: every one, or those named.
    pub branches: Option<Vec<String>>,
}

fn value<'s>(settings: &'s Settings, key: &str) -> Option<&'s str> {
    let found = settings.iter().rfind(|(name, _)| name == key);
    found.and_then(|(_, value)| value.as_deref())
}

/// Refuses a project whose config sends git elsewhere for its settings, names a program or
/// decides who signs in. Output: nothing, or the sentence with the setting's name.
pub(crate) fn plain_settings(settings: &Settings) -> Result<(), String> {
    for (key, _) in settings {
        let includes = key.starts_with("include.") || key.starts_with("includeif.");
        if includes || key == "extensions.worktreeconfig" {
            return Err(format!(
                "This project's git settings are read from more than one file (`{key}`), so the \
                 editor cannot be sure where the remote is. Use your own terminal."
            ));
        }
        let way = key
            .strip_prefix("remote.")
            .and_then(|rest| rest.rsplit_once('.'))
            .is_some_and(|(_, last)| REMOTE_WAYS.contains(&last));
        if way || WAYS.iter().any(|way| key.starts_with(way)) {
            return Err(format!(
                "This project's own git settings hold `{key}`. The editor takes sign-in and \
                 connection settings from your own git settings only: move it there, or use your \
                 own terminal."
            ));
        }
    }
    Ok(())
}

/// Every remote the project's config names, in order.
pub(crate) fn names(settings: &Settings) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (key, _) in settings {
        let name = key
            .strip_prefix("remote.")
            .and_then(|rest| rest.strip_suffix(".url"));
        if let Some(name) = name
            && !names.iter().any(|held| held == name)
        {
            names.push(name.to_owned());
        }
    }
    names
}

/// The remote and the branch there that a local branch follows, when its config says both.
pub(crate) fn followed(settings: &Settings, branch: &str) -> Option<(String, String)> {
    let remote = value(settings, &format!("branch.{branch}.remote"))?;
    let merge = value(settings, &format!("branch.{branch}.merge"))?;
    let there = merge.strip_prefix("refs/heads/")?;
    Some((remote.to_owned(), there.to_owned()))
}

/// Reads one remote. Inputs: the project's settings and the remote's name. Output: the remote,
/// or the sentence for one that is not there, has several addresses or keeps its branches in
/// another place than git's usual one.
pub(crate) fn remote(settings: &Settings, name: &str) -> Result<Remote, String> {
    let all = |last: &str| -> Vec<&str> {
        let key = format!("remote.{name}.{last}");
        settings
            .iter()
            .filter(|(found, _)| *found == key)
            .filter_map(|(_, value)| value.as_deref())
            .collect()
    };
    let (urls, pushes) = (all("url"), all("pushurl"));
    let plain = crate::git_remote::push::branch_plain(name);
    let from = match urls[..] {
        [_, ..] if !plain => return Err("The editor cannot use this remote's name.".to_owned()),
        [] => return Err(format!("This project has no remote named `{name}`.")),
        [one] if pushes.len() <= 1 => one,
        _ => {
            return Err(format!(
                "The remote `{name}` has more than one address. Use your own terminal."
            ));
        }
    };
    let here = format!("refs/remotes/{name}/");
    let mut branches = Some(Vec::new());
    for rule in all("fetch") {
        let rule = rule.strip_prefix('+').unwrap_or(rule);
        let same = rule
            .strip_prefix("refs/heads/")
            .and_then(|rule| rule.split_once(':'))
            .filter(|(there, kept)| kept.strip_prefix(&here) == Some(*there));
        match same {
            Some(("*", _)) => branches = None,
            Some((there, _)) if crate::git_remote::push::branch_plain(there) => {
                if let Some(named) = &mut branches {
                    named.push(there.to_owned());
                }
            }
            _ => {
                return Err(format!(
                    "The remote `{name}` keeps its branches in a place of its own. Use your own \
                     terminal."
                ));
            }
        }
    }
    Ok(Remote {
        name: name.to_owned(),
        from: from.to_owned(),
        to: pushes.first().copied().unwrap_or(from).to_owned(),
        branches,
    })
}
