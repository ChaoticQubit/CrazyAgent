#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::string::String;

use sdk::Refusal;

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
/// The bytes a rule id, a job kind or a fixed code may hold.
pub const WORD_BYTES_MAX: usize = 64;
/// The branch rules one list may hold.
pub const RULES_MAX: usize = 25;
/// The repositories one page may hold.
pub const REPOS_PAGE_MAX: usize = 50;
/// The owner logins one reply may hold.
pub const OWNERS_MAX: usize = 64;
/// The scan findings one reply may hold.
pub const FINDINGS_MAX: usize = 200;
/// The check names one rule report may hold.
pub const CHECKS_MAX: usize = 50;

/// One input a verb measures before it answers.
#[derive(Debug, Clone, Copy)]
pub enum Input<'a> {
    /// A text and the most bytes it may hold.
    Text(&'a str, usize),
    /// A list, the most items it may hold and the most bytes each may hold.
    List(&'a [String], usize, usize),
}

impl Input<'_> {
    fn fits(self) -> bool {
        match self {
            Input::Text(text, bytes) => text.len() <= bytes,
            Input::List(items, count, bytes) => {
                items.len() <= count && items.iter().all(|item| item.len() <= bytes)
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
