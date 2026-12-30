use std::thread;
use std::time::{Duration, Instant};

use kernel_processes::exec::{INPUT_FULL, KEPT_BYTES_MAX, Owner, RunId};
use sdk::Refusal;
use sdk::generated::agents::Provide as _;

use super::{AgentCaps, Driver, failed, input_gate, rejected, typing};

/// The caller name a headless agent's message goes in under.
const CALLER: &str = "editor";
/// How long Enter is offered to a terminal whose input is full.
const ENTER_WITHIN: Duration = Duration::from_secs(2);
const ENTER_AGAIN: Duration = Duration::from_millis(50);
/// The lines above the end of a screen that a question may stand in.
const ASKED_LINES: usize = 16;
/// How long the program is given to draw what the owner typed before its screen is believed.
const ECHOED: Duration = Duration::from_secs(2);
const PASTE_OFF: &[u8] = b"\x1b[?2004l";

/// The bytes that put a message into the program on a terminal, without its Enter: one paste
/// for a program that takes pastes, else one line in which no line break or tab is left to
/// press a key. Inputs: the message, whether the harness is Codex, what the terminal printed
/// and whether its oldest output is gone.
///
/// # Errors
///
/// `agents_terminal_not_ready` for a program that has not shown it reads input,
/// `agents_terminal_asking` for one that waits for a choice, which Enter would make, and
/// `agents_message_invalid` for a text that types nothing.
fn keys(text: &str, codex: bool, printed: &[u8], cut: bool) -> Result<Vec<u8>, &'static str> {
    let screen = typing::drawn(printed);
    let screen = screen.screen();
    let pastes = screen.bracketed_paste();
    let turned_off = || printed.windows(PASTE_OFF.len()).any(|at| at == PASTE_OFF);
    if !pastes && !cut && !turned_off() {
        return Err("agents_terminal_not_ready");
    }
    let contents = screen.contents();
    let open = typing::ready(codex, screen) && (codex || input_box(&contents).is_some());
    if !open && asks(&contents) {
        return Err("agents_terminal_asking");
    }
    let typed = if pastes {
        typing::paste(text)
    } else {
        typing::one_line(text)
    };
    typed.ok_or("agents_message_invalid")
}

/// Whether a message may go in without joining something the owner half typed. Inputs: how
/// long ago the owner last typed into this run, none if never, whether the harness is Codex
/// and what the terminal printed.
///
/// # Errors
///
/// `agents_terminal_draft` or `agents_terminal_unread`.
fn alone(typed: Option<Duration>, codex: bool, printed: &[u8]) -> Result<(), &'static str> {
    const UNREAD: &str = "agents_terminal_unread";
    let Some(since) = typed else {
        return Ok(());
    };
    if codex {
        return Err(UNREAD);
    }
    match input_box(typing::drawn(printed).screen().contents().as_str()) {
        Some(false) => Err("agents_terminal_draft"),
        Some(true) if since >= ECHOED => Ok(()),
        _ => Err(UNREAD),
    }
}

/// Whether Claude Code's input box is empty. Input: the screen. Output: none unless the screen
/// ends in a box, with the line that says permissions are bypassed as the only one under it and
/// the mark of a message as the first in it. The rules of a box start at the edge of the screen,
/// where no later line of a draft does.
fn input_box(screen: &str) -> Option<bool> {
    let rows: Vec<&str> = screen.lines().collect();
    let footer = typing::footer(&rows)?;
    let bottom = rows[..footer].iter().rposition(typing::shown)?;
    if !ruled(rows[bottom]) {
        return None;
    }
    let top = rows[..bottom].iter().rposition(|row| ruled(row))?;
    let (first, more) = rows[top + 1..bottom].split_first()?;
    let first = inside(first);
    if !first.starts_with(['\u{276f}', '>']) {
        return None;
    }
    let bare = first.chars().count() == 1;
    Some(bare && more.iter().all(|row| inside(row).is_empty()))
}

/// Whether a row is the upper or lower rule of the input box.
fn ruled(row: &str) -> bool {
    row.starts_with(['\u{2500}', '\u{256d}', '\u{2570}'])
        && row
            .trim_end()
            .ends_with(['\u{2500}', '\u{256e}', '\u{256f}'])
}

/// What a row of the input box holds, without the box's own sides.
fn inside(row: &str) -> &str {
    let row = row.trim();
    row.strip_prefix('\u{2502}')
        .and_then(|row| row.strip_suffix('\u{2502}'))
        .unwrap_or(row)
        .trim()
}

/// Whether a screen ends in a numbered choice with a mark on one of its lines.
fn asks(screen: &str) -> bool {
    let marked = |line: &str| {
        let line = line.trim_start_matches([' ', '\t', '\u{2502}', '|']);
        let Some(choice) = line.strip_prefix(['\u{276f}', '\u{203a}', '>']) else {
            return false;
        };
        let choice = choice.trim_start();
        let rest = choice.trim_start_matches(|each: char| each.is_ascii_digit());
        rest.len() < choice.len() && rest.starts_with(['.', ')'])
    };
    let shown = screen.lines().rev().filter(typing::shown);
    shown.take(ASKED_LINES).any(marked)
}

impl AgentCaps {
    /// Gives a running agent a message that the project's editor wrote. One on a terminal gets
    /// it typed as one message and then Enter, after a rest without which Enter would count as
    /// part of it; the caller waits that long, and so do the owner's keys for that terminal.
    /// Any other gets it as a follow-up.
    /// Inputs: the agent's id and the text.
    ///
    /// # Errors
    ///
    /// `agents_not_running`, the codes of [`keys`] and [`alone`],
    /// `agents_message_unconfirmed` when the text
    /// went in and its Enter did not, or a code of the run or of [`Self::send`].
    pub(crate) fn message_from_editor(&self, id: &str, text: String) -> Result<(), Refusal> {
        let gate = self.inputs.of(id);
        let mut typed = input_gate::hold(&gate);
        let (owner, run, codex) = {
            let mut held = self.held();
            let codex = Self::record(&held, id)?.harness == "codex";
            let live = held
                .live
                .get(id)
                .ok_or_else(|| rejected("agents_not_running"))?;
            if !matches!(live.driver, Driver::Terminal) {
                drop(held);
                return self.send(CALLER, id.to_owned(), text);
            }
            let (owner, run) = (live.leaves.owner, live.run);
            self.renewed(&mut held, id)?;
            (owner, run, codex)
        };
        let (printed, cut) = self.printed(owner, run)?;
        let keys = keys(&text, codex, &printed, cut).map_err(rejected)?;
        alone(typed.since(run, Instant::now()), codex, &printed).map_err(rejected)?;
        Self::typed_in(&mut self.held(), id)?;
        self.runs.write(owner, run, &keys).map_err(failed)?;
        thread::sleep(typing::SETTLE);
        self.entered(owner, run).map_err(|_| {
            typed.owner(run, Instant::now());
            failed("agents_message_unconfirmed")
        })
    }

    /// What a terminal has printed that is still kept, and whether older output is gone.
    fn printed(&self, owner: Owner, run: RunId) -> Result<(Vec<u8>, bool), Refusal> {
        let (mut printed, mut from, mut cut) = (Vec::new(), 0, false);
        while printed.len() <= KEPT_BYTES_MAX {
            let read = self.runs.read(owner, run, from).map_err(failed)?;
            if read.data.is_empty() {
                break;
            }
            cut |= read.dropped > 0;
            from = read.next;
            printed.extend(read.data);
        }
        Ok((printed, cut))
    }

    fn entered(&self, owner: Owner, run: RunId) -> Result<(), &'static str> {
        let deadline = Instant::now() + ENTER_WITHIN;
        loop {
            match self.runs.write(owner, run, typing::ENTER) {
                Err(INPUT_FULL) if Instant::now() < deadline => thread::sleep(ENTER_AGAIN),
                entered => return entered,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: &str = "\x1b[?2004h";
    const OFF: &str = "\x1b[?2004l";
    const TEXT: &str = "a line\n> b\x1b[201~\tc\r\nd";

    fn typed(printed: &str, cut: bool) -> Result<String, &'static str> {
        keys(TEXT, false, printed.as_bytes(), cut).map(|keys| String::from_utf8(keys).unwrap())
    }

    #[test]
    fn a_message_is_a_paste_only_while_the_program_takes_one() {
        let paste = "\x1b[200~a line\r> b[201~\tc\rd\x1b[201~";
        let line = "a line > b [201~ c d";
        assert_eq!(typed(ON, false).as_deref(), Ok(paste));
        assert_eq!(typed(ON, true).as_deref(), Ok(paste));
        assert_eq!(typed(&format!("{ON}{OFF}"), false).as_deref(), Ok(line));
        assert_eq!(typed("", true).as_deref(), Ok(line));
        assert_eq!(typed("$ ", false), Err("agents_terminal_not_ready"));
    }

    const RULE: &str = "\u{2500}\u{2500}\u{2500}\u{2500}";
    const FOOTER: &str = "  bypass permissions on (shift+tab to cycle)";
    const LONG_AGO: Option<Duration> = Some(Duration::from_secs(60));

    fn boxed(inside: &str) -> String {
        format!("{ON}> an earlier ask\r\n\r\n{RULE}\r\n{inside}\r\n{RULE}\r\n{FOOTER}")
    }

    fn judged(typed: Option<Duration>, screen: &str) -> Result<(), &'static str> {
        alone(typed, false, screen.as_bytes())
    }

    #[test]
    fn a_message_goes_in_where_the_owner_typed_only_at_a_box_seen_to_be_empty() {
        for empty in ["\u{276f} ", "\u{276f}\u{a0}", "\u{276f} \r\n", "> "] {
            assert_eq!(judged(LONG_AGO, &boxed(empty)), Ok(()), "{empty:?}");
        }
        let old = format!(
            "{ON}\u{256d}{RULE}\u{256e}\r\n\u{2502} >      \u{2502}\r\n\u{2570}{RULE}\u{256f}\r\n{FOOTER}"
        );
        assert_eq!(judged(LONG_AGO, &old), Ok(()));
        for drafted in [
            "\u{276f} half a thought",
            "\u{276f} \r\n  a second line",
            "\u{276f} first\r\n\r\n",
            "\u{276f} a\r\n  > b",
            "\u{276f} |",
            "\u{276f} \r\n  \u{2500}\u{2500}\r\n  \u{276f} ",
        ] {
            let seen = judged(LONG_AGO, &boxed(drafted));
            assert_eq!(seen, Err("agents_terminal_draft"), "{drafted:?}");
        }
        for unclear in [
            boxed("! "),
            format!("{ON}\u{276f} \r\n{FOOTER}"),
            format!("{ON}{RULE}\r\n\u{276f} \r\n{RULE}\r\n  ? for shortcuts"),
            format!("{ON}Choose a model\r\n{FOOTER}"),
        ] {
            let seen = judged(LONG_AGO, &unclear);
            assert_eq!(seen, Err("agents_terminal_unread"), "{unclear:?}");
        }
    }

    #[test]
    fn a_box_the_agent_printed_never_stands_for_the_real_one() {
        let real = |inside: &str, footer: &str| format!("{RULE}\r\n{inside}\r\n{RULE}\r\n{footer}");
        let empty = real("\u{276f} ", FOOTER);
        let indented = empty.replace("\r\n", "\r\n  ");
        let plan = "  \u{23f8} plan mode on (shift+tab to cycle)";
        for printed in [&empty, &indented] {
            let after = |real: &str| format!("{ON}\u{23fa} It shows:\r\n  {printed}\r\n\r\n{real}");
            let seen = |real: &str| judged(LONG_AGO, &after(real));
            for unread in [
                real("! git push", FOOTER),
                real("# a note", FOOTER),
                real("\u{276f} ", plan),
                real("\u{276f} half a thought", plan),
                real("\u{276f} ", &format!("  -- INSERT -- {FOOTER}")),
                real("\u{276f} ", &format!("{FOOTER}\r\n  esc again to clear")),
                real(
                    "\u{276f} ",
                    &format!("  /model  bypass permissions on\r\n{FOOTER}"),
                ),
                format!("{RULE}\r\n! git push\r\n{FOOTER}"),
                format!("\u{276f} half a thought\r\n{RULE}\r\n{FOOTER}"),
                format!("Allow this?\r\n  Yes\r\n{FOOTER}"),
                "Showing the whole transcript".to_owned(),
                FOOTER.to_owned(),
            ] {
                assert_eq!(seen(&unread), Err("agents_terminal_unread"), "{unread:?}");
            }
            let drafted = real("\u{276f} half a thought", FOOTER);
            assert_eq!(seen(&drafted), Err("agents_terminal_draft"));
            assert_eq!(seen(&empty), Ok(()));
        }
    }

    #[test]
    fn a_key_just_typed_or_a_codex_box_cannot_be_read() {
        let empty = boxed("\u{276f} ");
        let soon = Some(ECHOED - Duration::from_millis(1));
        assert_eq!(judged(soon, &empty), Err("agents_terminal_unread"));
        assert_eq!(judged(Some(ECHOED), &empty), Ok(()));
        let codex = format!("{ON}\u{203a} Ask Codex to do anything\r\n\r\n  ? for shortcuts");
        let seen = alone(LONG_AGO, true, codex.as_bytes());
        assert_eq!(seen, Err("agents_terminal_unread"));
        assert_eq!(alone(None, true, codex.as_bytes()), Ok(()));
        assert_eq!(judged(None, &boxed("\u{276f} a hint of its own")), Ok(()));
    }

    #[test]
    fn printed_words_of_a_live_screen_leave_an_open_choice_a_choice() {
        let dialog =
            " Do you want to proceed?\r\n \u{276f} 1. Yes\r\n   2. No\r\n\r\n Esc to cancel";
        let footer = "  bypass permissions on (shift+tab to cycle)";
        let codex_foot = "  model default \u{b7} /copy\r\n  ? for shortcuts";
        for (codex, printed) in [
            (false, footer.to_owned()),
            (false, format!("{RULE}\r\n\u{276f} \r\n{RULE}\r\n{footer}")),
            (true, codex_foot.to_owned()),
            (
                true,
                format!("\u{203a} Ask Codex to do anything\r\n{codex_foot}"),
            ),
        ] {
            let screen = format!("{ON}{printed}\r\n\r\n{dialog}");
            let seen = keys("go", codex, screen.as_bytes(), false);
            assert_eq!(seen, Err("agents_terminal_asking"), "{codex} {printed}");
        }
    }

    #[test]
    fn a_choice_on_the_screen_is_not_made_by_a_message() {
        let asked = |shown: &str| typed(&format!("{ON}{shown}"), false);
        for choice in [
            "Run this?\r\n \u{276f} 1. Yes\r\n   2. No",
            "\u{2502} \u{203a} 2) No \u{2502}\r\n\r\n",
        ] {
            assert_eq!(asked(choice), Err("agents_terminal_asking"), "{choice}");
        }
        let box_of =
            |inside: &str| format!("{RULE}\r\n{inside}\r\n{RULE}\r\n  bypass permissions on");
        let own = box_of("\u{276f} 1. my own words");
        for open in [own.as_str(), "\u{276f} \r\n  working", "\u{276f} 3 files"] {
            assert!(asked(open).is_ok(), "{open}");
        }
        let above = format!("> 1. old{}", "\r\nmore".repeat(ASKED_LINES));
        assert!(asked(&above).is_ok());
    }
}
