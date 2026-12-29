//! A stand-in GitHub, project and storage for this plugin's tests.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::git_publish::{Committed, Local, Scan};
use sdk::json::{self, Json};
use sdk::net::{self, Method};
use sdk::secrets::Secret;

use crate::account::{Account, Kernel, number, text_of};
use crate::publish::{Files, Publisher, flag};

pub(crate) const PROJECT: &str = "shop";
pub(crate) const HEAD: &str = "1111111111111111111111111111111111111111";
pub(crate) const COMMIT: &str = "2222222222222222222222222222222222222222";
pub(crate) const NOW_MS: u64 = 1_798_761_599_000;
const NOW: &str = "2026-12-31T23:59:59Z";

#[derive(Clone)]
pub(crate) struct Repo {
    pub(crate) full_name: String,
    pub(crate) id: u64,
    pub(crate) is_private: bool,
    pub(crate) description: String,
    pub(crate) created_at: String,
    pub(crate) branches: Vec<String>,
}

/// What goes wrong with one request, by its method and the end of its path.
#[derive(Clone)]
pub(crate) enum Fault {
    /// GitHub answers this and does nothing.
    Says(u16, &'static str),
    /// GitHub does it and the answer is lost.
    LostAfter,
    /// Nothing reaches GitHub.
    Lost,
    /// GitHub does it and answers this.
    Answers(u16, &'static str),
}

pub(crate) struct Fake {
    pub(crate) rows: BTreeMap<String, Vec<u8>>,
    pub(crate) repos: Vec<Repo>,
    pub(crate) faults: Vec<(Method, &'static str, Fault)>,
    pub(crate) asked: Vec<(Method, String, Option<Json>)>,
    pub(crate) local: Local,
    pub(crate) scan: Scan,
    /// The codes the next commits refuse with.
    pub(crate) commit_refusals: Vec<&'static str>,
    pub(crate) push_refusals: Vec<&'static str>,
    pub(crate) prepared: Vec<(String, bool, Files)>,
    pub(crate) committed: Vec<(Vec<String>, Option<String>, u32)>,
    pub(crate) workflows: bool,
    pub(crate) attached: Vec<String>,
    pub(crate) origin: bool,
    /// The memberships GitHub lists, page by page.
    pub(crate) orgs: Vec<Vec<Json>>,
}

impl Fake {
    pub(crate) fn new() -> Fake {
        let mut fake = Fake {
            rows: BTreeMap::new(),
            repos: Vec::new(),
            faults: Vec::new(),
            asked: Vec::new(),
            local: Local {
                repository: true,
                history: true,
                branch: Some("main".into()),
                remote: None,
                gitignore: b"*.pem\n".to_vec(),
                workflows: false,
                head: Some(HEAD.into()),
                commits: 3,
                files: vec!["app.txt".into()],
                file_count: Some(1),
                ecosystems: vec!["cargo".into()],
            },
            scan: Scan {
                findings: Vec::new(),
                more: false,
                head: Some(HEAD.into()),
                older: Vec::new(),
                older_count: 0,
            },
            commit_refusals: Vec::new(),
            push_refusals: Vec::new(),
            prepared: Vec::new(),
            committed: Vec::new(),
            workflows: false,
            attached: Vec::new(),
            origin: true,
            orgs: Vec::new(),
        };
        fake.sign_in("octo", 7, &["repo", "workflow"]);
        fake
    }

    /// A project with files and no commit.
    pub(crate) fn without_history() -> Fake {
        let mut fake = Fake::new();
        fake.local.history = false;
        fake.local.head = None;
        fake.local.commits = 0;
        fake
    }

    pub(crate) fn sign_in(&mut self, login: &str, user_id: u64, scopes: &[&str]) {
        let value = Json::object([
            ("login", Json::text(login)),
            ("user_id", number(user_id)),
            (
                "scopes",
                Json::list(scopes.iter().map(|scope| Json::text(scope))),
            ),
            ("method", Json::text("device")),
        ]);
        self.rows.insert("account".into(), value.write());
    }

    pub(crate) fn fault(&mut self, method: Method, end: &'static str, fault: Fault) {
        self.faults.push((method, end, fault));
    }

    pub(crate) fn posts(&self) -> usize {
        self.asked
            .iter()
            .filter(|(method, ..)| *method == Method::Post)
            .count()
    }

    pub(crate) fn find_repo(&self, full_name: &str) -> Option<usize> {
        self.repos
            .iter()
            .position(|repo| repo.full_name.eq_ignore_ascii_case(full_name))
    }

    pub(crate) fn make(&mut self, full_name: &str, is_private: bool) -> &mut Repo {
        let id = 100 + self.repos.len() as u64;
        self.repos.push(Repo {
            full_name: full_name.into(),
            id,
            is_private,
            description: String::new(),
            created_at: NOW.into(),
            branches: Vec::new(),
        });
        self.repos.last_mut().unwrap()
    }

    pub(crate) fn body_of(repo: &Repo) -> String {
        let description = match repo.description.is_empty() {
            true => Json::null(),
            false => Json::text(&repo.description),
        };
        let value = Json::object([
            ("full_name", Json::text(&repo.full_name)),
            ("id", number(repo.id)),
            ("private", Json::bool(repo.is_private)),
            ("description", description),
            ("created_at", Json::text(&repo.created_at)),
        ]);
        String::from_utf8(value.write()).unwrap()
    }

    /// What GitHub does with a request that reaches it.
    pub(crate) fn github(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&Json>,
    ) -> (u16, String) {
        let taken =
            r#"{"errors":[{"field":"name","message":"name already exists on this account"}]}"#;
        if method == Method::Post {
            let owner = match path.strip_prefix("orgs/") {
                Some(rest) => rest.trim_end_matches("/repos").to_string(),
                None => "octo".into(),
            };
            let body = body.expect("what to make");
            let full_name = format!("{owner}/{}", text_of(body, "name"));
            if self.find_repo(&full_name).is_some() {
                return (422, taken.into());
            }
            let description = text_of(body, "description");
            let repo = self.make(&full_name, flag(body, "private"));
            repo.description = description;
            return (201, Fake::body_of(repo));
        }
        if let Some((_, page)) = path.split_once("memberships/orgs?") {
            let page = page.rsplit('=').next().unwrap().parse::<usize>().unwrap();
            let listed = self.orgs.get(page - 1).cloned().unwrap_or_default();
            return (200, String::from_utf8(Json::list(listed).write()).unwrap());
        }
        let path = path.strip_prefix("repos/").unwrap_or(path);
        let (name, branches) = match path.split_once("/branches") {
            Some((name, _)) => (name, true),
            None => (path, false),
        };
        match self.find_repo(name) {
            None => (404, r#"{"message":"Not Found"}"#.into()),
            Some(at) if branches => {
                let names = self.repos[at].branches.iter().map(|name| Json::text(name));
                (200, String::from_utf8(Json::list(names).write()).unwrap())
            }
            Some(at) => (200, Fake::body_of(&self.repos[at])),
        }
    }
}

impl Kernel for Fake {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        Ok(self.rows.get(key).cloned())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        assert!(value.len() <= 32_768, "{key} is over one storage value");
        assert!(key.len() <= 256, "{key} is over one storage key");
        self.rows.insert(key.to_string(), value);
        Ok(())
    }

    fn remove(&mut self, key: &str) -> Result<(), Refusal> {
        self.rows.remove(key);
        Ok(())
    }

    fn put_from_owner(&mut self, _: &str) -> Result<Secret, Refusal> {
        unreachable!("a publish stores no secret")
    }

    fn find(&mut self, _: &str) -> Result<Option<Secret>, Refusal> {
        Ok(Some(Secret::from_kernel(7)))
    }

    fn forget(&mut self, _: Secret) -> Result<(), Refusal> {
        unreachable!("a publish deletes no secret")
    }

    fn request(&mut self, request: net::Request) -> Result<net::Reply, Refusal> {
        assert!(request.bearer.is_some() && request.capture.is_empty());
        let path = request.url.strip_prefix("https://api.github.com/");
        let path = path.expect("only GitHub's own address").to_string();
        let body = request.json.map(|body| json::read(&body).unwrap());
        self.asked
            .push((request.method, path.clone(), body.clone()));
        let at = self
            .faults
            .iter()
            .position(|(method, end, _)| *method == request.method && path.ends_with(end));
        let lost = || Refusal::Failed {
            code: "net_failed".into(),
        };
        let (status, body) = match at.map(|at| self.faults.remove(at).2) {
            None => self.github(request.method, &path, body.as_ref()),
            Some(Fault::Says(status, text)) => (status, text.into()),
            Some(Fault::Lost) => return Err(lost()),
            Some(Fault::LostAfter) => {
                self.github(request.method, &path, body.as_ref());
                return Err(lost());
            }
            Some(Fault::Answers(status, text)) => {
                self.github(request.method, &path, body.as_ref());
                (status, text.into())
            }
        };
        Ok(net::Reply {
            status,
            headers: Vec::new(),
            body: body.into_bytes(),
            captured: Vec::new(),
        })
    }

    fn changed(&mut self) -> Result<(), Refusal> {
        Ok(())
    }
}

fn refusal(codes: &mut Vec<&'static str>) -> Result<(), Refusal> {
    match codes.is_empty() {
        true => Ok(()),
        false => Err(Refusal::Failed {
            code: codes.remove(0).into(),
        }),
    }
}

impl Publisher for Fake {
    fn inspect(&mut self, project: &str, _: bool) -> Result<Local, Refusal> {
        assert_eq!(project, PROJECT);
        Ok(self.local.clone())
    }

    fn scan(&mut self, _: &str, _: &[String], _: bool) -> Result<Scan, Refusal> {
        Ok(self.scan.clone())
    }

    fn prepare(
        &mut self,
        _: &str,
        lines: &str,
        docs: bool,
        files: Files,
    ) -> Result<Vec<String>, Refusal> {
        self.prepared.push((lines.into(), docs, files));
        Ok(vec![".gitignore".into()])
    }

    fn commit(
        &mut self,
        _: &str,
        written: &[String],
        _: bool,
        (head, older): (Option<String>, u32),
        account: &Account,
    ) -> Result<Committed, Refusal> {
        assert_eq!((account.login.as_str(), account.user_id), ("octo", 7));
        refusal(&mut self.commit_refusals)?;
        self.committed.push((written.to_vec(), head, older));
        Ok(Committed {
            branch: "main".into(),
            commit: COMMIT.into(),
            workflows: self.workflows,
        })
    }

    fn push(
        &mut self,
        (owner, name): (&str, &str),
        commit: &str,
        branch: &str,
        _: Secret,
    ) -> Result<(), Refusal> {
        refusal(&mut self.push_refusals)?;
        let at = self
            .find_repo(&format!("{owner}/{name}"))
            .expect("a push goes to a repository that is there");
        let branch = format!("{branch} {commit}");
        if !self.repos[at].branches.contains(&branch) {
            self.repos[at].branches.push(branch);
        }
        Ok(())
    }

    fn attach(
        &mut self,
        project: &str,
        (owner, name): (&str, &str),
        branch: &str,
        commit: &str,
    ) -> Result<bool, Refusal> {
        self.attached
            .push(format!("{project} {owner}/{name} {branch} {commit}"));
        Ok(self.origin)
    }
}
