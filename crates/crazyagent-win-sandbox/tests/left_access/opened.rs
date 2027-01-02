//! What an agent can do in the files and folders it may read, beside the entries that say who guards them.
use super::super::{Case, agent, at, case, icacls, output, plain, ran, read_sddl};
use super::changed::{mark, starts};
use super::guarded::{guards, mate};
use super::sid_of;
use crazyagent_win_sandbox::profile::Guard;
use crazyagent_win_sandbox::release;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{GENERIC_READ, WAIT_FAILED};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, SYNCHRONIZE, WRITE_OWNER,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;

/// Names the paths the started program looks at, each after a bar.
const LOOKS: &str = "CRAZYAGENT_TEST_LOOKS";
const CHILD: [&str; 5] = [
    "left_access::opened::looks_at_what_it_is_told",
    "--exact",
    "--nocapture",
    "--test-threads",
    "1",
];

/// Opens a file or folder that is there with these rights, to which Windows adds `SYNCHRONIZE`.
fn open(path: &Path, rights: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(rights)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

fn waits(path: &Path, rights: u32) -> bool {
    open(path, rights).is_ok_and(|file| {
        // SAFETY: the handle is open until the file is dropped, after the call, which ends at once.
        let waited = unsafe { WaitForSingleObject(file.as_raw_handle(), 0) };
        waited != WAIT_FAILED
    })
}

/// What the running program cannot do with a path, by name: open it for reading, wait on it by a handle for that and by
/// one for nothing else, read its text, or as a folder list it and read a file in it.
fn cannot(path: &Path) -> Vec<&'static str> {
    let listed = || fs::read_dir(path).and_then(|all| all.collect::<io::Result<Vec<_>>>());
    let reads = match open(path, 0).and_then(|file| file.metadata()) {
        Ok(data) if data.is_file() => fs::read(path).is_ok(),
        _ => listed().is_ok_and(|all| {
            let mut files = all.iter().filter(|one| one.path().is_file());
            files.any(|one| fs::read(one.path()).is_ok())
        }),
    };
    let done = [
        ("open", open(path, GENERIC_READ).is_ok()),
        ("wait after open", waits(path, GENERIC_READ)),
        ("wait", waits(path, SYNCHRONIZE)),
        ("read", reads),
    ];
    let failed = done.into_iter().filter(|(_, can)| !can);
    failed.map(|(what, _)| what).collect()
}

/// The started half of the row below: says what it cannot do with each path it is told. In a normal run it does
/// nothing.
#[test]
fn looks_at_what_it_is_told() {
    let Ok(paths) = std::env::var(LOOKS) else {
        return;
    };
    for path in paths.split('|') {
        println!("\nLOOKS {path} cannot {:?}.", cannot(Path::new(path)));
    }
}

/// Has an agent look at some paths. Inputs: its profile, the case, a copy of this program it may run and the paths.
/// Output: what it cannot do with each of them.
fn looks(profile: &Path, case: &Case, program: &Path, paths: &[PathBuf]) -> Vec<String> {
    let mut command = agent(profile, &case.project, &plain(program));
    let all: Vec<String> = paths.iter().map(|path| plain(path)).collect();
    command.env(LOOKS, all.join("|"));
    let looked = output(command, &CHILD);
    assert!(looked.status.success(), "{}", ran(&looked));
    let said = String::from_utf8_lossy(&looked.stdout).into_owned();
    let of = |path: &String| {
        let begins = format!("LOOKS {path} cannot ");
        let mut lines = said.lines().filter_map(|line| line.strip_prefix(&begins));
        let line = lines.next().unwrap_or_else(|| panic!("{path}: {said}"));
        line.trim_end_matches('.').to_owned()
    };
    all.iter().map(of).collect()
}

/// A folder and a file that are only read, a folder above a guarded one, and one in which a guarded file is missing: an
/// agent opens, lists and reads each of them and waits on it by its own entry, beside the entry that says it guards
/// that path, and so do two agents beside the entries of both. A hidden folder it cannot open. Where such an entry
/// counts, as it does for this program when it names everybody, it takes the right to make another the owner and no
/// other.
#[test]
fn an_agent_reads_lists_and_waits_beside_the_entry_of_each_guard() {
    const FIRST: &str = "crazyagent.test.opened.first";
    const SECOND: &str = "crazyagent.test.opened.second";
    const NOTHING_LEFT: &str = r#"["open", "wait after open", "wait", "read"]"#;
    let case = case(FIRST);
    for folder in [r"repo\hooks", "state", ".vault"] {
        fs::create_dir_all(at(&case, folder)).unwrap();
        fs::write(at(&case, folder).join("own.txt"), "text").unwrap();
    }
    fs::write(at(&case, r"repo\head.txt"), "text").unwrap();
    let program = at(&case, "looks.exe");
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let read = ["context", "readme.txt", r"repo\hooks"].map(|path| at(&case, path));
    let (missing, vault) = (at(&case, r"state\missing.md"), at(&case, ".vault"));
    let guarded = [
        (read[0].as_path(), Guard::ReadOnly),
        (read[1].as_path(), Guard::ReadOnly),
        (read[2].as_path(), Guard::ReadOnly),
        (missing.as_path(), Guard::ReadOnly),
        (vault.as_path(), Guard::Hidden),
    ];
    let [context, readme, hooks] = read.clone();
    let paths = [
        context,
        readme,
        hooks,
        at(&case, "repo"),
        at(&case, "state"),
    ];

    guards(&case, &guarded);
    starts(&case.profile, &case);
    let second = mate(&case, SECOND, &guarded);
    let (one, both) = (
        vec![(&case.profile, FIRST)],
        vec![(&case.profile, FIRST), (&second, SECOND)],
    );
    for agents in [one, both] {
        for (profile, _) in &agents {
            starts(profile, &case);
        }
        for path in &paths {
            let list = read_sddl(path);
            assert!(list.starts_with("D:P"), "{path:?}: {list}");
            assert!(
                !list.contains(";;;AC)"),
                "{path:?} lets every package in: {list}"
            );
            for (_, container) in &agents {
                let allow = format!(";;;{})", sid_of(container));
                let entry = mark(container);
                let others = list.replacen(&entry, "", 1);
                assert!(
                    list.contains(&entry) && others.contains(&allow),
                    "{path:?}: {list}"
                );
            }
        }
        for (profile, container) in &agents {
            let cannot = looks(profile, &case, &program, &paths);
            assert_eq!(
                cannot,
                vec!["[]"; paths.len()],
                "{container} of {}",
                agents.len()
            );
            let hidden = looks(profile, &case, &program, std::slice::from_ref(&vault));
            assert_eq!(hidden, [NOTHING_LEFT], "{container} of {}", agents.len());
        }
    }

    let counts = case.outside.join("counts.txt");
    fs::write(&counts, "text").unwrap();
    assert!(cannot(&counts).is_empty());
    assert!(open(&counts, WRITE_OWNER).is_ok());
    icacls(&counts, &["/deny", "*S-1-1-0:(WO)"]);
    let list = read_sddl(&counts);
    assert!(list.contains("(D;;WO;;;WD)"), "{list}");
    assert!(open(&counts, WRITE_OWNER).is_err(), "it does not count");
    assert!(cannot(&counts).is_empty(), "{:?}", cannot(&counts));
    release(&second, SECOND).unwrap();
    release(&case.profile, FIRST).unwrap();
}
