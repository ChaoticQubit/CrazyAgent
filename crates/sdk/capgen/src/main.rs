#![forbid(unsafe_code)]

use std::path::Path;
use std::process::ExitCode;

/// Every mode that generates from a caps folder.
const MODES: [&str; 10] = [
    "--write",
    "--check",
    "--write-ts",
    "--check-ts",
    "--write-wit",
    "--check-wit",
    "--write-host",
    "--check-host",
    "--write-test-host",
    "--check-test-host",
];

/// The usage line for every mode capgen takes.
const USAGE: &str = "usage: capgen --write|--check|--write-ts|--check-ts|--write-wit|--check-wit\
                     |--write-host|--check-host|--write-test-host|--check-test-host \
                     <caps dir> <generated dir>, capgen --write-permissions|--check-permissions\
                     |--write-served|--check-served <caps dir> <plugins dir> <generated dir>, or capgen --test-module \
                     <cap file> <out file>|--check-module <cap file> <checked-in file>";

/// The prefix of the line a passing check prints, which proves at run time that the path it
/// names was drift-checked.
const CHECKED: &str = "capgen-checked";

/// Runs capgen: `--write`/`--check` write or compare the Rust SDK files, `--write-ts`/
/// `--check-ts` the TS ones, `--write-wit`/`--check-wit` the WIT one and `--write-host`/
/// `--check-host` the SDK host binding and its none base, `--write-test-host`/`--check-test-host`
/// its test binding over the SDK's `fixture_served` modules, from `<caps dir>` into
/// `<generated dir>`; `--write-permissions`/`--check-permissions` plugin_host's permission
/// table and `--write-served`/`--check-served` the host's served wiring, from
/// `<caps dir>` and `<plugins dir>`; `--test-module` writes one test module and
/// `--check-module` compares it. Input: the command line. Output: 0 when written, or equal
/// with a `capgen-checked` line per compared path, 1 with each differing path, 2 on a refusal.
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [mode, caps, plugins, generated] = args.as_slice()
        && matches!(
            mode.as_str(),
            "--write-permissions" | "--check-permissions" | "--write-served" | "--check-served"
        )
    {
        return permissions(
            mode,
            Path::new(caps),
            Path::new(plugins),
            Path::new(generated),
        );
    }
    let [mode, caps, generated] = args.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if mode == "--test-module" {
        return test_module(Path::new(caps), Path::new(generated));
    }
    if mode == "--check-module" {
        return check_module(Path::new(caps), Path::new(generated));
    }
    if !MODES.contains(&mode.as_str()) {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let files = match crazyagent_capgen::load(Path::new(caps)).and_then(|loaded| {
        let borrowed: Vec<(&str, crazyagent_cap::File)> = loaded
            .iter()
            .map(|(stem, file)| (stem.as_str(), file.clone()))
            .collect();
        emit(mode, &borrowed)
    }) {
        Ok(files) => files,
        Err(error) => {
            eprintln!("{} {}: {}", error.code, error.file, error.detail);
            return ExitCode::from(2);
        }
    };
    let generated = Path::new(generated);
    if mode.starts_with("--write") {
        write(generated, &files)
    } else {
        check(generated, &files)
    }
}

/// Writes or compares plugin_host's `permissions.rs`, or the host's `served.rs`. Inputs:
/// a permissions or served mode, the caps folder, the plugins folder and the generated
/// folder.
/// Output: as [`write`] or [`check`], or 2 on a refusal.
fn permissions(mode: &str, caps: &Path, plugins: &Path, generated: &Path) -> ExitCode {
    let files = match crazyagent_capgen::load(caps).and_then(|loaded| {
        let borrowed: Vec<(&str, crazyagent_cap::File)> = loaded
            .iter()
            .map(|(stem, file)| (stem.as_str(), file.clone()))
            .collect();
        if mode.ends_with("-served") {
            crazyagent_capgen::served_wiring(&borrowed, plugins)
        } else {
            crazyagent_capgen::permissions(&borrowed, plugins)
        }
    }) {
        Ok(files) => files,
        Err(error) => {
            eprintln!("{} {}: {}", error.code, error.file, error.detail);
            return ExitCode::from(2);
        }
    };
    if mode.starts_with("--write") {
        write(generated, &files)
    } else {
        check(generated, &files)
    }
}

/// Generates the files of one mode's target: Rust for `--write`/`--check`, TS for the
/// `-ts` modes, WIT for the `-wit` modes, the SDK host binding and its none base for
/// the `-host` modes.
/// Inputs: one of [`MODES`] and the parsed files.
/// Output: the generated files, or the refusal.
fn emit(
    mode: &str,
    files: &[(&str, crazyagent_cap::File)],
) -> Result<Vec<(String, String)>, crazyagent_capgen::CapgenError> {
    match mode {
        "--write" | "--check" => crazyagent_capgen::rust(files),
        "--write-ts" | "--check-ts" => crazyagent_capgen::ts(files),
        "--write-wit" | "--check-wit" => crazyagent_capgen::wit(files),
        "--write-host" | "--check-host" => {
            let mut host = crazyagent_capgen::binding(files)?;
            host.extend(crazyagent_capgen::unprovided(files)?);
            Ok(host)
        }
        "--write-test-host" | "--check-test-host" => crazyagent_capgen::test_binding(files),
        _ => unreachable!("{mode} is one of MODES"),
    }
}

/// Writes the generated files into their folder, refusing any other file already there.
/// Inputs: the folder and the files. Output: 0 when written, 2 on an extra file or a
/// write error.
fn write(generated: &Path, files: &[(String, String)]) -> ExitCode {
    if let Err(error) = std::fs::create_dir_all(generated) {
        eprintln!("capgen_write {}: {error}", generated.display());
        return ExitCode::from(2);
    }
    for path in crazyagent_capgen::drift(generated, files) {
        if !files.iter().any(|(name, _)| *name == path) {
            eprintln!("capgen_extra_file {path}");
            return ExitCode::from(2);
        }
    }
    for (path, text) in files {
        let target = generated.join(path);
        if let Some(parent) = target.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            eprintln!("capgen_write {path}: {error}");
            return ExitCode::from(2);
        }
        if let Err(error) = std::fs::write(&target, text) {
            eprintln!("capgen_write {path}: {error}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

/// Compares the generated files with their folder and prints each differing path, or the
/// checked line naming the folder when every file is equal and the folder holds no other.
/// Inputs: the folder and the files. Output: 0 when equal, 1 on drift.
fn check(generated: &Path, files: &[(String, String)]) -> ExitCode {
    let differing = crazyagent_capgen::drift(generated, files);
    for path in &differing {
        println!("{path}");
    }
    if differing.is_empty() {
        println!("{CHECKED} {}", generated.display());
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// The Rust test module of one `.cap` file. Input: the `.cap` file.
/// Output: the module text, or the refusal line.
fn module_text(cap: &Path) -> Result<String, String> {
    let Some(stem) = cap.file_stem().and_then(|stem| stem.to_str()) else {
        return Err(format!("capgen_file_name {}", cap.display()));
    };
    std::fs::read_to_string(cap)
        .map_err(|error| format!("capgen_read {}: {error}", cap.display()))
        .and_then(|source| {
            crazyagent_cap::parse_as(stem, &source).map_err(|error| {
                format!(
                    "{} {}: line {} column {}",
                    error.code,
                    cap.display(),
                    error.line,
                    error.column
                )
            })
        })
        .and_then(|file| {
            crazyagent_capgen::rust_test_module(stem, &file)
                .map_err(|error| format!("{} {}: {}", error.code, error.file, error.detail))
        })
}

/// Writes one `.cap` file as a test module. Inputs: the `.cap` file and the file to write.
/// Output: 0 when written, 2 on a refusal.
fn test_module(cap: &Path, out: &Path) -> ExitCode {
    let written = module_text(cap).and_then(|text| {
        std::fs::write(out, text)
            .map_err(|error| format!("capgen_write {}: {error}", out.display()))
    });
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(line) => {
            eprintln!("{line}");
            ExitCode::from(2)
        }
    }
}

/// Compares one `.cap` file's test module with a checked-in file, printing the checked line
/// naming that file when they are equal and the file's path when they are not.
/// Inputs: the `.cap` file and the checked-in file.
/// Output: 0 when equal, 1 on drift, 2 on a refusal.
fn check_module(cap: &Path, checked_in: &Path) -> ExitCode {
    let text = match module_text(cap) {
        Ok(text) => text,
        Err(line) => {
            eprintln!("{line}");
            return ExitCode::from(2);
        }
    };
    if std::fs::read_to_string(checked_in).ok().as_deref() == Some(text.as_str()) {
        println!("{CHECKED} {}", checked_in.display());
        ExitCode::SUCCESS
    } else {
        println!("{}", checked_in.display());
        ExitCode::from(1)
    }
}
