use super::bounded::waits;
use super::file_id::id;
use super::{BoundaryError, owner, private, windows};
use crate::held::{DOOR, Declared, GATE, Held, Holds, Leave, Taken, place_of};
use crate::private::Store;
use crate::wait::Wait;
use std::cell::Cell;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES};

const FOLDER: &str = r"AppData\Local\CrazyAgent Agent Access";
const FILE: &str = "access-lists.lock";
/// The file beside it with a place for each file whose list is changed while nobody has the turn.
const PLACES: &str = "one-file-each.lock";
/// The shortest time one file is waited for, which a turn that is just being used outlasts seldom.
const FILE_WAIT: Duration = Duration::from_secs(5);
const LONGEST: Duration = Duration::from_secs(300);
const BUSY: &str = "other agents that are starting or ending have been setting access to their \
                    folders for five minutes; start this agent again when they are done";

/// The file whose lock lets one helper of this user at a time change access lists. It lies in this
/// account's own folder, wherever a copy of the app keeps its data and whatever the helper's
/// variables say. Neither a box nor another account opens it; a program this user runs outside a box
/// can, as it can also end the helper. Output: its path, or the failed step.
pub fn access_lock() -> Result<PathBuf, BoundaryError> {
    Ok(home()?.join(FOLDER).join(FILE))
}

fn home() -> Result<PathBuf, BoundaryError> {
    owner::user_home().map_err(windows("find your account's own folder"))
}

/// One start or end that takes turns with all others of this user, and how long it waits in all.
pub(super) struct Queue {
    home: PathBuf,
    pub(super) wait: Wait,
    longest: Duration,
    held: Held,
}

impl Queue {
    /// Joins for at most five minutes, however many locks are taken in that time. Output: the
    /// queue, or the failed step.
    pub(super) fn join() -> Result<Self, BoundaryError> {
        Self::within(LONGEST)
    }

    /// Joins as [`Queue::join`] does for a given time. Input: the longest wait in all. Output: the
    /// queue, or the failed step.
    pub(super) fn within(longest: Duration) -> Result<Self, BoundaryError> {
        Ok(Self::below(home()?, longest))
    }

    /// The queue in one account's own folder. Inputs: that folder and the longest wait.
    pub(super) fn below(home: PathBuf, longest: Duration) -> Self {
        Self {
            home,
            wait: Wait::lasting(longest),
            longest,
            held: Held::default(),
        }
    }

    /// The same queue with its five minutes from now, for the end of an agent that ran.
    pub(super) fn again(self) -> Self {
        Self::below(self.home, LONGEST)
    }

    /// The same queue with its whole time from now, for what comes after the time the files took.
    pub(super) fn afterwards(&self) -> Self {
        Self {
            home: self.home.clone(),
            wait: Wait::lasting(self.longest),
            longest: self.longest,
            held: self.held.clone(),
        }
    }

    /// Waits for the turn, and then until no helper changes one file ([`Files::alone`]), which is at
    /// most one file more of each, since none begins another while this one waits at the door. A
    /// helper that is killed ends its turn. Output: the turn, or the refusal, which names the folder
    /// of the lock when that cannot be used.
    ///
    /// # Panics
    ///
    /// When this helper has the turn or a file already.
    pub(super) fn take(&self) -> Result<Turn, BoundaryError> {
        let taken = self.held.takes(Holds::Turn);
        let [folder, file, places] = self.opened()?;
        self.soon(|| private::lock(&file))?;
        for place in [DOOR, GATE] {
            self.soon(|| private::lock_at(&places, place, true))?;
        }
        Ok(Turn {
            file,
            places,
            _folder: folder,
            taken,
        })
    }

    /// The places of single files, for a helper that changes lists while others do, too. Input: what its
    /// record names as being changed. Output: them, or the refusal of [`Self::take`].
    pub(super) fn files(&self, declared: Declared) -> Result<Files, BoundaryError> {
        let [folder, _, places] = self.opened()?;
        Ok(Files {
            places,
            _folder: folder,
            longest: self.longest.max(FILE_WAIT),
            held: self.held.clone(),
            over: Cell::new(false),
            declared,
        })
    }

    fn opened(&self) -> Result<[File; 3], BoundaryError> {
        self.soon(|| opened(&self.home))
    }

    /// Asks until the time of this queue is over.
    fn soon<T>(&self, mut ask: impl FnMut() -> io::Result<T>) -> Result<T, BoundaryError> {
        let answer = self.wait.answer(|| unless_busy(ask()));
        let answer = answer.map_err(|why| BoundaryError::Turn {
            path: self.home.join(FOLDER).display().to_string(),
            why,
        })?;
        answer.ok_or(BoundaryError::Refused(BUSY))
    }
}

/// One helper's turn at changing access lists, whichever grants folder it was given, so no change
/// is made on a list another helper of this user is changing. It cannot be taken twice at once.
pub(super) struct Turn {
    file: File,
    places: File,
    _folder: File,
    taken: Taken,
}

impl Turn {
    /// Leave to write lists until the turn is given back.
    pub(super) fn leave(&self) -> Leave {
        self.taken.in_turn()
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let gate = private::unlock_at(&self.places, GATE);
        let door = private::unlock_at(&self.places, DOOR);
        let ended = gate.and(door).and(private::unlock(&self.file));
        assert!(ended.is_ok(), "the turn ends with the locks it took");
    }
}

/// The places of single files. Helpers go through their agents' folders side by side with it: each
/// changes one file at a time, no two the same one at once, and none while another has the turn.
pub(super) struct Files {
    places: File,
    _folder: File,
    longest: Duration,
    held: Held,
    over: Cell<bool>,
    declared: Declared,
}

impl Files {
    /// Does a step on the list of one open file or folder while no other helper changes that list or
    /// has the turn, so nothing another one writes there is lost. The step gets leave for that, changes no other
    /// list and waits for no other helper. The time others make it wait counts as waited ([`waits`]). Inputs: the
    /// file and the step. Output: what the step gives, or `TimedOut`, from then on for every file at once, when the
    /// others take too long.
    ///
    /// # Panics
    ///
    /// When this helper has the turn or another file.
    pub(super) fn alone<T>(&self, file: &File, step: impl FnOnce(&Leave) -> T) -> io::Result<T> {
        let taken = self.held.takes(Holds::File);
        if self.over.get() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let (volume, id) = id(file)?;
        let wait = Wait::lasting(self.longest);
        let door = self.place(&wait, DOOR, false)?;
        let _gate = self.place(&wait, GATE, false)?;
        drop(door);
        let _own = self.place(&wait, place_of(volume, id), true)?;
        Ok(step(&taken.as_declared(&self.declared)))
    }

    /// Looks whether the record names all that a walk goes through. Input: the folder it begins at.
    ///
    /// # Panics
    ///
    /// When it does not.
    pub(super) fn covers(&self, path: &str) {
        self.declared.covers(path);
    }

    fn place(&self, wait: &Wait, at: u64, alone: bool) -> io::Result<Place<'_>> {
        let busy = Cell::new(None);
        let locked = wait.answer(|| {
            let locked = unless_busy(private::lock_at(&self.places, at, alone))?;
            if locked.is_none() && busy.get().is_none() {
                busy.set(Some(Instant::now()));
            }
            Ok::<_, io::Error>(locked)
        });
        if let Some(since) = busy.get() {
            waits(since.elapsed());
        }
        let locked = locked?;
        if locked.is_none() {
            self.over.set(true);
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(Place {
            places: &self.places,
            at,
        })
    }
}

/// One place held, until it is dropped.
struct Place<'a> {
    places: &'a File,
    at: u64,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let ended = private::unlock_at(self.places, self.at);
        assert!(ended.is_ok(), "a place ends with the lock it took");
    }
}

/// Does a step while no helper of this user changes an access list, so that a list it reads stays as
/// it is until the step is done. The step must not ask for a turn itself. Inputs: how long to wait
/// for the turn and the step. Output: what the step gives, `TimedOut` with nothing done when other
/// agents are starting or ending all that time, or why the turn cannot be taken.
pub fn between_changes<T>(
    longest: Duration,
    step: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    let turn = Queue::within(longest).and_then(|queue| queue.take());
    let turn = turn.map_err(|error| match error {
        BoundaryError::Refused(_) => io::Error::new(
            io::ErrorKind::TimedOut,
            "other agents that are starting or ending are setting access to their folders",
        ),
        error => io::Error::other(error.to_string()),
    })?;
    let done = step();
    drop(turn);
    done
}

/// None for an error that says another program has the file open or locked right now.
fn unless_busy<T>(done: io::Result<T>) -> io::Result<Option<T>> {
    const BUSY: [u32; 2] = [ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION];
    match done {
        Ok(done) => Ok(Some(done)),
        Err(error) => match error.raw_os_error() {
            Some(code) if BUSY.contains(&code.cast_unsigned()) => Ok(None),
            _ => Err(error),
        },
    }
}

/// Opens the two lock files, making their folder and them when they are missing, private from their
/// first moment. Programs of a lower level can open neither; a folder from an earlier version is closed to
/// them here. Neither may be a link or junction or lie behind one below the account's own folder, and
/// neither can be moved or deleted while it is open.
/// Input: the account's own folder. Output: the folder, the file of the turn and the one of the places,
/// or why they cannot be used.
fn opened(home: &Path) -> io::Result<[File; 3]> {
    let look = |path: &Path| {
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
    };
    let path = really(&look(home)?)?.join(FOLDER);
    let above = path.parent().expect("the folder has one above it");
    lies_at(&look(above)?, above)?;
    let folder = private::store_dir(&path, Store::Secret)?;
    lies_at(&folder, &path)?;
    let [turn, places] = [FILE, PLACES].map(|name| lock_file(&path.join(name)));
    Ok([folder, turn?, places?])
}

fn lock_file(name: &Path) -> io::Result<File> {
    match private::file(name, false) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => match private::secret_file(name) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                private::file(name, false)
            }
            made => made,
        },
        found => found,
    }
}

/// Refuses an open folder that a link or junction led to. Inputs: the folder and the path it was
/// opened by, whose first part is known to have none. Output: Ok, or the refusal or Windows error.
fn lies_at(folder: &File, path: &Path) -> io::Result<()> {
    let place = really(folder)?;
    if place.as_os_str().eq_ignore_ascii_case(path) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "a folder above it is a link or a junction",
    ))
}

fn really(folder: &File) -> io::Result<PathBuf> {
    private::place(folder).map(|units| PathBuf::from(OsString::from_wide(&units)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::bounded::waited;
    use std::fs;
    use std::io::{BufRead, BufReader, Read};
    use std::process::{Command, Stdio};
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel,
    };
    use windows_sys::Win32::Storage::FileSystem::{FILE_LIST_DIRECTORY, FILE_TRAVERSE};
    use windows_sys::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const SHORT: Duration = Duration::from_millis(300);
    const HOLD: &str = "CRAZYAGENT_TEST_HOLD_FOLDER";
    const HOLD_RIGHT: &str = "CRAZYAGENT_TEST_HOLD_RIGHT";
    /// The level SID S-1-16-4096, the level of a program in an agent's box, in words so that Windows
    /// reads it aligned.
    const LOW: [u32; 3] = [0x0000_0101, 0x1000_0000, 0x0000_1000];

    fn account() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join(r"AppData\Local")).unwrap();
        home
    }

    fn take(home: &Path) -> Result<Turn, String> {
        let queue = Queue::below(home.to_owned(), SHORT);
        queue.take().map_err(|error| error.to_string())
    }

    #[test]
    fn a_turn_ends_when_it_is_dropped_and_one_that_lasts_is_told() {
        let home = account();
        for _ in 0..3 {
            let turn = take(home.path()).unwrap();
            let said = take(home.path()).err().unwrap();
            assert_eq!(
                said,
                "agent not started: other agents that are starting or ending have been setting \
                 access to their folders for five minutes; start this agent again when they are \
                 done"
            );
            drop(turn);
        }
    }

    /// The folder and file are private, carry a label for lower levels, and stay in place while a
    /// turn is held.
    #[test]
    fn the_lock_is_private_and_stays_where_it_is() {
        let home = account();
        let folder = home.path().join(FOLDER);
        let turn = take(home.path()).unwrap();
        private::check(&turn.file).unwrap();
        private::check(&turn._folder).unwrap();
        assert!(private::facts(&turn.file).unwrap().label.is_some());
        assert!(private::facts(&turn._folder).unwrap().label.is_some());
        let granted = Command::new("icacls")
            .arg(home.path())
            .args(["/grant", "*S-1-15-2-1:(OI)(CI)(M)"])
            .output()
            .unwrap();
        assert!(granted.status.success(), "{granted:?}");
        private::check(&turn.file).expect("nothing granted above reaches it");
        private::check(&turn._folder).unwrap();
        assert!(fs::remove_file(folder.join(FILE)).is_err());
        assert!(fs::rename(&folder, home.path().join("moved")).is_err());
        drop(turn);
        fs::remove_dir_all(&folder).unwrap();
        take(home.path()).unwrap();
    }

    /// Two helpers change two files at once and the same one one after the other. Nobody has the turn
    /// while a file is changed, and no file is changed while somebody has it. A wait that was too long
    /// is not waited again.
    #[test]
    fn files_change_side_by_side_and_never_during_a_turn() {
        let home = account();
        let queue = || Queue::below(home.path().to_owned(), SHORT);
        let file = |name: &str| File::create(home.path().join(name)).unwrap();
        let [one, other] = ["one", "other"].map(file);
        let mut first = queue().files(Declared::new(Vec::new())).unwrap();
        let mut second = queue().files(Declared::new(Vec::new())).unwrap();
        for files in [&mut first, &mut second] {
            files.longest = SHORT;
        }
        let busy = |done: io::Result<()>| done.unwrap_err().kind() == io::ErrorKind::TimedOut;
        first
            .alone(&one, |_| {
                second.alone(&other, |_| ()).unwrap();
                assert!(take(home.path()).is_err());
                assert!(busy(second.alone(&one, |_| panic!("both change it"))));
            })
            .unwrap();
        assert!(busy(second.alone(&one, |_| panic!("its time is over"))));

        let turn = take(home.path()).unwrap();
        assert!(busy(first.alone(&one, |_| panic!("somebody has the turn"))));
        drop(turn);
        let again = queue().files(Declared::new(Vec::new())).unwrap();
        again.alone(&one, |_| ()).unwrap();
        take(home.path()).unwrap();
    }

    /// The time a helper waits for a file another one changes is counted.
    #[test]
    fn the_wait_for_another_helpers_file_is_counted() {
        let home = account();
        let queue = || Queue::below(home.path().to_owned(), SHORT * 20);
        let file = File::create(home.path().join("one")).unwrap();
        let (first, mut second) = (
            queue().files(Declared::new(Vec::new())).unwrap(),
            queue().files(Declared::new(Vec::new())).unwrap(),
        );
        second.longest = SHORT;
        let before = waited();
        first.alone(&file, |_| ()).unwrap();
        assert_eq!(waited(), before, "nobody was in the way");
        first
            .alone(&file, |_| {
                let asked = Instant::now();
                let late = second.alone(&file, |_| panic!("both change it"));
                assert_eq!(late.unwrap_err().kind(), io::ErrorKind::TimedOut);
                let counted = waited() - before;
                assert!(counted > Duration::ZERO && counted <= asked.elapsed());
                assert!(counted >= SHORT / 2, "{counted:?}");
            })
            .unwrap();
    }

    /// A folder that lets others in is refused by name, and so is one that cannot be made; nothing
    /// is locked elsewhere instead.
    #[test]
    fn a_folder_that_is_not_private_or_cannot_be_made_is_named() {
        let home = account();
        let folder = home.path().join(FOLDER);
        fs::create_dir(&folder).unwrap();
        let everyone = Command::new("icacls")
            .arg(&folder)
            .args(["/grant", "*S-1-1-0:(OI)(CI)(M)"])
            .output()
            .unwrap();
        assert!(everyone.status.success(), "{everyone:?}");
        let said = take(home.path()).err().unwrap();
        println!("{said}");
        let named = format!("agent not started: the folder {},", folder.display());
        assert!(said.starts_with(&named), "{said}");
        assert!(said.ends_with("CrazyAgent makes a new one at the next start"));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);

        let bare = tempfile::tempdir().unwrap();
        let said = take(bare.path()).err().unwrap();
        println!("{said}");
        assert!(said.contains(&*bare.path().join(FOLDER).display().to_string()));
        assert!(said.ends_with("(Windows error 3)"), "{said}");
    }

    /// Lowers this whole program to the low level. Output: the level Windows then gives it.
    fn lower() -> u32 {
        let mut token: HANDLE = std::ptr::null_mut();
        let mut level = LOW;
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: level.as_mut_ptr().cast(),
                Attributes: SE_GROUP_INTEGRITY as u32,
            },
        };
        let mut read = [0_u64; 8];
        let mut length = 0;
        // SAFETY: every structure and buffer outlives its call with its own size passed, and Windows
        // wrote a label whose SID lies in the same buffer.
        unsafe {
            let rights = TOKEN_QUERY | TOKEN_ADJUST_DEFAULT;
            let opened = OpenProcessToken(GetCurrentProcess(), rights, &mut token);
            assert_ne!(opened, 0, "{}", io::Error::last_os_error());
            let set = SetTokenInformation(
                token,
                TokenIntegrityLevel,
                (&raw const label).cast(),
                (size_of::<TOKEN_MANDATORY_LABEL>() + size_of_val(&level)) as u32,
            );
            assert_ne!(set, 0, "{}", io::Error::last_os_error());
            let told = GetTokenInformation(
                token,
                TokenIntegrityLevel,
                read.as_mut_ptr().cast(),
                size_of_val(&read) as u32,
                &mut length,
            );
            assert_ne!(told, 0, "{}", io::Error::last_os_error());
            let label = &*read.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
            *label.Label.Sid.cast::<u32>().add(2)
        }
    }

    /// The program the row below starts; without its variables it does nothing. It lowers itself to
    /// the low level, opens a folder for one right, shares nothing and keeps it until its input ends.
    #[test]
    fn held_by_a_lower_level() {
        let Some(folder) = std::env::var_os(HOLD) else {
            return;
        };
        let right = std::env::var(HOLD_RIGHT).unwrap().parse().unwrap();
        assert_eq!(lower(), LOW[2]);
        let held = OpenOptions::new()
            .access_mode(right)
            .share_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&folder);
        let code = held.as_ref().err().and_then(io::Error::raw_os_error);
        println!("\nHOLD {}", code.unwrap_or(0));
        let _ = io::stdin().read_line(&mut String::new());
    }

    /// A program of a lower level can open the folder of the lock neither to list it nor to pass
    /// through it, while a private folder without the label opens for it. A start takes its turn
    /// while such a program runs. Whether its hold shuts others out of the other folder is only shown.
    #[test]
    fn a_program_of_a_lower_level_cannot_open_the_folder_or_keep_a_start_waiting() {
        let home = account();
        drop(take(home.path()).unwrap());
        let bare = home.path().join("bare");
        drop(private::dir(&bare).unwrap());
        let opens = |folder: &Path| {
            [FILE_LIST_DIRECTORY, FILE_TRAVERSE].map(|right| {
                let mut holder = Command::new(std::env::current_exe().unwrap())
                    .args(["win::turn::tests::held_by_a_lower_level", "--exact"])
                    .arg("--nocapture")
                    .env(HOLD, folder)
                    .env(HOLD_RIGHT, right.to_string())
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                let mut spoken = BufReader::new(holder.stdout.take().unwrap());
                let said = spoken
                    .by_ref()
                    .lines()
                    .find_map(|line| line.unwrap().strip_prefix("HOLD ").map(str::to_owned));
                let read = private::dir(&bare).map(drop);
                let turn = take(home.path()).map(drop);
                drop(holder.stdin.take());
                spoken.read_to_end(&mut Vec::new()).unwrap();
                assert!(holder.wait().unwrap().success());
                println!("HOLD {folder:?} {right}: {said:?}, read {read:?}, turn {turn:?}");
                turn.unwrap();
                said.expect("the holder tried").parse::<u32>().unwrap()
            })
        };
        assert!(opens(&bare).contains(&0), "the control opens nothing");
        assert_eq!(opens(&home.path().join(FOLDER)), [ERROR_ACCESS_DENIED; 2]);
    }

    #[test]
    fn a_junction_above_the_lock_is_not_followed() {
        let home = tempfile::tempdir().unwrap();
        let real = home.path().join("real");
        fs::create_dir_all(real.join("Local")).unwrap();
        let link = home.path().join("AppData");
        let made = Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .args([&link, &real])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let said = take(home.path()).err().unwrap();
        println!("{said}");
        assert!(said.contains("a folder above it is a link or a junction"));
        assert_eq!(fs::read_dir(real.join("Local")).unwrap().count(), 0);
    }
}
