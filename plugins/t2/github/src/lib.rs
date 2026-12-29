#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod account;
mod create;
mod defaults;
#[cfg(test)]
mod fake;
mod ignore;
mod owners;
mod prompt;
mod publish;
mod repos;
mod rules;
#[cfg(test)]
mod unapproved_tests;

use alloc::string::String;
use alloc::vec::Vec;

use crate::account::Live;
use crate::publish::Approval;
use sdk::Refusal;
use sdk::generated::github::{
    CloneStatus, Ended, OwnerList, Plan, PromptAnswer, Publish, RepoPage, RuleChoice, RuleReport,
    Serve, Status, Work,
};

/// The job id no attempt has. Finishing it ends the wait for a paste's write and queues the
/// deletion of a token that no sign-in and no account wants.
pub const PASTE_SETTLED_JOB: &str = "paste.0";
/// The bytes a project's id may hold.
pub const PROJECT_BYTES_MAX: usize = 4096;
/// The bytes a GitHub login or organization name may hold.
pub const OWNER_BYTES_MAX: usize = 39;
/// The bytes a repository name may hold.
pub const NAME_BYTES_MAX: usize = 100;
/// The bytes an `owner/name` pair may hold.
pub const FULL_NAME_BYTES_MAX: usize = OWNER_BYTES_MAX + 1 + NAME_BYTES_MAX;
/// The bytes a repository description may hold.
pub const DESCRIPTION_BYTES_MAX: usize = 350;
/// The bytes a path inside a project may hold.
pub const PATH_BYTES_MAX: usize = 1024;
/// The bytes one ignore line may hold.
pub const LINE_BYTES_MAX: usize = 256;
/// The ignore lines one approval may hold.
pub const LINES_MAX: usize = 200;
/// The bytes all the ignore lines of one approval may hold, the most a `text` carries.
pub const LINES_BYTES_MAX: usize = sdk::TEXT_BYTES_MAX;
/// The bytes a rule id, a job kind or a fixed code may hold.
pub const WORD_BYTES_MAX: usize = 64;
/// The branch rules one list may hold.
pub const RULES_MAX: usize = 25;
/// The repositories one page may hold.
pub const REPOS_PAGE_MAX: usize = 50;
/// The owner logins one reply may hold.
pub const OWNERS_MAX: usize = 64;
/// The scan findings one reply may hold.
pub const FINDINGS_MAX: usize = sdk::LIST_ITEMS_MAX;
/// The check names one rule report may hold.
pub const CHECKS_MAX: usize = 50;

/// One input a verb measures before it answers.
#[derive(Debug, Clone, Copy)]
pub enum Input<'a> {
    /// A text and the most bytes it may hold.
    Text(&'a str, usize),
    /// A list, the most items it may hold and the most bytes each may hold.
    List(&'a [String], usize, usize),
    /// Ignore lines in one newline separated text, held to the three line limits.
    Lines(&'a str),
}

impl Input<'_> {
    fn fits(self) -> bool {
        match self {
            Input::Text(text, bytes) => text.len() <= bytes,
            Input::List(items, count, bytes) => {
                items.len() <= count && items.iter().all(|item| item.len() <= bytes)
            }
            Input::Lines(text) => {
                text.len() <= LINES_BYTES_MAX
                    && text.lines().count() <= LINES_MAX
                    && text.lines().all(|line| line.len() <= LINE_BYTES_MAX)
            }
        }
    }
}

/// The answer of a verb that has no code yet. Input: every text and list the verb was
/// given. Output: never a value; `github_input_too_large` when one is over its limit,
/// else `github_not_ready`.
pub fn answer<T>(inputs: &[Input<'_>]) -> Result<T, Refusal> {
    measured(inputs)?;
    Err(Refusal::Failed {
        code: "github_not_ready".into(),
    })
}

/// Holds every input to its limit. Input: the texts and lists. Output: nothing, or
/// `github_input_too_large`.
fn measured(inputs: &[Input<'_>]) -> Result<(), Refusal> {
    match inputs.iter().all(|input| input.fits()) {
        true => Ok(()),
        false => Err(Refusal::Rejected {
            code: "github_input_too_large".into(),
        }),
    }
}

/// The GitHub plugin's server for the `github` stem. The sign-in by device code or a pasted
/// token, the account, signing out, the list of repositories, cloning, publishing and the rules of
/// a published repository work; signing in through the GitHub CLI refuses.
pub struct Github {
    sign_in: bool,
}

impl Github {
    /// The server. Input: whether this system may sign in. Output: the server.
    pub const fn new(sign_in: bool) -> Github {
        Github { sign_in }
    }
}

/// The served provider the host's generated `served()` names for the `github` stem. Sign-in
/// is off on Linux, where a sandboxed agent is not yet shown to be unable to reach the
/// desktop's secret store.
pub static GITHUB: Github = Github::new(!cfg!(target_os = "linux"));

impl Serve for Github {
    /// Serves github.status. Output: the sign-in's state.
    fn status(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<Status, Refusal> {
        account::status(&Live(host), self.sign_in)
    }

    /// Serves github.sign_in. Output: the refusal of a sign-in
    /// that may not start.
    fn sign_in(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<(), Refusal> {
        account::sign_in(&mut Live(host), self.sign_in)
    }

    /// Serves github.cancel_sign_in. Output: nothing, or the kernel's refusal.
    fn cancel_sign_in(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<(), Refusal> {
        account::cancel(&mut Live(host))
    }

    /// Serves github.use_cli. Output: the refusal of [`answer`].
    fn use_cli(&self, _host: &dyn sdk::Host, _caller: &'static str) -> Result<(), Refusal> {
        answer(&[])
    }

    /// Serves github.save_token. Output: nothing, or the refusal of a paste that may not
    /// be kept.
    fn save_token(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<(), Refusal> {
        account::save_token(&mut Live(host), self.sign_in)
    }

    /// Serves github.sign_out. Output: nothing, or the kernel's refusal.
    fn sign_out(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<(), Refusal> {
        account::sign_out(&mut Live(host))?;
        repos::forget(&mut Live(host))?;
        owners::forget(&mut Live(host))
    }

    /// Serves github.repos. Input: the page. Output: the list as last read.
    fn repos(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        page: u32,
    ) -> Result<RepoPage, Refusal> {
        repos::repos(&Live(host), page)
    }

    /// Serves github.repos_load. Input: the page. Output: nothing once its read is queued.
    fn repos_load(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        page: u32,
    ) -> Result<(), Refusal> {
        repos::load(&mut Live(host), page)
    }

    /// Serves github.clone. Input: `owner/name`. Output: nothing once it is queued.
    fn clone(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        full_name: String,
    ) -> Result<(), Refusal> {
        measured(&[Input::Text(&full_name, FULL_NAME_BYTES_MAX)])?;
        repos::start_clone(&mut Live(host), &full_name)
    }

    /// Serves github.clone_status. Output: how the latest clone is going.
    fn clone_status(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
    ) -> Result<CloneStatus, Refusal> {
        repos::clone_status(&Live(host))
    }

    /// Serves github.owners. Output: the accounts as last read.
    fn owners(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<OwnerList, Refusal> {
        owners::owners(&Live(host))
    }

    /// Serves github.owners_load. Output: nothing once their read is queued.
    fn owners_load(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<(), Refusal> {
        owners::load(&mut Live(host))
    }

    /// Serves github.publish_start. Inputs: the project and the plan. Output: nothing once
    /// the look at the project is queued.
    fn publish_start(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        plan: Plan,
    ) -> Result<(), Refusal> {
        measured(&[
            Input::Text(&project, PROJECT_BYTES_MAX),
            Input::Text(&plan.owner, OWNER_BYTES_MAX),
            Input::Text(&plan.name, NAME_BYTES_MAX),
            Input::Text(&plan.description, DESCRIPTION_BYTES_MAX),
        ])?;
        publish::start(&mut Live(host), &project, plan)
    }

    /// Serves github.publish. Input: the project. Output: how its publish stands.
    fn publish(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<Publish, Refusal> {
        measured(&[Input::Text(&project, PROJECT_BYTES_MAX)])?;
        publish::publish(&Live(host), &project)
    }

    /// Serves github.publish_approve. Inputs: the project and all the sheet showed. Output:
    /// nothing once the publish is queued.
    fn publish_approve(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        account: String,
        full_name: String,
        is_private: bool,
        description: String,
        docs: bool,
        sends: String,
        older: Vec<String>,
        older_count: u32,
        lines: String,
    ) -> Result<(), Refusal> {
        measured(&[
            Input::Text(&project, PROJECT_BYTES_MAX),
            Input::Text(&account, OWNER_BYTES_MAX),
            Input::Text(&full_name, FULL_NAME_BYTES_MAX),
            Input::Text(&description, DESCRIPTION_BYTES_MAX),
            Input::List(&older, FINDINGS_MAX, PATH_BYTES_MAX),
            Input::Lines(&lines),
        ])?;
        let approval = Approval {
            account,
            full_name,
            is_private,
            description,
            docs,
            sends,
            older,
            older_count,
            lines,
        };
        publish::approve(&mut Live(host), &project, approval)
    }

    /// Serves github.publish_exclude. Inputs: the project and a file that blocks its publish.
    /// Output: nothing once a new look is queued.
    fn publish_exclude(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        path: String,
    ) -> Result<(), Refusal> {
        measured(&[
            Input::Text(&project, PROJECT_BYTES_MAX),
            Input::Text(&path, PATH_BYTES_MAX),
        ])?;
        publish::exclude(&mut Live(host), &project, &path)
    }

    /// Serves github.publish_recheck. Input: the project. Output: nothing once a new look is
    /// queued.
    fn publish_recheck(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<(), Refusal> {
        measured(&[Input::Text(&project, PROJECT_BYTES_MAX)])?;
        publish::recheck(&mut Live(host), &project)
    }

    /// Serves github.publish_continue. Input: the project. Output: nothing once the step it
    /// stopped at is queued again.
    fn publish_continue(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<(), Refusal> {
        measured(&[Input::Text(&project, PROJECT_BYTES_MAX)])?;
        publish::go_on(&mut Live(host), &project)
    }

    /// Serves github.publish_discard. Input: the project. Output: nothing.
    fn publish_discard(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<(), Refusal> {
        measured(&[Input::Text(&project, PROJECT_BYTES_MAX)])?;
        publish::discard(&mut Live(host), &project)
    }

    /// Serves github.prompt. Input: the project. Output: whether to offer publishing it.
    fn prompt(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<bool, Refusal> {
        measured(&[Input::Text(&project, PROJECT_BYTES_MAX)])?;
        prompt::prompt(&Live(host), &project)
    }

    /// Serves github.prompt_load. Input: the project. Output: nothing once the look is queued.
    fn prompt_load(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<(), Refusal> {
        measured(&[Input::Text(&project, PROJECT_BYTES_MAX)])?;
        prompt::load(&mut Live(host), &project)
    }

    /// Serves github.answer_prompt. Inputs: the project and the answer. Output: nothing.
    fn answer_prompt(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        answer: PromptAnswer,
    ) -> Result<(), Refusal> {
        measured(&[Input::Text(&project, PROJECT_BYTES_MAX)])?;
        prompt::answer(&mut Live(host), &project, answer)
    }

    /// Serves github.defaults. Output: every rule and whether a new repository starts with it.
    fn defaults(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
    ) -> Result<Vec<RuleChoice>, Refusal> {
        defaults::defaults(&Live(host))
    }

    /// Serves github.save_defaults. Input: the rules to change. Output: nothing.
    fn save_defaults(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        rules: Vec<RuleChoice>,
    ) -> Result<(), Refusal> {
        let names: Vec<String> = rules.iter().map(|choice| choice.rule.clone()).collect();
        measured(&[Input::List(&names, RULES_MAX, WORD_BYTES_MAX)])?;
        defaults::save(&mut Live(host), &rules)
    }

    /// Serves github.rules. Input: the project. Output: its repository's rules as last read.
    fn rules(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<RuleReport, Refusal> {
        measured(&[Input::Text(&project, PROJECT_BYTES_MAX)])?;
        rules::rules(&Live(host), &project)
    }

    /// Serves github.rules_load. Input: the project. Output: nothing once the read is queued.
    fn rules_load(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<(), Refusal> {
        measured(&[Input::Text(&project, PROJECT_BYTES_MAX)])?;
        rules::load(&mut Live(host), &project)
    }

    /// Serves github.set_rule. Inputs: the project, the rule and whether it is to be on.
    /// Output: nothing once the change is queued.
    fn set_rule(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        rule: String,
        on: bool,
    ) -> Result<(), Refusal> {
        measured(&[
            Input::Text(&project, PROJECT_BYTES_MAX),
            Input::Text(&rule, WORD_BYTES_MAX),
        ])?;
        rules::set(&mut Live(host), &project, &rule, on)
    }

    /// Serves github.take. Input: the clock. Output: the job that is due.
    fn take(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        now_ms: u64,
    ) -> Result<Option<Work>, Refusal> {
        let mut kernel = Live(host);
        if let Some(work) = account::take(&mut kernel, self.sign_in, now_ms)? {
            return Ok(Some(work));
        }
        if let Some(work) = repos::take(&mut kernel)? {
            return Ok(Some(work));
        }
        if let Some(work) = owners::take(&mut kernel)? {
            return Ok(Some(work));
        }
        if let Some(work) = prompt::take(&mut kernel, now_ms)? {
            return Ok(Some(work));
        }
        if let Some(work) = rules::take(&mut kernel, now_ms)? {
            return Ok(Some(work));
        }
        publish::take(&mut kernel, now_ms)
    }

    /// Serves github.run. Input: the job. Output: what it learned.
    fn run(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        work: Work,
    ) -> Result<Ended, Refusal> {
        measured(&[
            Input::Text(&work.job, WORD_BYTES_MAX),
            Input::Text(
                work.project.as_deref().unwrap_or_default(),
                PROJECT_BYTES_MAX,
            ),
        ])?;
        match work.job.as_str() {
            job if repos::owns(job) => repos::run(&mut Live(host), work),
            job if owners::owns(job) => owners::run(&mut Live(host), work),
            job if prompt::owns(job) => prompt::run(&mut Live(host), work),
            job if rules::owns(job) => rules::run(&mut Live(host), work),
            job if publish::owns(job) => publish::run(&mut Live(host), work),
            _ => account::run(&mut Live(host), work),
        }
    }

    /// Serves github.finish. Input: the ended job. Output: nothing, or why not.
    fn finish(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        ended: Ended,
    ) -> Result<(), Refusal> {
        measured(&[
            Input::Text(&ended.job, WORD_BYTES_MAX),
            Input::Text(
                ended.project.as_deref().unwrap_or_default(),
                PROJECT_BYTES_MAX,
            ),
            Input::Text(ended.code.as_deref().unwrap_or_default(), WORD_BYTES_MAX),
        ])?;
        match ended.job.as_str() {
            job if repos::owns(job) => repos::finish(&mut Live(host), ended),
            job if owners::owns(job) => owners::finish(&mut Live(host), ended),
            job if prompt::owns(job) => prompt::finish(&mut Live(host), ended),
            job if rules::owns(job) => rules::finish(&mut Live(host), ended),
            job if publish::owns(job) => publish::finish(&mut Live(host), ended),
            _ => account::finish(&mut Live(host), ended),
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;

    fn code(inputs: &[Input<'_>]) -> String {
        match answer::<()>(inputs) {
            Err(Refusal::Failed { code } | Refusal::Rejected { code }) => code,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn ignore_lines_are_held_to_their_count_their_length_and_their_total() {
        let full = "a\n".repeat(LINES_MAX);
        assert_eq!(code(&[Input::Lines(&full)]), "github_not_ready");
        let many = "a\n".repeat(LINES_MAX + 1);
        let long = "a".repeat(LINE_BYTES_MAX + 1);
        let big = ("a".repeat(LINE_BYTES_MAX) + "\n").repeat(LINES_BYTES_MAX / LINE_BYTES_MAX + 1);
        for over in [&many, &long, &big] {
            assert_eq!(code(&[Input::Lines(over)]), "github_input_too_large");
        }
    }

    #[test]
    fn an_input_at_its_limit_is_not_ready_and_one_over_is_too_large() {
        let at = "a".repeat(NAME_BYTES_MAX);
        let over = "a".repeat(NAME_BYTES_MAX + 1);
        assert_eq!(
            code(&[Input::Text(&at, NAME_BYTES_MAX)]),
            "github_not_ready"
        );
        assert_eq!(
            code(&[Input::Text(&over, NAME_BYTES_MAX)]),
            "github_input_too_large"
        );
        let full = vec![at.clone(); 2];
        let long = vec![over];
        let many = vec![at; 3];
        assert_eq!(
            code(&[Input::List(&full, 2, NAME_BYTES_MAX)]),
            "github_not_ready"
        );
        for list in [&long, &many] {
            assert_eq!(
                code(&[Input::List(list, 2, NAME_BYTES_MAX)]),
                "github_input_too_large"
            );
        }
    }
}
