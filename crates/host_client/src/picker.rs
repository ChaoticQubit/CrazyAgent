use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long the OS folder dialog may stay open, the sheet's own bound.
pub const DIALOG_WAIT: Duration = Duration::from_secs(300);
/// The longest path a dialog program's answer is read to.
const PATH_BYTES_MAX: u64 = 4_096;

/// The code for a dialog that could not be shown or whose answer is no path.
pub const FAILED: &str = "folder_dialog_failed";

/// The code of a picked folder whose path is not readable text.
pub const NAME_UNREADABLE: &str = "folder_name_unreadable";

/// What a folder is picked for, which fixes the dialog's title. Nothing a plugin or the web
/// view sends is ever placed into a dialog's command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Title {
    SetHome,
    MoveHome,
    CopyIn,
    KeepPlace,
    KeepCopy,
    FindProject,
}

#[cfg(target_os = "macos")]
fn dialog(title: Title) -> Option<Command> {
    let script = match title {
        Title::SetHome => {
            "POSIX path of (choose folder with prompt \"Choose the folder that holds your projects.\")"
        }
        Title::MoveHome => {
            "POSIX path of (choose folder with prompt \"Choose the new folder for your projects.\")"
        }
        Title::CopyIn => {
            "POSIX path of (choose folder with prompt \"Choose the folder to copy into your projects.\")"
        }
        Title::KeepPlace => {
            "POSIX path of (choose folder with prompt \"Choose the folder to add as a project.\")"
        }
        Title::KeepCopy => {
            "POSIX path of (choose folder with prompt \"Choose the folder to keep a copy of.\")"
        }
        Title::FindProject => {
            "POSIX path of (choose folder with prompt \"Choose this project's folder.\")"
        }
    };
    let mut command = Command::new("/usr/bin/osascript");
    command.args(["-e", script]);
    Some(command)
}

#[cfg(target_os = "linux")]
impl Title {
    /// What the dialog asks for, in the words its title shows.
    pub fn words(self) -> &'static str {
        match self {
            Self::SetHome => "Choose the folder that holds your projects",
            Self::MoveHome => "Choose the new folder for your projects",
            Self::CopyIn => "Choose the folder to copy into your projects",
            Self::KeepPlace => "Choose the folder to add as a project",
            Self::KeepCopy => "Choose the folder to keep a copy of",
            Self::FindProject => "Choose this project's folder",
        }
    }
}

#[cfg(target_os = "linux")]
fn dialog(title: Title) -> Option<Command> {
    let program = ["/usr/bin", "/usr/local/bin", "/run/current-system/sw/bin"]
        .iter()
        .map(|folder| std::path::Path::new(folder).join("zenity"))
        .find(|program| program.is_file())?;
    let mut command = Command::new(program);
    command.args(["--file-selection", "--directory", "--title", title.words()]);
    Some(command)
}

#[cfg(target_os = "windows")]
fn dialog(title: Title) -> Option<Command> {
    use std::os::windows::process::CommandExt;
    let title = match title {
        Title::SetHome => "Choose the folder that holds your projects.",
        Title::MoveHome => "Choose the new folder for your projects.",
        Title::CopyIn => "Choose the folder to copy into your projects.",
        Title::KeepPlace => "Choose the folder to add as a project.",
        Title::KeepCopy => "Choose the folder to keep a copy of.",
        Title::FindProject => "Choose the folder of this project.",
    };
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; \
         $d = New-Object System.Windows.Forms.FolderBrowserDialog; $d.Description = '{title}'; \
         if ($d.ShowDialog() -eq 'OK') {{ [Console]::OutputEncoding = [Text.Encoding]::UTF8; \
         [Console]::Out.Write($d.SelectedPath) }}"
    );
    let root = std::env::var_os("SystemRoot")?;
    let program =
        std::path::Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut command = Command::new(program);
    command
        .args(["-NoProfile", "-STA", "-Command", &script])
        .creation_flags(0x0800_0000);
    Some(command)
}

/// The path a dialog wrote, without its trailing newline and separator. Output: none for an
/// empty answer.
///
/// # Errors
///
/// `folder_name_unreadable` for bytes that are no UTF-8 path.
fn path_of(written: Vec<u8>) -> Result<Option<String>, &'static str> {
    let text = String::from_utf8(written).map_err(|_| NAME_UNREADABLE)?;
    let mut path = text.trim_end_matches(['\n', '\r']);
    if path.len() > 1 {
        path = path.strip_suffix('/').unwrap_or(path);
    }
    Ok((!path.is_empty()).then(|| path.to_owned()))
}

/// The environment name a debug build's test sets to a file that holds the dialog's answer.
#[cfg(debug_assertions)]
const SCRIPTED: &str = "CRAZYAGENT_TEST_FOLDER_ANSWER";

/// A test's answer in the dialog's place. Input: the answer file. Output: as [`choose`].
///
/// # Errors
///
/// `folder_dialog_failed` when the file cannot be read, `folder_name_unreadable` when it holds no
/// UTF-8 path.
#[cfg(debug_assertions)]
fn scripted(file: &std::path::Path) -> Result<Option<String>, &'static str> {
    path_of(std::fs::read(file).map_err(|_| FAILED)?)
}

/// Shows the OS folder dialog and waits for the owner. Input: what the folder is for. Output:
/// the picked path, or none when the owner cancelled or the dialog was left open too long.
///
/// # Errors
///
/// `folder_dialog_failed` when this computer shows no dialog, `folder_name_unreadable` for a
/// folder whose path is no UTF-8.
pub fn choose(title: Title) -> Result<Option<String>, &'static str> {
    answer_of(dialog(title).ok_or(FAILED)?, DIALOG_WAIT)
}

/// Asks through a folder dialog, but a debug build whose environment names an answer file reads
/// that in the dialog's place. Inputs: the dialog and what the folder is for. Output: as
/// [`choose`].
///
/// # Errors
///
/// What the dialog answers, or `folder_dialog_failed` for an answer file that cannot be read.
pub(crate) fn asked(
    dialog: impl FnOnce(Title) -> Result<Option<String>, &'static str>,
    title: Title,
) -> Result<Option<String>, &'static str> {
    #[cfg(debug_assertions)]
    if let Some(file) = std::env::var_os(SCRIPTED) {
        return scripted(std::path::Path::new(&file));
    }
    dialog(title)
}

/// Runs a dialog program and reads the path it prints, giving it at most `wait`.
fn answer_of(mut command: Command, wait: Duration) -> Result<Option<String>, &'static str> {
    command.stdin(Stdio::null()).stderr(Stdio::null());
    let mut child = command.stdout(Stdio::piped()).spawn().map_err(|_| FAILED)?;
    let ended_well = ended_within(&mut child, wait)?;
    if !ended_well {
        return Ok(None);
    }
    let printed = child.stdout.take().ok_or(FAILED)?;
    let mut written = Vec::new();
    match printed.take(PATH_BYTES_MAX).read_to_end(&mut written) {
        Ok(_) => path_of(written),
        Err(_) => Err(FAILED),
    }
}

/// Waits for a dialog to end, killing one left open past `wait`.
/// Output: whether it ended by itself and well.
fn ended_within(child: &mut std::process::Child, wait: Duration) -> Result<bool, &'static str> {
    const LOOK: Duration = Duration::from_millis(100);
    let opened = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) if opened.elapsed() < wait => std::thread::sleep(LOOK),
            Ok(None) => break,
            Err(_) => return Err(FAILED),
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(debug_assertions)]
    #[test]
    fn a_scripted_answer_is_read_like_a_dialog_answer() {
        let folder = std::env::temp_dir().join(format!("ca-picker-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("answer");
        std::fs::write(&file, "/a/b/\n").unwrap();
        assert_eq!(scripted(&file), Ok(Some("/a/b".to_owned())));
        std::fs::write(&file, "").unwrap();
        assert_eq!(scripted(&file), Ok(None), "an empty answer is a cancel");
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(scripted(&file), Err(FAILED));
    }

    #[test]
    fn any_folder_dialog_is_told_what_the_folder_is_for_and_answers_as_it_likes() {
        for answer in [Ok(Some("/a".to_owned())), Ok(None), Err(FAILED)] {
            let shown = |title| {
                assert_eq!(title, Title::KeepPlace);
                answer.clone()
            };
            assert_eq!(asked(shown, Title::KeepPlace), answer);
        }
    }

    #[test]
    fn a_dialog_answer_is_one_path_or_nothing() {
        assert_eq!(path_of(b"/a/b/\n".to_vec()), Ok(Some("/a/b".to_owned())));
        assert_eq!(path_of(b"/".to_vec()), Ok(Some("/".to_owned())));
        assert_eq!(path_of(Vec::new()), Ok(None));
        assert_eq!(path_of(vec![0xff]), Err(NAME_UNREADABLE));
        assert_eq!(NAME_UNREADABLE, "folder_name_unreadable");
    }

    #[cfg(unix)]
    #[test]
    fn a_dialog_program_is_read_only_when_it_ends_well_and_in_time() {
        let answered = |script: &str, wait| {
            let mut shell = Command::new("/bin/sh");
            shell.args(["-c", script]);
            answer_of(shell, wait)
        };
        let soon = Duration::from_secs(20);
        assert_eq!(answered("echo /a/b", soon), Ok(Some("/a/b".to_owned())));
        assert_eq!(
            answered("read x; echo /a/$?", soon),
            Ok(Some("/a/1".to_owned()))
        );
        assert_eq!(answered("echo /a/b; exit 1", soon), Ok(None));
        let started = Instant::now();
        assert_eq!(
            answered("exec sleep 30", Duration::from_millis(100)),
            Ok(None)
        );
        assert!(started.elapsed() < soon);
        assert_eq!(
            answer_of(Command::new("/no/such/program"), soon),
            Err(FAILED)
        );
        assert_eq!(
            answered("printf '/%05000d' 0", soon).map(|path| path.map(|path| path.len())),
            Ok(Some(usize::try_from(PATH_BYTES_MAX).unwrap()))
        );
    }
}
