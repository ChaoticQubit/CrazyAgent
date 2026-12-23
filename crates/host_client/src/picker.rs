use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long the OS folder dialog may stay open, the sheet's own bound.
const DIALOG_WAIT: Duration = Duration::from_secs(300);
const PATH_BYTES_MAX: u64 = 4_096;
const FAILED: &str = "folder_dialog_failed";

/// What a folder is picked for, which fixes the dialog's title. Nothing a plugin or the web
/// view sends is ever placed into a dialog's command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Title {
    SetHome,
    MoveHome,
    CopyIn,
    KeepPlace,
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
    };
    let mut command = Command::new("/usr/bin/osascript");
    command.args(["-e", script]);
    Some(command)
}

#[cfg(target_os = "linux")]
fn dialog(title: Title) -> Option<Command> {
    let title = match title {
        Title::SetHome => "--title=Choose the folder that holds your projects.",
        Title::MoveHome => "--title=Choose the new folder for your projects.",
        Title::CopyIn => "--title=Choose the folder to copy into your projects.",
        Title::KeepPlace => "--title=Choose the folder to add as a project.",
    };
    let program = ["/usr/bin", "/usr/local/bin", "/run/current-system/sw/bin"]
        .iter()
        .map(|folder| std::path::Path::new(folder).join("zenity"))
        .find(|program| program.is_file())?;
    let mut command = Command::new(program);
    command.args(["--file-selection", "--directory", title]);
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
/// `folder_dialog_failed` for bytes that are no UTF-8 path.
fn path_of(written: Vec<u8>) -> Result<Option<String>, &'static str> {
    let text = String::from_utf8(written).map_err(|_| FAILED)?;
    let mut path = text.trim_end_matches(['\n', '\r']);
    if path.len() > 1 {
        path = path.strip_suffix('/').unwrap_or(path);
    }
    Ok((!path.is_empty()).then(|| path.to_owned()))
}

/// Shows the OS folder dialog and waits for the owner. Input: what the folder is for. Output:
/// the picked path, or none when the owner cancelled or the dialog was left open too long.
///
/// # Errors
///
/// `folder_dialog_failed` when this computer shows no dialog.
pub fn choose(title: Title) -> Result<Option<String>, &'static str> {
    let mut child = dialog(title)
        .ok_or(FAILED)?
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| FAILED)?;
    let deadline = Instant::now() + DIALOG_WAIT;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|_| FAILED)? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if !status.success() {
        return Ok(None);
    }
    let mut written = Vec::new();
    child
        .stdout
        .take()
        .ok_or(FAILED)?
        .take(PATH_BYTES_MAX)
        .read_to_end(&mut written)
        .map_err(|_| FAILED)?;
    path_of(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_answer_is_one_path_or_nothing() {
        assert_eq!(path_of(b"/a/b/\n".to_vec()), Ok(Some("/a/b".to_owned())));
        assert_eq!(path_of(b"/".to_vec()), Ok(Some("/".to_owned())));
        assert_eq!(path_of(Vec::new()), Ok(None));
        assert_eq!(path_of(vec![0xff]), Err(FAILED));
    }
}
