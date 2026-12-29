use super::*;
use crate::git_remote::push::{CONFIG, store_of};

const ORIGIN: &str = "https://github.com/octo/site.git";

impl Case {
    fn kept(&self, commit: &str) -> PathBuf {
        store_of(&self.layout.state_root().join("github-pushes"), commit)
    }

    /// Runs git in the kept repository of a commit and nowhere else.
    fn in_kept(&self, commit: &str, args: &[&str]) -> (bool, String) {
        let out = Command::new("/usr/bin/git")
            .args(args)
            .env("GIT_DIR", self.kept(commit))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(self.home())
            .output()
            .expect("git runs");
        let text = String::from_utf8_lossy(&out.stdout).trim_end().to_owned();
        (out.status.success(), text)
    }

    fn objects(&self, commit: &str) -> Vec<String> {
        let every = ["cat-file", "--batch-all-objects", "--batch-check"];
        let (ok, listed) = self.in_kept(commit, &every);
        assert!(ok);
        listed.lines().map(str::to_owned).collect()
    }

    pub(super) fn attach(&self, commit: &str) -> Result<bool, String> {
        self.attach_named("octo", "site", "main", commit)
    }

    fn attach_named(
        &self,
        owner: &str,
        name: &str,
        branch: &str,
        commit: &str,
    ) -> Result<bool, String> {
        self.with(|publish| {
            publish.attach(
                CALLER,
                PROJECT.into(),
                owner.into(),
                name.into(),
                branch.into(),
                commit.into(),
            )
        })
        .map_err(code)
    }

    pub(super) fn attach_through(
        &self,
        publish: &GitPublish<'_>,
        commit: &str,
    ) -> Result<bool, String> {
        let [owner, name, branch] = ["octo", "site", "main"].map(Into::into);
        publish
            .attach(CALLER, PROJECT.into(), owner, name, branch, commit.into())
            .map_err(code)
    }

    fn config(&self) -> String {
        fs::read_to_string(self.project.join(".git/config")).expect("a config")
    }
}

#[test]
fn a_commit_keeps_exactly_its_own_objects_for_the_push() {
    let case = Case::repository();
    case.write("app.txt", "one\n");
    case.git(&["add", "app.txt"]);
    case.git(&["commit", "-q", "-m", "one"]);
    case.git(&["branch", "side"]);
    case.git(&["checkout", "-q", "side"]);
    case.write("secret.txt", format!("key {}\n", token()));
    case.git(&["add", "secret.txt"]);
    case.git(&["commit", "-q", "-m", "not sent"]);
    let aside = case.git(&["rev-parse", "HEAD"]);
    case.git(&["checkout", "-q", "main"]);
    case.write("loose.txt", format!("key {}\n", token()));
    let loose = case.git(&["hash-object", "-w", "loose.txt"]);
    let before = case.head().expect("a commit");
    let commit = case.commit(&[]).expect("committed");
    assert_eq!(commit, before);
    let objects = case.objects(&commit);
    assert_eq!(objects.len(), 3, "{objects:?}");
    for other in [&aside, &loose] {
        assert!(!objects.iter().any(|line| line.starts_with(other.as_str())));
    }
    let store = case.kept(&commit);
    assert_eq!(fs::read_to_string(store.join("config")).unwrap(), CONFIG);
    assert!(!store.join("hooks").exists());
    assert!(!store.join("objects/info/alternates").exists());
    let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(store.clone()), 0o700);
    assert_eq!(mode(store.parent().unwrap().to_path_buf()), 0o700);
    assert!(case.in_kept(&commit, &["fsck", "--full"]).0);
}

#[test]
fn a_change_of_the_project_after_the_check_does_not_reach_what_is_kept() {
    let case = Case::repository();
    case.write(".gitignore", "*.log\n");
    case.write("app.txt", "one\n");
    let commit = case.commit(&[".gitignore"]).expect("committed");
    let before = case.objects(&commit);
    case.write("app.txt", format!("key {}\n", token()));
    case.git(&["add", "app.txt"]);
    case.git(&["commit", "-q", "--amend", "-m", "swapped"]);
    fs::write(
        case.project.join(".git/config"),
        "[core]\n\thooksPath = /x\n",
    )
    .unwrap();
    fs::remove_dir_all(case.project.join(".git/objects")).unwrap();
    assert_eq!(case.objects(&commit), before);
    let shown = case.in_kept(&commit, &["show", &format!("{commit}:app.txt")]);
    assert_eq!(shown, (true, "one".to_owned()));
}

#[test]
fn a_refused_commit_keeps_nothing() {
    let case = Case::repository();
    case.write("app.txt", format!("key {}\n", token()));
    let done = case.commit(&[]);
    assert_eq!(done, Err("github_publish_secret_found".into()));
    let pushes = case.layout.state_root().join("github-pushes");
    let left = fs::read_dir(pushes).map_or(0, |entries| entries.count());
    assert_eq!(left, 0);
}

#[test]
fn a_pushed_project_gets_its_origin_its_upstream_and_its_remote_branch() {
    let case = Case::repository();
    case.write("app.txt", "one\n");
    let commit = case.commit(&[]).expect("committed");
    case.git(&["config", "alias.kept", "status"]);
    let place = case.project.join(".git/config");
    fs::set_permissions(&place, fs::Permissions::from_mode(0o600)).expect("mode");
    assert_eq!(case.attach(&commit), Ok(true));
    for (name, value) in [
        ("remote.origin.url", ORIGIN),
        ("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"),
        ("branch.main.remote", "origin"),
        ("branch.main.merge", "refs/heads/main"),
        ("alias.kept", "status"),
    ] {
        assert_eq!(case.git(&["config", "--get-all", name]), value);
    }
    assert_eq!(case.git(&["rev-parse", "origin/main"]), commit);
    assert_eq!(
        case.git(&["status", "-sb"]).lines().next(),
        Some("## main...origin/main")
    );
    let mode = fs::metadata(&place).expect("a config").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(!case.kept(&commit).exists());
    let config = case.config();
    assert_eq!(case.attach(&commit), Ok(true));
    assert_eq!(case.config(), config);
}

#[test]
fn an_origin_of_another_place_and_an_upstream_are_left_as_they_are() {
    let case = Case::repository();
    case.write("app.txt", "one\n");
    let commit = case.commit(&[]).expect("committed");
    case.git(&["remote", "add", "origin", "https://example.invalid/x.git"]);
    let config = case.config();
    assert_eq!(case.attach(&commit), Ok(false));
    assert_eq!(case.config(), config);
    assert!(!case.project.join(".git/refs/remotes/origin").exists());

    case.git(&["remote", "remove", "origin"]);
    case.git(&["config", "branch.main.remote", "elsewhere"]);
    assert_eq!(case.attach(&commit), Ok(true));
    assert_eq!(
        case.git(&["config", "--get-all", "branch.main.remote"]),
        "elsewhere"
    );
}

#[test]
fn a_config_in_use_or_a_name_that_reads_as_more_changes_nothing() {
    let case = Case::repository();
    case.write("app.txt", "one\n");
    let commit = case.commit(&[]).expect("committed");
    let config = case.config();
    for (owner, name, branch, id) in [
        ("octo", "../x", "main", commit.as_str()),
        ("o\ncto", "site", "main", commit.as_str()),
        ("octo", "site", "a\nb", commit.as_str()),
        ("octo", "site", "../../x", commit.as_str()),
        ("octo", "site", "main", "HEAD"),
    ] {
        let done = case.attach_named(owner, name, branch, id);
        assert_eq!(done, Err("github_publish_origin_invalid".into()));
    }
    let lock = case.project.join(".git/config.lock");
    fs::write(&lock, "theirs").unwrap();
    let done = case.attach(&commit);
    assert_eq!(done, Err("github_publish_config_locked".into()));
    assert_eq!(fs::read_to_string(&lock).unwrap(), "theirs");
    assert_eq!(case.config(), config);
}

#[test]
fn the_config_is_locked_only_to_put_a_change_of_what_it_still_is() {
    let case = Case::repository();
    case.write("app.txt", "one\n");
    let commit = case.commit(&[]).expect("committed");
    let at = |now: &str| {
        if now == "computed" {
            case.git(&["config", "alias.mine", "status"]);
        }
    };
    let done = case.with_steps(&|| false, &at, |publish| {
        case.attach_through(publish, &commit)
    });
    assert_eq!(done, Err("github_publish_config_locked".into()));
    assert_eq!(case.git(&["config", "alias.mine"]), "status");
    assert!(!case.config().contains("origin"));
    assert_eq!(case.attach(&commit), Ok(true));
    assert_eq!(case.git(&["config", "alias.mine"]), "status");
}

#[test]
fn a_host_that_is_stopping_starts_no_change_of_the_config() {
    let case = Case::repository();
    case.write("app.txt", "one\n");
    let commit = case.commit(&[]).expect("committed");
    let config = case.config();
    let done = case.with(|publish| {
        publish.installs.close(|_| Ok(())).expect("closed");
        case.attach_through(publish, &commit)
    });
    assert_eq!(done, Err("github_publish_stopped".into()));
    assert_eq!(case.config(), config);
}

#[test]
fn a_kept_commit_is_dropped_alone_and_only_by_its_whole_id() {
    let case = Case::repository();
    case.write("app.txt", "one\n");
    let first = case.commit(&[]).expect("committed");
    case.write(".gitignore", "*.log\n");
    let second = case.commit(&[".gitignore"]).expect("committed");
    let drop = |commit: &str| {
        case.with(|publish| publish.drop(CALLER, commit.into()))
            .map_err(code)
    };
    for other in ["", "..", "HEAD", &first[..39]] {
        assert_eq!(drop(other), Err("github_publish_failed".into()));
    }
    assert!(case.kept(&first).exists());
    assert_eq!(drop(&first), Ok(()));
    assert_eq!(drop(&first), Ok(()));
    assert!(!case.kept(&first).exists());
    assert!(case.kept(&second).exists());
}
