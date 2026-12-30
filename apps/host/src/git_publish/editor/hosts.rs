use std::collections::BTreeSet;
use std::path::PathBuf;

use super::pattern::fits;
use super::ssh_settings::{UNREAD, further_words};

/// The most names of servers told apart; past them every block of settings may apply.
const NAMES_MAX: usize = 64;
/// What `CanonicalizeHostname` says when ssh keeps to the names it has.
const AS_WRITTEN: [&str; 3] = ["no", "false", "none"];

/// What a setting leads ssh to beside the files it names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct More {
    /// Files ssh is told to take settings from.
    pub settings: Vec<PathBuf>,
    /// Servers another ssh is started for on the way, as they are written.
    pub jumps: Vec<String>,
    /// What `HostName` says.
    pub names: Vec<String>,
    /// Whether ssh may look for blocks of settings by a name that no setting has.
    pub renamed: bool,
}

impl More {
    pub(super) fn add(&mut self, more: Self) {
        self.settings.extend(more.settings);
        self.jumps.extend(more.jumps);
        self.names.extend(more.names);
        self.renamed |= more.renamed;
    }

    /// Takes what a line that names servers says. Inputs: the keyword in small letters and the
    /// line's words.
    pub(super) fn hear(&mut self, keyword: &str, words: &[String]) {
        let kept = |word: &String| AS_WRITTEN.iter().any(|it| it.eq_ignore_ascii_case(word));
        match keyword {
            "hostname" => self.names.extend_from_slice(words),
            "proxyjump" => {
                let jumps = words.iter().flat_map(|word| word.split(','));
                let jumps = jumps.filter(|jump| *jump != "none");
                self.jumps.extend(jumps.map(str::to_owned));
            }
            "canonicalizehostname" => self.renamed |= !words.iter().all(kept),
            _ => {}
        }
    }
}

/// The servers whose blocks of ssh's settings may be used during one sign-in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Hosts {
    /// Those an ssh is started for.
    asked: BTreeSet<String>,
    /// The names those have in the settings.
    named: BTreeSet<String>,
    /// Whether it may be any server.
    any: bool,
}

/// The server's name in `[ssh://][user@]server[:port]`.
fn server_of(text: &str) -> &str {
    let text = text.strip_prefix("ssh://").unwrap_or(text);
    let text = text.rsplit('@').next().unwrap_or_default();
    let text = text.split('/').next().unwrap_or_default();
    if let Some((server, _)) = text.strip_prefix('[').and_then(|text| text.split_once(']')) {
        return server;
    }
    match text.split_once(':') {
        Some((server, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => server,
        _ => text,
    }
}

/// A name with each server's in place of `%h` and `%n`. Output: the names, or none when another
/// token is in it.
fn expanded(name: &str, servers: &BTreeSet<String>) -> Option<Vec<String>> {
    if name.contains(UNREAD) {
        return None;
    }
    if !name.contains('%') {
        return Some(vec![name.to_owned()]);
    }
    let whole = |server: &String| {
        let (mut text, mut marks) = (String::new(), name.chars());
        while let Some(mark) = marks.next() {
            match mark {
                '%' => match marks.next()? {
                    'h' | 'n' => text.push_str(server),
                    '%' => text.push('%'),
                    _ => return None,
                },
                mark => text.push(mark),
            }
        }
        Some(text)
    };
    servers.iter().map(whole).collect()
}

impl Hosts {
    /// The one server an address names.
    pub(super) fn of(server: &str) -> Self {
        Self {
            asked: BTreeSet::from([server.to_lowercase()]),
            ..Self::default()
        }
    }

    /// Every server there is.
    pub(super) fn any() -> Self {
        Self {
            any: true,
            ..Self::default()
        }
    }

    /// Counts the servers a setting leads to among them.
    pub(super) fn add(&mut self, more: &More) {
        let all = self.asked.union(&self.named).cloned().collect();
        let jumps = more
            .jumps
            .iter()
            .map(|jump| expanded(server_of(jump), &all));
        let jumps: Option<Vec<_>> = jumps.collect();
        let names = more.names.iter().map(|name| expanded(name, &self.asked));
        let names: Option<Vec<_>> = names.collect();
        self.any |= more.renamed || jumps.is_none() || names.is_none();
        let small = |names: Option<Vec<Vec<String>>>| {
            let names = names.into_iter().flatten().flatten();
            names.map(|name| name.to_lowercase())
        };
        self.asked.extend(small(jumps));
        self.named.extend(small(names));
        self.any |= self.asked.len() + self.named.len() > NAMES_MAX;
        if self.any {
            *self = Self::any();
        }
    }

    /// Whether one of them may fit some of the patterns. Those after a `!` only take servers
    /// away, so they are left out unless there are no others.
    fn may_fit<'p>(&self, patterns: impl Iterator<Item = &'p str>) -> bool {
        let mut fitting: Vec<_> = patterns
            .filter(|pattern| !pattern.starts_with('!'))
            .collect();
        fitting.retain(|pattern| !pattern.is_empty());
        let one = |pattern: &str| {
            let pattern = pattern.to_lowercase();
            let mut servers = self.asked.union(&self.named);
            pattern.contains(UNREAD) || servers.any(|server| fits(&pattern, server.as_bytes()))
        };
        self.any || fitting.is_empty() || fitting.into_iter().any(one)
    }

    /// Whether a `Host` line may be for one of them. Input: what follows the keyword.
    pub(super) fn on_host_line(&self, rest: &str) -> bool {
        let words = further_words(rest);
        words.is_none_or(|words| self.may_fit(words.iter().map(String::as_str)))
    }

    /// What a `Match` line asks, as ssh goes through it: no command after a list of servers that
    /// has none of these is run. Input: the line's words. Output: the commands ssh may run, none
    /// for one that is not there, and whether the line may be for one of these servers.
    pub(super) fn on_match_line<'w>(&self, words: &'w [String]) -> (Vec<Option<&'w str>>, bool) {
        let mut commands = Vec::new();
        let mut words = words.iter();
        while let Some(word) = words.next() {
            let plain = word.trim_start_matches('!');
            let (name, attached) = plain.split_once('=').unwrap_or((plain, ""));
            let name = name.to_ascii_lowercase();
            if ["all", "canonical", "final"].contains(&name.as_str()) {
                continue;
            }
            let value = match attached {
                "" => words.next().map(|next| next.trim_start_matches('=')),
                attached => Some(attached),
            };
            let value = value.filter(|value| !value.is_empty());
            let servers = ["host", "originalhost"].contains(&name.as_str()) && plain == word;
            if name == "exec" {
                commands.push(value);
            } else if servers && value.is_some_and(|list| !self.may_fit(list.split(','))) {
                return (commands, false);
            }
        }
        (commands, true)
    }
}
