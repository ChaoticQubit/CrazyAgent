use super::ProjectSandbox;
use super::hidden_held::Held;
use crate::paths::{any_case, clean_absolute, regex_escape};
use crate::profile::consts::SBPL_STRING_MAX;
use crate::profile::seatbelt::seatbelt_pattern;
use std::fs;
use std::io::ErrorKind;

/// The rule that denies moving or removing the folders a filter matches. Input: the filter.
/// Output: the rule.
fn unmoved(folders: &str) -> String {
    format!(
        "(deny file-write-unlink\n  (require-all\n    (vnode-type DIRECTORY)\n    {folders}))\n"
    )
}

/// How many folders [`above`] names one inside the other: the profile reader ends without a word
/// past 16 groups in each other.
const NAMED_MAX: usize = 8;

/// The most letters a pattern leaves optional: past twice as many Seatbelt takes seconds to read
/// it or ends.
const OPTIONAL_MAX: usize = 12;

/// [`any_case`] with each `i` as one bracket class that takes one or more, since Seatbelt reads a
/// dozen of its groups with a dotless i for seconds or ends. It matches more, so it holds only in
/// a deny. Input: the path. Output: the spelling.
fn cased(path: &str) -> String {
    any_case(path).replace("(i|I|ı)", "[iIı]+")
}

/// How a path is spelled in a pattern: in any letter case, or as it is written for one with so
/// many letters that fold together that Seatbelt could not read it. Input: the path. Output: the
/// spelling.
fn spelling(path: &str) -> fn(&str) -> String {
    match cased(path).matches(")?").count() <= OPTIONAL_MAX {
        true => cased,
        false => regex_escape,
    }
}

/// The Seatbelt filter for a relative path under folders a pattern matches, in any letter case.
/// Inputs: the pattern after `^`, ending in a slash, and the path. Output: what holds it and
/// everything below it: one regex, or when that is longer than Seatbelt reads, one for each part
/// of the path at its own depth. A part too long in every spelling is held as it is written, and
/// one too deep for any is left out, so the filter then holds more folders and never fewer. With
/// no part that fits, the one regex, which an install refuses.
fn filter(folders: &str, relative: &str) -> String {
    let end = "(/|$)";
    let whole = format!("^{folders}{}{end}", spelling(relative)(relative));
    let mut held = String::new();
    if whole.len() > SBPL_STRING_MAX {
        let mut above = format!("^{folders}");
        let mut parts = relative.split('/').peekable();
        while let Some(part) = parts.next() {
            let end = parts.peek().map_or(end, |_| "/");
            let body = [spelling(part)(part), regex_escape(part)]
                .map(|name| format!("{above}{name}{end}"))
                .into_iter()
                .find(|body| body.len() <= SBPL_STRING_MAX);
            if let Some(body) = body {
                held.push_str(&format!("\n    (regex #\"{body}\")"));
            }
            above.push_str("[^/]+/");
        }
    }
    match held.is_empty() {
        true => format!("(regex #\"{whole}\")"),
        false => format!("(require-all{held})"),
    }
}

/// The Seatbelt filter for each folder above a relative path, under folders a pattern matches,
/// in any letter case. Inputs: the pattern after `^`, ending in a slash, and the path. Output:
/// one regex, whose folders past [`NAMED_MAX`] or what Seatbelt reads stand for any folder there,
/// or none for a path right under those folders. A first folder too long in every spelling is
/// held as it is written.
fn above(folders: &str, relative: &str) -> Option<String> {
    let parts: Vec<&str> = relative.split('/').collect();
    let (_, parts) = parts.split_last().filter(|(_, above)| !above.is_empty())?;
    let body = |spelled: fn(&str) -> String, named: usize| {
        let names: Vec<String> = parts[..named].iter().map(|part| spelled(part)).collect();
        let rest = match named < parts.len() {
            true => "(/[^/]+)*",
            false => "",
        };
        format!(
            "^{folders}{}{rest}{}$",
            names.join("(/"),
            ")?".repeat(named - 1)
        )
    };
    let body = (1..=parts.len().min(NAMED_MAX))
        .rev()
        .map(|named| body(spelling(relative), named))
        .find(|body| body.len() <= SBPL_STRING_MAX)
        .unwrap_or_else(|| body(regex_escape, 1));
    Some(format!("(regex #\"{body}\")"))
}

impl ProjectSandbox {
    /// The pattern of the project's copies, ending in the slash after a copy's own name: each
    /// folder in the engine's, the project's or Claude Code's `worktrees` and in the teammates'
    /// folder, also inside another copy, in any letter case. Output: the pattern after `^`.
    fn copies(&self) -> String {
        let state = any_case(self.hooks.crazyagent_directory);
        let claude = any_case(".claude");
        let worktrees = any_case("worktrees");
        let teammates = any_case(self.hooks.teammates_folder);
        format!(
            "{}((/({state}|{claude}))?/{worktrees}/[^/]+|/{teammates}/[^/]+)+/",
            seatbelt_pattern(&self.project_root)
        )
    }

    /// The pattern of every copy, every folder that holds copies and every landing folder.
    /// Output: the whole pattern, anchored.
    fn copy_folders(&self) -> String {
        let state = any_case(self.hooks.crazyagent_directory);
        let claude = any_case(".claude");
        let worktrees = any_case("worktrees");
        let teammates = any_case(self.hooks.teammates_folder);
        let landing = any_case("landing-");
        format!(
            "^{}((/({state}|{claude}))?/{worktrees}/[^/]+|/{teammates}/[^/]+|/{state}/{landing}[^/]*)*(/({state}|{claude}))?(/{worktrees}|/{teammates})?$",
            seatbelt_pattern(&self.project_root)
        )
    }

    /// The Seatbelt rules that keep each hidden folder of the project closed at the same place
    /// in every copy of the project and in what the host sets aside of a copy, also in one made
    /// after the launch, as the project's own folder is and in any letter case. No folder is
    /// cloned whole, and no folder above a hidden one is moved where the sandbox could move it
    /// or in a copy that holds it at the launch, since either would give the files a path no
    /// rule names. A copy without the hidden folder keeps its folders free to move, unless the
    /// copies cannot all be named: then every folder of and above a copy stays where it is.
    /// Input: the policy. Output: the rules, empty when it hides no folder inside the project.
    pub(super) fn hidden_copies_rule(&self) -> String {
        let hidden: Vec<&str> = self
            .hidden
            .iter()
            .filter(|folder| clean_absolute(folder))
            .filter_map(|folder| folder.strip_prefix(&self.project_root).ok()?.to_str())
            .filter(|relative| !relative.is_empty())
            .collect();
        if hidden.is_empty() {
            return String::new();
        }
        let project = seatbelt_pattern(&self.project_root);
        let copies = self.copies();
        let aside = format!(
            "{project}/{}/{}[^/]*/(.+/)?",
            any_case(".git"),
            any_case("crazyagent-")
        );
        let landing = format!(
            "{project}/{}/{}[^/]*/",
            any_case(self.hooks.crazyagent_directory),
            any_case("landing-")
        );
        let mut text =
            String::from("(deny file-read* file-write* process-exec file-link file-clone");
        for relative in &hidden {
            for folders in [&copies, &aside, &landing] {
                text.push_str(&format!("\n  {}", filter(folders, relative)));
            }
        }
        text.push_str(")\n(deny file-clone (vnode-type DIRECTORY))\n");
        let held = self.held_copies(&hidden);
        for relative in &hidden {
            let mut under = Vec::new();
            match held {
                Held::All => under.extend([&copies, &landing]),
                Held::Named(_) if self.moves_above(relative) => under.push(&copies),
                Held::Named(_) => {}
            }
            let root = format!("{project}/");
            if self.moves_above(relative) {
                under.push(&root);
            }
            for folders in under {
                if let Some(folders) = above(folders, relative) {
                    text.push_str(&unmoved(&folders));
                }
            }
        }
        match held {
            Held::All => text.push_str(&unmoved(&format!("(regex #\"{}\")", self.copy_folders()))),
            Held::Named(folders) if !folders.is_empty() => {
                text.push_str("(deny file-write-unlink");
                for folder in folders {
                    text.push_str(&format!("\n  (literal {folder})"));
                }
                text.push_str(")\n");
            }
            Held::Named(_) => {}
        }
        text
    }

    /// Whether the sandbox could move a folder above a hidden one: it writes the project folder
    /// that holds it, or a copy where it is there or cannot be looked at. Input: the hidden
    /// folder's path from the project folder. Output: the answer.
    fn moves_above(&self, relative: &str) -> bool {
        let here = self.project_root.join(relative);
        self.writable_roots().any(|root| {
            here.starts_with(root)
                || !matches!(
                    fs::symlink_metadata(root.join(relative)).map_err(|error| error.kind()),
                    Err(ErrorKind::NotFound | ErrorKind::NotADirectory)
                )
        })
    }
}
