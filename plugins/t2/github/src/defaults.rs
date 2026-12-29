//! The rules the owner wants for new repositories.

use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::github::RuleChoice;
use sdk::json::Json;

use crate::account::{Kernel, stored};
use crate::publish::texts;
use crate::repos::rejected;
use crate::rules::{Chosen, Rule, chosen, words};

const KEY: &str = "defaults";

/// The rules a new repository starts with. Input: the kernel. Output: the owner's choice, or
/// every rule but signed commits before there is one.
pub(crate) fn wanted(kernel: &dyn Kernel) -> Result<Chosen, Refusal> {
    Ok(match stored(kernel, KEY)? {
        Some(value) => chosen(&texts(&value, "on")),
        None => Rule::defaults(),
    })
}

/// Every rule in order, each with whether it is on for a new repository. Input: the kernel.
pub(crate) fn defaults(kernel: &dyn Kernel) -> Result<Vec<RuleChoice>, Refusal> {
    let on = wanted(kernel)?;
    let choice = |(rule, word): (Rule, &str)| RuleChoice {
        rule: word.into(),
        on: on.contains(&rule),
    };
    Ok(Rule::ALL.into_iter().map(choice).collect())
}

/// Keeps the owner's choice for the rules named; every other rule stays as it was. A repository
/// already published does not change. Inputs: the kernel and the choices. Output: nothing.
///
/// # Errors
///
/// `github_rule_unknown`, or the kernel's refusal.
pub(crate) fn save(kernel: &mut dyn Kernel, choices: &[RuleChoice]) -> Result<(), Refusal> {
    let mut on = wanted(kernel)?;
    for choice in choices {
        let rule = Rule::of(&choice.rule).ok_or_else(|| rejected("github_rule_unknown"))?;
        match choice.on {
            true => on.insert(rule),
            false => on.remove(&rule),
        };
    }
    kernel.put(KEY, Json::object([("on", words(&on))]).write())?;
    kernel.changed()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Fake;

    fn choice(rule: &str, on: bool) -> RuleChoice {
        RuleChoice {
            rule: rule.into(),
            on,
        }
    }

    #[test]
    fn every_rule_but_signed_commits_starts_on_and_the_owner_s_choice_is_kept() {
        let mut fake = Fake::new();
        let shown = defaults(&fake).unwrap();
        assert_eq!(shown.len(), Rule::ALL.len());
        let off: Vec<_> = shown.iter().filter(|choice| !choice.on).collect();
        assert_eq!(off, [&choice("signed_commits", false)]);

        save(
            &mut fake,
            &[choice("wiki_off", false), choice("signed_commits", true)],
        )
        .unwrap();
        let off = |fake: &Fake| -> Vec<_> {
            let shown = defaults(fake).unwrap();
            shown.into_iter().filter(|choice| !choice.on).collect()
        };
        assert_eq!(off(&fake), [choice("wiki_off", false)]);
        assert!(
            save(
                &mut fake,
                &[choice("issues_on", false), choice("other", true)]
            )
            .is_err()
        );
        assert_eq!(off(&fake), [choice("wiki_off", false)], "all or nothing");
    }
}
