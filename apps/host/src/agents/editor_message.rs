use std::time::{Duration, Instant};

use kernel_processes::exec::{Owner, RunId};
use sdk::Refusal;
use sdk::generated::agents::Provide as _;

use super::live_box::{self, Drawn, Holds};
use super::{AgentCaps, Driver, failed, input_gate, rejected, typing};

/// The caller name a headless agent's message goes in under.
const CALLER: &str = "editor";
/// The rows at the end of a screen that an open question's marked choice is named from.
const ASKED_LINES: usize = 16;
/// How long the program is given to draw what the owner typed before its screen is believed.
const ECHOED: Duration = Duration::from_secs(2);
const PASTE_OFF: &[u8] = b"\x1b[?2004l";

/// The bytes that put a message into the program on a terminal, without its Enter, as
/// [`typing::keys`] makes them. Inputs: the message, whether the harness is Codex, the screen,
/// what the terminal printed and whether its oldest output is gone.
///
/// # Errors
///
/// `agents_terminal_not_ready` for a program that has not shown it reads input,
/// `agents_terminal_asking` or `agents_terminal_unjudged` for one whose input box is not seen,
/// which may wait for a choice that Enter would make. The first code is for a harness's own
/// mark on a choice at the end of the screen. And `agents_message_invalid` for a text that
/// types nothing.
fn keys(
    text: &str,
    codex: bool,
    screen: &vt100::Screen,
    printed: &[u8],
    cut: bool,
) -> Result<Vec<u8>, &'static str> {
    let turned_off = printed.windows(PASTE_OFF.len()).any(|at| at == PASTE_OFF);
    let pastes = screen.bracketed_paste() || (cut && !turned_off);
    if !pastes && !turned_off {
        return Err("agents_terminal_not_ready");
    }
    if live_box::holds(codex, screen, false).is_none() {
        let contents = screen.contents();
        let end = contents.lines().rev().filter(|row| live_box::shown(row));
        let asked = end
            .take(ASKED_LINES)
            .any(|row| matches!(marked(row), Some('\u{276f}' | '\u{203a}')));
        return Err(if asked {
            "agents_terminal_asking"
        } else {
            "agents_terminal_unjudged"
        });
    }
    typing::keys(text, pastes).ok_or("agents_message_invalid")
}

/// Whether a message may go in without joining text that is already in the input box, the
/// owner's or left there by the program. Inputs: how long ago the owner last typed into this
/// run, none if never, whether the harness is Codex and the screen.
///
/// # Errors
///
/// `agents_terminal_draft` or `agents_terminal_unread`.
fn alone(typed: Option<Duration>, codex: bool, screen: &vt100::Screen) -> Result<(), &'static str> {
    match live_box::holds(codex, screen, false) {
        Some(Holds::Text) => Err("agents_terminal_draft"),
        Some(Holds::Nothing) if typed.is_none_or(|since| since >= ECHOED) => Ok(()),
        _ => Err("agents_terminal_unread"),
    }
}

/// The mark on a row that holds a numbered choice with one.
fn marked(row: &str) -> Option<char> {
    let row = row.trim_start_matches([' ', '\t', '\u{2502}', '|']);
    let mark = row.chars().next()?;
    let choice = row
        .strip_prefix(['\u{276f}', '\u{203a}', '>'])?
        .trim_start();
    let rest = choice.trim_start_matches(|each: char| each.is_ascii_digit());
    let numbered = rest.len() < choice.len() && rest.starts_with(['.', ')']);
    numbered.then_some(mark)
}

/// The run of an agent's terminal and whether its harness is Codex.
type Addressed = (Owner, RunId, bool);

impl AgentCaps {
    /// Gives a running agent a message that the project's editor wrote. One on a terminal gets
    /// it typed as [`Self::type_message`] types it. Any other gets it as a follow-up.
    /// Inputs: the agent's id and the text.
    ///
    /// # Errors
    ///
    /// `agents_not_running`, the codes of [`Self::type_message`], or a code of [`Self::send`].
    pub(crate) fn message_from_editor(&self, id: &str, text: String) -> Result<(), Refusal> {
        let gate = self.inputs.of(id);
        let mut typed = input_gate::hold(&gate);
        let Some(to) = self.addressed(id)? else {
            return self.send(CALLER, id.to_owned(), text);
        };
        self.type_message(&mut typed, id, to, &text)
    }

    /// Types what the owner wrote in the box beside an agent's terminal, as
    /// [`Self::type_message`] types it. Inputs: the agent's id and the text.
    ///
    /// # Errors
    ///
    /// `terminal_unknown` for anything that is no running agent's terminal, else the codes of
    /// [`Self::type_message`].
    pub(super) fn message_from_box(&self, id: &str, text: &str) -> Result<(), Refusal> {
        let gate = self.inputs.of(id);
        let mut typed = input_gate::hold(&gate);
        let terminal = matches!(
            self.held.look().live.get(id).map(|live| &live.driver),
            Some(Driver::Terminal)
        );
        if !terminal {
            return Err(rejected("terminal_unknown"));
        }
        let to = self
            .addressed(id)?
            .ok_or_else(|| rejected("terminal_unknown"))?;
        self.type_message(&mut typed, id, to, text)
    }

    /// Where a message to a running agent is typed. Input: the agent's id. Output: none for
    /// one that runs on no terminal.
    fn addressed(&self, id: &str) -> Result<Option<Addressed>, Refusal> {
        let mut held = self.held.look();
        let codex = Self::record(&held, id)?.harness == "codex";
        let live = held
            .live
            .get(id)
            .ok_or_else(|| rejected("agents_not_running"))?;
        if !matches!(live.driver, Driver::Terminal) {
            return Ok(None);
        }
        let (owner, run) = (live.leaves.owner, live.run);
        self.renewed(&mut held, id)?;
        Ok(Some((owner, run, codex)))
    }

    /// Types one message into an agent's terminal and then Enter, after a rest without which
    /// Enter would count as part of it. The screen is looked at before the paste, whose box has
    /// to be empty, and again before Enter, as [`typing::enter`] does. The caller waits that
    /// long, and so do the owner's keys for that terminal. Inputs: the hold on the terminal's
    /// input, the agent's id, where it runs and the text.
    ///
    /// # Errors
    ///
    /// The codes of [`keys`], [`alone`] and [`typing::enter`], or a code of the run.
    fn type_message(
        &self,
        typed: &mut input_gate::Typed,
        id: &str,
        (owner, run, codex): Addressed,
        text: &str,
    ) -> Result<(), Refusal> {
        let at = (owner, run);
        let (printed, cut, next) = typing::printed(&self.runs, at, 0).map_err(failed)?;
        let drawn = Drawn::new(&printed);
        let keys = keys(text, codex, drawn.screen(), &printed, cut).map_err(rejected)?;
        alone(typed.since(run, Instant::now()), codex, drawn.screen()).map_err(rejected)?;
        Self::typed_in(&mut self.held.look(), id)?;
        self.runs.write(owner, run, &keys).map_err(failed)?;
        typing::enter(&self.runs, at, codex, text, drawn, next).map_err(|code| {
            typed.owner(run, Instant::now());
            failed(code)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::live_box::ROWS;
    use super::super::live_box::tests::{CLAUDE, CODEX, recorded};
    use super::*;

    const ON: &str = "\x1b[?2004h";
    const OFF: &str = "\x1b[?2004l";
    const TEXT: &str = "a line\n> b\x1b[201~\tc\r\nd";
    const RULE: &str = "\u{2500}\u{2500}\u{2500}\u{2500}";
    const FOOTER: &str = "  bypass permissions on (shift+tab to cycle)";
    const LONG_AGO: Option<Duration> = Some(Duration::from_secs(60));

    fn typed(text: &str, codex: bool, printed: &[u8], cut: bool) -> Result<String, &'static str> {
        let drawn = Drawn::new(printed);
        keys(text, codex, drawn.screen(), printed, cut)
            .map(|keys| String::from_utf8(keys).expect("text"))
    }

    fn sent(codex: bool, printed: &str, cut: bool) -> Result<(), &'static str> {
        typed("go", codex, printed.as_bytes(), cut).map(|_| ())
    }

    fn judged(typed: Option<Duration>, codex: bool, printed: &[u8]) -> Result<(), &'static str> {
        alone(typed, codex, Drawn::new(printed).screen())
    }

    fn boxed(inside: &str) -> String {
        format!("{ON}> an earlier ask\r\n\r\n{RULE}\r\n{inside}\r\n{RULE}\r\n{FOOTER}")
    }

    #[test]
    fn a_message_is_a_paste_only_while_the_program_takes_one() {
        let paste = "\x1b[200~a line\r> b[201~\tc\rd\x1b[201~";
        let line = "a line > b [201~ c d";
        let on = boxed("\u{276f} ");
        let bare = on.replace(ON, "");
        let seen = |printed: &str, cut| typed(TEXT, false, printed.as_bytes(), cut);
        assert_eq!(seen(&on, false).as_deref(), Ok(paste));
        assert_eq!(seen(&on, true).as_deref(), Ok(paste));
        assert_eq!(seen(&format!("{on}{OFF}"), false).as_deref(), Ok(line));
        assert_eq!(seen(&bare, true).as_deref(), Ok(paste));
        assert_eq!(seen(&format!("{bare}{OFF}"), true).as_deref(), Ok(line));
        assert_eq!(seen("$ ", false), Err("agents_terminal_not_ready"));
        let nothing = typed("\x07 \n", false, on.as_bytes(), false);
        assert_eq!(nothing, Err("agents_message_invalid"));
    }

    #[test]
    fn a_message_goes_in_only_at_a_box_seen_to_be_empty() {
        for typed in [None, LONG_AGO] {
            for empty in ["\u{276f} ", "\u{276f}\u{a0}", "\u{276f} \r\n", "> "] {
                let seen = judged(typed, false, boxed(empty).as_bytes());
                assert_eq!(seen, Ok(()), "{empty:?}");
            }
            let old = format!(
                "{ON}\u{256d}{RULE}\u{256e}\r\n\u{2502} >      \u{2502}\r\n\u{2570}{RULE}\u{256f}\r\n{FOOTER}"
            );
            assert_eq!(judged(typed, false, old.as_bytes()), Ok(()));
            for drafted in [
                "\u{276f} half a thought",
                "\u{276f} \r\n  a second line",
                "\u{276f} first\r\n\r\n",
                "\u{276f} a\r\n  > b",
                "\u{276f} |",
                "\u{276f} \r\n  \u{2500}\u{2500}\r\n  \u{276f} ",
            ] {
                let seen = judged(typed, false, boxed(drafted).as_bytes());
                assert_eq!(seen, Err("agents_terminal_draft"), "{drafted:?}");
            }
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
                let seen = sent(false, &after(&unread), false);
                assert_eq!(seen, Err("agents_terminal_unjudged"), "{unread:?}");
            }
            let drafted = after(&real("\u{276f} half a thought", FOOTER));
            let seen = judged(LONG_AGO, false, drafted.as_bytes());
            assert_eq!(seen, Err("agents_terminal_draft"));
            let seen = judged(LONG_AGO, false, after(&empty).as_bytes());
            assert_eq!(seen, Ok(()));
        }
    }

    #[test]
    fn a_draft_in_either_installed_harness_is_not_joined_and_its_own_words_are_no_draft() {
        for (codex, harness) in [CLAUDE, CODEX] {
            for (state, long_ago) in [
                ("idle", Ok(())),
                ("queued", Ok(())),
                ("draft", Err("agents_terminal_draft")),
            ] {
                let printed = recorded(harness, state);
                for typed in [None, LONG_AGO] {
                    let seen = judged(typed, codex, &printed);
                    assert_eq!(seen, long_ago, "{harness} {state}");
                }
            }
            let soon = Some(ECHOED - Duration::from_millis(1));
            let idle = recorded(harness, "idle");
            let seen = judged(soon, codex, &idle);
            assert_eq!(seen, Err("agents_terminal_unread"), "{harness}");
            assert_eq!(judged(Some(ECHOED), codex, &idle), Ok(()), "{harness}");
        }
    }

    #[test]
    fn a_question_of_an_installed_harness_is_not_answered_by_a_message() {
        for ((codex, harness), state, code) in [
            (CLAUDE, "model-picker", "agents_terminal_asking"),
            (CODEX, "model-picker", "agents_terminal_asking"),
            (CODEX, "folder-question", "agents_terminal_asking"),
            (CLAUDE, "status-panel", "agents_terminal_unjudged"),
            (CODEX, "status-panel", "agents_terminal_unjudged"),
        ] {
            let seen = typed("go", codex, &recorded(harness, state), false);
            assert_eq!(seen, Err(code), "{harness} {state}");
        }
    }

    #[test]
    fn printed_words_of_a_live_screen_leave_an_open_choice_a_choice() {
        let dialog =
            " Do you want to proceed?\r\n \u{276f} 1. Yes\r\n   2. No\r\n\r\n Esc to cancel";
        let codex_foot = "  model default \u{b7} /copy\r\n  ? for shortcuts";
        for (codex, printed) in [
            (false, FOOTER.to_owned()),
            (false, format!("{RULE}\r\n\u{276f} \r\n{RULE}\r\n{FOOTER}")),
            (true, codex_foot.to_owned()),
            (
                true,
                format!("\u{203a} Ask Codex to do anything\r\n{codex_foot}"),
            ),
        ] {
            let screen = format!("{ON}{printed}\r\n\r\n{dialog}");
            let seen = sent(codex, &screen, false);
            assert_eq!(seen, Err("agents_terminal_asking"), "{codex} {printed}");
        }
    }

    /// A question of four choices, the marked one first, each with so many rows under it.
    fn question(mark: &str, rows: usize) -> String {
        let choices: String = (1..=4)
            .map(|each| {
                let mark = if each == 1 { mark } else { " " };
                let under = "     what this choice does\r\n".repeat(rows);
                format!("{mark} {each}. Choice {each}\r\n{under}")
            })
            .collect();
        format!(
            " Which way?\r\n\r\n{choices}  5. Type something.\r\n{RULE}\r\n  6. Chat about this\
             \r\n\r\nEnter to select \u{b7} Esc to cancel"
        )
    }

    /// Every row of a screen broken at a width, as a harness lays it out in a narrow terminal.
    fn narrow(screen: &str, width: usize) -> String {
        let broken = screen.split("\r\n").map(|row| {
            let row: Vec<char> = row.chars().collect();
            let parts = row.chunks(width).map(String::from_iter);
            parts.collect::<Vec<_>>().join("\r\n")
        });
        broken.collect::<Vec<_>>().join("\r\n")
    }

    #[test]
    fn a_question_of_any_length_or_width_is_never_answered_by_a_message() {
        for (codex, mark) in [(false, "\u{276f}"), (true, "\u{203a}")] {
            for rows in [1, 2, 3, 6] {
                let asked = question(mark, rows);
                for shown in [narrow(&asked, 24), asked] {
                    let seen = sent(codex, &format!("{ON}{shown}"), false);
                    assert!(seen.is_err(), "codex {codex}, {rows} rows: {shown}");
                }
            }
        }
    }

    #[test]
    fn a_screen_whose_top_is_gone_proves_no_question_absent() {
        let under = "     more of the choice\r\n".repeat(usize::from(ROWS));
        for codex in [false, true] {
            let tall = format!("{ON}Run it?\r\n\u{203a} 1. Yes\r\n{under}  2. No");
            assert!(sent(codex, &tall, false).is_err(), "{codex} scrolled");
            let rest = format!("{ON}     the rest of a choice\r\n  2. No");
            assert!(sent(codex, &rest, true).is_err(), "{codex} cut");
        }
    }

    #[test]
    fn a_message_reaches_claude_code_under_a_long_answer_or_in_a_narrow_terminal() {
        let foot = "  \u{23f5}\u{23f5} bypass permissions on (shift+tab to cycle)";
        let claude = |above: &str, foot: &str| {
            format!("{above}\r\n\r\n{RULE}\r\n\u{276f} \r\n{RULE}\r\n{foot}")
        };
        let answer = "an answer\r\n".repeat(usize::from(ROWS));
        let at_work = format!("{foot} \u{b7} esc to interrupt");
        for screen in [
            claude(&answer, foot),
            narrow(&claude("> an earlier ask", foot), 30),
            narrow(&claude("\u{2733} Working", &at_work), 30),
        ] {
            for (printed, cut) in [(format!("{ON}{screen}"), false), (screen.clone(), true)] {
                assert_eq!(sent(false, &printed, cut), Ok(()), "cut {cut}: {screen}");
            }
        }
    }
}
