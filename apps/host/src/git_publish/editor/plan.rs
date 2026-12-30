use crate::git_remote::push::branch_plain;

/// The most words of one command, and the longest one.
const WORDS_MAX: usize = 16;
const WORD_BYTES_MAX: usize = 1024;

/// One command that reaches a remote, as the host understood it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Plan {
    Fetch(Fetch),
    Push(Push),
}

/// What is fetched. Without a remote it is the branch's own, else origin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Fetch {
    pub remote: Option<String>,
    pub branch: Option<String>,
    /// Every remote of the project.
    pub every: bool,
    /// Every tag, not only those on what is fetched.
    pub tags: bool,
    /// For a pull: only the branch the current one follows may be named.
    pub pull: bool,
}

/// What is pushed. Without a branch it is the current one to the branch it follows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Push {
    pub remote: Option<String>,
    /// The local branch and the remote one.
    pub branches: Option<(String, String)>,
    /// Whether the local branch follows the remote one from now on.
    pub follow: bool,
    /// Whether the remote branch may lose commits, those the project knows and no other.
    pub force: bool,
}

/// The sentence for a word the host does not carry out.
fn refused(word: &str) -> String {
    let shown: String = word
        .chars()
        .filter(|each| !each.is_control())
        .take(80)
        .collect();
    format!("The editor does not run git with `{shown}`. Use your own terminal.")
}

fn name(word: &str) -> Result<String, String> {
    let odd = word.starts_with(['-', '+']) || word.contains("@{") || ["HEAD", "@"].contains(&word);
    match branch_plain(word) && !odd {
        true => Ok(word.to_owned()),
        false => Err(refused(word)),
    }
}

/// The branch a word names, in full or by its short name.
fn branch(word: &str) -> Result<String, String> {
    name(word.strip_prefix("refs/heads/").unwrap_or(word)).map_err(|_| refused(word))
}

/// Reads the words of one git command into what is asked for. Only the verbs `fetch`, `pull` and
/// `push` and a closed list of options pass, each by its exact spelling, and every name is a
/// plain one. A pull's words here are its fetch's. Output: the plan, or the sentence that says
/// which word is not carried out.
pub(crate) fn plan(words: &[String]) -> Result<Plan, String> {
    let fits = (1..=WORDS_MAX).contains(&words.len())
        && words
            .iter()
            .all(|word| word.len() <= WORD_BYTES_MAX && !word.contains('\0'));
    if !fits {
        return Err("The editor does not run a git command that long.".to_owned());
    }
    let (verb, rest) = words.split_first().ok_or_else(|| refused(""))?;
    let (options, names): (Vec<&str>, Vec<&str>) = rest
        .iter()
        .map(String::as_str)
        .partition(|word| word.starts_with('-'));
    match verb.as_str() {
        "fetch" | "pull" => fetch(verb == "pull", &options, &names),
        "push" => push(&options, &names),
        _ => Err(refused(verb)),
    }
}

fn fetch(pull: bool, options: &[&str], names: &[&str]) -> Result<Plan, String> {
    let mut asked = Fetch {
        pull,
        ..Fetch::default()
    };
    for option in options {
        match *option {
            "--tags" | "-t" => asked.tags = true,
            "--all" if !pull => asked.every = true,
            "--prune" | "-p" if !pull => {}
            "--quiet" | "-q" => {}
            other => return Err(refused(other)),
        }
    }
    let mut names = names.iter();
    asked.remote = names.next().map(|word| name(word)).transpose()?;
    asked.branch = names.next().map(|word| branch(word)).transpose()?;
    match names.next() {
        Some(word) => Err(refused(word)),
        None if asked.every && asked.remote.is_some() => Err(refused("--all")),
        None => Ok(Plan::Fetch(asked)),
    }
}

fn push(options: &[&str], names: &[&str]) -> Result<Plan, String> {
    let mut asked = Push::default();
    for option in options {
        match *option {
            "-u" | "--set-upstream" => asked.follow = true,
            "--force-with-lease" | "--force-if-includes" => asked.force = true,
            "--quiet" | "-q" => {}
            other => return Err(refused(other)),
        }
    }
    let mut names = names.iter();
    asked.remote = names.next().map(|word| name(word)).transpose()?;
    asked.branches = names
        .next()
        .map(|word| {
            let (from, to) = word.split_once(':').unwrap_or((word, word));
            let both = branch(from).and_then(|from| Ok((from, branch(to)?)));
            both.map_err(|_| refused(word))
        })
        .transpose()?;
    names
        .next()
        .map_or(Ok(Plan::Push(asked)), |word| Err(refused(word)))
}
