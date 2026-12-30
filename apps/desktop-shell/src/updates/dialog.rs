#[cfg(unix)]
use std::process::Command;

const KEEP: &str = "Keep running";
const STOP: &str = "Stop and restart";
const LATER: &str = "Not now";
const INSTALL: &str = "Install and restart";
const VERSION_CHARS_MAX: usize = 64;
#[cfg(target_os = "macos")]
const NAME_CHARS_MAX: usize = 64;
#[cfg(unix)]
const TITLE: &str = "CrazyAgent";
#[cfg(target_os = "macos")]
const WORK_ON: &str = "Keep working";
#[cfg(target_os = "macos")]
const LOSE: &str = "Close anyway";

/// The environment name a debug build's test sets to a file that holds the pressed button's
/// label. Each question is added to the file of that name with `.asked` after it.
#[cfg(debug_assertions)]
const SCRIPTED: &str = "CRAZYAGENT_TEST_DIALOG_ANSWER";

/// Adds a line to a file a test reads. Inputs: the file and the line.
#[cfg(debug_assertions)]
pub fn note(file: &std::ffi::OsStr, line: &str) {
    let earlier = std::fs::read_to_string(file).unwrap_or_default();
    let _ = std::fs::write(file, format!("{earlier}{line}\n"));
}

/// A test's answer in the dialog's place. Output: none when no test gives one.
#[cfg(debug_assertions)]
fn scripted(text: &str, yes: &str) -> Option<bool> {
    let file = std::env::var_os(SCRIPTED)?;
    let mut asked = file.clone();
    asked.push(".asked");
    note(&asked, text);
    Some(std::fs::read_to_string(file).is_ok_and(|answer| answer.trim() == yes))
}

/// Shows a question with two buttons and waits for the owner. Output: true only for `yes`.
fn asks(text: &str, no: &str, yes: &str) -> bool {
    #[cfg(debug_assertions)]
    if let Some(answer) = scripted(text, yes) {
        return answer;
    }
    show(text, no, yes)
}

fn question(running: u64) -> String {
    format!(
        "CrazyAgent was updated, but its background service is still the old one and has \
         {running} running task(s): agents, terminals, sign-ins, installs, clones, folder moves \
         or copies, landings or workflow runs. Stopping it ends them now; their work so far stays on disk. Keep running leaves \
         them as they are, and you are asked again when you next open the app."
    )
}

#[cfg(target_os = "macos")]
fn show(text: &str, no: &str, yes: &str) -> bool {
    let script = format!(
        "display dialog \"{text}\" with title \"{TITLE}\" buttons {{\"{no}\", \"{yes}\"}} \
         default button \"{no}\" giving up after 600"
    );
    Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .is_ok_and(|out| {
            String::from_utf8_lossy(&out.stdout).contains(&format!("button returned:{yes}"))
        })
}

#[cfg(all(unix, not(target_os = "macos")))]
fn show(text: &str, no: &str, yes: &str) -> bool {
    let zenity = Command::new("zenity")
        .args(["--question", "--title", TITLE, "--text", text])
        .args(["--ok-label", yes, "--cancel-label", no])
        .status();
    match zenity {
        Ok(status) => status.success(),
        Err(_) => Command::new("kdialog")
            .args(["--title", TITLE, "--yes-label", yes, "--no-label", no])
            .args(["--warningyesno", text])
            .status()
            .is_ok_and(|status| status.success()),
    }
}

/// No dialog here, so the answer is always no.
#[cfg(not(unix))]
fn show(_: &str, _: &str, _: &str) -> bool {
    false
}

/// Asks the owner, in the OS's own dialog that no page can answer, whether the running work
/// may be stopped. Input: how many pieces run. Output: true only for an explicit yes.
pub fn stop_agents(running: u64) -> bool {
    asks(&question(running), KEEP, STOP)
}

/// The offer of a release, its version cut to the characters a version holds so no feed can
/// write into the dialog or its script.
fn offer(version: &str) -> String {
    let version: String = version
        .chars()
        .filter(|char| char.is_ascii_alphanumeric() || ".-+".contains(*char))
        .take(VERSION_CHARS_MAX)
        .collect();
    format!(
        "The CrazyAgent background service is not usable. Version {version} is available. \
         Install it and restart the app?"
    )
}

/// Asks the owner whether to install a release. Input: its version. Output: true only for an
/// explicit yes.
pub fn install(version: &str) -> bool {
    asks(&offer(version), LATER, INSTALL)
}

/// Asks the owner whether an editor may close with files that are not saved. Input: whether
/// it is every editor, because the app or its engine ends, or one project's. Output: true only
/// for an explicit yes.
#[cfg(target_os = "macos")]
pub fn lose_unsaved(every: bool) -> bool {
    let text = if every {
        "An open editor has files that are not saved, or could not say whether it has. Close \
         every editor and go on?"
    } else {
        "This editor has files that are not saved, or could not say whether it has. Close it?"
    };
    asks(text, WORK_ON, LOSE)
}

/// What the owner is asked before a change closes one project's editor. Input: the project's
/// name, of which only the characters that cannot write into the dialog or its script are kept.
#[cfg(target_os = "macos")]
fn ending(name: Option<&str>) -> String {
    let name: String = name
        .unwrap_or_default()
        .chars()
        .filter(|each| each.is_alphanumeric() || " .,-_+'()&#@!".contains(*each))
        .take(NAME_CHARS_MAX)
        .collect();
    let whose = match name.trim() {
        "" => "the project's editor".to_owned(),
        name => format!("the editor of \u{201c}{name}\u{201d}"),
    };
    format!(
        "This change closes {whose}, which has files that are not saved, or could not say \
         whether it has. Close it and make the change?"
    )
}

/// Asks the owner whether a change they just confirmed may close editors with files that are
/// not saved. Inputs: whether it closes every editor or one project's, and that project's name
/// when it is known. Output: true only for an explicit yes.
#[cfg(target_os = "macos")]
pub fn ends_unsaved(every: bool, name: Option<&str>) -> bool {
    if !every {
        return asks(&ending(name), WORK_ON, LOSE);
    }
    let text = "This change closes every open editor, and one has files that are not saved, or \
                could not say whether it has. Close them and make the change?";
    asks(text, WORK_ON, LOSE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feeds_version_cannot_write_into_the_dialog_script() {
        let text = offer("9.0.0\" & (do shell script \"x\") & \"");
        assert!(
            !text.contains('"') && !text.contains('(') && !text.contains('&'),
            "{text}"
        );
        assert!(text.contains("9.0.0"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_question_names_the_project_and_no_name_writes_into_it_or_its_script() {
        assert!(
            ending(Some("Bob's shop, 2nd"))
                .contains("the editor of \u{201c}Bob's shop, 2nd\u{201d}, which has")
        );
        let hostile = ending(Some(
            "a\" & (do shell script \"x\") & \"\\\u{202e}\nClose\u{0}",
        ));
        assert!(
            !hostile.contains(['"', '\\', '\n', '\0', '\u{202e}']),
            "{hostile}"
        );
        assert!(ending(Some(&"n".repeat(500))).chars().count() < 300);
        for unnamed in [None, Some(""), Some("\"\n")] {
            assert!(ending(unnamed).contains("the project's editor, which has"));
        }
        for name in [None, Some("Shop")] {
            assert!(ending(name).contains("files that are not saved"));
        }
    }
}
