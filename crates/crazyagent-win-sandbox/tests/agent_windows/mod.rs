use crazyagent_win_sandbox::container_sid;
use crazyagent_win_sandbox::profile::{BoundaryProfile, Capability, check_path};
use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, GetKernelObjectSecurity};

const HELPER: &str = env!("CARGO_BIN_EXE_crazyagent-win-boundary");
pub const GIT: &str = r"C:\Program Files\Git\cmd\git.exe";
const ASK: &str = "CRAZYAGENT_TEST_ASK_PLACES";
const BACKUP: u32 = 0x0200_0000;
const READ_CONTROL: u32 = 0x0002_0000;
/// The part of a descriptor before its lists: revision, control bits and four offsets.
const HEAD: usize = 20;

fn flags(path: &str) -> u32 {
    if path.starts_with(r"\\.\") { 0 } else { BACKUP }
}

/// An object's control bits and access list, read by this test's own code. Relies on the buffer
/// being writable for the size passed. Input: the object's path. Output: both.
pub fn list(path: &str) -> (u16, Vec<u8>) {
    let object = OpenOptions::new()
        .access_mode(READ_CONTROL)
        .custom_flags(flags(path))
        .open(path)
        .unwrap();
    let mut words = vec![0_u32; 16 * 1024];
    let mut size = 0;
    // SAFETY: the object is open and the buffer is writable for the size passed.
    let read = unsafe {
        GetKernelObjectSecurity(
            object.as_raw_handle(),
            DACL_SECURITY_INFORMATION,
            words.as_mut_ptr().cast(),
            (words.len() * 4) as u32,
            &mut size,
        )
    };
    assert_ne!(read, 0, "{path}: {}", std::io::Error::last_os_error());
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let start = u32::from_le_bytes(bytes[16..HEAD].try_into().unwrap()) as usize;
    assert!(start >= HEAD, "{path} has a list");
    let length = usize::from(u16::from_le_bytes([bytes[start + 2], bytes[start + 3]]));
    (
        u16::from_le_bytes([bytes[2], bytes[3]]),
        bytes[start..start + length].to_vec(),
    )
}

/// A new folder directly below this user's own one. Output: the folder, removed when dropped.
pub fn user_folder() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::var_os("USERPROFILE").unwrap()).unwrap()
}

fn text(path: &Path) -> String {
    let text = path.to_str().unwrap().to_owned();
    assert_eq!(check_path(&text), Ok(()), "{text}");
    text
}

/// One agent's folders below this user's own folder, and its box.
pub struct Agent {
    _top: Option<tempfile::TempDir>,
    pub root: PathBuf,
    pub sid: Vec<u8>,
    pub project: PathBuf,
    pub home: PathBuf,
    pub profile: PathBuf,
}

impl Agent {
    /// An agent with a new folder of its own directly below this user's. Inputs: its container and
    /// capabilities. Output: the agent.
    pub fn new(container: &str, capabilities: Vec<Capability>) -> Self {
        let top = user_folder();
        let root = top.path().to_owned();
        let mut agent = Self::below(container, capabilities, &root, &root.join("grants"), &[]);
        agent._top = Some(top);
        agent
    }

    /// An agent in a folder the row made. Inputs: its container and capabilities, the folder for
    /// its own ones, the grants folder and the folders it only reads. Output: the agent.
    pub fn below(
        container: &str,
        capabilities: Vec<Capability>,
        root: &Path,
        grants: &Path,
        read: &[PathBuf],
    ) -> Self {
        let [project, home, tmp] = ["project", "home", "tmp"].map(|name| root.join(name));
        for folder in [&project, &home, &tmp, &grants.to_owned()] {
            fs::create_dir_all(folder).unwrap();
        }
        let profile = root.join("agent.profile");
        let words = BoundaryProfile {
            container: container.into(),
            capabilities,
            read_roots: read.iter().map(|path| text(path)).collect(),
            write_roots: vec![text(&project), text(&home), text(&tmp)],
            guarded: Vec::new(),
            active_processes: 32,
            grants: text(grants),
        };
        fs::write(&profile, words.encode().unwrap()).unwrap();
        Self {
            _top: None,
            root: root.to_owned(),
            sid: container_sid(container).unwrap(),
            project,
            home,
            profile,
        }
    }

    pub fn command(&self, program: &str, args: &[&str]) -> Command {
        let tmp = self.root.join("tmp");
        let mut command = Command::new(HELPER);
        command
            .arg("--profile")
            .arg(&self.profile)
            .arg("--")
            .arg(program)
            .args(args)
            .current_dir(&self.project)
            .envs([("HOME", &self.home), ("USERPROFILE", &self.home)])
            .envs([("TEMP", &tmp), ("TMP", &tmp)])
            .envs([
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", "safe.directory"),
                ("GIT_CONFIG_VALUE_0", "*"),
                ("GIT_AUTHOR_NAME", "Row"),
                ("GIT_AUTHOR_EMAIL", "row@example.invalid"),
                ("GIT_COMMITTER_NAME", "Row"),
                ("GIT_COMMITTER_EMAIL", "row@example.invalid"),
            ])
            .stdin(Stdio::null());
        command
    }

    pub fn runs(&self, program: &str, args: &[&str]) -> Output {
        self.command(program, args).output().unwrap()
    }

    /// Whether git makes a repository and a commit in the project, asked of a git outside the
    /// box. Output: the answer and what git said.
    pub fn commits(&self) -> (bool, String) {
        let made = self.runs(GIT, &["init", "-q", "."]);
        let kept = self.runs(GIT, &["commit", "-q", "--allow-empty", "-m", "first"]);
        let said = format!("{made:?} {kept:?}");
        let count = Command::new(GIT)
            .args(["-c", "safe.directory=*", "rev-list", "--count", "HEAD"])
            .current_dir(&self.project)
            .env("GIT_CEILING_DIRECTORIES", &self.root)
            .output()
            .unwrap();
        let one = String::from_utf8_lossy(&count.stdout).trim() == "1";
        (made.status.success() && kept.status.success() && one, said)
    }

    /// Asks each object for rights from inside the box, with this test's own program. Input: the
    /// rights and paths. Output: for each whether Windows gave them.
    pub fn asks(&self, wanted: &[(u32, String)]) -> Vec<bool> {
        let program = self.home.join("ask.exe");
        if !program.is_file() {
            fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        }
        let line: Vec<String> = wanted
            .iter()
            .map(|(rights, path)| format!("{rights}|{path}"))
            .collect();
        let args = ["asked_from_inside", "--exact", "--nocapture"];
        let done = self
            .command(program.to_str().unwrap(), &args)
            .env(ASK, line.join(";"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stdout).into_owned();
        println!("{said}");
        let answers: Vec<bool> = said
            .lines()
            .filter_map(|line| line.split_once("ASKED "))
            .map(|(_, answer)| answer.starts_with("given"))
            .collect();
        assert_eq!(answers.len(), wanted.len(), "{done:?}");
        answers
    }
}

/// A program of Windows. Input: its file name. Output: its path.
pub fn system(program: &str) -> String {
    format!(
        r"{}\System32\{program}",
        std::env::var("SystemRoot").unwrap()
    )
}

/// The program [`Agent::asks`] starts in the box; without its variable it does nothing. Each test file has a row `asked_from_inside` that calls this. A
/// refusal counts only as access denied, so an object that is missing is never one.
pub fn answer() {
    let Ok(line) = std::env::var(ASK) else {
        return;
    };
    println!();
    for wanted in line.split(';') {
        let (rights, path) = wanted.split_once('|').unwrap();
        let opened = OpenOptions::new()
            .access_mode(rights.parse().unwrap())
            .custom_flags(flags(path))
            .open(path);
        match opened {
            Ok(_) => println!("ASKED given {path}"),
            Err(error) if error.raw_os_error() == Some(5) => println!("ASKED refused {path}"),
            Err(error) => println!("{path}: {error}"),
        }
    }
}
