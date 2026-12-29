//! What each step of a publish does outside the storage: the look at the project, the check
//! and the commit, the repository, the push and what follows it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::git_publish::Approved;
use sdk::generated::github::{Ended, Step, Work};
use sdk::json::Json;

use super::{
    DROP_JOB, DROPS_KEY, Files, NOT_KEPT, Publisher, Row, SECRET_FOUND, current, lines_of, queue,
    short, signed_in,
};
use crate::account::{Account, number};
use crate::create::{self, Made, Unmade, Wanted};
use crate::ignore;
use crate::repos::{self, STALE, code_of};
use crate::rules::{self, Rule};

const PUSH_FAILED: &str = "github_push_failed";
const WORKFLOW_SCOPE: &str = "github_publish_workflow_scope";

/// What a step learned: a fixed code when it stopped, and the fields [`super::finish`] keeps.
type Learned = Result<Json, (String, Json)>;

fn stopped(code: impl Into<String>) -> (String, Json) {
    (code.into(), Json::null())
}

/// Runs a taken step. It writes nothing to the plugin's storage. Inputs: the kernel and the
/// job. Output: what the step learned, never a secret.
pub(crate) fn run(kernel: &mut dyn Publisher, work: Work) -> Result<Ended, Refusal> {
    if work.job == DROP_JOB {
        return dropped(kernel, work);
    }
    let learned = match current(kernel, &work.job, work.project.as_deref())? {
        None => Err(stopped(STALE)),
        Some((project, row)) => match signed_in(kernel) {
            Err(refusal) => Err(stopped(code_of(refusal))),
            Ok(account) if !row.is_of(&account) => Err(stopped("github_publish_other_account")),
            Ok(account) => step(kernel, &project, &row, &account),
        },
    };
    let (code, output) = match learned {
        Ok(output) => (None, output),
        Err((code, output)) => (Some(code), output),
    };
    Ok(Ended {
        job: work.job,
        project: work.project,
        code,
        output: match output.is_null() {
            true => Vec::new(),
            false => output.write(),
        },
        ended_ms: 0,
    })
}

/// Has the copies of the commits given up removed, each tried once: the host removes what is
/// left of them by their age.
fn dropped(kernel: &mut dyn Publisher, work: Work) -> Result<Ended, Refusal> {
    let commits = queue(kernel, DROPS_KEY)?;
    for commit in &commits {
        let _ = kernel.drop_kept(commit);
    }
    let output = Json::object([(
        "dropped",
        Json::list(commits.iter().map(|id| Json::text(id))),
    )]);
    Ok(Ended {
        job: work.job,
        project: work.project,
        code: None,
        output: output.write(),
        ended_ms: 0,
    })
}

fn step(kernel: &mut dyn Publisher, project: &str, row: &Row, account: &Account) -> Learned {
    match row.step {
        Step::Lines => look(kernel, project, row),
        Step::Checking => check(kernel, project, row, account),
        Step::Creating => create(kernel, row, account),
        Step::Created => push(kernel, row),
        Step::Pushed if row.origin.is_none() => settle(kernel, project, row),
        Step::Pushed => ruling(kernel, project, row),
        _ => Err(stopped(STALE)),
    }
}

fn shown_findings(scan: &sdk::generated::git_publish::Scan) -> Json {
    Json::list(scan.findings.iter().map(|found| {
        Json::object([
            ("path", Json::text(&short(&found.path))),
            ("line", number(found.line.into())),
            ("kind", Json::text(&found.kind)),
        ])
    }))
}

fn paths(list: &[String]) -> Json {
    Json::list(list.iter().map(|path| Json::text(&short(path))))
}

/// The files, counted, in words.
fn files_word(count: Option<u32>) -> String {
    match count {
        Some(1) => "1 file".into(),
        Some(count) => format!("{count} files"),
        None => "more files than can be counted".into(),
    }
}

/// Reads what a publish would send now. The commits of a project that has some are scanned
/// here, before the owner is asked anything.
fn look(kernel: &mut dyn Publisher, project: &str, row: &Row) -> Learned {
    let docs = row.plan.docs;
    let local = kernel
        .inspect(project, docs)
        .map_err(|refusal| stopped(code_of(refusal)))?;
    let head = local.head.clone().unwrap_or_default();
    let branch = local.branch.clone().unwrap_or_else(|| "main".into());
    let files = files_word(local.file_count);
    let sends = match (local.repository, local.history) {
        (_, true) => {
            let commits = match local.commits {
                1 => "The 1 commit".into(),
                count => format!("All {count} commits"),
            };
            format!(
                "{commits} of the branch {branch} up to {}, with {files}, and one commit more \
                 if the ignore lines, SECURITY.md or .github/dependabot.yml change",
                head.get(..12).unwrap_or(&head)
            )
        }
        (true, false) => format!(
            "Every file the ignore lines do not leave out, as one commit on the branch {branch}: \
             {files} before the lines below"
        ),
        (false, false) => format!(
            "Every file the ignore lines do not leave out, as one commit on the branch {branch} \
             of a new git repository: {files} before the lines below"
        ),
    };
    let digest = local.digest.unwrap_or_default();
    let seen = match digest.get(..12) {
        Some(mark) => format!("The mark of the files and their contents as shown is {mark}"),
        None => "Not every file could be read yet, so you are asked again before anything is \
                 sent"
            .into(),
    };
    let sends = format!(
        "{sends}. {seen}. Then {} of the {} standard rules are turned on for the repository, \
         where GitHub allows them",
        row.rules.len(),
        Rule::ALL.len()
    );
    let scan = match local.history {
        true => Some(
            kernel
                .scan(project, &[], docs)
                .map_err(|refusal| stopped(code_of(refusal)))?,
        ),
        false => None,
    };
    if scan.as_ref().is_some_and(|scan| scan.head != local.head) {
        return Err(stopped(super::HEAD_MOVED));
    }
    let older = scan.as_ref().map(|scan| paths(&scan.older));
    let findings = scan.as_ref().map(shown_findings);
    Ok(Json::object([
        ("head", Json::text(&head)),
        ("branch", Json::text(&branch)),
        ("history", Json::bool(local.history)),
        ("digest", Json::text(&digest)),
        ("sends", Json::text(&sends)),
        (
            "file_count",
            local
                .file_count
                .map_or_else(Json::null, |count| number(count.into())),
        ),
        (
            "lines",
            Json::text(&ignore::proposed(&local.ecosystems, &local.gitignore)),
        ),
        ("files", paths(&local.files)),
        ("older", older.unwrap_or_else(|| Json::list([]))),
        (
            "older_count",
            number(scan.as_ref().map_or(0, |scan| scan.older_count.into())),
        ),
        ("findings", findings.unwrap_or_else(|| Json::list([]))),
        ("more", Json::bool(scan.is_some_and(|scan| scan.more))),
    ]))
}

/// Writes the approved lines, then checks and commits exactly what the owner approved.
fn check(kernel: &mut dyn Publisher, project: &str, row: &Row, account: &Account) -> Learned {
    let lines = lines_of(kernel, project)
        .map_err(|refusal| stopped(code_of(refusal)))?
        .unwrap_or_default();
    let docs = row.plan.docs;
    let files = Files {
        dependabot: row.rules.contains(&Rule::DependabotVersionUpdates),
        security: row.rules.contains(&Rule::SecurityPolicy),
    };
    let prepared = kernel
        .prepare(
            project,
            &lines,
            docs,
            files,
            repos::some(row.digest.clone()),
        )
        .map_err(|refusal| stopped(code_of(refusal)))?;
    let digest = prepared.digest.as_deref().unwrap_or_default();
    let kept = ("digest", Json::text(digest));
    let approved = Approved {
        head: repos::some(row.head.clone()),
        older_count: row.older_count,
        digest: prepared.digest.clone(),
    };
    let committed = kernel.commit(project, &prepared.written, docs, approved, account);
    match committed.map_err(code_of) {
        Ok(done) => Ok(Json::object([
            kept,
            ("commit", Json::text(&done.commit)),
            ("branch", Json::text(&done.branch)),
            ("workflows", Json::bool(done.workflows)),
        ])),
        Err(code) if code == SECRET_FOUND => {
            let scan = kernel
                .scan(project, &prepared.written, docs)
                .map_err(|refusal| stopped(code_of(refusal)))?;
            let blocked = Json::object([
                kept,
                ("findings", shown_findings(&scan)),
                ("more", Json::bool(scan.more)),
            ]);
            Err((code, blocked))
        }
        Err(code) => Err((code, Json::object([kept]))),
    }
}

/// Makes the repository, or finds the one this publish made before. A commit with workflows
/// goes no further with a token GitHub would not take them from.
fn create(kernel: &mut dyn Publisher, row: &Row, account: &Account) -> Learned {
    let unmade = |code: String| (code, Json::object([("unmade", Json::bool(true))]));
    let tried = row.tried.then_some(row.sent_ms);
    if tried.is_none() && row.workflows && account.lacks(&["workflow"]) {
        return Err(unmade(WORKFLOW_SCOPE.into()));
    }
    let wanted = Wanted {
        owner: &row.plan.owner,
        name: &row.plan.name,
        description: &row.plan.description,
        is_private: row.plan.is_private,
    };
    match create::repository(kernel, account, &wanted, tried) {
        Ok(made) => Ok(Json::object([
            ("made", Json::text(&made.full_name)),
            ("id", number(made.id)),
        ])),
        Err(Unmade::Surely(code)) => Err(unmade(code)),
        Err(Unmade::Maybe(code)) => Err(stopped(code)),
    }
}

/// Sends the commit to the repository this publish made and to no other. git says only that it
/// failed, so GitHub is asked again to tell a lost network or a refused token apart. A failure
/// before git was started says that nothing was sent.
fn push(kernel: &mut dyn Publisher, row: &Row) -> Learned {
    let unsent = |code: String| (code, Json::object([("unsent", Json::bool(true))]));
    let made = Made {
        full_name: row.made.clone(),
        id: row.made_id,
    };
    let repository = repos::split(&row.made).ok_or_else(|| unsent(repos::NAME_INVALID.into()))?;
    create::still(kernel, &made, row.plan.is_private).map_err(unsent)?;
    let token = repos::token(kernel).map_err(unsent)?;
    match kernel
        .push(repository, &row.commit, &row.branch, token)
        .map_err(code_of)
    {
        Ok(()) => Ok(Json::object([])),
        Err(code) if code == NOT_KEPT => Err(unsent(code)),
        Err(code) if code == PUSH_FAILED => {
            create::still(kernel, &made, row.plan.is_private).map_err(stopped)?;
            Err(stopped(code))
        }
        Err(code) => Err(stopped(code)),
    }
}

/// Points the project at the repository its commit is now in.
fn settle(kernel: &mut dyn Publisher, project: &str, row: &Row) -> Learned {
    let repository = repos::split(&row.made).ok_or_else(|| stopped(repos::NAME_INVALID))?;
    kernel
        .attach(project, repository, &row.branch, &row.commit)
        .map(|origin| Json::object([("origin", Json::bool(origin))]))
        .map_err(|refusal| stopped(code_of(refusal)))
}

/// Sets the rules the publish was approved with and reads them back.
fn ruling(kernel: &mut dyn Publisher, project: &str, row: &Row) -> Learned {
    match rules::apply(kernel, project, &row.published()) {
        Ok((None, learned)) => Ok(learned),
        Ok((Some(code), learned)) => Err((code, learned)),
        Err(refusal) => Err(stopped(code_of(refusal))),
    }
}
