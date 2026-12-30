use std::time::Duration;

use super::*;
use crate::git_remote::push::{CONFIG, store_of};
use crate::git_server_tests::{GitServer, Mode, TOKEN, basic, git, helper};

/// A secret store that hands git a helper of the test's own.
struct WithHelper {
    items: Items,
    helper: String,
}

impl Store for WithHelper {
    fn put(
        &self,
        service: &str,
        name: &str,
        secret: &SecretString,
    ) -> Result<SecretRef, StoreError> {
        self.items.put(service, name, secret)
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        self.items.get(found)
    }

    fn delete(&self, found: &SecretRef) -> Result<(), StoreError> {
        self.items.delete(found)
    }

    fn git_credential_helper(&self, _: &SecretRef, _: &str) -> Result<String, StoreError> {
        Ok(self.helper.clone())
    }
}

/// A kept commit, a server with an empty repository for it and a secret store.
struct Pushing {
    rig: Rig,
    store: WithHelper,
    server: GitServer,
    bare: PathBuf,
    commit: String,
    limits: Limits,
    stopping: bool,
}

impl Pushing {
    fn new() -> Self {
        let rig = Rig::new();
        let server = GitServer::start(&rig.root.join("served"));
        let bare = server.make("octo/site");
        let commit = kept(&rig, "hello\n");
        let store = WithHelper {
            items: Items::default(),
            helper: helper(&rig.root),
        };
        Self {
            rig,
            store,
            server,
            bare,
            commit,
            limits: Limits::default(),
            stopping: false,
        }
    }

    fn push(&self, commit: &str, branch: &str) -> Result<(), String> {
        self.push_for(commit, branch, &[self.server.host()])
    }

    fn push_for(&self, commit: &str, branch: &str, hosts: &[String]) -> Result<(), String> {
        let rig = &self.rig;
        let secrets = Secrets::for_request(
            &self.store,
            "dev.crazyagent.unit",
            &rig.scopes,
            &rig.handles,
            None,
        );
        let token = SecretString::new(TOKEN.as_bytes().to_vec()).unwrap();
        let (id, _) = secrets.keep("github", "token", &token, hosts).unwrap();
        let setup = Setup {
            web: self.server.web(),
            git: Box::new(|| Some(vec!["/usr/bin/git".into()])),
            limits: self.limits,
            ..rig.setup(Cli::none())
        };
        let stopping = || self.stopping;
        let remote = GitRemote::new(&secrets, setup, &rig.installs, &stopping);
        let (commit, branch) = (commit.to_owned(), branch.to_owned());
        let token = Secret::from_kernel(id);
        remote
            .push(
                "github",
                "octo".into(),
                "site".into(),
                commit,
                branch,
                token,
            )
            .map_err(|refusal| match refusal {
                Refusal::Failed { code } => code,
                other => panic!("{other:?}"),
            })
    }

    fn refs(&self) -> String {
        git(
            &self.bare,
            &["for-each-ref", "--format=%(refname) %(objectname)"],
        )
    }

    fn left(&self) -> Vec<String> {
        std::fs::read_dir(self.rig.root.join("pushes"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }
}

/// Keeps a new commit whose one file holds `text`, as a checked publish leaves it.
fn kept(rig: &Rig, text: &str) -> String {
    let work = rig.root.join("work");
    if !work.exists() {
        std::fs::create_dir(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
    }
    std::fs::write(work.join("note.txt"), text).unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "one"]);
    let commit = git(&work, &["rev-parse", "HEAD"]);
    let place = store_of(&rig.root.join("pushes"), &commit);
    let shown = place.to_str().unwrap();
    git(&rig.root, &["clone", "-q", "--bare", "work", shown]);
    std::fs::write(place.join("config"), CONFIG).unwrap();
    let _ = std::fs::remove_dir_all(place.join("hooks"));
    commit
}

#[test]
fn a_push_sends_the_commit_and_the_token_shows_nowhere() {
    let case = Pushing::new();
    case.push(&case.commit, "main").unwrap();
    assert_eq!(case.refs(), format!("refs/heads/main {}", case.commit));
    let asked = case.server.asked();
    assert!(
        asked.iter().any(|one| one.auth == Some(basic())),
        "{asked:?}"
    );
    let processes = case.server.processes();
    assert!(processes.contains("push"), "git was not seen");
    assert!(processes.contains("GIT_CONFIG_NOSYSTEM=1"));
    for secret in [TOKEN, &basic()[6..]] {
        assert!(!processes.contains(secret), "the token shows in ps");
    }
    assert_eq!(case.left(), [format!("{}.git", case.commit)]);
}

#[test]
fn a_second_push_of_the_same_commit_is_done_already() {
    let case = Pushing::new();
    case.push(&case.commit, "feature/x").unwrap();
    case.push(&case.commit, "feature/x").unwrap();
    assert_eq!(case.refs(), format!("refs/heads/feature/x {}", case.commit));
}

#[test]
fn a_branch_that_holds_other_work_is_never_overwritten() {
    let case = Pushing::new();
    let other = case.rig.root.join("other");
    std::fs::create_dir(&other).unwrap();
    git(&other, &["init", "-q", "-b", "main"]);
    git(&other, &["commit", "-q", "--allow-empty", "-m", "theirs"]);
    git(
        &other,
        &["push", "-q", case.bare.to_str().unwrap(), "main:main"],
    );
    let before = case.refs();
    assert_eq!(
        case.push(&case.commit, "main"),
        Err("github_push_failed".into())
    );
    assert_eq!(case.refs(), before);
}

#[test]
fn a_redirect_takes_the_token_nowhere() {
    let case = Pushing::new();
    let other = GitServer::start(&case.rig.root.join("served"));
    case.server.answers(Mode::Redirect(other.web().to_string()));
    let hosts = [case.server.host(), other.host()];
    assert_eq!(
        case.push_for(&case.commit, "main", &hosts),
        Err("github_push_failed".into())
    );
    assert!(case.server.asked().iter().any(|one| one.auth.is_some()));
    assert!(other.asked().is_empty());
    assert_eq!(case.refs(), "");
}

#[test]
fn a_server_that_answers_badly_fails_the_push_and_the_next_one_goes() {
    for mode in [
        Mode::Garbage,
        Mode::Refuse,
        Mode::DropAsked,
        Mode::DropAnswer,
    ] {
        let case = Pushing::new();
        case.server.answers(mode.clone());
        assert_eq!(
            case.push(&case.commit, "main"),
            Err("github_push_failed".into()),
            "{mode:?}"
        );
        case.server.answers(Mode::Serve);
        case.push(&case.commit, "main").unwrap();
        assert_eq!(case.refs(), format!("refs/heads/main {}", case.commit));
    }
}

#[test]
fn a_silent_server_and_a_stop_cut_the_push_off() {
    let mut case = Pushing::new();
    case.limits.time = Duration::from_millis(1500);
    case.server.answers(Mode::Silent);
    assert_eq!(
        case.push(&case.commit, "main"),
        Err("github_push_timed_out".into())
    );
    case.stopping = true;
    assert_eq!(
        case.push(&case.commit, "main"),
        Err("github_push_stopped".into())
    );
    assert_eq!(case.rig.installs.running(), 0);
}

#[test]
fn a_token_kept_for_another_host_is_not_sent() {
    let case = Pushing::new();
    let done = case.push_for(&case.commit, "main", &["github.com".to_owned()]);
    assert_eq!(done, Err("github_not_signed_in".into()));
    assert!(case.server.asked().is_empty());
}

#[test]
fn a_store_that_is_not_as_it_was_made_is_not_pushed() {
    let case = Pushing::new();
    let missing = "0".repeat(40);
    assert_eq!(
        case.push(&missing, "main"),
        Err("github_push_commit_not_kept".into())
    );
    let store = store_of(&case.rig.root.join("pushes"), &case.commit);
    for (file, text) in [
        ("config", "[http]\n\tproxy = http://127.0.0.1:9\n"),
        ("objects/info/alternates", "/tmp\n"),
        ("hooks/pre-push", "#!/bin/sh\n"),
    ] {
        let at = store.join(file);
        let before = std::fs::read(&at).ok();
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(&at, text).unwrap();
        assert_eq!(
            case.push(&case.commit, "main"),
            Err("github_push_commit_not_kept".into()),
            "{file}"
        );
        match before {
            Some(before) => std::fs::write(&at, before).unwrap(),
            None => std::fs::remove_file(&at).unwrap(),
        }
    }
    assert!(case.server.asked().is_empty());
}

#[test]
fn a_commit_or_branch_that_reads_as_more_is_refused_before_any_git() {
    let case = Pushing::new();
    for (commit, branch) in [
        ("main", "main"),
        ("../../etc", "main"),
        (&case.commit[..12], "main"),
        (case.commit.as_str(), "+main"),
        (case.commit.as_str(), "a b"),
        (case.commit.as_str(), "a:b"),
        (case.commit.as_str(), "-f"),
        (case.commit.as_str(), "a//b"),
        (case.commit.as_str(), ""),
    ] {
        let done = case.push(commit, branch);
        match branch {
            "+main" => assert_eq!(done, Ok(())),
            _ => assert_eq!(done, Err("github_push_commit_invalid".into()), "{branch}"),
        }
    }
    assert_eq!(case.refs(), format!("refs/heads/+main {}", case.commit));
}

#[test]
fn a_start_removes_what_a_push_left_and_keeps_a_commit_ready_to_go() {
    let case = Pushing::new();
    let pushes = case.rig.root.join("pushes");
    std::fs::create_dir(pushes.join("0011223344556677.making")).unwrap();
    let old = kept(&case.rig, "older\n");
    let place = store_of(&pushes, &old);
    let then = std::time::SystemTime::now() - Duration::from_secs(15 * 24 * 60 * 60);
    std::fs::File::open(&place)
        .unwrap()
        .set_modified(then)
        .unwrap();
    let others = ["notes", "notes.making", "0011.git"].map(|name| pushes.join(name));
    for other in &others {
        std::fs::create_dir(other).unwrap();
        let open = std::fs::File::open(other).unwrap();
        open.set_modified(then).unwrap();
    }
    crate::git_remote::push::sweep(&pushes);
    for other in &others {
        std::fs::remove_dir(other).expect("it stayed, since the host made no such name");
    }
    assert_eq!(case.left(), [format!("{}.git", case.commit)]);
}
