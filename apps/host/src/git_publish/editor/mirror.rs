//! The host's own copy of one remote. The git that signs in for the owner runs here and nowhere
//! else: it opens no file of the project, so nothing in the project can change what it does.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read as _, Seek as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use kernel_processes::finding::Places;
use kernel_processes::spawn_gate;
use sha2::{Digest as _, Sha256};

use super::super::{GitPublish, OwnerGit};
use super::address::Address;
use super::command::RUNS_IN;
use super::remote::Scheme;
use super::sign_in::{self, SignIn, Trust};
use crate::editor::private;
use crate::git_remote::command;
use crate::git_remote::push::{CONFIG, Making};

/// The folder under the state root that holds the copies, and the mark of one that changes.
pub(crate) const COPIES: &str = "editor-remotes";
const CHANGING: &str = "changing";

/// The file ssh takes settings for the whole computer from.
const ALL_SSH: &str = "/etc/ssh/ssh_config";
/// The longest one command's work with a remote takes, and the most of its words kept.
const WORK_TIME: Duration = Duration::from_secs(600);
const SAID_BYTES_MAX: u64 = 64 << 10;
const OUT_BYTES_MAX: u64 = 32 << 20;
/// The most a copy of a remote may hold, which is also the most that is handed over from it, and
/// the pause between two looks at that while a command runs.
const COPY_BYTES_MAX: u64 = if cfg!(test) { 8 << 20 } else { 4 << 30 };
const LOOK: Duration = Duration::from_millis(100);
const LINES_MAX: usize = 200;

pub(crate) const FAILED: &str = "CrazyAgent could not reach the remote. Run the command again.";
const NO_OWNER: &str = "CrazyAgent cannot find your own git settings. Use your own terminal.";
const STOPPED: &str = "This was stopped before it was done.";
const TOO_LONG: &str = "The remote took longer than ten minutes. Use your own terminal.";

/// What git says of a server that sends it on, and the sentence that follows it.
const REDIRECTED: &str = "The requested URL returned error: 30";
const MOVED: &str = "The remote sends git to another address, which the editor does not follow. \
     Set the remote's address to the one it has now.";
const TOO_BIG: &str = "The remote sent more than the 4 GB the editor takes, so CrazyAgent ended \
     this. Use your own terminal.";

/// What the host's environment gives a git that signs in.
const PASSED: [&str; 5] = ["USER", "LOGNAME", "SSH_AUTH_SOCK", "LANG", "LC_ALL"];
const TOLD: [(&str, &str); 9] = [
    ("GIT_TRACE2", "0"),
    ("GIT_TRACE2_EVENT", "0"),
    ("GIT_TRACE2_PERF", "0"),
    ("GIT_ATTR_NOSYSTEM", "1"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
    ("GIT_ASKPASS", ""),
    ("SSH_ASKPASS_REQUIRE", "never"),
];
const SETTINGS: [&str; 12] = [
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "core.attributesFile=/dev/null",
    "credential.interactive=never",
    "submodule.recurse=false",
    "fetch.recurseSubmodules=false",
    "protocol.allow=never",
    "http.followRedirects=false",
    "fetch.unpackLimit=1",
    "push.gpgSign=false",
    "gc.auto=0",
    "maintenance.auto=false",
];

/// What a git left: how it ended, its output and what it said.
pub(crate) struct Ran {
    pub code: i32,
    pub out: Vec<u8>,
    pub said: String,
}

/// The git that signs in for the owner, with a private folder for what it is told.
pub(crate) struct Signed<'a> {
    publish: &'a GitPublish<'a>,
    owner: &'a OwnerGit,
    git: PathBuf,
    path: OsString,
    folder: Making,
    since: Cell<Instant>,
    pub(crate) state: PathBuf,
    pub(crate) sign_in: SignIn,
    trust: Trust<'static>,
}

impl<'a> Signed<'a> {
    /// Takes the owner's sign-in settings for one command. Inputs: the provider and the
    /// project's folder, from which no setting is taken. Output: the git, or the sentence that
    /// says why not.
    pub(crate) fn new(publish: &'a GitPublish<'a>, project: &Path) -> Result<Self, String> {
        let owner = publish.owner.as_ref().ok_or(NO_OWNER)?;
        let (layout, exec) = (publish.sandbox)().ok_or(FAILED)?;
        let git = exec.git.clone().ok_or(FAILED)?;
        let state = layout.state_root();
        private(&state.join(COPIES)).map_err(|_| FAILED)?;
        let folder = Making::new(&state.join(COPIES)).ok_or(FAILED)?;
        let places = crate::search_places::places(&layout);
        let looked_in = looked_in(&places, [project, state]);
        let path = std::env::join_paths(&looked_in).map_err(|_| FAILED)?;
        let trust = Trust {
            theirs: vec![project.to_owned(), state.to_owned()],
            open: Box::new(move |step| places.open_to_agents(step)),
            home: owner.home.clone(),
            looked_in,
            known: RefCell::new(HashMap::new()),
            all_ssh: owner.system.then(|| PathBuf::from(ALL_SSH)),
        };
        let mut signed = Self {
            publish,
            owner,
            git,
            path,
            folder,
            since: Cell::new(Instant::now()),
            state: state.to_owned(),
            sign_in: SignIn::default(),
            trust,
        };
        let mut found = signed.settings(&[])?;
        for file in sign_in::added_for(&found, &project.join(".git"), &owner.home) {
            if file.is_file() {
                let file = file.to_str().ok_or(FAILED)?;
                found.extend(signed.settings(&["--file", file])?);
            }
        }
        publish.reached("settings-read");
        signed.sign_in = sign_in::kept(found, &signed.trust)?;
        publish.reached("settings-judged");
        let config = signed.folder.folder.join("gitconfig");
        let mut file = File::options();
        file.write(true).create_new(true).mode(0o600);
        file.open(config)
            .and_then(|mut file| file.write_all(signed.sign_in.config().as_bytes()))
            .map_err(|_| FAILED)?;
        Ok(signed)
    }

    /// The settings the owner's git reads outside any repository, or those of one file.
    fn settings(&self, of: &[&str]) -> Result<Vec<sign_in::Found>, String> {
        let mut command = self.plain();
        command
            .env("XDG_CONFIG_HOME", &self.owner.config)
            .arg("config")
            .args(of)
            .args(["--includes", "--show-origin", "-z", "--list"]);
        if !self.owner.system {
            command.env("GIT_CONFIG_NOSYSTEM", "1");
        }
        let ran = self.ran(&mut command, "", None, None)?;
        Ok(sign_in::found(&ran.out))
    }

    /// A git with none of the host's variables but those a sign-in needs, in the private folder
    /// and with no look at a repository above it.
    fn plain(&self) -> Command {
        let above = self.folder.folder.parent();
        let mut command = Command::new(&self.git);
        let passed = PASSED
            .into_iter()
            .filter_map(|name| Some(name).zip(std::env::var_os(name)));
        command
            .env_clear()
            .envs(passed)
            .envs(TOLD)
            .env("PATH", &self.path)
            .env("HOME", &self.owner.home)
            .env("GIT_CEILING_DIRECTORIES", above.unwrap_or(Path::new("/")))
            .current_dir(&self.folder.folder);
        command
    }

    /// A git in one copy, with the owner's sign-in settings alone and one transport. It and all
    /// it starts run in the top folder, where no agent can put a file, so it is given every path
    /// from there on.
    fn over(&self, copy: &Path, scheme: Scheme) -> Command {
        assert!(copy.is_absolute() && self.folder.folder.is_absolute());
        let mut command = self.plain();
        command
            .current_dir(RUNS_IN)
            .env("GIT_CONFIG_GLOBAL", self.folder.folder.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ALLOW_PROTOCOL", scheme.word())
            .env("GIT_DIR", copy);
        for setting in SETTINGS {
            command.args(["-c", setting]);
        }
        let allowed = format!("protocol.{}.allow=always", scheme.word());
        command.args(["-c", &allowed]);
        command
    }

    /// Runs one git to its end. Inputs: the command, the text it reads, where its output goes,
    /// when it is not kept, and the folder it writes packs in. Output: what it left, or the
    /// sentence for one that was stopped, which one that writes too much is.
    fn ran(
        &self,
        command: &mut Command,
        input: &str,
        into: Option<File>,
        packs: Option<&Path>,
    ) -> Result<Ran, String> {
        use std::os::unix::process::CommandExt as _;
        let new = |name: &str| {
            let place = self.folder.folder.join(name);
            let _last_one = fs::remove_file(&place);
            let mut both = File::options();
            both.read(true).write(true).create_new(true).open(place)
        };
        let (mut out, mut said) = (
            new("out").map_err(|_| FAILED)?,
            new("said").map_err(|_| FAILED)?,
        );
        let mut given = new("given").map_err(|_| FAILED)?;
        given
            .write_all(input.as_bytes())
            .and_then(|()| given.rewind())
            .map_err(|_| FAILED)?;
        let kept = |file: &File| file.try_clone().map(Stdio::from);
        let sent = into.as_ref().map(File::try_clone).transpose();
        let sent = sent.map_err(|_| FAILED)?;
        let too_big = || {
            let sent = sent.as_ref().and_then(|file| file.metadata().ok());
            let folders = packs.into_iter().chain([self.folder.folder.as_path()]);
            let most = folders.map(size).chain(sent.map(|about| about.len())).max();
            most.is_some_and(|most| most > COPY_BYTES_MAX)
                .then_some(TOO_BIG)
        };
        command
            .process_group(0)
            .stdin(Stdio::from(given))
            .stdout(match into {
                Some(file) => Stdio::from(file),
                None => kept(&out).map_err(|_| FAILED)?,
            })
            .stderr(kept(&said).map_err(|_| FAILED)?);
        let child = spawn_gate::spawn(command).map_err(|_| FAILED)?;
        let mut looked = Instant::now();
        let status = command::wait(child, FAILED, || {
            self.give_up().or_else(|| {
                let due = looked.elapsed() >= LOOK;
                due.then(|| looked = Instant::now())
                    .and_then(|()| too_big())
            })
        })?;
        too_big().map_or(Ok(()), Err)?;
        let mut text = Vec::new();
        said.rewind()
            .and_then(|()| said.take(SAID_BYTES_MAX).read_to_end(&mut text))
            .map_err(|_| FAILED)?;
        let mut bytes = Vec::new();
        out.rewind()
            .and_then(|()| out.take(OUT_BYTES_MAX + 1).read_to_end(&mut bytes))
            .map_err(|_| FAILED)?;
        if bytes.len() as u64 > OUT_BYTES_MAX {
            return Err(FAILED.to_owned());
        }
        Ok(Ran {
            code: status.code().unwrap_or(128),
            out: bytes,
            said: shown(&String::from_utf8_lossy(&text)),
        })
    }

    fn give_up(&self) -> Option<&'static str> {
        command::overdue(
            self.since.get(),
            WORK_TIME,
            self.publish.stopping,
            STOPPED,
            TOO_LONG,
        )
    }

    /// Whether the command goes on: nobody stopped it and its time is not over.
    pub(crate) fn goes_on(&self) -> Result<(), String> {
        self.give_up().map_or(Ok(()), |words| Err(words.to_owned()))
    }

    /// Starts the clock again, after the owner was asked.
    pub(crate) fn asked(&self) {
        self.since.set(Instant::now());
    }
}

/// The folders in which a git that signs in, and what it starts, finds a program. Inputs: the
/// owner's places and two folders nothing is taken from, the project's and the host's own.
/// Output: the places that are there and that no agent, no editor and no one but the owner can
/// change, also through a link on the way to one, and then the system's.
pub(crate) fn looked_in(places: &Places, closed: [&Path; 2]) -> Vec<PathBuf> {
    let system = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from);
    let own = places.folders().iter().filter(|place| {
        !system.contains(place)
            && !closed.iter().any(|folder| place.starts_with(folder))
            && places.kept_for_children(place)
    });
    own.cloned().chain(system.clone()).collect()
}

/// The bytes of the files in a folder, none of those further below.
fn size(folder: &Path) -> u64 {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    let about = files.filter_map(|file| file.metadata().ok());
    about.map(|about| about.len()).sum()
}

/// What git said, for the editor: no control character but line ends, and no address with a
/// password in it, or with a name unless it is one of ssh.
pub(crate) fn shown(text: &str) -> String {
    let plain = |line: &str| {
        let line = line.trim_end_matches('\r');
        let line = line.rsplit('\r').next().unwrap_or_default();
        let line: String = line.chars().filter(|each| !each.is_control()).collect();
        let mut words = Vec::new();
        for word in line.split(' ') {
            let start = word.find("://").map(|at| at + 3);
            let hidden = start.and_then(|start| {
                let rest = &word[start..];
                let end = rest.find('/').unwrap_or(rest.len());
                let at = rest[..end].rfind('@')?;
                let user = rest[..at].split(':').next().unwrap_or_default();
                let user = match word[..start].ends_with("ssh://") {
                    true => format!("{user}@"),
                    false => String::new(),
                };
                Some(format!("{}{user}{}", &word[..start], &rest[at + 1..]))
            });
            words.push(hidden.unwrap_or_else(|| word.to_owned()));
        }
        words.join(" ")
    };
    let trimmed = text.trim_end_matches(['\n', '\r']);
    let lines: Vec<String> = trimmed.split('\n').take(LINES_MAX).map(plain).collect();
    lines.join("\n")
}

/// The host's copy of what one address holds, for one project.
pub(crate) struct Mirror<'s, 'a> {
    signed: &'s Signed<'a>,
    pub(crate) place: PathBuf,
    address: String,
    scheme: Scheme,
}

/// Where the copy keeps the branches of the remote.
pub(crate) const FAR: &str = "refs/far/";

impl<'s, 'a> Mirror<'s, 'a> {
    /// Opens the copy, new when there is none or when the last work on it was cut off. Inputs:
    /// the git that signs in, the project's folder and the address.
    /// Output: the copy, or the sentence that says why not.
    pub(crate) fn open(
        signed: &'s Signed<'a>,
        project: &Path,
        address: &Address,
    ) -> Result<Self, String> {
        signed.trust.unasked(address, &signed.sign_in)?;
        let (address, scheme) = (address.given(), address.scheme());
        let mut hash = Sha256::new();
        hash.update(project.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(address.as_bytes());
        let name: String = hash.finalize()[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let copies = signed.folder.folder.parent().ok_or(FAILED)?;
        let place = copies.join(format!("{name}.git"));
        if place.join(CHANGING).exists() || !place.join("HEAD").exists() {
            let _none_yet = fs::remove_dir_all(&place);
        }
        for folder in [
            "",
            "objects",
            "objects/info",
            "objects/pack",
            "refs",
            "refs/heads",
        ] {
            private(&place.join(folder)).map_err(|_| FAILED)?;
        }
        for (file, text) in [("config", CONFIG), ("HEAD", "ref: refs/heads/main\n")] {
            File::create(place.join(file))
                .and_then(|mut file| file.write_all(text.as_bytes()))
                .map_err(|_| FAILED)?;
        }
        Ok(Self {
            signed,
            place,
            address,
            scheme,
        })
    }

    /// Runs git in the copy, which goes when git does not end by itself, and which is marked as
    /// changing until then, so that a stopped host leaves none that is not whole. Inputs: its
    /// words, the text it reads and where its output goes, when it is not kept. Output: what it
    /// left, or the sentence for one that was stopped.
    pub(crate) fn git(
        &self,
        args: &[&str],
        input: &str,
        into: Option<File>,
    ) -> Result<Ran, String> {
        let mark = self.place.join(CHANGING);
        fs::write(&mark, "").map_err(|_| FAILED)?;
        let mut command = self.signed.over(&self.place, self.scheme);
        let packs = self.place.join("objects/pack");
        let ran = self
            .signed
            .ran(command.args(args), input, into, Some(&packs))
            .inspect_err(|_| {
                let _next_time = fs::remove_dir_all(&self.place);
            })?;
        fs::remove_file(&mark).map_err(|_| FAILED)?;
        Ok(ran)
    }

    /// The text output of a git that must end well.
    pub(crate) fn told(&self, args: &[&str], input: &str) -> Result<String, String> {
        let ran = self.git(args, input, None)?;
        match ran.code {
            0 => String::from_utf8(ran.out).map_err(|_| FAILED.to_owned()),
            _ => Err(FAILED.to_owned()),
        }
    }

    /// Brings the copy's branches up to what the remote has. It is always every branch, so that
    /// the remote hears no name the project or its editor asked for. Input: whether every tag
    /// comes too. Output: what git left.
    pub(crate) fn fetch(&self, tags: bool) -> Result<Ran, String> {
        let rule = format!("+refs/heads/*:{FAR}*");
        let mut args = vec!["fetch", "--quiet", "--no-write-fetch-head", "--prune"];
        args.push("--no-recurse-submodules");
        args.extend(tags.then_some("--tags"));
        args.extend(["--", &self.address, &rule]);
        let mut ran = self.git(&args, "", None)?;
        if ran.code != 0 && ran.said.contains(REDIRECTED) {
            ran.said = format!("{}\n{MOVED}", ran.said);
        }
        Ok(ran)
    }

    /// The copy's refs below a start, each as its id and the rest of its name. Inputs: the start
    /// and commits, when only refs on the way to one of them count.
    pub(crate) fn refs(
        &self,
        below: &str,
        to: Option<&[String]>,
    ) -> Result<Vec<(String, String)>, String> {
        let to = to.into_iter().flatten();
        let only: Vec<String> = to.map(|id| format!("--merged={id}")).collect();
        let mut args = vec!["for-each-ref", "--format=%(objectname) %(refname)"];
        args.extend(only.iter().map(String::as_str));
        args.push(below);
        let told = self.told(&args, "")?;
        let row = |line: &str| {
            let (id, name) = line.split_once(' ')?;
            Some((id.to_owned(), name.strip_prefix(below)?.to_owned()))
        };
        Ok(told.lines().filter_map(row).collect())
    }

    /// Which of these ids the copy has. Input: the ids, in full.
    pub(crate) fn has(&self, ids: &[String]) -> Result<Vec<String>, String> {
        let asked: String = ids.iter().map(|id| format!("{id}\n")).collect();
        let told = self.told(&["cat-file", "--batch-check=%(objectname)"], &asked)?;
        let held = told.lines().filter(|line| !line.ends_with(" missing"));
        Ok(held.map(str::to_owned).collect())
    }

    /// Sends one commit to one branch, only while that branch is what the copy last saw.
    /// Inputs: the commit, the branch and what it was, none for a new one. Output: what git
    /// left.
    pub(crate) fn push(
        &self,
        commit: &str,
        branch: &str,
        was: Option<&str>,
    ) -> Result<Ran, String> {
        let only = format!(
            "--force-with-lease=refs/heads/{branch}:{}",
            was.unwrap_or_default()
        );
        let rule = format!("{commit}:refs/heads/{branch}");
        let args = [
            "push",
            "--no-verify",
            "--no-follow-tags",
            "--recurse-submodules=no",
            &only,
            "--",
            &self.address,
            &rule,
        ];
        self.git(&args, "", None)
    }
}
