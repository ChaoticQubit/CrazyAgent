//! A project published through the worker: the real plugin, the real confined git and push,
//! and a stand-in GitHub on this computer whose API and git server share their repositories.

use kernel_common::names::ENGINE_DATABASE;
use sdk::generated::github::{Plan, Publish, RuleReport, RuleStanding, RuleState, Step};
use serde_json::json;

use super::*;
use crate::git_server_tests::{GitServer, Mode, TOKEN, basic, git, helper};
use crate::layout::{HostLayout, LayoutScope};

const OWNER_ID: u64 = 583_231;

/// GitHub's API over the bare repositories the git server serves.
struct Api {
    policy: Curl,
    served: PathBuf,
    made: Mutex<Vec<Value>>,
    asked: Arc<Mutex<Vec<String>>>,
    /// Whether the answer to the next request that makes a repository is lost.
    lose: Arc<AtomicBool>,
}

impl Api {
    fn answer(&self, line: &str, body: &str) -> (u16, String) {
        let mut made = self.made.lock().unwrap();
        if line == "POST user/repos" {
            let asked: Value = serde_json::from_str(body).unwrap();
            let full_name = format!("octocat/{}", asked["name"].as_str().unwrap());
            let bare = self.served.join(format!("{full_name}.git"));
            assert!(!bare.exists(), "a second repository");
            std::fs::create_dir_all(&bare).unwrap();
            git(&bare, &["init", "-q", "--bare", "-b", "main"]);
            made.push(json!({
                "full_name": full_name, "id": 9, "private": asked["private"],
                "description": asked["description"], "created_at": "2026-12-31T23:59:59Z",
                "default_branch": "main",
            }));
            return (201, made.last().unwrap().to_string());
        }
        let Some(path) = line.strip_prefix("GET repos/") else {
            return (403, r#"{"message":"Not here."}"#.into());
        };
        let name = path.split("/branches").next().unwrap();
        let found = made.iter().find(|one| one["full_name"] == name);
        match found {
            None => (404, "{}".into()),
            Some(_) if path.contains("/branches") => {
                let bare = self.served.join(format!("{name}.git"));
                let refs = git(&bare, &["for-each-ref", "--format=%(refname)"]);
                (200, json!(refs.lines().collect::<Vec<_>>()).to_string())
            }
            Some(one) => (200, one.to_string()),
        }
    }
}

impl Egress for Api {
    fn allows(
        &self,
        caller: &'static str,
        scheme: &str,
        host: &str,
        port: u16,
    ) -> Result<(), StoreError> {
        self.policy.allows(caller, scheme, host, port)
    }

    fn resolve(&self, _: &str, _: u16) -> Result<Vec<IpAddr>, StoreError> {
        Ok(vec![IpAddr::from([140, 82, 112, 3])])
    }

    fn send(&self, sealed: Sealed) -> Result<RawReply, StoreError> {
        let config = String::from_utf8_lossy(sealed.config()).into_owned();
        assert!(config.contains(TOKEN), "the kept token goes with it");
        let value = |name: &str| {
            let start = format!("{name} = \"");
            let line = config.lines().find_map(|line| line.strip_prefix(&start))?;
            let text = line.strip_suffix('"')?;
            Some(text.replace("\\\"", "\"").replace("\\\\", "\\"))
        };
        let url = value("url").expect("an address");
        let path = url.strip_prefix("https://api.github.com/").expect("GitHub");
        let method = value("request").unwrap_or_else(|| "GET".into());
        let line = format!("{method} {path}");
        self.asked.lock().unwrap().push(line.clone());
        let (status, body) = self.answer(&line, &value("data-raw").unwrap_or_default());
        if method == "POST" && self.lose.swap(false, Ordering::SeqCst) {
            return Err(StoreError::code("net_failed"));
        }
        Ok(RawReply {
            status,
            headers: Vec::new(),
            body: body.into_bytes(),
        })
    }
}

struct Publishing {
    folder: PathBuf,
    layout: HostLayout,
    worker: Worker,
    server: GitServer,
    asked: Arc<Mutex<Vec<String>>>,
    lose: Arc<AtomicBool>,
    project: String,
    _dir: tempfile::TempDir,
}

/// The kept secrets of a host that hands git a helper of the test's own.
struct Kept {
    items: Arc<Items>,
    helper: String,
}

impl Store for Kept {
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

impl Publishing {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let folder = root.join("projects/shop");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir(&home).unwrap();
        let layout =
            HostLayout::from_env(|name| (name == "HOME").then(|| home.clone().into_os_string()))
                .unwrap();
        layout.prepare().unwrap();
        let state = layout.state_root().to_path_buf();
        if !state.join(ENGINE_DATABASE).exists() {
            std::fs::write(state.join(ENGINE_DATABASE), b"").unwrap();
        }

        let mut db = store::open(&state).unwrap();
        let tx = db.transaction().unwrap();
        kernel_storage::fs_home::home::set_home(&tx, &root.join("projects")).unwrap();
        tx.commit().unwrap();
        let serving = Arc::new(Serving::new());
        let (entered, _) = channel();
        let (_, released) = channel();
        let items = Arc::new(Items {
            held: Mutex::default(),
            hung: AtomicBool::new(false),
            entered: Mutex::new(entered),
            release: Mutex::new(released),
            writes: Mutex::default(),
        });
        let dispatch = host(&state, &serving, &items);
        let adopted = dispatch.call(
            "projects-ui",
            Phase::Act,
            "projects.adopt",
            br#"{"folder":"shop"}"#,
            None,
        );
        let adopted: Value = serde_json::from_slice(&adopted).unwrap();
        let project = adopted["output"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{adopted}"))
            .to_owned();

        let served = root.join("served");
        let server = GitServer::start(&served);
        let asked = Arc::default();
        let lose = Arc::new(AtomicBool::new(false));
        let mut security = Security::new(&state);
        security.use_egress(Box::new(Api {
            policy: Curl::with_hosts(&BUNDLED_HOSTS),
            served,
            made: Mutex::default(),
            asked: Arc::clone(&asked),
            lose: Arc::clone(&lose),
        }));
        security.use_store(Arc::new(Kept {
            items,
            helper: helper(&root),
        }) as _);
        crate::daemon::dispatch::lend(&security, |secrets, _| {
            let token = SecretString::new(TOKEN.as_bytes().to_vec()).unwrap();
            let hosts = ["api.github.com".to_owned(), server.host()];
            secrets.0.keep("github", "token", &token, &hosts).unwrap();
        });
        let web = server.web();
        let worker = Worker::new(
            &state,
            store::open(&state).unwrap(),
            bundled_grants(),
            &serving,
            Arc::new(security),
        )
        .cloning_with(Box::new(move |state_root, home| {
            let mut setup = Setup::github(state_root, home);
            setup.web = web.clone();
            setup.git = Box::new(|| Some(vec!["/usr/bin/git".into()]));
            setup
        }));
        let case = Self {
            folder,
            layout,
            worker,
            server,
            asked,
            lose,
            project,
            _dir: dir,
        };
        let account = json!({
            "login": "octocat", "user_id": OWNER_ID, "method": "device",
            "scopes": ["repo", "workflow"],
        });
        case.write(|host| host.storage_put("account".into(), account.to_string().into_bytes()));
        case
    }

    fn write<T>(&self, call: impl FnOnce(&dyn sdk::Host) -> Result<T, sdk::Refusal>) -> T {
        super::super::write(&self.worker.parts(), &github::TAKE, call).expect("a write")
    }

    fn shown(&self) -> Publish {
        let project = self.project.clone();
        self.write(|host| GITHUB.publish(host, super::super::HOST_CALLER, project))
    }

    fn rules(&self) -> RuleReport {
        let project = self.project.clone();
        self.write(|host| GITHUB.rules(host, super::super::HOST_CALLER, project))
    }

    fn start(&self) {
        let plan = Plan {
            owner: "octocat".into(),
            name: "shop".into(),
            description: "A shop".into(),
            is_private: true,
            docs: false,
        };
        let project = self.project.clone();
        self.write(|host| GITHUB.publish_start(host, super::super::HOST_CALLER, project, plan));
    }

    fn approve(&self) {
        let shown = self.shown();
        assert!(shown.ready, "{shown:?}");
        let plan = shown.plan.expect("a plan");
        self.write(|host| {
            GITHUB.publish_approve(
                host,
                super::super::HOST_CALLER,
                self.project.clone(),
                shown.account.expect("an account"),
                format!("{}/{}", plan.owner, plan.name),
                plan.is_private,
                plan.description,
                plan.docs,
                shown.sends,
                shown.older,
                shown.older_count,
                shown.lines,
            )
        });
    }

    fn go_on(&self) {
        let project = self.project.clone();
        self.write(|host| GITHUB.publish_continue(host, super::super::HOST_CALLER, project));
    }

    /// Runs every waiting step. Output: where the publish stands and why it stopped.
    fn drain(&self) -> (Step, Option<String>) {
        let _scope = LayoutScope::enter(&self.layout);
        for _ in 0..12 {
            self.worker.pass(&|| 1_798_761_599_000).expect("a pass");
            let shown = self.shown();
            if !shown.busy {
                return (shown.step, shown.stopped);
            }
        }
        panic!("the publish never settles");
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.folder, args)
    }

    fn remote(&self, args: &[&str]) -> String {
        let bare = self.layout.state_root().ancestors().find_map(|at| {
            let bare = at.join("served/octocat/shop.git");
            bare.exists().then_some(bare)
        });
        git(&bare.expect("the repository"), args)
    }

    fn write_file(&self, path: &str, text: &str) {
        let at = self.folder.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }
}

/// Every place under a folder that holds a text, git's packed objects aside.
fn holding(folder: &Path, text: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(at) = pending.pop() {
        for entry in std::fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            let kind = std::fs::symlink_metadata(&path).unwrap();
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                let bytes = std::fs::read(&path).unwrap();
                if bytes
                    .windows(text.len())
                    .any(|part| part == text.as_bytes())
                {
                    found.push(path);
                }
            }
        }
    }
    found
}

#[test]
fn a_folder_with_no_git_is_published_as_one_checked_commit() {
    let case = Publishing::new();
    case.write_file("app.txt", "hello\n");
    case.write_file(".env", "SECRET=1\n");
    case.write_file(".crazyagent/state", "own\n");
    case.write_file("Cargo.toml", "[package]\n");
    case.write_file("target/out", "built\n");
    case.start();
    assert_eq!(case.drain(), (Step::Lines, None));
    assert!(!case.folder.join(".git").exists() && !case.folder.join(".gitignore").exists());
    case.approve();
    assert_eq!(case.drain(), (Step::Done, None));
    let files = case.remote(&["ls-tree", "-r", "--name-only", "main"]);
    let files: Vec<&str> = files.lines().collect();
    assert_eq!(
        files,
        [
            ".github/dependabot.yml",
            ".gitignore",
            "Cargo.toml",
            "SECURITY.md",
            "app.txt"
        ]
    );
    assert_eq!(case.remote(&["rev-list", "--count", "--all"]), "1");
    let who = case.remote(&["log", "-1", "--format=%an %ae", "main"]);
    assert_eq!(
        who,
        format!("octocat {OWNER_ID}+octocat@users.noreply.github.com")
    );
    assert_eq!(
        case.git(&["rev-parse", "HEAD"]),
        case.remote(&["rev-parse", "main"])
    );
    assert_eq!(
        case.git(&["config", "remote.origin.url"]),
        "https://github.com/octocat/shop.git"
    );
    assert!(case.git(&["status", "--porcelain"]).is_empty());
    let asked = case.asked.lock().unwrap().clone();
    let get = "GET repos/octocat/shop";
    assert_eq!(asked[..3], [get, "POST user/repos", get]);
    let set = "PUT repos/octocat/shop/vulnerability-alerts";
    assert!(asked.iter().any(|line| line == set));
    let alerts = |one: &RuleState| one.rule == "dependabot_alerts";
    let rules = case.rules();
    let alerts = rules.rules.into_iter().find(alerts).expect("the rule");
    assert_eq!(alerts.on, Some(false));
    assert_eq!(alerts.state, RuleStanding::Refused);
    assert_eq!(alerts.message.as_deref(), Some("Not here."));
    assert!(holding(&case.folder, TOKEN).is_empty());
    assert!(holding(case.layout.state_root(), TOKEN).is_empty());
    assert!(!case.server.processes().contains(TOKEN));
}

/// A project with one commit, a second branch and a config that would lead git elsewhere.
fn hostile() -> (Publishing, String) {
    let case = Publishing::new();
    case.git(&["init", "-q", "-b", "main"]);
    case.write_file("app.txt", "hello\n");
    case.git(&["add", "app.txt"]);
    case.git(&["commit", "-q", "-m", "one"]);
    case.git(&["checkout", "-q", "-b", "side"]);
    case.write_file("side.txt", "not sent\n");
    case.git(&["add", "side.txt"]);
    case.git(&["commit", "-q", "-m", "side"]);
    let side = case.git(&["rev-parse", "HEAD"]);
    case.git(&["checkout", "-q", "main"]);
    let marker = case.folder.parent().unwrap().join("ran");
    let run = format!("!touch '{}'", marker.display());
    let web = case.server.web().to_string();
    for (name, value) in [
        ("url.http://127.0.0.1:9/.insteadOf", web.as_str()),
        ("url.http://127.0.0.1:9/.pushInsteadOf", web.as_str()),
        ("http.proxy", "http://127.0.0.1:9"),
        ("credential.helper", run.as_str()),
        ("core.askPass", run.as_str()),
    ] {
        case.git(&["config", name, value]);
    }
    case.write_file(
        ".git/hooks/pre-push",
        &format!("#!/bin/sh\n{}\n", &run[1..]),
    );
    let hook = case.folder.join(".git/hooks/pre-push");
    std::fs::set_permissions(hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    (case, side)
}

#[test]
fn the_project_s_own_git_settings_never_meet_the_push_and_other_branches_stay_home() {
    let (case, side) = hostile();
    case.start();
    assert_eq!(case.drain(), (Step::Lines, None));
    case.approve();
    assert_eq!(case.drain(), (Step::Done, None));
    let refs = case.remote(&["for-each-ref", "--format=%(refname)"]);
    assert_eq!(refs, "refs/heads/main");
    let every = ["cat-file", "--batch-all-objects", "--batch-check"];
    assert!(!case.remote(&every).contains(&side));
    assert!(!case.folder.parent().unwrap().join("ran").exists());
    assert!(
        case.server
            .asked()
            .iter()
            .any(|one| one.auth == Some(basic()))
    );
}

#[test]
fn a_project_changed_between_the_check_and_the_push_sends_what_was_checked() {
    let (case, _) = hostile();
    case.start();
    case.drain();
    case.approve();
    case.server.answers(Mode::DropAsked);
    assert_eq!(
        case.drain(),
        (Step::Created, Some("github_push_failed".into()))
    );
    let shown = case.shown();
    assert_eq!(shown.full_name.as_deref(), Some("octocat/shop"));
    let checked = case.git(&["rev-parse", "HEAD"]);
    case.write_file("app.txt", "swapped\n");
    case.git(&["commit", "-q", "-a", "--amend", "-m", "swapped"]);
    std::fs::remove_dir_all(case.folder.join(".git/objects")).unwrap();
    std::fs::create_dir(case.folder.join(".git/objects")).unwrap();
    case.server.answers(Mode::Serve);
    case.go_on();
    let (step, _) = case.drain();
    assert_eq!(step, Step::Done);
    assert_eq!(case.remote(&["rev-parse", "main"]), checked);
    assert_eq!(case.remote(&["show", "main:app.txt"]), "hello");
}

#[test]
fn a_lost_answer_and_a_host_that_stopped_make_one_repository() {
    let (case, _) = hostile();
    case.start();
    case.drain();
    case.approve();
    case.lose.store(true, Ordering::SeqCst);
    assert_eq!(
        case.drain(),
        (Step::Creating, Some("github_unreachable".into()))
    );
    case.go_on();
    let taken = case.write(|host| GITHUB.take(host, super::super::HOST_CALLER, 0));
    {
        let _scope = LayoutScope::enter(&case.layout);
        case.worker.run(taken.expect("a step")).expect("it runs");
    }
    assert_eq!(
        case.drain(),
        (Step::Creating, Some("github_publish_stopped".into()))
    );
    case.go_on();
    assert_eq!(case.drain(), (Step::Done, None));
    let posts = case.asked.lock().unwrap().clone();
    let posts = posts
        .iter()
        .filter(|line| *line == "POST user/repos")
        .count();
    assert_eq!(posts, 1);
}

#[test]
fn a_publish_given_up_leaves_no_kept_commit_and_the_next_one_gets_through() {
    let (case, _) = hostile();
    case.start();
    case.drain();
    case.approve();
    case.server.answers(Mode::DropAsked);
    let stopped = Some("github_push_failed".into());
    assert_eq!(case.drain(), (Step::Created, stopped));
    let pushes = case
        .layout
        .state_root()
        .join(crate::git_remote::push::PUSHES);
    let kept = || {
        std::fs::read_dir(&pushes)
            .expect("the kept commits")
            .count()
    };
    assert_eq!(kept(), 1);
    let project = case.project.clone();
    case.write(|host| GITHUB.publish_discard(host, super::super::HOST_CALLER, project));
    assert_eq!(case.shown().left.as_deref(), Some("octocat/shop"));
    assert_eq!(kept(), 1);
    case.drain();
    assert_eq!(kept(), 0);
    case.server.answers(Mode::Serve);
    case.start();
    assert_eq!(case.drain(), (Step::Lines, None));
}
