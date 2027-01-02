//! Whether anything still runs in the sandboxes of a project's terminals and of its editor once what
//! was started there is closed. Every event that has to know asks [`ended`].

use std::path::{Path, PathBuf};

/// The programs that still run in a sandbox, by name and number, none when it cannot be told which
/// or whether one does.
pub(crate) type Programs = Vec<String>;

/// The longest one question takes, of however many sandboxes.
#[cfg(target_os = "macos")]
const ASK_TIME: std::time::Duration = std::time::Duration::from_secs(2);

/// Ends whatever still runs in some sandboxes, in none of which anything may be open, and tells
/// whether all of it has ended. Input: the folder of each that only its own programs may write into,
/// made when it is not there, none for a sandbox nothing tells of. Output: the answer for each, in
/// their order.
#[cfg(target_os = "macos")]
pub(crate) fn ended(homes: &[Option<PathBuf>]) -> Vec<Result<(), Programs>> {
    let known: Vec<PathBuf> = homes.iter().flatten().cloned().collect();
    for home in &known {
        if let Err(error) = kernel_storage::private_files::make_folder(home) {
            eprintln!("confined_folder_unmade {}", error.kind());
        }
    }
    let mut answers = crazyagent_macos_fs::end_boxed(&known, ASK_TIME).into_iter();
    let answer = |home: &Option<PathBuf>| match home {
        Some(_) => answers.next().expect("an answer for each folder"),
        None => Err(Programs::new()),
    };
    homes.iter().map(answer).collect()
}

/// Where no project has a confined terminal and no editor, nothing tells of one that ended.
#[cfg(not(target_os = "macos"))]
pub(crate) fn ended(homes: &[Option<PathBuf>]) -> Vec<Result<(), Programs>> {
    vec![Err(Programs::new()); homes.len()]
}

/// The folder of a project's confined terminals. Inputs: the host's state folder and the project.
/// Output: the folder, none for a project that is not a project id or where no such terminal runs.
pub(crate) fn of_terminals(state_root: &Path, project: &str) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    return kernel_sandbox::ide_shell::confined_home(state_root, project);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (state_root, project);
        None
    }
}
