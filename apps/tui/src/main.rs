/// Runs the terminal client over this process's own arguments.
/// Output: the exit code [`crazyagent_tui::cli::run`] ended with.
fn main() -> std::process::ExitCode {
    crazyagent_tui::cli::run(std::env::args_os().skip(1))
}
