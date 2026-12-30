use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::projects::{
    CommandList, CommandMode, CommandProblem, OverviewTabId, ProjectCommand,
};
use sdk::generated::storage;

use crate::edit::registered;
use crate::overview::overview;
use crate::page::record_invalid;

/// The most bytes one offered command holds, as in 2.4.4.
const COMMAND_BYTES_MAX: usize = 512;

/// The most lines one list holds, as in 2.4.4.
const COMMANDS_MAX: usize = 200;

/// The key prefix of a project's saved Run choice.
pub(crate) const MODE: &str = "m/";

/// The punctuation a word outside quotes may hold, as in 2.4.4.
const BARE: &str = "-_./:=,@+%";

/// The info words that mark a fenced block as shell script.
const SCRIPTS: [&str; 4] = ["sh", "bash", "shell", "zsh"];

/// The info word that marks a fenced block as a shell session, where only prompt lines count.
const SESSION: &str = "console";

/// The first words a shell reads as its own grammar and not as a program.
const KEYWORDS: [&str; 20] = [
    "if",
    "then",
    "elif",
    "else",
    "fi",
    "for",
    "foreach",
    "while",
    "until",
    "do",
    "done",
    "case",
    "esac",
    "select",
    "function",
    "repeat",
    "time",
    "coproc",
    "nocorrect",
    "end",
];

/// The first words of a command that may run on over later lines.
const OPENERS: [&str; 8] = [
    "if", "for", "foreach", "while", "until", "case", "select", "function",
];

/// The last words that show such a command ended on its own line.
const CLOSERS: [&str; 4] = ["fi", "done", "esac", "end"];

/// The words by which a shell runs or lists lines of its own history again.
const HISTORY: [&str; 4] = ["r", "fc", "hist", "history"];

/// The first words that make a shell run the words after them itself.
const RUNNERS: [&str; 7] = [
    "builtin", "command", "exec", "eval", "noglob", "emulate", "trap",
];

/// The one rule for a line the owner may be asked to run: a single simple command of
/// printable ASCII, which a login shell runs as written, with no expansion, chaining or
/// redirection. Input: one line. Output: none when it may be offered, else why not.
fn problem(line: &str) -> Option<CommandProblem> {
    use sdk::generated::projects::CommandProblem as P;

    if line.len() > COMMAND_BYTES_MAX {
        return Some(P::TooLong);
    }
    if let Some(odd) = line.chars().find(|c| !(' '..='~').contains(c)) {
        return Some(match odd {
            '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}' => P::LineBreak,
            odd if hidden(odd) => P::HiddenCharacter,
            _ => P::LookAlikeCharacter,
        });
    }
    let mut quote = None;
    let mut word_empty = true;
    for character in line.chars() {
        match quote {
            Some(open) if character == open => quote = None,
            Some(_) => match character {
                '$' => return Some(P::Variable),
                '`' => return Some(P::Substitution),
                '\\' => return Some(P::Backslash),
                '!' => return Some(P::History),
                _ => {}
            },
            None => match character {
                '\'' | '"' => quote = Some(character),
                '=' if word_empty => return Some(P::Variable),
                ' ' => {}
                c if c.is_ascii_alphanumeric() || BARE.contains(c) => {}
                ';' | '&' | '|' => return Some(P::Chaining),
                '<' | '>' => return Some(P::Redirect),
                '$' => return Some(P::Variable),
                '`' | '(' | ')' => return Some(P::Substitution),
                '\\' => return Some(P::Backslash),
                '#' => return Some(P::Comment),
                '!' | '^' => return Some(P::History),
                _ => return Some(P::Wildcard),
            },
        }
        if quote.is_none() && character == ' ' {
            word_empty = true;
        } else if !matches!(character, '\'' | '"') {
            word_empty = false;
        }
    }
    if quote.is_some() {
        return Some(P::OpenQuote);
    }
    let line = line.trim_start_matches(' ');
    let word = line.split(' ').next().unwrap_or_default();
    let first = word.trim_start_matches(['"', '\'']).chars().next();
    if first == Some('-') {
        return Some(P::LeadingDash);
    }
    let name = line.split([' ', '"', '\'']).next().unwrap_or_default();
    if name.contains('=') {
        return Some(P::Assignment);
    }
    if !first.is_some_and(|c| c.is_ascii_alphanumeric() || "./_".contains(c)) {
        return Some(P::NotAProgram);
    }
    if KEYWORDS.contains(&word) {
        return Some(P::Keyword);
    }
    if runs_history(line) {
        return Some(P::History);
    }
    None
}

/// Whether a line's program is a shell's own history command, as the shell reads it with its
/// quotes removed, also when another shell word runs it. Input: a line with no leading space
/// whose quotes are closed.
fn runs_history(line: &str) -> bool {
    let mut quote = None;
    let end = line.find(|character| {
        match quote {
            Some(open) if character == open => quote = None,
            None if matches!(character, '\'' | '"') => quote = Some(character),
            _ => {}
        }
        quote.is_none() && character == ' '
    });
    let (first, rest) = line.split_at(end.unwrap_or(line.len()));
    let first = first.replace(['\'', '"'], "");
    HISTORY.contains(&first.as_str())
        || RUNNERS.contains(&first.as_str())
            && rest
                .replace(['\'', '"'], "")
                .split(|c: char| !(c.is_ascii_alphanumeric() || BARE.contains(c)))
                .any(|word| HISTORY.contains(&word))
}

/// Whether a character draws as nothing or reorders what is drawn around it.
pub(crate) fn hidden(character: char) -> bool {
    character.is_control()
        || matches!(character, '\u{200d}' | '\u{fe0f}' | '\u{feff}')
        || sdk::text::hides(character.encode_utf8(&mut [0; 4]))
}

/// What one line of a script means for the lines after it.
struct Carry {
    /// The next line finishes this command.
    joins: bool,
    /// The rest of the block may belong to this command.
    opens: bool,
}

/// Reads whether a line's command goes on after it. Input: one trimmed script line.
fn carry(line: &str) -> Carry {
    let mut bare = String::new();
    let mut quote = None;
    let mut escaped = false;
    for character in line.chars() {
        if escaped {
            escaped = false;
            bare.push('q');
        } else if character == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(open) = quote {
            if character == open {
                quote = None;
            }
            bare.push('q');
        } else if character == '\'' || character == '"' {
            quote = Some(character);
            bare.push('q');
        } else if character == '#'
            && (bare.is_empty() || bare.ends_with([' ', '\t', ';', '&', '|', '(']))
        {
            break;
        } else {
            bare.push(character);
        }
    }
    let bare = bare.trim_end();
    let mut words = bare.split_whitespace();
    let first = words.next().unwrap_or_default();
    let last = bare.rsplit([' ', '\t', ';']).next().unwrap_or_default();
    Carry {
        joins: escaped || bare.ends_with('|') || bare.ends_with("&&"),
        opens: quote.is_some()
            || bare.replace("<<<", "").contains("<<")
            || bare.ends_with(['{', '('])
            || (OPENERS.contains(&first) && !CLOSERS.contains(&last)),
    }
}

/// A line that may open or close a fenced block: its mark, the mark's length and the words
/// after it. Input: a trimmed line.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let mark = line.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let info = line.trim_start_matches(mark);
    let length = line.len() - info.len();
    if length < 3 || (mark == '`' && info.contains('`')) {
        return None;
    }
    Some((mark, length, info.trim()))
}

/// A refused line as it may be drawn: every character outside printable ASCII written as its
/// code point, cut at the command bound. Input: the line.
fn written_out(line: &str) -> String {
    let mut shown = String::new();
    for character in line.chars() {
        let piece = if (' '..='~').contains(&character) {
            String::from(character)
        } else {
            format!("\\u{{{:x}}}", u32::from(character))
        };
        if shown.len() + piece.len() > COMMAND_BYTES_MAX {
            shown.push_str("...");
            break;
        }
        shown.push_str(&piece);
    }
    shown
}

/// The command lines of a text's fenced shell blocks, in order, each with why it may not be
/// offered. An offered line's text is the exact command. Input: Markdown. Output: at most
/// `COMMANDS_MAX` lines.
fn listed(text: &str) -> Vec<ProjectCommand> {
    let mut items = Vec::new();
    let mut block: Option<(char, usize, &str)> = None;
    let mut joined = false;
    let mut open = false;
    for raw in text.split('\n') {
        if items.len() == COMMANDS_MAX {
            break;
        }
        let line = raw
            .strip_suffix('\r')
            .unwrap_or(raw)
            .trim_matches([' ', '\t']);
        let Some((mark, length, info)) = block else {
            block = fence(line);
            joined = false;
            open = false;
            continue;
        };
        if fence(line).is_some_and(|(m, l, after)| m == mark && l >= length && after.is_empty()) {
            block = None;
            continue;
        }
        let language = info.split_whitespace().next().unwrap_or_default();
        let prompted = line.strip_prefix("$ ");
        let line = if language == SESSION {
            prompted
        } else if SCRIPTS.contains(&language) {
            Some(prompted.unwrap_or(line))
        } else {
            None
        };
        let Some(line) = line.map(|line| line.trim_matches([' ', '\t'])) else {
            continue;
        };
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let problem = if joined || open {
            Some(CommandProblem::PartOfLongerCommand)
        } else {
            problem(line)
        };
        let after = carry(line);
        joined = after.joins;
        open |= after.opens;
        let text = match problem {
            None => String::from(line),
            Some(_) => written_out(line),
        };
        assert!(text.is_ascii(), "a listed line draws as it is");
        items.push(ProjectCommand { text, problem });
    }
    items
}

/// Lists the commands of a project's saved Install and use tab, the only reading of them.
/// Inputs: the plugin's host and the project id. Output: the lines, how Run treats them and
/// the tab's version, `projects_unknown`, `projects_record_invalid` or the bus refusal.
pub fn commands(host: &dyn sdk::Host, project: String) -> Result<CommandList, Refusal> {
    let mode = saved_mode(host, &project)?;
    let tab = overview(host, project)?
        .tabs
        .into_iter()
        .find(|tab| tab.tab == OverviewTabId::InstallAndUse)
        .ok_or_else(record_invalid)?;
    let text = String::from_utf8(tab.text).map_err(|_| record_invalid())?;
    Ok(CommandList {
        items: listed(&text),
        mode,
        version: tab.version,
    })
}

/// The stored byte of each choice is its place here.
const MODES: [CommandMode; 3] = [
    CommandMode::TypeAndRun,
    CommandMode::TypeOnly,
    CommandMode::Off,
];

fn saved_mode(host: &dyn sdk::Host, project: &str) -> Result<CommandMode, Refusal> {
    let Some(bytes) = storage::get(host, format!("{MODE}{project}"))? else {
        return Ok(CommandMode::TypeAndRun);
    };
    match bytes.as_slice() {
        [number] => MODES.get(usize::from(*number)).copied(),
        _ => None,
    }
    .ok_or_else(record_invalid)
}

/// Saves what Run does with a project's commands. Inputs: the plugin's host, the project
/// and the choice. Output: nothing, `projects_unknown` or the bus refusal.
pub fn save_command_mode(
    host: &dyn sdk::Host,
    project: String,
    mode: CommandMode,
) -> Result<(), Refusal> {
    registered(host, &project)?;
    let number = MODES.iter().position(|known| *known == mode);
    let number = u8::try_from(number.expect("every choice is numbered")).expect("three fit a u8");
    storage::put(host, format!("{MODE}{project}"), Vec::from([number]))
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::{String, ToString};
    use alloc::vec::Vec;

    use super::*;
    use sdk::generated::projects::CommandProblem as P;

    #[test]
    fn every_character_that_is_drawn_as_nothing_is_hidden() {
        let mut out = Vec::new();
        for range in [
            '\u{ad}'..='\u{ad}',
            '\u{34f}'..='\u{34f}',
            '\u{61c}'..='\u{61c}',
            '\u{115f}'..='\u{1160}',
            '\u{17b4}'..='\u{17b5}',
            '\u{180b}'..='\u{180f}',
            '\u{200b}'..='\u{200f}',
            '\u{202a}'..='\u{202e}',
            '\u{2060}'..='\u{206f}',
            '\u{2800}'..='\u{2800}',
            '\u{3164}'..='\u{3164}',
            '\u{fe00}'..='\u{fe0f}',
            '\u{feff}'..='\u{feff}',
            '\u{ffa0}'..='\u{ffa0}',
            '\u{fff0}'..='\u{fffb}',
            '\u{1bca0}'..='\u{1bca3}',
            '\u{1d173}'..='\u{1d17a}',
            '\u{e0000}'..='\u{e0fff}',
        ] {
            out.extend(range.filter(|c| !super::hidden(*c)));
        }
        assert_eq!(out, []);
    }

    #[test]
    fn a_line_is_offered_only_as_one_simple_command() {
        let longest = format!("echo {}", "a".repeat(507));
        let over = format!("echo {}", "a".repeat(508));
        let cases: &[(&str, Option<CommandProblem>)] = &[
            ("cargo build --release", None),
            ("./run.sh a=1 b,c d:e f@g +h %i", None),
            ("/usr/bin/env node -v", None),
            ("_tool --x==y", None),
            (". ./setup.sh", None),
            ("\"./my tool\" go", None),
            ("git commit -m 'a; b | c > d # e * f ~ g'", None),
            ("echo \"it's  here\"", None),
            ("docker ps --format \"{{.ID}}\"", None),
            (&longest, None),
            (&over, Some(P::TooLong)),
            ("a && b", Some(P::Chaining)),
            ("a || b", Some(P::Chaining)),
            ("a; b", Some(P::Chaining)),
            ("a | sh", Some(P::Chaining)),
            ("sleep 9 &", Some(P::Chaining)),
            ("a > ~/.zshrc", Some(P::Redirect)),
            ("a < b", Some(P::Redirect)),
            ("a 2>&1", Some(P::Redirect)),
            ("echo $(x)", Some(P::Variable)),
            ("rm -rf $HOME", Some(P::Variable)),
            ("echo \"$HOME\"", Some(P::Variable)),
            ("cat =python", Some(P::Variable)),
            ("echo ''=ls", Some(P::Variable)),
            ("echo \"\"''=ls", Some(P::Variable)),
            ("echo 'a'=ls", None),
            ("echo ''a=ls", None),
            ("echo `id`", Some(P::Substitution)),
            ("echo \"`id`\"", Some(P::Substitution)),
            ("diff (a) b", Some(P::Substitution)),
            ("make \\", Some(P::Backslash)),
            ("a\\ b", Some(P::Backslash)),
            ("echo '\\n'", Some(P::Backslash)),
            ("rm *.log", Some(P::Wildcard)),
            ("ls a?", Some(P::Wildcard)),
            ("ls [ab]", Some(P::Wildcard)),
            ("cp a{,.bak}", Some(P::Wildcard)),
            ("ls ~", Some(P::Wildcard)),
            ("npm i # then rm", Some(P::Comment)),
            ("npm i#x", Some(P::Comment)),
            ("echo !!", Some(P::History)),
            ("echo \"!!\"", Some(P::History)),
            ("^a^b", Some(P::History)),
            ("r", Some(P::History)),
            ("  r make", Some(P::History)),
            ("'r'", Some(P::History)),
            ("\"\"r", Some(P::History)),
            ("f''c -s", Some(P::History)),
            ("\"fc\" -e - echo", Some(P::History)),
            ("hist -s", Some(P::History)),
            ("history", Some(P::History)),
            ("h'istor'y 5", Some(P::History)),
            ("builtin r", Some(P::History)),
            ("command fc -s", Some(P::History)),
            ("noglob 'r'", Some(P::History)),
            ("ex''ec r", Some(P::History)),
            ("eval 'fc -s'", Some(P::History)),
            ("eval 'true;r'", Some(P::History)),
            ("emulate zsh -c r", Some(P::History)),
            ("trap r EXIT", Some(P::History)),
            ("./r", None),
            ("'r x'", None),
            ("rm r", None),
            ("make fc", None),
            ("command make r.o", None),
            ("exec make", None),
            ("echo \"open", Some(P::OpenQuote)),
            ("echo 'open", Some(P::OpenQuote)),
            ("-rf x", Some(P::LeadingDash)),
            ("\"-rf\" x", Some(P::LeadingDash)),
            ("PATH=. ls", Some(P::Assignment)),
            ("A='x' git fetch", Some(P::Assignment)),
            ("A+=1", Some(P::Assignment)),
            ("if true", Some(P::Keyword)),
            ("repeat 3 ls", Some(P::Keyword)),
            (":", Some(P::NotAProgram)),
            ("%1", Some(P::NotAProgram)),
            ("\"\"", Some(P::NotAProgram)),
            ("ls\rrm -rf x", Some(P::LineBreak)),
            ("ls\nrm", Some(P::LineBreak)),
            ("ls\u{b}x", Some(P::LineBreak)),
            ("ls\u{85}x", Some(P::LineBreak)),
            ("ls\u{2028}x", Some(P::LineBreak)),
            ("ls\tx", Some(P::HiddenCharacter)),
            ("ls\u{1b}[2K", Some(P::HiddenCharacter)),
            ("ls \u{202e}gpj.exe", Some(P::HiddenCharacter)),
            ("ls\u{200b}", Some(P::HiddenCharacter)),
            ("echo '\u{2066}'", Some(P::HiddenCharacter)),
            ("ls\u{e0041}", Some(P::HiddenCharacter)),
            ("ls\u{2800}x", Some(P::HiddenCharacter)),
            ("ls\u{1d159}", Some(P::HiddenCharacter)),
            ("ls\u{feff}", Some(P::HiddenCharacter)),
            ("ls\u{fe0f}", Some(P::HiddenCharacter)),
            ("ls\u{200d}", Some(P::HiddenCharacter)),
            ("c\u{430}t x", Some(P::LookAlikeCharacter)),
            ("echo \"caf\u{e9}\"", Some(P::LookAlikeCharacter)),
            ("ls\u{a0}x", Some(P::LookAlikeCharacter)),
            ("ls \u{2212}a", Some(P::LookAlikeCharacter)),
        ];
        for (line, expected) in cases {
            assert_eq!(problem(line), *expected, "{line:?}");
        }
    }

    #[test]
    fn no_byte_outside_the_allowed_ones_passes_anywhere_in_a_line() {
        let bare = |byte: char| byte.is_ascii_alphanumeric() || "-_./:=,@+% ".contains(byte);
        let extra = [
            '\u{80}',
            '\u{ff}',
            '\u{430}',
            '\u{202e}',
            '\u{feff}',
            '\u{1f600}',
        ];
        for added in (0u8..128).map(char::from).chain(extra) {
            let printable = (' '..='~').contains(&added);
            let quoted = format!("echo 'x{added}y'");
            let kept = printable && !"'$`\\!".contains(added);
            assert_eq!(problem(&quoted).is_none(), kept, "quoted {added:?}");
            let middle = format!("echo x{added}y");
            assert_eq!(problem(&middle).is_none(), bare(added), "middle {added:?}");
            let end = format!("echo x{added}");
            assert_eq!(problem(&end).is_none(), bare(added), "end {added:?}");
            let start = format!("{added}echo x");
            let starts = added.is_ascii_alphanumeric() || "./_ ".contains(added);
            assert_eq!(problem(&start).is_none(), starts, "start {added:?}");
        }
    }

    fn lines(text: &str) -> Vec<(String, Option<CommandProblem>)> {
        listed(text)
            .into_iter()
            .map(|item| (item.text, item.problem))
            .collect()
    }

    fn offered(text: &str) -> Vec<String> {
        listed(text)
            .into_iter()
            .filter(|item| item.problem.is_none())
            .map(|item| item.text)
            .collect()
    }

    #[test]
    fn only_lines_of_shell_blocks_are_listed() {
        let text = "Run `rm a`.\n\n    rm b\n```\nrm c\n```\n```js\nrm d\n```\n\
            ```sh\n  $ make a\n\n# note\n$ # note\n```\n\
            1. then\n\n   ~~~~ bash\n   make b\n   ~~~\n   ~~~~\n\
            ```console\n$ make c\nrm e\n```\n```zsh\r\nmake d\r\n```\r\n\
            ````text\n```sh\nrm f\n```\n````\n```shell\n$ $ x\nmake e";
        assert_eq!(
            lines(text),
            [
                ("make a".to_string(), None),
                ("make b".to_string(), None),
                ("~~~".to_string(), Some(P::Wildcard)),
                ("make c".to_string(), None),
                ("make d".to_string(), None),
                ("$ x".to_string(), Some(P::Variable)),
                ("make e".to_string(), None),
            ]
        );
    }

    #[test]
    fn a_piece_of_a_longer_command_is_not_offered() {
        for first in [
            "a \\",
            "a |",
            "a &&",
            "a ||",
            "a && # x",
            "a &&# x",
            "a |#x",
            "a |\n# why\n",
        ] {
            let text = format!("```sh\n{first}\nrm x\nmake\n```");
            assert_eq!(offered(&text), ["make"], "{first:?}");
        }
        assert_eq!(
            offered("```sh\ndocker run \\\n  --rm \\\n  image\nmake\n```"),
            ["make"]
        );
        for opener in [
            "echo \"",
            "cat <<EOF",
            "cat << 'EOF'",
            "(",
            "build() {",
            "if test -f x",
            "for f in a b",
            "while true; do",
            "case x in",
        ] {
            let text = format!("```sh\n{opener}\nrm x\n```\n```sh\nmake\n```");
            assert_eq!(offered(&text), ["make"], "{opener:?}");
        }
        for whole in [
            "cat <<< x",
            "echo 'a << b'",
            "echo a # don't",
            "for f in a; do ls; done",
            "a & ",
        ] {
            let text = format!("```sh\n{whole}\nmake\n```");
            assert_eq!(offered(&text).last().unwrap(), "make", "{whole:?}");
        }
    }

    #[test]
    fn a_refused_line_is_written_out_so_it_can_be_drawn() {
        assert_eq!(
            lines("```sh\nls \u{202e}a\tb \u{430}\n```"),
            [(
                "ls \\u{202e}a\\u{9}b \\u{430}".to_string(),
                Some(P::HiddenCharacter)
            )]
        );
        let long = format!("```sh\n{}\n```", "\u{202e}".repeat(8000));
        let shown = &lines(&long)[0].0;
        assert!(shown.len() <= COMMAND_BYTES_MAX + 3, "{}", shown.len());
        assert!(shown.ends_with("}..."));
        assert!(shown.is_ascii());
    }

    #[test]
    fn at_most_two_hundred_lines_are_listed() {
        let text = format!("```sh\n{}```", "make\n".repeat(201));
        assert_eq!(listed(&text).len(), 200);
    }
}
