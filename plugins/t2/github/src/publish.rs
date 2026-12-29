//! Publishing a project as a new repository on GitHub: what is recorded, what the owner is
//! shown and approves, and how one step follows another. A step that talks to GitHub is
//! recorded before its request goes out, so a stop at any point is picked up again.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::git_publish::{Approved, Committed, Local, Prepared, Scan};
use sdk::generated::github::{Ended, Finding, Plan, Publish, Step, Work};
use sdk::json::{self, Json};
use sdk::secrets::Secret;

use crate::account::{self, Account, Kernel, Live, number, number_of, stored, text_of};
use crate::create::CHANGED;
use crate::repos::{
    NAME_INVALID, NOT_SIGNED_IN, Phase, REPO_NOT_FOUND, attempt_of, rejected, some, split,
};
use crate::rules::{self, Chosen};
use crate::{DESCRIPTION_BYTES_MAX, FINDINGS_MAX, PATH_BYTES_MAX, defaults, ignore};

mod run;
#[cfg(test)]
mod tests;

pub(crate) use self::run::run;

/// The projects with a publish waiting or running.
const QUEUE_KEY: &str = "publishing";
/// The commits of publishes that were given up, whose copies the host still keeps.
const DROPS_KEY: &str = "publish.drops";
/// The job that has those copies removed.
const DROP_JOB: &str = "publish.drop";
const QUEUED_MAX: usize = 32;
const PROJECT_ID_BYTES_MAX: usize = 128;
/// The bytes each stored list of paths may take, so the three fit one storage value.
const PATHS_BYTES_MAX: usize = 10_000;

const INVALID: &str = "github_publish_step_invalid";
const RUNNING: &str = "github_publish_running";
const STOPPED: &str = "github_publish_stopped";
const SECRET_FOUND: &str = "github_publish_secret_found";
const HEAD_MOVED: &str = "github_publish_head_moved";
const OLDER_FILES: &str = "github_publish_older_private_files";
const NOT_SEEN: &str = "github_publish_files_not_seen";
const NOT_KEPT: &str = "github_push_commit_not_kept";

/// The kernel calls publishing adds to the sign-in's.
pub(crate) trait Publisher: Kernel {
    fn inspect(&mut self, project: &str, docs: bool) -> Result<Local, Refusal>;
    fn scan(&mut self, project: &str, written: &[String], docs: bool) -> Result<Scan, Refusal>;
    /// Writes the approved lines and the chosen files, unless the project changed since the
    /// look whose digest is `seen`. Output: the paths written and the digest of what a commit
    /// would now take.
    fn prepare(
        &mut self,
        project: &str,
        lines: &str,
        docs: bool,
        files: Files,
        seen: Option<String>,
    ) -> Result<Prepared, Refusal>;
    /// Commits what was approved. Inputs: the project, the paths written, whether the docs go,
    /// what the owner approved and the account.
    fn commit(
        &mut self,
        project: &str,
        written: &[String],
        docs: bool,
        approved: Approved,
        account: &Account,
    ) -> Result<Committed, Refusal>;
    fn push(
        &mut self,
        repository: (&str, &str),
        commit: &str,
        branch: &str,
        token: Secret,
    ) -> Result<(), Refusal>;
    fn attach(
        &mut self,
        project: &str,
        repository: (&str, &str),
        branch: &str,
        commit: &str,
    ) -> Result<bool, Refusal>;
    /// Removes the copy of a commit kept for its push.
    fn drop_kept(&mut self, commit: &str) -> Result<(), Refusal>;
}

/// The files a publish adds when the project has none of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Files {
    pub(crate) dependabot: bool,
    pub(crate) security: bool,
}

impl Publisher for Live<'_> {
    fn inspect(&mut self, project: &str, docs: bool) -> Result<Local, Refusal> {
        self.0.git_publish_inspect(project.into(), docs)
    }

    fn scan(&mut self, project: &str, written: &[String], docs: bool) -> Result<Scan, Refusal> {
        self.0
            .git_publish_scan(project.into(), written.to_vec(), docs)
    }

    fn prepare(
        &mut self,
        project: &str,
        lines: &str,
        docs: bool,
        files: Files,
        seen: Option<String>,
    ) -> Result<Prepared, Refusal> {
        self.0.git_publish_prepare(
            project.into(),
            lines.into(),
            docs,
            files.dependabot,
            files.security,
            seen,
        )
    }

    fn commit(
        &mut self,
        project: &str,
        written: &[String],
        docs: bool,
        approved: Approved,
        account: &Account,
    ) -> Result<Committed, Refusal> {
        self.0.git_publish_commit(
            project.into(),
            written.to_vec(),
            docs,
            approved,
            account.login.clone(),
            account.user_id,
        )
    }

    fn push(
        &mut self,
        (owner, name): (&str, &str),
        commit: &str,
        branch: &str,
        token: Secret,
    ) -> Result<(), Refusal> {
        self.0.git_remote_push(
            owner.into(),
            name.into(),
            commit.into(),
            branch.into(),
            token,
        )
    }

    fn attach(
        &mut self,
        project: &str,
        (owner, name): (&str, &str),
        branch: &str,
        commit: &str,
    ) -> Result<bool, Refusal> {
        self.0.git_publish_attach(
            project.into(),
            owner.into(),
            name.into(),
            branch.into(),
            commit.into(),
        )
    }

    fn drop_kept(&mut self, commit: &str) -> Result<(), Refusal> {
        self.0.git_publish_drop(commit.into())
    }
}

const STEPS: [(Step, &str); 9] = [
    (Step::NotStarted, "not_started"),
    (Step::Lines, "lines"),
    (Step::Checking, "checking"),
    (Step::Blocked, "blocked"),
    (Step::Committed, "committed"),
    (Step::Creating, "creating"),
    (Step::Created, "created"),
    (Step::Pushed, "pushed"),
    (Step::Done, "done"),
];

fn step_word(step: Step) -> &'static str {
    STEPS
        .iter()
        .find(|(known, _)| *known == step)
        .map_or("", |(_, word)| word)
}

/// One project's publish as recorded. A word is empty and a number 0 while not known.
struct Row {
    attempt: u64,
    phase: Phase,
    step: Step,
    /// Whether the owner may approve what the latest look found.
    ready: bool,
    plan: Plan,
    account: String,
    user_id: u64,
    head: String,
    branch: String,
    history: bool,
    sends: String,
    file_count: Option<u32>,
    older_count: u32,
    more: bool,
    /// The digest of what the latest look saw, or of what that became once the approved files
    /// were written. Empty while some of it could not be read.
    digest: String,
    /// The rules on for a new repository when the publish started.
    rules: Chosen,
    commit: String,
    workflows: bool,
    /// When the first request to make the repository went out.
    sent_ms: u64,
    /// Whether such a request went out before the one now due.
    tried: bool,
    made: String,
    made_id: u64,
    /// The pushes into the repository that may have reached it.
    pushes: u64,
    /// Whether the project names the repository as its origin, once that was tried.
    origin: Option<bool>,
    stopped: String,
    left: String,
    /// The repository an earlier publish left the project with. It is the project's until this
    /// publish has pushed into its own.
    earlier: Option<Published>,
}

fn row_key(project: &str) -> String {
    format!("publish/{project}")
}

fn lines_key(project: &str) -> String {
    format!("publish.lines/{project}")
}

fn paths_key(project: &str) -> String {
    format!("publish.paths/{project}")
}

pub(crate) fn flag(value: &Json, name: &str) -> bool {
    value.field(name).and_then(Json::as_bool) == Some(true)
}

fn small(value: &Json, name: &str) -> u32 {
    u32::try_from(number_of(value, name)).unwrap_or(u32::MAX)
}

pub(crate) fn texts(value: &Json, name: &str) -> Vec<String> {
    let items = value.field(name).and_then(Json::items);
    items
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_text().map(String::from))
        .collect()
}

fn count(value: &Json) -> Option<u32> {
    value
        .field("file_count")
        .and_then(Json::as_unsigned)
        .and_then(|count| u32::try_from(count).ok())
}

impl Row {
    fn load(kernel: &dyn Kernel, project: &str) -> Result<Option<Row>, Refusal> {
        Ok(stored(kernel, &row_key(project))?.map(|value| {
            let step = text_of(&value, "step");
            Row {
                attempt: number_of(&value, "attempt"),
                phase: Phase::of(&value),
                step: STEPS
                    .iter()
                    .find(|(_, word)| *word == step)
                    .map_or(Step::NotStarted, |(step, _)| *step),
                ready: flag(&value, "ready"),
                plan: Plan {
                    owner: text_of(&value, "owner"),
                    name: text_of(&value, "name"),
                    description: text_of(&value, "description"),
                    is_private: flag(&value, "private"),
                    docs: flag(&value, "docs"),
                },
                account: text_of(&value, "account"),
                user_id: number_of(&value, "user_id"),
                head: text_of(&value, "head"),
                branch: text_of(&value, "branch"),
                history: flag(&value, "history"),
                sends: text_of(&value, "sends"),
                file_count: count(&value),
                older_count: small(&value, "older_count"),
                more: flag(&value, "more"),
                digest: text_of(&value, "digest"),
                rules: rules::chosen(&texts(&value, "rules")),
                commit: text_of(&value, "commit"),
                workflows: flag(&value, "workflows"),
                sent_ms: number_of(&value, "sent_ms"),
                tried: flag(&value, "tried"),
                made: text_of(&value, "made"),
                made_id: number_of(&value, "made_id"),
                pushes: number_of(&value, "pushes"),
                origin: value.field("origin").and_then(Json::as_bool),
                stopped: text_of(&value, "stopped"),
                left: text_of(&value, "left"),
                earlier: value.field("earlier").and_then(Published::of),
            }
        }))
    }

    fn save(&self, kernel: &mut dyn Kernel, project: &str) -> Result<(), Refusal> {
        let value = Json::object([
            ("attempt", number(self.attempt)),
            ("phase", Json::text(self.phase.word())),
            ("step", Json::text(step_word(self.step))),
            ("ready", Json::bool(self.ready)),
            ("owner", Json::text(&self.plan.owner)),
            ("name", Json::text(&self.plan.name)),
            ("description", Json::text(&self.plan.description)),
            ("private", Json::bool(self.plan.is_private)),
            ("docs", Json::bool(self.plan.docs)),
            ("account", Json::text(&self.account)),
            ("user_id", number(self.user_id)),
            ("head", Json::text(&self.head)),
            ("branch", Json::text(&self.branch)),
            ("history", Json::bool(self.history)),
            ("sends", Json::text(&self.sends)),
            (
                "file_count",
                self.file_count
                    .map_or_else(Json::null, |count| number(count.into())),
            ),
            ("older_count", number(self.older_count.into())),
            ("more", Json::bool(self.more)),
            ("digest", Json::text(&self.digest)),
            ("rules", rules::words(&self.rules)),
            ("commit", Json::text(&self.commit)),
            ("workflows", Json::bool(self.workflows)),
            ("sent_ms", number(self.sent_ms)),
            ("tried", Json::bool(self.tried)),
            ("made", Json::text(&self.made)),
            ("made_id", number(self.made_id)),
            ("pushes", number(self.pushes)),
            ("origin", self.origin.map_or_else(Json::null, Json::bool)),
            ("stopped", Json::text(&self.stopped)),
            ("left", Json::text(&self.left)),
            (
                "earlier",
                self.earlier
                    .as_ref()
                    .map_or_else(Json::null, Published::json),
            ),
        ]);
        kernel.put(&row_key(project), value.write())
    }

    /// A publish of this plan with nothing done yet.
    fn new(attempt: u64, plan: Plan, (login, user_id): (&str, u64)) -> Row {
        Row {
            attempt,
            phase: Phase::Over,
            step: Step::Lines,
            ready: false,
            plan,
            account: login.into(),
            user_id,
            head: String::new(),
            branch: String::new(),
            history: false,
            sends: String::new(),
            file_count: None,
            older_count: 0,
            more: false,
            digest: String::new(),
            rules: Chosen::new(),
            commit: String::new(),
            workflows: false,
            sent_ms: 0,
            tried: false,
            made: String::new(),
            made_id: 0,
            pushes: 0,
            origin: None,
            stopped: String::new(),
            left: String::new(),
            earlier: None,
        }
    }

    fn full_name(&self) -> String {
        format!("{}/{}", self.plan.owner, self.plan.name)
    }

    /// Whether a repository of this publish is, or may be, on GitHub already.
    fn may_be_made(&self) -> bool {
        !self.made.is_empty() || self.step == Step::Creating
    }

    fn published(&self) -> Published {
        Published {
            full_name: self.made.clone(),
            id: self.made_id,
            is_private: self.plan.is_private,
            user_id: self.user_id,
            rules: self.rules.clone(),
            busy: self.phase != Phase::Over,
        }
    }

    /// The repository the project has: this publish's once its commit is there, else the one an
    /// earlier publish left.
    fn repository(&self) -> Option<Published> {
        match self.step {
            Step::Pushed | Step::Done => Some(self.published()),
            _ => self.earlier.clone(),
        }
    }

    /// As [`Row::repository`], for the record of what comes after this publish.
    fn handed_on(&self) -> Option<Published> {
        let idle = |repository| Published {
            busy: false,
            ..repository
        };
        self.repository().map(idle)
    }

    /// Whether an account is the one the publish was started with, under any name.
    fn is_of(&self, account: &Account) -> bool {
        self.user_id == account.user_id
    }

    /// Goes back to the owner's approval, with a fresh look at the project first. What was
    /// approved and committed before no longer holds; a repository already made does.
    fn look_again(&mut self) {
        self.step = Step::Lines;
        self.ready = false;
        self.digest.clear();
        self.commit.clear();
    }
}

/// The projects that wait in a queue. Inputs: the kernel and the queue's key.
pub(crate) fn queue(kernel: &dyn Kernel, key: &str) -> Result<Vec<String>, Refusal> {
    let value = stored(kernel, key)?.unwrap_or_else(Json::null);
    Ok(texts(&value, "projects"))
}

fn save_queue(kernel: &mut dyn Kernel, key: &str, projects: &[String]) -> Result<(), Refusal> {
    let projects = Json::list(projects.iter().map(|project| Json::text(project)));
    kernel.put(key, Json::object([("projects", projects)]).write())
}

/// Puts a project in a queue once. Inputs: the kernel, the queue's key and the project.
///
/// # Errors
///
/// `github_publish_busy` for a full queue, or the kernel's refusal.
pub(crate) fn queued(kernel: &mut dyn Kernel, key: &str, project: &str) -> Result<(), Refusal> {
    let mut projects = queue(kernel, key)?;
    if projects.iter().any(|queued| queued == project) {
        return Ok(());
    }
    if projects.len() >= QUEUED_MAX {
        return Err(rejected("github_publish_busy"));
    }
    projects.push(project.into());
    save_queue(kernel, key, &projects)
}

/// Takes a project out of a queue. Inputs: the kernel, the queue's key and the project.
pub(crate) fn unqueued(kernel: &mut dyn Kernel, key: &str, project: &str) -> Result<(), Refusal> {
    let mut projects = queue(kernel, key)?;
    projects.retain(|queued| queued != project);
    save_queue(kernel, key, &projects)
}

/// Saves a publish whose next step is due and queues its project.
fn due(kernel: &mut dyn Kernel, project: &str, mut row: Row) -> Result<(), Refusal> {
    queued(kernel, QUEUE_KEY, project)?;
    row.attempt = row.attempt.saturating_add(1);
    row.phase = Phase::Queued;
    row.save(kernel, project)?;
    kernel.changed()
}

/// The repository a publish made and pushed to.
#[derive(Clone)]
pub(crate) struct Published {
    pub(crate) full_name: String,
    pub(crate) id: u64,
    pub(crate) is_private: bool,
    /// The account that made it.
    pub(crate) user_id: u64,
    /// The rules it was approved with.
    pub(crate) rules: Chosen,
    /// Whether the publish still works on it.
    pub(crate) busy: bool,
}

impl Published {
    /// The repository as [`Published::json`] wrote it, of which no publish works any more.
    fn of(value: &Json) -> Option<Published> {
        let full_name = text_of(value, "full_name");
        (!full_name.is_empty()).then(|| Published {
            full_name,
            id: number_of(value, "id"),
            is_private: flag(value, "private"),
            user_id: number_of(value, "user_id"),
            rules: rules::chosen(&texts(value, "rules")),
            busy: false,
        })
    }

    fn json(&self) -> Json {
        assert!(!self.busy);
        Json::object([
            ("full_name", Json::text(&self.full_name)),
            ("id", number(self.id)),
            ("private", Json::bool(self.is_private)),
            ("user_id", number(self.user_id)),
            ("rules", rules::words(&self.rules)),
        ])
    }
}

/// The repository of a project, once its commit is there. A later publish takes its place only
/// once its own commit is in its own repository. Inputs: the kernel and the project.
pub(crate) fn published(kernel: &dyn Kernel, project: &str) -> Result<Option<Published>, Refusal> {
    Ok(Row::load(kernel, project)?.and_then(|row| row.repository()))
}

/// Whether a project has a repository or a publish that was not discarded. Inputs: the kernel
/// and the project.
pub(crate) fn recorded(kernel: &dyn Kernel, project: &str) -> Result<bool, Refusal> {
    Ok(Row::load(kernel, project)?
        .is_some_and(|row| row.step != Step::NotStarted || row.earlier.is_some()))
}

/// Holds a project's id to what a storage key takes. Input: the id. Output: nothing, or
/// `github_publish_project_invalid`.
pub(crate) fn known(project: &str) -> Result<(), Refusal> {
    let word = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte);
    match (1..=PROJECT_ID_BYTES_MAX).contains(&project.len()) && project.bytes().all(word) {
        true => Ok(()),
        false => Err(rejected("github_publish_project_invalid")),
    }
}

pub(crate) fn signed_in(kernel: &dyn Kernel) -> Result<Account, Refusal> {
    account::account(kernel)?.ok_or_else(|| rejected(NOT_SIGNED_IN))
}

/// The publish of a project that no step of is running, for the owner to change.
fn still(kernel: &dyn Kernel, project: &str) -> Result<Row, Refusal> {
    known(project)?;
    let row = Row::load(kernel, project)?
        .filter(|row| row.step != Step::NotStarted)
        .ok_or_else(|| rejected("github_publish_not_started"))?;
    match row.phase {
        Phase::Over => Ok(row),
        _ => Err(rejected(RUNNING)),
    }
}

/// Starts a publish and queues the first look at the project. Nothing is written, made or
/// sent before [`approve`]. Inputs: the kernel, the project and the plan. Output: nothing.
///
/// # Errors
///
/// `github_repo_name_invalid`, `github_repo_description_invalid`, `github_not_signed_in`,
/// `github_publish_running`, `github_publish_in_progress` when an earlier publish has made its
/// repository or may have and its commit is not there yet, or the kernel's refusal.
pub(crate) fn start(kernel: &mut dyn Kernel, project: &str, plan: Plan) -> Result<(), Refusal> {
    known(project)?;
    if split(&format!("{}/{}", plan.owner, plan.name)).is_none() {
        return Err(rejected(NAME_INVALID));
    }
    let described = plan.description.len() <= DESCRIPTION_BYTES_MAX
        && !plan.description.chars().any(char::is_control);
    if !described {
        return Err(rejected("github_repo_description_invalid"));
    }
    let account = signed_in(kernel)?;
    let last = Row::load(kernel, project)?;
    if let Some(last) = &last {
        if last.phase != Phase::Over {
            return Err(rejected(RUNNING));
        }
        let sent = last.step == Step::Done || last.origin.is_some();
        if last.may_be_made() && !sent {
            return Err(rejected("github_publish_in_progress"));
        }
    }
    kernel.remove(&lines_key(project))?;
    kernel.remove(&paths_key(project))?;
    let row = Row {
        earlier: last.as_ref().and_then(Row::handed_on),
        rules: defaults::wanted(kernel)?,
        ..Row::new(
            last.map_or(0, |last| last.attempt),
            plan,
            (&account.login, account.user_id),
        )
    };
    due(kernel, project, row)
}

fn lines_of(kernel: &dyn Kernel, project: &str) -> Result<Option<String>, Refusal> {
    let held = kernel.get(&lines_key(project))?;
    Ok(held.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
}

/// Tells how a project's publish stands. Inputs: the kernel and the project. Output: the plan,
/// the step, what is sent, what blocks it and what is left on GitHub.
pub(crate) fn publish(kernel: &dyn Kernel, project: &str) -> Result<Publish, Refusal> {
    known(project)?;
    let mut shown = Publish {
        plan: None,
        step: Step::NotStarted,
        busy: false,
        ready: false,
        account: None,
        full_name: None,
        lines: String::new(),
        sends: String::new(),
        files: Vec::new(),
        file_count: None,
        older: Vec::new(),
        older_count: 0,
        findings: Vec::new(),
        more: false,
        stopped: None,
        left: None,
        rules: Vec::new(),
    };
    let Some(row) = Row::load(kernel, project)? else {
        return Ok(shown);
    };
    shown.stopped = some(row.stopped);
    shown.left = some(row.left);
    if row.step == Step::NotStarted {
        shown.full_name = row.earlier.map(|earlier| earlier.full_name);
        return Ok(shown);
    }
    let paths = stored(kernel, &paths_key(project))?.unwrap_or_else(Json::null);
    let findings = paths.field("findings").and_then(Json::items);
    shown.findings = findings
        .into_iter()
        .flatten()
        .map(|found| Finding {
            path: text_of(found, "path"),
            line: small(found, "line"),
            kind: text_of(found, "kind"),
        })
        .collect();
    shown.plan = Some(row.plan);
    shown.rules = row.rules.iter().map(|rule| rule.word().into()).collect();
    shown.step = row.step;
    shown.busy = row.phase != Phase::Over;
    shown.ready = row.ready && !shown.busy;
    shown.account = some(row.account);
    shown.full_name = some(row.made);
    shown.lines = lines_of(kernel, project)?.unwrap_or_default();
    shown.sends = row.sends;
    shown.files = texts(&paths, "files");
    shown.file_count = row.file_count;
    shown.older = texts(&paths, "older");
    shown.older_count = row.older_count;
    shown.more = row.more;
    Ok(shown)
}

/// What the owner's confirm sheet showed.
pub(crate) struct Approval {
    pub(crate) account: String,
    pub(crate) full_name: String,
    pub(crate) is_private: bool,
    pub(crate) description: String,
    pub(crate) docs: bool,
    pub(crate) sends: String,
    pub(crate) older: Vec<String>,
    pub(crate) older_count: u32,
    pub(crate) lines: String,
}

/// Takes the owner's approval and queues the check and the commit. Only the ignore lines may
/// differ from what [`publish`] shows. Inputs: the kernel, the project and what the sheet
/// showed. Output: nothing.
///
/// # Errors
///
/// `github_publish_step_invalid` while there is nothing to approve,
/// `github_publish_approval_differs`, `github_publish_ignore_invalid`,
/// `github_publish_other_account`, or the kernel's refusal.
pub(crate) fn approve(
    kernel: &mut dyn Kernel,
    project: &str,
    approval: Approval,
) -> Result<(), Refusal> {
    let mut row = still(kernel, project)?;
    if row.step != Step::Lines || !row.ready {
        return Err(rejected(INVALID));
    }
    let account = signed_in(kernel)?;
    if !row.is_of(&account) {
        return Err(rejected("github_publish_other_account"));
    }
    let paths = stored(kernel, &paths_key(project))?.unwrap_or_else(Json::null);
    let same = approval.account == row.account
        && approval.full_name == row.full_name()
        && approval.is_private == row.plan.is_private
        && approval.description == row.plan.description
        && approval.docs == row.plan.docs
        && approval.sends == row.sends
        && approval.older == texts(&paths, "older")
        && approval.older_count == row.older_count;
    if !same {
        return Err(rejected("github_publish_approval_differs"));
    }
    if !ignore::plain(&approval.lines) {
        return Err(rejected("github_publish_ignore_invalid"));
    }
    kernel.put(&lines_key(project), approval.lines.into_bytes())?;
    row.step = Step::Checking;
    row.ready = false;
    row.stopped.clear();
    due(kernel, project, row)
}

/// Leaves a file that holds a secret out through an ignore line, then looks again for a new
/// approval. Inputs: the kernel, the project and the file as the check named it. Output:
/// nothing.
///
/// # Errors
///
/// `github_publish_step_invalid` unless a secret blocks the publish,
/// `github_publish_secret_in_history` for a project whose commits hold the file,
/// `github_publish_exclude_invalid`, or the kernel's refusal.
pub(crate) fn exclude(kernel: &mut dyn Kernel, project: &str, path: &str) -> Result<(), Refusal> {
    let mut row = still(kernel, project)?;
    if row.step != Step::Blocked {
        return Err(rejected(INVALID));
    }
    if row.history {
        return Err(rejected("github_publish_secret_in_history"));
    }
    let paths = stored(kernel, &paths_key(project))?.unwrap_or_else(Json::null);
    let mut findings = paths
        .field("findings")
        .and_then(Json::items)
        .into_iter()
        .flatten();
    let lines = lines_of(kernel, project)?.unwrap_or_default();
    let lines = findings
        .any(|found| text_of(found, "path") == path)
        .then(|| ignore::leaving_out(&lines, path))
        .flatten()
        .ok_or_else(|| rejected("github_publish_exclude_invalid"))?;
    kernel.put(&lines_key(project), lines.into_bytes())?;
    row.look_again();
    row.stopped.clear();
    due(kernel, project, row)
}

/// Looks at the project again, for a new approval. Inputs: the kernel and the project. Output:
/// nothing.
///
/// # Errors
///
/// `github_publish_step_invalid` unless the publish waits for the owner, or the kernel's
/// refusal.
pub(crate) fn recheck(kernel: &mut dyn Kernel, project: &str) -> Result<(), Refusal> {
    let mut row = still(kernel, project)?;
    if !matches!(row.step, Step::Lines | Step::Blocked) {
        return Err(rejected(INVALID));
    }
    row.look_again();
    row.stopped.clear();
    due(kernel, project, row)
}

/// Goes on with a publish that stopped, from the step it reached and with what the owner
/// approved. Inputs: the kernel and the project. Output: nothing.
///
/// # Errors
///
/// `github_publish_step_invalid` while the owner is asked something or all is done, or the
/// kernel's refusal.
pub(crate) fn go_on(kernel: &mut dyn Kernel, project: &str) -> Result<(), Refusal> {
    let mut row = still(kernel, project)?;
    let waits = matches!(row.step, Step::Lines | Step::Blocked | Step::Done);
    if waits {
        return Err(rejected(INVALID));
    }
    row.stopped.clear();
    due(kernel, project, row)
}

/// Forgets a publish that is not done and queues the removal of the copy of its commit. Nothing
/// on GitHub or in the project changes; a repository it made, or may have made, is named, with
/// whether it is empty. Inputs: the kernel
/// and the project. Output: nothing.
///
/// # Errors
///
/// `github_publish_running`, `github_publish_step_invalid` once done, or the kernel's refusal.
pub(crate) fn discard(kernel: &mut dyn Kernel, project: &str) -> Result<(), Refusal> {
    let row = still(kernel, project)?;
    let (left, stopped) = match row.step {
        Step::Done => return Err(rejected(INVALID)),
        Step::Pushed => (row.made.clone(), "github_publish_left_pushed"),
        _ if !row.made.is_empty() => match row.pushes {
            0 => (row.made.clone(), "github_publish_left_empty"),
            _ => (row.made.clone(), "github_publish_left_maybe_pushed"),
        },
        Step::Creating => (row.full_name(), "github_publish_left_maybe"),
        _ => (String::new(), ""),
    };
    if !row.commit.is_empty() && queue(kernel, DROPS_KEY)?.len() < QUEUED_MAX {
        queued(kernel, DROPS_KEY, &row.commit)?;
    }
    kernel.remove(&lines_key(project))?;
    kernel.remove(&paths_key(project))?;
    Row {
        step: Step::NotStarted,
        stopped: stopped.into(),
        left,
        earlier: row.handed_on(),
        ..Row::new(row.attempt, row.plan, ("", 0))
    }
    .save(kernel, project)?;
    kernel.changed()
}

/// Whether a job id is a publish's. Input: the id.
pub(crate) fn owns(id: &str) -> bool {
    id.starts_with("publish.")
}

/// Starts the publish step that is due, recording first that its request goes out. One thread
/// takes and runs, so a step still marked running here has no run behind it: its host stopped,
/// and the publish waits as stopped, to be gone on with. The copies of commits given up go
/// first, before a new publish can keep the same commit again. Inputs: the kernel and the clock.
/// Output: the job, none while nothing waits.
pub(crate) fn take(kernel: &mut dyn Kernel, now_ms: u64) -> Result<Option<Work>, Refusal> {
    if !queue(kernel, DROPS_KEY)?.is_empty() {
        return Ok(Some(Work {
            job: DROP_JOB.into(),
            project: None,
        }));
    }
    for project in queue(kernel, QUEUE_KEY)? {
        let mut row = match Row::load(kernel, &project)? {
            Some(row) if row.phase == Phase::Queued => row,
            other => {
                if let Some(mut row) = other.filter(|row| row.phase == Phase::Running) {
                    row.phase = Phase::Over;
                    row.stopped = STOPPED.into();
                    row.save(kernel, &project)?;
                    kernel.changed()?;
                }
                unqueued(kernel, QUEUE_KEY, &project)?;
                continue;
            }
        };
        row.phase = Phase::Running;
        if matches!(row.step, Step::Committed | Step::Creating) {
            row.step = Step::Creating;
            row.tried = row.sent_ms != 0;
            if !row.tried {
                row.sent_ms = now_ms.max(1);
            }
        }
        if row.step == Step::Created {
            row.pushes = row.pushes.saturating_add(1);
        }
        if row.step == Step::Pushed && row.origin.is_some() {
            rules::starting(kernel, &project, &row.published(), now_ms)?;
        }
        row.save(kernel, &project)?;
        return Ok(Some(Work {
            job: format!("publish.{}", row.attempt),
            project: Some(project),
        }));
    }
    Ok(None)
}

/// The publish a job runs or ran for, unless it was replaced since.
fn current(
    kernel: &dyn Kernel,
    job: &str,
    project: Option<&str>,
) -> Result<Option<(String, Row)>, Refusal> {
    let Some(project) = project.filter(|project| known(project).is_ok()) else {
        return Ok(None);
    };
    let attempt = attempt_of(job, "publish");
    Ok(Row::load(kernel, project)?
        .filter(|row| Some(row.attempt) == attempt && row.phase == Phase::Running)
        .map(|row| (project.into(), row)))
}

/// Records how a step ended and queues the next. A job that was replaced changes nothing.
/// Inputs: the kernel and the ended job. Output: nothing, or the refusal.
pub(crate) fn finish(kernel: &mut dyn Kernel, ended: Ended) -> Result<(), Refusal> {
    if ended.job == DROP_JOB {
        if ended.output.is_empty() {
            return kernel.remove(DROPS_KEY);
        }
        for commit in texts(&json::read(&ended.output)?, "dropped") {
            unqueued(kernel, DROPS_KEY, &commit)?;
        }
        return Ok(());
    }
    let Some((project, mut row)) = current(kernel, &ended.job, ended.project.as_deref())? else {
        return Ok(());
    };
    let output = match ended.output.is_empty() {
        true => Json::null(),
        false => json::read(&ended.output)?,
    };
    let code = ended.code.unwrap_or_default();
    row.phase = Phase::Over;
    if output.field("findings").is_some() {
        kernel.put(&paths_key(&project), fitting(&output).write())?;
        row.more = flag(&output, "more");
    }
    let next = match row.step {
        Step::Lines => looked(kernel, &project, &mut row, &output, &code)?,
        Step::Checking => checked(&mut row, &output, &code),
        Step::Creating => created(&mut row, &output, &code),
        Step::Created => pushed(&mut row, &output, &code),
        Step::Pushed if row.origin.is_none() => settled(&mut row, &output, &code),
        Step::Pushed => {
            let learned = (&output, code.as_str());
            rules::applied(kernel, &project, &row.published(), learned, ended.ended_ms)?;
            ruled(&mut row, &code)
        }
        _ => false,
    };
    if next {
        return due(kernel, &project, row);
    }
    unqueued(kernel, QUEUE_KEY, &project)?;
    row.save(kernel, &project)?;
    kernel.changed()
}

/// The three lists of a reply, each cut to its room in one storage value.
fn fitting(output: &Json) -> Json {
    let list = |name: &str| {
        let mut room = PATHS_BYTES_MAX;
        let items = output.field(name).and_then(Json::items);
        let fits = items
            .into_iter()
            .flatten()
            .take(FINDINGS_MAX)
            .take_while(|item| {
                let bytes = item.write().len() + 1;
                let fits = bytes <= room;
                room = room.saturating_sub(bytes);
                fits
            });
        Json::list(fits.cloned())
    };
    Json::object([
        ("files", list("files")),
        ("older", list("older")),
        ("findings", list("findings")),
    ])
}

/// Records a look: the owner approves what it found, or a secret in the commits blocks it.
fn looked(
    kernel: &mut dyn Kernel,
    project: &str,
    row: &mut Row,
    output: &Json,
    code: &str,
) -> Result<bool, Refusal> {
    if !code.is_empty() {
        row.stopped = code.into();
        return Ok(false);
    }
    row.head = text_of(output, "head");
    row.branch = text_of(output, "branch");
    row.history = flag(output, "history");
    row.digest = text_of(output, "digest");
    row.sends = text_of(output, "sends");
    row.file_count = count(output);
    row.older_count = small(output, "older_count");
    if kernel.get(&lines_key(project))?.is_none() {
        let lines = text_of(output, "lines");
        kernel.put(&lines_key(project), lines.into_bytes())?;
    }
    let findings = output.field("findings").and_then(Json::length);
    match findings {
        Some(0) => row.ready = true,
        _ => {
            row.step = Step::Blocked;
            row.stopped = SECRET_FOUND.into();
        }
    }
    Ok(false)
}

/// Records the check and the commit. A project that changed since the owner approved, or one
/// with files the owner was not shown, is looked at again for a new approval.
fn checked(row: &mut Row, output: &Json, code: &str) -> bool {
    if output.field("digest").is_some() {
        row.digest = text_of(output, "digest");
    }
    row.stopped = code.into();
    match code {
        "" => {
            row.commit = text_of(output, "commit");
            row.branch = text_of(output, "branch");
            row.workflows = flag(output, "workflows");
            row.step = match row.made.is_empty() {
                true => Step::Committed,
                false => Step::Created,
            };
            true
        }
        SECRET_FOUND => {
            row.step = Step::Blocked;
            false
        }
        HEAD_MOVED | OLDER_FILES | NOT_SEEN => {
            row.look_again();
            true
        }
        _ => false,
    }
}

/// Records the repository made. One that is surely not made puts the publish back to where a
/// plan with another name may start.
fn created(row: &mut Row, output: &Json, code: &str) -> bool {
    row.stopped = code.into();
    if code.is_empty() {
        row.made = text_of(output, "made");
        row.made_id = number_of(output, "id");
        row.step = Step::Created;
        return true;
    }
    if flag(output, "unmade") {
        row.step = Step::Committed;
        row.sent_ms = 0;
        row.tried = false;
    }
    false
}

/// Records the push, and takes it back from the count only when the job says that nothing was
/// sent: a job the host ended itself says nothing. A commit no longer kept is checked again; the
/// repository stays its own.
fn pushed(row: &mut Row, output: &Json, code: &str) -> bool {
    row.stopped = code.into();
    if flag(output, "unsent") {
        row.pushes = row.pushes.saturating_sub(1);
    }
    match code {
        "" => {
            row.step = Step::Pushed;
            true
        }
        NOT_KEPT => {
            row.look_again();
            true
        }
        _ => false,
    }
}

/// Records whether the project names the repository now. Its rules are set next.
fn settled(row: &mut Row, output: &Json, code: &str) -> bool {
    row.stopped = code.into();
    if code.is_empty() {
        row.origin = Some(flag(output, "origin"));
    }
    code.is_empty()
}

/// Records that the rules were gone over. One GitHub refused is told with the rules and holds
/// nothing up; a repository that is gone ends the publish.
fn ruled(row: &mut Row, code: &str) -> bool {
    row.stopped = code.into();
    if code.is_empty() || [REPO_NOT_FOUND, CHANGED].contains(&code) {
        row.step = Step::Done;
        if code.is_empty() && row.origin == Some(false) {
            row.stopped = "github_publish_origin_kept".into();
        }
    }
    false
}

/// A path cut to what an approval may carry back.
fn short(path: &str) -> String {
    if path.len() <= PATH_BYTES_MAX {
        return path.into();
    }
    let mut end = PATH_BYTES_MAX - '\u{2026}'.len_utf8();
    while !path.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\u{2026}", &path[..end])
}
