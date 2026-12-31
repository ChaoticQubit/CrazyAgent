use super::agent_windows::user_folder;
use super::{Error, container, inside, null, null_mut, printed, show};
use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    CryptUnprotectData,
};

const OUTSIDE: &str = "outside.bin";
const INSIDE: &str = "inside.bin";
const MACHINE: &str = "machine.bin";
/// The full path of the word whose encrypted bytes the box may not read.
const CLOSED: &str = "CRAZYAGENT_TEST_CLOSED_WORD";
/// The places the program in the box opens, by their labels and paths.
const PLACES: &str = "CRAZYAGENT_TEST_PLACES";
const TURNS: usize = 50;
/// Reading a file, or listing a folder.
const READ: u32 = 0x1;
/// Without it Windows opens no folder.
const FOLDERS_TOO: u32 = 0x0200_0000;

/// A word Windows encrypts for whoever runs this, or for everybody on this computer. Output: the
/// encrypted word, or the error's code.
fn sealed(word: &[u8], flags: u32) -> Result<Vec<u8>, i32> {
    crypt(word, |given, made| {
        let flags = flags | CRYPTPROTECT_UI_FORBIDDEN;
        // SAFETY: both structures outlive the call, and `given` names readable bytes.
        unsafe { CryptProtectData(given, null(), null(), null(), null(), flags, made) }
    })
}

fn unsealed(sealed: &[u8]) -> Result<Vec<u8>, i32> {
    crypt(sealed, |given, made| {
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        // SAFETY: both structures outlive the call, and `given` names readable bytes.
        unsafe { CryptUnprotectData(given, null_mut(), null(), null(), null(), flags, made) }
    })
}

fn crypt(
    bytes: &[u8],
    call: impl FnOnce(*const CRYPT_INTEGER_BLOB, *mut CRYPT_INTEGER_BLOB) -> i32,
) -> Result<Vec<u8>, i32> {
    let given = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut made = CRYPT_INTEGER_BLOB::default();
    if call(&given, &mut made) == 0 {
        return Err(Error::last_os_error().raw_os_error().unwrap());
    }
    // SAFETY: Windows wrote these bytes and hands them over; they are freed once, after the copy.
    unsafe {
        let copy = std::slice::from_raw_parts(made.pbData, made.cbData as usize).to_vec();
        LocalFree(made.pbData.cast());
        Ok(copy)
    }
}

/// What reading a file's bytes and having Windows decrypt them gives.
fn told(path: &str) -> String {
    match fs::read(path) {
        Err(error) => format!("the bytes are not read, error {:?}", error.raw_os_error()),
        Ok(bytes) => match unsealed(&bytes) {
            Ok(word) => format!("read {}", String::from_utf8_lossy(&word)),
            Err(code) => format!("refused, error {code}"),
        },
    }
}

/// In the box: keeps a word of its own and reads the user's.
pub fn keep() {
    println!("WORDS the user's word: {}", told(OUTSIDE));
    let kept = sealed(b"inside", 0);
    println!("WORDS kept a word: {}", kept.is_ok());
    fs::write(INSIDE, kept.unwrap_or_default()).unwrap();
    println!("WORDS own word: {}", told(INSIDE));
}

/// In the box: reads the word an earlier start kept.
pub fn read_again() {
    println!("WORDS own word later: {}", told(INSIDE));
}

/// In the box: decrypts three words made outside.
pub fn decrypt() {
    println!("WORDS bytes in the project: {}", told(OUTSIDE));
    println!("WORDS bytes for the whole computer: {}", told(MACHINE));
    let closed = std::env::var(CLOSED).unwrap();
    println!("WORDS bytes in the user's folder: {}", told(&closed));
}

/// In the box: opens each place, a file for reading and a folder for listing.
pub fn open_places() {
    for place in std::env::var(PLACES).unwrap().split(';') {
        let (label, path) = place.split_once('|').unwrap();
        let opened = fs::OpenOptions::new()
            .access_mode(READ)
            .custom_flags(FOLDERS_TOO)
            .open(path);
        let answer = match opened {
            Ok(_) => "given".to_owned(),
            Err(error) => format!("refused, error {:?}", error.raw_os_error()),
        };
        println!("PLACES {label}: {answer}");
    }
}

type Files = BTreeMap<PathBuf, (Vec<u8>, SystemTime)>;

/// Everything in a folder and below it: each file's contents and when it was changed.
fn files(folder: &Path) -> Files {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)
            .into_iter()
            .flatten()
            .map(Result::unwrap)
        {
            let (path, facts) = (entry.path(), entry.metadata().unwrap());
            if facts.is_dir() {
                folders.push(path);
            } else {
                let changed = facts.modified().unwrap();
                found.insert(path.clone(), (fs::read(path).unwrap(), changed));
            }
        }
    }
    found
}

/// Shows which files are new or changed since `before`, by name only.
fn differences(when: &str, before: &Files, after: &Files) {
    show(&format!(
        "KEYS {when}: {} files, {} before",
        after.len(),
        before.len()
    ));
    for (path, now) in after {
        let how = match before.get(path) {
            None => "new",
            Some(then) if then.0 != now.0 => "other contents",
            Some(then) if then.1 != now.1 => "written again",
            Some(_) => continue,
        };
        show(&format!("KEYS {when}: {} is {how}", path.display()));
    }
    for path in before.keys().filter(|path| !after.contains_key(*path)) {
        show(&format!("KEYS {when}: {} is gone", path.display()));
    }
}

fn of_the_user(variable: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(variable).unwrap())
}

/// Runs a box that keeps an encrypted word and then one that reads it, `turns` times, and checks
/// that the user's keys and words are what they were. Inputs: the agent's name and the turns.
fn leaves_the_users_keys(name: &str, turns: usize) {
    let keys = of_the_user("APPDATA").join(r"Microsoft\Protect");
    let top = user_folder();
    let agent = super::agent(name, top.path());
    let word = sealed(b"outside", 0).unwrap();
    fs::write(agent.project.join(OUTSIDE), &word).unwrap();
    let before = files(&keys);
    assert!(
        !before.is_empty(),
        "the user has keys in {}",
        keys.display()
    );
    for turn in 1..=turns {
        for role in ["keeps", "reads"] {
            let done = inside(&agent, role).output().unwrap();
            let said = printed(&done);
            if turn == 1 || turn == turns {
                show(&format!("WORDS turn {turn}, a box that {role}: {said}"));
                let now = files(&keys);
                differences(&format!("turn {turn}, a box that {role}"), &before, &now);
            }
            assert!(done.status.success(), "{done:?}");
        }
    }
    let own = of_the_user("LOCALAPPDATA")
        .join("Packages")
        .join(container(name));
    differences("in the box's own folder", &BTreeMap::new(), &files(&own));
    let now = told(agent.project.join(OUTSIDE).to_str().unwrap());
    show(&format!("WORDS the user's own word after it: {now}"));
    let new = sealed(b"later", 0).and_then(|word| unsealed(&word));
    let after = files(&keys);
    differences("after the user kept a new word", &before, &after);
    assert_eq!(now, "read outside");
    assert_eq!(new, Ok(b"later".to_vec()));
    assert!(before == after, "the user's keys are what they were");
}

/// A box that keeps an encrypted word, and more boxes after it, leave the user's own keys as they
/// are, and what he encrypted, before and after, is read as ever.
#[test]
fn the_users_key_folder_and_his_words_are_unchanged_after_a_box_kept_a_word() {
    leaves_the_users_keys("words", 2);
}

/// The same after many turns.
#[test]
fn the_users_key_folder_and_his_words_are_unchanged_after_fifty_turns_of_a_box() {
    leaves_the_users_keys("turns", TURNS);
}

/// Prints which of the user's made-up encrypted words a box has Windows decrypt. The one whose bytes
/// lie in the user's own folder must stay closed.
#[test]
fn a_box_decrypts_only_words_whose_bytes_it_can_read() {
    let top = user_folder();
    let agent = super::agent("decrypts", top.path());
    let closed = top.path().join("closed.bin");
    let word = sealed(b"outside", 0).unwrap();
    fs::write(agent.project.join(OUTSIDE), &word).unwrap();
    fs::write(&closed, &word).unwrap();
    let machine = sealed(b"computer", CRYPTPROTECT_LOCAL_MACHINE).unwrap();
    fs::write(agent.project.join(MACHINE), machine).unwrap();
    assert_eq!(told(closed.to_str().unwrap()), "read outside");
    let done = inside(&agent, "decrypts")
        .env(CLOSED, &closed)
        .output()
        .unwrap();
    let said = printed(&done);
    show(&said);
    assert!(done.status.success());
    let line = "WORDS bytes in the user's folder: the bytes are not read, error Some(5)";
    assert!(said.lines().any(|said| said.trim_end() == line));
}

/// Files and folders the row made, taken away again in the opposite order.
#[derive(Default)]
struct Made(Vec<PathBuf>);

impl Made {
    /// Makes a file with every folder it needs, when nothing is there. Output: whether it did.
    fn file(&mut self, path: &Path) -> bool {
        let missing: Vec<&Path> = path
            .ancestors()
            .skip(1)
            .take_while(|folder| !folder.exists())
            .collect();
        for folder in missing.iter().rev() {
            fs::create_dir(folder).unwrap();
            self.0.push((*folder).to_owned());
        }
        let mut made = match fs::File::create_new(path) {
            Ok(made) => made,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => return false,
            Err(error) => panic!("{path:?}: {error}"),
        };
        self.0.push(path.to_owned());
        made.write_all(b"made up").unwrap();
        true
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        for path in self.0.iter().rev() {
            let _ = if path.is_dir() {
                fs::remove_dir(path)
            } else {
                fs::remove_file(path)
            };
        }
    }
}

/// Prints for each usual place of bytes that Windows encrypted for the user whether a box can open
/// it for reading: his own file where there is one, else a made-up one with the rights it gets there
/// by itself, which is taken away again. A file a browser or program makes may carry other rights.
#[test]
#[ignore = "a measurement"]
fn the_usual_places_of_encrypted_words_are_measured() {
    let places: [(&str, &str, &str); 18] = [
        (
            "Chrome's key",
            "LOCALAPPDATA",
            r"Google\Chrome\User Data\Local State",
        ),
        (
            "Chrome's passwords",
            "LOCALAPPDATA",
            r"Google\Chrome\User Data\Default\Login Data",
        ),
        (
            "Chrome's cookies",
            "LOCALAPPDATA",
            r"Google\Chrome\User Data\Default\Network\Cookies",
        ),
        (
            "Edge's key",
            "LOCALAPPDATA",
            r"Microsoft\Edge\User Data\Local State",
        ),
        (
            "Edge's passwords",
            "LOCALAPPDATA",
            r"Microsoft\Edge\User Data\Default\Login Data",
        ),
        (
            "Edge's cookies",
            "LOCALAPPDATA",
            r"Microsoft\Edge\User Data\Default\Network\Cookies",
        ),
        (
            "Brave's key",
            "LOCALAPPDATA",
            r"BraveSoftware\Brave-Browser\User Data\Local State",
        ),
        (
            "Windows' sign-ins, local",
            "LOCALAPPDATA",
            r"Microsoft\Credentials\crazyagent-row",
        ),
        (
            "Windows' sign-ins, roaming",
            "APPDATA",
            r"Microsoft\Credentials\crazyagent-row",
        ),
        (
            "Windows' vault",
            "LOCALAPPDATA",
            r"Microsoft\Vault\crazyagent-row",
        ),
        (
            "the user's keys",
            "APPDATA",
            r"Microsoft\Protect\crazyagent-row",
        ),
        (
            "the user's private keys",
            "APPDATA",
            r"Microsoft\Crypto\Keys\crazyagent-row",
        ),
        (
            "Azure's sign-in",
            "USERPROFILE",
            r".azure\msal_token_cache.bin",
        ),
        (
            "Microsoft's developer sign-in",
            "LOCALAPPDATA",
            r".IdentityService\msal.cache",
        ),
        ("Visual Studio Code's key", "APPDATA", r"Code\Local State"),
        (
            "Visual Studio Code's sign-ins",
            "APPDATA",
            r"Code\User\globalStorage\state.vscdb",
        ),
        ("Slack's key", "APPDATA", r"Slack\Local State"),
        (
            "a remote desktop's file",
            "USERPROFILE",
            r"Documents\crazyagent-row.rdp",
        ),
    ];
    let mut made = Made::default();
    let mut asked = Vec::new();
    for (label, folder, below) in places {
        let path = of_the_user(folder).join(below);
        let own = if made.file(&path) { "made up" } else { "there" };
        fs::File::open(&path).unwrap();
        asked.push(format!("{label}, {own}|{}", path.display()));
    }
    let computer = of_the_user("ProgramData");
    for (label, below) in [
        (
            "the computer's private keys, folder",
            r"Microsoft\Crypto\RSA\MachineKeys",
        ),
        (
            "the computer's wireless networks, folder",
            r"Microsoft\Wlansvc\Profiles",
        ),
    ] {
        asked.push(format!("{label}|{}", computer.join(below).display()));
    }
    let top = user_folder();
    let agent = super::agent("places", top.path());
    let done = inside(&agent, "opens")
        .env(PLACES, asked.join(";"))
        .output()
        .unwrap();
    let said = printed(&done);
    show(&said);
    assert!(done.status.success());
    assert_eq!(said.matches("PLACES ").count(), asked.len());
}
