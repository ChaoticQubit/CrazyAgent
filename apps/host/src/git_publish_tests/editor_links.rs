//! The owner's git settings and their programs when links lead to them.

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use super::super::editor::address::address;
use super::super::editor::sign_in::{Found, SignIn, Trust, kept};
use super::Case;
use super::editor_reach::Left;

/// Judges what is used without being named on the way to an address.
fn unasked(trust: &Trust<'_>, to: &str) -> Result<(), String> {
    trust.unasked(&address(to)?, &SignIn::default())
}

/// Points a link somewhere else, or makes it.
fn led(link: &Path, to: &Path) {
    let _none_yet = fs::remove_file(link);
    symlink(to, link).unwrap();
}

impl Case {
    /// Fetches while `change` runs once at a named point.
    fn fetches_while(&self, point: &str, change: &dyn Fn()) -> Left {
        let reached = std::cell::Cell::new(false);
        let at = |now: &str| {
            if now == point && !reached.replace(true) {
                change();
            }
        };
        self.asks_while("fetch", &|| false, &|_| panic!("asked"), &at)
    }

    /// The file a program of the project makes when it is run.
    fn ran(&self) -> PathBuf {
        self.home().join("ran")
    }

    /// A folder with a stand-in for ssh that notes that it ran.
    fn planted(&self, folder: &Path) {
        fs::create_dir_all(folder).unwrap();
        let ssh = folder.join("ssh");
        fs::write(&ssh, format!("#!/bin/sh\n: > {}\n", self.ran().display())).unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn refuses(&self, left: Left) {
        assert!(!self.ran().exists(), "a program of the project ran");
        let refused = left.0.unwrap_err();
        assert!(refused.contains("an agent may change it"), "{refused}");
        assert!(!self.went_out());
    }
}

#[test]
fn settings_that_a_link_in_the_project_leads_to_are_not_used_wherever_it_leads_later() {
    let case = Case::following();
    let (own, settings) = (
        case.home().join("own.config"),
        case.home().join(".gitconfig"),
    );
    fs::rename(&settings, &own).unwrap();
    let theirs = format!("[core]\n\tsshCommand = touch {}\n", case.ran().display());
    case.write("theirs.config", theirs);
    let turned = case.project.join("turned");
    led(&settings, &turned);
    led(&turned, &case.project.join("theirs.config"));
    let left = case.fetches_while("settings-read", &|| led(&turned, &own));
    case.refuses(left);

    fs::remove_file(&settings).unwrap();
    led(&turned, &case.project.join("theirs.config"));
    let included = format!("[include]\n\tpath = {}\n", turned.display());
    fs::write(&settings, included).unwrap();
    let left = case.fetches_while("settings-read", &|| led(&turned, &own));
    case.refuses(left);
}

#[test]
fn a_program_that_a_link_in_the_project_leads_to_is_not_used_wherever_it_leads_now() {
    let case = Case::following();
    let (turned, through) = (case.project.join("turned"), case.home().join("tools"));
    let kept = case.home().join("kept");
    fs::create_dir(&kept).unwrap();
    fs::copy(case.home().join("ssh"), kept.join("ssh")).unwrap();
    case.planted(&case.project.join("theirs"));
    led(&through, &turned);
    led(&turned, &kept);
    let command = format!("[core]\n\tsshCommand = {}/ssh\n", through.display());
    fs::write(case.home().join(".gitconfig"), command).unwrap();
    let left = case.fetches_while("settings-judged", &|| {
        led(&turned, &case.project.join("theirs"));
    });
    case.refuses(left);
}

#[test]
fn a_program_that_is_not_there_yet_is_not_used_when_an_agent_could_make_it() {
    let case = Case::following();
    let later = case.project.join("later");
    led(&case.home().join("tools"), &later);
    let command = "[core]\n\tsshCommand = ~/tools/ssh\n";
    fs::write(case.home().join(".gitconfig"), command).unwrap();
    let left = case.fetches_while("settings-judged", &|| case.planted(&later));
    case.refuses(left);
}

#[test]
fn settings_and_programs_behind_the_owners_own_links_are_used() {
    let case = Case::following();
    let store = case.home().join("store/1");
    fs::create_dir_all(store.join("bin")).unwrap();
    fs::rename(case.home().join("ssh"), store.join("bin/connect")).unwrap();
    fs::rename(case.home().join("far"), store.join("bin/far")).unwrap();
    fs::write(
        store.join("gitconfig"),
        "[include]\n\tpath = more.config\n\tpath = not-there.config\n[http]\n\tcookieFile = ~/not-there\n",
    )
    .unwrap();
    fs::write(
        store.join("more.config"),
        "[core]\n\tsshCommand = ~/bin/ssh\n[ssh]\n\tvariant = ssh\n",
    )
    .unwrap();
    led(&case.home().join("dotfiles"), &store);
    led(&case.home().join("bin"), Path::new("dotfiles/bin"));
    led(&store.join("bin/ssh"), Path::new("../bin/connect"));
    for name in ["gitconfig", "more.config"] {
        let link = match name {
            "gitconfig" => case.home().join(".gitconfig"),
            _ => case.home().join(name),
        };
        led(&link, &Path::new("dotfiles").join(name));
    }
    fs::rename(store.join("bin/far"), case.home().join("bin/far")).unwrap();
    assert_eq!(case.reaches("fetch").0.unwrap().code, 0);
}

#[test]
fn a_file_an_agent_writes_does_not_choose_which_settings_are_read() {
    let case = Case::following();
    let own = case.home().join("own.config");
    fs::rename(case.home().join(".gitconfig"), &own).unwrap();
    case.write(
        "chosen.config",
        format!("[include]\n\tpath = {}\n", own.display()),
    );
    let chosen = case.project.join("chosen.config");
    led(&case.home().join(".gitconfig"), &chosen);
    let left = case.reaches("fetch");
    case.refuses(left);

    case.write("chosen.config", "[user]\n\tname = o\n");
    fs::create_dir_all(case.home().join(".config/git")).unwrap();
    fs::rename(&own, case.home().join(".config/git/config")).unwrap();
    assert_eq!(case.reaches("fetch").0.unwrap().code, 0);
}

#[test]
fn reading_the_settings_writes_nothing_they_ask_for() {
    let case = Case::following();
    let traced = case.home().join("traced");
    let trace = ["normalTarget", "eventTarget", "perfTarget"]
        .map(|name| format!("\t{name} = {}\n", traced.display()))
        .concat();
    case.write("trace.config", format!("[trace2]\n{trace}"));
    let file = case.project.join("trace.config");
    case.settings(&format!("[include]\n\tpath = {}\n", file.display()));
    let _either = case.reaches("fetch");
    assert!(!traced.exists());
}

#[test]
fn the_settings_of_ssh_itself_are_not_read_from_a_place_an_agent_writes() {
    let case = Case::following();
    fs::create_dir(case.home().join(".ssh")).unwrap();
    led(
        &case.home().join(".ssh/config"),
        &case.project.join("ssh_config"),
    );
    let left = case.reaches("fetch");
    case.refuses(left);

    let own = case.home().join("ssh_config");
    fs::write(&own, "").unwrap();
    led(&case.home().join(".ssh/config"), &own);
    assert_eq!(case.reaches("fetch").0.unwrap().code, 0);
}

#[test]
fn a_program_found_by_name_through_a_link_into_the_project_is_not_used() {
    let case = Case::following();
    let (looked, further) = (case.home().join("bin"), case.home().join("more/bin"));
    fs::create_dir_all(&looked).unwrap();
    case.planted(&further);
    let trust = Trust {
        theirs: vec![case.project.clone()],
        open: Box::new(|_| false),
        home: case.home(),
        looked_in: vec![looked.clone(), further],
        known: RefCell::default(),
        all_ssh: None,
    };
    let one = |key: &str, value: &str| Found {
        file: case.home().join(".gitconfig"),
        key: key.into(),
        value: Some(value.into()),
    };
    let settings = [
        ("core.sshcommand", "ssh -o IdentitiesOnly=yes", "ssh"),
        ("credential.helper", "own --all", "git-credential-own"),
        ("credential.helper", "!own --all", "own"),
        ("core.sshcommand", "ssh -o ProxyCommand=own", "own"),
        ("core.sshcommand", "ssh -oProxyCommand=own", "own"),
        ("core.sshcommand", "ssh -o 'ProxyCommand own -a'", "own"),
        ("core.sshcommand", "ssh -o 'ProxyCommand=\"own\" -a'", "own"),
        ("core.sshcommand", "ssh -o KnownHostsCommand=own", "own"),
        (
            "core.sshcommand",
            "ssh -o 'ProxyCommand own</dev/null'",
            "own",
        ),
        ("core.sshcommand", "ssh -o LocalCommand='exec own'", "own"),
        ("credential.helper", "!sh -c 'KEY=1 own'", "own"),
    ];
    let taken = |key: &str, value: &str| {
        let sign_in = kept(vec![one(key, value)], &trust)?;
        sign_in.fits(&address("https://a.invalid/x.git")?)
    };
    for (key, value, name) in settings {
        taken(key, value).expect(name);
        unasked(&trust, "ssh://a.invalid/x").unwrap();
        led(&looked.join(name), &case.project.join("theirs"));
        let refused = taken(key, value).expect_err(name);
        assert!(refused.contains("an agent may change it"), "{refused}");
        assert_eq!(unasked(&trust, "ssh://a.invalid/x").is_err(), name == "ssh");
        unasked(&trust, "https://a.invalid/x").unwrap();
        fs::remove_file(looked.join(name)).unwrap();
    }
    led(&case.home().join(".netrc"), &case.project.join("netrc"));
    let refused = unasked(&trust, "https://a.invalid/x").unwrap_err();
    assert!(
        refused.starts_with("Your file `~/.netrc` is in"),
        "{refused}"
    );
}

/// Gives a file a second name in the project, then makes it one of its own again.
fn doubled(case: &Case, file: &Path, refused: &dyn Fn() -> String) {
    let second = case.project.join("second");
    fs::hard_link(file, &second).unwrap();
    let said = refused();
    let name = file.strip_prefix(case.home()).unwrap().display();
    assert!(said.contains(&format!("`~/{name}`")), "{said}");
    assert!(said.contains("a second name"), "{said}");
    assert!(!case.went_out());
    fs::copy(file, case.home().join("copy")).unwrap();
    fs::rename(case.home().join("copy"), file).unwrap();
    fs::remove_file(second).unwrap();
}

#[test]
fn a_settings_file_with_a_second_name_is_not_used() {
    let case = Case::following();
    let ssh = case.home().join(".ssh");
    fs::create_dir(&ssh).unwrap();
    case.settings("[include]\n\tpath = ~/more\n");
    fs::write(case.home().join("more"), "[http]\n\tversion = HTTP/1.1\n").unwrap();
    fs::write(ssh.join("config"), "Include own\n").unwrap();
    fs::write(ssh.join("own"), "User o\n").unwrap();
    for name in [".gitconfig", "more", ".ssh/config", ".ssh/own"] {
        let refused = || case.reaches("fetch").0.expect_err(name);
        doubled(&case, &case.home().join(name), &refused);
    }
    assert_eq!(case.reaches("fetch").0.unwrap().code, 0);

    fs::remove_file(case.home().join("ssh.log")).unwrap();
    fs::write(case.home().join(".netrc"), "").unwrap();
    let trust = Trust {
        theirs: vec![case.project.clone()],
        open: Box::new(|_| false),
        home: case.home(),
        looked_in: Vec::new(),
        known: RefCell::default(),
        all_ssh: None,
    };
    let refused = || unasked(&trust, "https://a.invalid/x").unwrap_err();
    doubled(&case, &case.home().join(".netrc"), &refused);
    unasked(&trust, "https://a.invalid/x").unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn a_settings_file_that_only_the_system_can_change_may_have_more_names() {
    use std::os::unix::fs::MetadataExt as _;

    let shared = Path::new("/usr/bin/git");
    assert!(fs::metadata(shared).unwrap().nlink() > 1);
    let trust = Trust {
        theirs: Vec::new(),
        open: Box::new(|_| false),
        home: "/home/o".into(),
        looked_in: Vec::new(),
        known: RefCell::default(),
        all_ssh: None,
    };
    let found = Found {
        file: shared.into(),
        key: "http.version".into(),
        value: Some("HTTP/1.1".into()),
    };
    kept(vec![found], &trust).unwrap();
}
