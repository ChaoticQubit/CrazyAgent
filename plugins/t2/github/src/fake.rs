//! A stand-in GitHub, project and storage for this plugin's tests.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::git_publish::{Approved, Committed, Local, Prepared, Scan};
use sdk::json::{self, Json};
use sdk::net::{self, Method};
use sdk::secrets::Secret;

use crate::account::{Account, Kernel, number, text_of};
use crate::publish::{Files, Publisher, flag};

pub(crate) const PROJECT: &str = "shop";
pub(crate) const HEAD: &str = "1111111111111111111111111111111111111111";
pub(crate) const COMMIT: &str = "2222222222222222222222222222222222222222";
pub(crate) const SEEN: &str = "5ee05ee05ee05ee05ee05ee0";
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
    pub(crate) attach_refusals: Vec<&'static str>,
    pub(crate) prepared: Vec<(String, bool, Files)>,
    /// The digest each of those came with.
    pub(crate) seen: Vec<Option<String>>,
    pub(crate) prepare_refusals: Vec<&'static str>,
    /// The paths the next one writes.
    pub(crate) writes: Vec<&'static str>,
    pub(crate) committed: Vec<(Vec<String>, Option<String>, u32)>,
    pub(crate) workflows: bool,
    pub(crate) attached: Vec<String>,
    /// The commits whose copies were removed.
    pub(crate) dropped: Vec<String>,
    pub(crate) origin: bool,
    /// The memberships GitHub lists, page by page.
    pub(crate) orgs: Vec<Vec<Json>>,
    pub(crate) settings: Settings,
}

/// The settings GitHub keeps for a repository.
pub(crate) struct Settings {
    pub(crate) fields: BTreeMap<String, bool>,
    /// The fields an organization's policy holds.
    pub(crate) held: BTreeSet<&'static str>,
    pub(crate) features: BTreeMap<String, bool>,
    toggles: BTreeSet<String>,
    /// What was put at each address under `actions/` and `code-scanning/`.
    puts: BTreeMap<String, Json>,
    pub(crate) rulesets: Vec<Json>,
    next_id: u64,
    pub(crate) made_at: &'static str,
    pub(crate) workflows: u64,
    pub(crate) checks: Vec<String>,
    /// What every request that changes something is refused with.
    pub(crate) refuses: Option<&'static str>,
}

impl Settings {
    fn new() -> Settings {
        let read = |text: &str| json::read(text.as_bytes()).unwrap();
        let puts = [
            (
                "actions/permissions",
                r#"{"enabled":true,"allowed_actions":"all"}"#,
            ),
            (
                "actions/permissions/selected-actions",
                r#"{"github_owned_allowed":false,"verified_allowed":false,"patterns_allowed":[]}"#,
            ),
            (
                "actions/permissions/workflow",
                r#"{"default_workflow_permissions":"write","can_approve_pull_request_reviews":true}"#,
            ),
            (
                "actions/permissions/fork-pr-contributor-approval",
                r#"{"approval_policy":"first_time_contributors"}"#,
            ),
            (
                "code-scanning/default-setup",
                r#"{"state":"not-configured"}"#,
            ),
        ];
        let named = |names: &[&str], on| names.iter().map(|name| (name.to_string(), on)).collect();
        Settings {
            fields: named(
                &[
                    "has_issues",
                    "has_wiki",
                    "has_projects",
                    "allow_squash_merge",
                ],
                true,
            ),
            held: BTreeSet::new(),
            features: named(
                &["secret_scanning", "secret_scanning_push_protection"],
                false,
            ),
            toggles: BTreeSet::new(),
            puts: puts.map(|(at, text)| (at.into(), read(text))).into(),
            rulesets: Vec::new(),
            next_id: 40,
            made_at: NOW,
            workflows: 0,
            checks: Vec::new(),
            refuses: None,
        }
    }

    fn patch(&mut self, body: &Json) {
        for name in [
            "has_issues",
            "has_wiki",
            "has_projects",
            "allow_squash_merge",
            "allow_merge_commit",
            "allow_rebase_merge",
            "delete_branch_on_merge",
            "allow_auto_merge",
        ] {
            if let Some(on) = body.field(name).and_then(Json::as_bool)
                && !self.held.contains(name)
            {
                self.fields.insert(name.into(), on);
            }
        }
        let features = body.field("security_and_analysis");
        for (name, on) in &mut self.features {
            if let Some(feature) = features.and_then(|features| features.field(name)) {
                *on = text_of(feature, "status") == "enabled";
            }
        }
    }

    pub(crate) fn add_ruleset(&mut self, body: &Json) -> u64 {
        self.next_id += 1;
        let ruleset = body
            .clone()
            .with("id", number(self.next_id))
            .with("source_type", Json::text("Repository"))
            .with("created_at", Json::text(self.made_at));
        self.rulesets.push(ruleset);
        self.next_id
    }

    fn answer(&mut self, method: Method, tail: &str, body: Option<&Json>) -> (u16, String) {
        let said = |status, value: &Json| (status, String::from_utf8(value.write()).unwrap());
        if let Some(refusal) = self.refuses.filter(|_| method != Method::Get) {
            return (403, refusal.into());
        }
        if let Some(kept) = self.puts.get_mut(tail) {
            return match body {
                None => said(200, kept),
                Some(body) => {
                    *kept = body.clone();
                    (if method == Method::Put { 204 } else { 202 }, String::new())
                }
            };
        }
        if tail == "actions/workflows?per_page=1" {
            return said(
                200,
                &Json::object([("total_count", number(self.workflows))]),
            );
        }
        if tail == "commits/main/check-runs?per_page=100" {
            let run = |name: &String| Json::object([("name", Json::text(name))]);
            let runs = Json::list(self.checks.iter().map(run));
            return said(200, &Json::object([("check_runs", runs)]));
        }
        if let Some(tail) = tail.strip_prefix("rulesets") {
            let id = tail.strip_prefix('/').map(|id| id.parse::<u64>().unwrap());
            let at = |id| {
                let is = |ruleset: &Json| crate::account::number_of(ruleset, "id") == id;
                self.rulesets.iter().position(is).expect("a ruleset")
            };
            return match (method, id) {
                (Method::Get, None) => said(200, &Json::list(self.rulesets.iter().cloned())),
                (Method::Get, Some(id)) => said(200, &self.rulesets[at(id)]),
                (Method::Post, None) => {
                    let id = self.add_ruleset(body.expect("a ruleset"));
                    said(201, &Json::object([("id", number(id))]))
                }
                (Method::Put, Some(id)) => {
                    let at = at(id);
                    let next = body.expect("a ruleset").clone().with("id", number(id));
                    self.rulesets[at] = next;
                    (200, "{}".into())
                }
                (Method::Delete, Some(id)) => {
                    let at = at(id);
                    self.rulesets.remove(at);
                    (204, String::new())
                }
                other => panic!("{other:?}"),
            };
        }
        let on = self.toggles.contains(tail);
        match method {
            Method::Get if tail == "vulnerability-alerts" => {
                (if on { 204 } else { 404 }, String::new())
            }
            Method::Get => said(200, &Json::object([("enabled", Json::bool(on))])),
            Method::Put => {
                self.toggles.insert(tail.into());
                (204, String::new())
            }
            Method::Delete => {
                self.toggles.remove(tail);
                (204, String::new())
            }
            other => panic!("{other:?} {tail}"),
        }
    }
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
                digest: Some(SEEN.into()),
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
            attach_refusals: Vec::new(),
            prepared: Vec::new(),
            seen: Vec::new(),
            prepare_refusals: Vec::new(),
            writes: vec![".gitignore"],
            committed: Vec::new(),
            workflows: false,
            attached: Vec::new(),
            dropped: Vec::new(),
            origin: true,
            orgs: Vec::new(),
            settings: Settings::new(),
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
            .filter(|(method, path, _)| *method == Method::Post && path.ends_with("/repos"))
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

    fn body_of(&self, at: usize) -> String {
        let repo = &self.repos[at];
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
            ("default_branch", Json::text("main")),
        ]);
        let value = self
            .settings
            .fields
            .iter()
            .fold(value, |value, (name, on)| value.with(name, Json::bool(*on)));
        let feature = |(name, on): (&String, &bool)| {
            let status = if *on { "enabled" } else { "disabled" };
            let status = Json::object([("status", Json::text(status))]);
            (name.clone(), status)
        };
        let features: Vec<_> = self.settings.features.iter().map(feature).collect();
        let features = Json::object(features.iter().map(|(name, on)| (&name[..], on.clone())));
        let value = value.with("security_and_analysis", features);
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
        if method == Method::Post && path.ends_with("/repos") {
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
            self.settings.patch(body);
            return (201, self.body_of(self.repos.len() - 1));
        }
        if let Some((_, page)) = path.split_once("memberships/orgs?") {
            let page = page.rsplit('=').next().unwrap().parse::<usize>().unwrap();
            let listed = self.orgs.get(page - 1).cloned().unwrap_or_default();
            return (200, String::from_utf8(Json::list(listed).write()).unwrap());
        }
        let path = path.strip_prefix("repos/").unwrap_or(path);
        let name_end = path.match_indices('/').nth(1).map(|(at, _)| at);
        if let Some((name, tail)) = name_end.map(|at| (&path[..at], &path[at + 1..]))
            && !tail.starts_with("branches")
        {
            return match self.find_repo(name) {
                None => (404, "{}".into()),
                Some(_) => self.settings.answer(method, tail, body),
            };
        }
        if method == Method::Patch {
            let at = self.find_repo(path).expect("a repository that is there");
            if let Some(refusal) = self.settings.refuses {
                return (403, refusal.into());
            }
            self.settings.patch(body.expect("what to change"));
            return (200, self.body_of(at));
        }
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
            Some(at) => (200, self.body_of(at)),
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
        seen: Option<String>,
    ) -> Result<Prepared, Refusal> {
        self.prepared.push((lines.into(), docs, files));
        self.seen.push(seen.clone());
        refusal(&mut self.prepare_refusals)?;
        Ok(Prepared {
            written: self.writes.iter().map(|path| (*path).into()).collect(),
            digest: seen.map(|seen| format!("{seen}+")),
        })
    }

    fn commit(
        &mut self,
        _: &str,
        written: &[String],
        _: bool,
        approved: Approved,
        account: &Account,
    ) -> Result<Committed, Refusal> {
        assert_eq!(account.user_id, 7);
        refusal(&mut self.commit_refusals)?;
        if approved.digest.is_none() {
            return Err(Refusal::Failed {
                code: "github_publish_files_not_seen".into(),
            });
        }
        let Approved {
            head, older_count, ..
        } = approved;
        self.committed.push((written.to_vec(), head, older_count));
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
        refusal(&mut self.attach_refusals)?;
        self.attached
            .push(format!("{project} {owner}/{name} {branch} {commit}"));
        Ok(self.origin)
    }

    fn drop_kept(&mut self, commit: &str) -> Result<(), Refusal> {
        self.dropped.push(commit.into());
        Ok(())
    }
}
