/// Starts the host daemon over this process's own arguments.
/// Output: the exit code the start sequence ended with.
fn main() -> std::process::ExitCode {
    host::daemon::run(std::env::args_os().skip(1))
}
