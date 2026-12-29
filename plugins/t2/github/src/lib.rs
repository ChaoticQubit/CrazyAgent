#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::github::{
    CloneStatus, Ended, OwnerList, Plan, PromptAnswer, Publish, RepoPage, RuleChoice, RuleReport,
    Serve, Status, Work,
};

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
    Err(match inputs.iter().all(|input| input.fits()) {
        true => Refusal::Failed {
            code: "github_not_ready".into(),
        },
        false => Refusal::Rejected {
            code: "github_input_too_large".into(),
        },
    })
}

/// The GitHub plugin's server for the `github` stem. It has no code yet: every verb
/// measures its inputs and refuses.
pub struct Github;

/// The served provider the host's generated `served()` names for the `github` stem.
pub static GITHUB: Github = Github;

impl Serve for Github {
    /// Serves github.status. Output: the refusal of [`answer`].
    fn status(&self, _host: &dyn sdk::Host, _caller: &'static str) -> Result<Status, Refusal> {
        answer(&[])
    }

    /// Serves github.sign_in. Output: the refusal of [`answer`].
    fn sign_in(&self, _host: &dyn sdk::Host, _caller: &'static str) -> Result<(), Refusal> {
        answer(&[])
    }

    /// Serves github.cancel_sign_in. Output: the refusal of [`answer`].
    fn cancel_sign_in(&self, _host: &dyn sdk::Host, _caller: &'static str) -> Result<(), Refusal> {
        answer(&[])
    }

    /// Serves github.use_cli. Output: the refusal of [`answer`].
    fn use_cli(&self, _host: &dyn sdk::Host, _caller: &'static str) -> Result<(), Refusal> {
        answer(&[])
    }

    /// Serves github.save_token. Output: the refusal of [`answer`].
    fn save_token(&self, _host: &dyn sdk::Host, _caller: &'static str) -> Result<(), Refusal> {
        answer(&[])
    }

    /// Serves github.sign_out. Output: the refusal of [`answer`].
    fn sign_out(&self, _host: &dyn sdk::Host, _caller: &'static str) -> Result<(), Refusal> {
        answer(&[])
    }

    /// Serves github.repos. Output: the refusal of [`answer`].
    fn repos(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        _page: u32,
    ) -> Result<RepoPage, Refusal> {
        answer(&[])
    }

    /// Serves github.clone. Output: the refusal of [`answer`].
    fn clone(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        full_name: String,
    ) -> Result<(), Refusal> {
        answer(&[Input::Text(&full_name, FULL_NAME_BYTES_MAX)])
    }

    /// Serves github.clone_status. Output: the refusal of [`answer`].
    fn clone_status(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
    ) -> Result<CloneStatus, Refusal> {
        answer(&[])
    }

    /// Serves github.owners. Output: the refusal of [`answer`].
    fn owners(&self, _host: &dyn sdk::Host, _caller: &'static str) -> Result<OwnerList, Refusal> {
        answer(&[])
    }

    /// Serves github.publish_start. Output: the refusal of [`answer`].
    fn publish_start(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        plan: Plan,
    ) -> Result<(), Refusal> {
        answer(&[
            Input::Text(&project, PROJECT_BYTES_MAX),
            Input::Text(&plan.owner, OWNER_BYTES_MAX),
            Input::Text(&plan.name, NAME_BYTES_MAX),
            Input::Text(&plan.description, DESCRIPTION_BYTES_MAX),
        ])
    }

    /// Serves github.publish. Output: the refusal of [`answer`].
    fn publish(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<Publish, Refusal> {
        answer(&[Input::Text(&project, PROJECT_BYTES_MAX)])
    }

    /// Serves github.publish_approve. Output: the refusal of [`answer`].
    fn publish_approve(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        full_name: String,
        _is_private: bool,
        lines: String,
    ) -> Result<(), Refusal> {
        answer(&[
            Input::Text(&project, PROJECT_BYTES_MAX),
            Input::Text(&full_name, FULL_NAME_BYTES_MAX),
            Input::Lines(&lines),
        ])
    }

    /// Serves github.publish_exclude. Output: the refusal of [`answer`].
    fn publish_exclude(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        path: String,
    ) -> Result<(), Refusal> {
        answer(&[
            Input::Text(&project, PROJECT_BYTES_MAX),
            Input::Text(&path, PATH_BYTES_MAX),
        ])
    }

    /// Serves github.publish_recheck. Output: the refusal of [`answer`].
    fn publish_recheck(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<(), Refusal> {
        answer(&[Input::Text(&project, PROJECT_BYTES_MAX)])
    }

    /// Serves github.publish_continue. Output: the refusal of [`answer`].
    fn publish_continue(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<(), Refusal> {
        answer(&[Input::Text(&project, PROJECT_BYTES_MAX)])
    }

    /// Serves github.publish_discard. Output: the refusal of [`answer`].
    fn publish_discard(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<(), Refusal> {
        answer(&[Input::Text(&project, PROJECT_BYTES_MAX)])
    }

    /// Serves github.prompt. Output: the refusal of [`answer`].
    fn prompt(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<bool, Refusal> {
        answer(&[Input::Text(&project, PROJECT_BYTES_MAX)])
    }

    /// Serves github.answer_prompt. Output: the refusal of [`answer`].
    fn answer_prompt(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        _answer: PromptAnswer,
    ) -> Result<(), Refusal> {
        answer(&[Input::Text(&project, PROJECT_BYTES_MAX)])
    }

    /// Serves github.defaults. Output: the refusal of [`answer`].
    fn defaults(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
    ) -> Result<Vec<RuleChoice>, Refusal> {
        answer(&[])
    }

    /// Serves github.save_defaults. Output: the refusal of [`answer`].
    fn save_defaults(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        rules: Vec<RuleChoice>,
    ) -> Result<(), Refusal> {
        let names: Vec<String> = rules.into_iter().map(|choice| choice.rule).collect();
        answer(&[Input::List(&names, RULES_MAX, WORD_BYTES_MAX)])
    }

    /// Serves github.rules. Output: the refusal of [`answer`].
    fn rules(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<RuleReport, Refusal> {
        answer(&[Input::Text(&project, PROJECT_BYTES_MAX)])
    }

    /// Serves github.set_rule. Output: the refusal of [`answer`].
    fn set_rule(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        rule: String,
        _on: bool,
    ) -> Result<(), Refusal> {
        answer(&[
            Input::Text(&project, PROJECT_BYTES_MAX),
            Input::Text(&rule, WORD_BYTES_MAX),
        ])
    }

    /// Serves github.take. Output: the refusal of [`answer`].
    fn take(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        _now_ms: u64,
    ) -> Result<Option<Work>, Refusal> {
        answer(&[])
    }

    /// Serves github.run. Output: the refusal of [`answer`].
    fn run(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        work: Work,
    ) -> Result<Ended, Refusal> {
        answer(&[
            Input::Text(&work.job, WORD_BYTES_MAX),
            Input::Text(
                work.project.as_deref().unwrap_or_default(),
                PROJECT_BYTES_MAX,
            ),
        ])
    }

    /// Serves github.finish. Output: the refusal of [`answer`].
    fn finish(
        &self,
        _host: &dyn sdk::Host,
        _caller: &'static str,
        ended: Ended,
    ) -> Result<(), Refusal> {
        answer(&[
            Input::Text(&ended.job, WORD_BYTES_MAX),
            Input::Text(
                ended.project.as_deref().unwrap_or_default(),
                PROJECT_BYTES_MAX,
            ),
            Input::Text(ended.code.as_deref().unwrap_or_default(), WORD_BYTES_MAX),
        ])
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
