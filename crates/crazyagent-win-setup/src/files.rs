/// The lasting program.
pub const PROGRAM: &str = "crazyagent-agent-access.exe";
/// The lasting program while it is written, before it takes its name.
pub const FRESH: &str = "new.exe";
/// What the last run says for the program that waits for it.
pub const TOLD: &str = "last-run.txt";
/// The start-up task's text while Windows reads it.
pub const TASK: &str = "task.xml";
/// The file one run holds while it changes anything.
pub const BUSY: &str = "busy";
/// The most old programs that wait for a restart at once.
pub const OLD_MAX: usize = 100;

/// The name of an old program that may still run. Input: its number. Output: the name.
pub fn old(at: usize) -> String {
    assert!(at < OLD_MAX);
    format!("old-{at}.exe")
}

/// Whether a file in the lasting program's folder is one this crate leaves there beside the
/// program, whatever stopped the run that made it. Input: the name. Output: the answer.
pub fn leftover(name: &str) -> bool {
    [FRESH, TOLD, TASK, BUSY].contains(&name) || (0..OLD_MAX).any(|at| old(at) == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_a_stopped_run_can_leave_is_known_and_no_other() {
        for name in [FRESH, TOLD, TASK, BUSY, &old(0), &old(99)] {
            assert!(leftover(name), "{name}");
        }
        for name in [
            PROGRAM,
            "old-100.exe",
            "old-07.exe",
            "old-.exe",
            "notes.txt",
        ] {
            assert!(!leftover(name), "{name}");
        }
    }
}
