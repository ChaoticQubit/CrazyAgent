#[cfg(windows)]
#[path = "lasting_windows/boxes.rs"]
mod boxes;
#[cfg(windows)]
#[path = "lasting_windows/rows.rs"]
mod rows;
#[cfg(windows)]
#[path = "lasting_windows/watch.rs"]
mod watch;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

/// The byte offsets of one report of `ReadDirectoryChangesExW` in its extended form.
const NEXT_AT: usize = 0;
const ACTION_AT: usize = 4;
const ID_AT: usize = 64;
const FOLDER_AT: usize = 72;
const NAME_BYTES_AT: usize = 80;
const NAME_AT: usize = 84;

const ADDED: u32 = 1;
const REMOVED: u32 = 2;
const MODIFIED: u32 = 3;
const OLD_NAME: u32 = 4;
const NEW_NAME: u32 = 5;

/// The worker number of the files that mark a place in the reports.
const MARKER: usize = 63;
const WORKERS: usize = 64;
const NUMBERS: u32 = 50_000_000;

const ALLOWED: u8 = 0;
const DENIED: u8 = 1;
const INHERITED: u8 = 0x10;
const LIST_HEAD: usize = 8;
const ENTRY_HEAD: usize = 8;

/// Whether a name came to be in a folder or went from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    Came,
    Went,
}

/// One change of a worker. Each name a worker uses carries a number it uses once, so a number and a
/// turn name one change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Change {
    number: u32,
    turn: Turn,
}

const fn came(number: u32) -> Change {
    Change {
        number,
        turn: Turn::Came,
    }
}

const fn went(number: u32) -> Change {
    Change {
        number,
        turn: Turn::Went,
    }
}

/// One report of Windows: what happened, the file, its folder and its name below the watched folder
/// in UTF-16 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Report<'a> {
    action: u32,
    id: i64,
    folder: i64,
    name: &'a [u8],
}

impl Report<'_> {
    fn turn(&self) -> Option<Turn> {
        match self.action {
            ADDED | NEW_NAME => Some(Turn::Came),
            REMOVED | OLD_NAME => Some(Turn::Went),
            _ => None,
        }
    }

    fn last_part(&self) -> &[u8] {
        let parts = self.name.as_chunks::<2>().0;
        let behind = parts.iter().rposition(|unit| *unit == [b'\\', 0]);
        &self.name[behind.map_or(0, |at| (at + 1) * 2)..]
    }

    /// The worker and the number in the last part of the name, as [`name`] writes them. Output: none
    /// for a name of another kind.
    fn mark(&self) -> Option<(usize, u32)> {
        let mut units = self.last_part().as_chunks::<2>().0.iter();
        let mut number = |ends: &[u8]| {
            let mut value = 0u32;
            let mut digits = 0;
            loop {
                match units.next() {
                    Some([digit @ b'0'..=b'9', 0]) if digits < 9 => {
                        value = value * 10 + u32::from(digit - b'0');
                        digits += 1;
                    }
                    None if digits > 0 && ends.contains(&0) => return Some(value),
                    Some([end, 0]) if digits > 0 && ends.contains(end) => return Some(value),
                    Some([b'w', 0]) if digits == 0 && ends == b"-" => {}
                    _ => return None,
                }
            }
        };
        let worker = number(b"-")? as usize;
        let value = number(b"\0.")?;
        (worker < WORKERS && value < NUMBERS).then_some((worker, value))
    }
}

/// The name a worker gives a file or folder. Inputs: the worker and a number it never used.
fn name(worker: usize, number: u32) -> String {
    assert!(worker < WORKERS && number < NUMBERS);
    format!("w{worker}-{number}")
}

fn number_at<const N: usize>(bytes: &[u8], at: usize) -> [u8; N] {
    bytes[at..at + N].try_into().expect("a slice of that size")
}

/// Goes through the reports in a buffer that Windows filled. Inputs: the bytes and what takes each.
/// Panics for bytes that are no such reports.
fn each_report<'a>(bytes: &'a [u8], mut take: impl FnMut(Report<'a>)) {
    let mut at = 0;
    loop {
        let one = &bytes[at..];
        let long = u32::from_le_bytes(number_at(one, NAME_BYTES_AT)) as usize;
        assert_eq!(long % 2, 0, "a name is whole characters");
        take(Report {
            action: u32::from_le_bytes(number_at(one, ACTION_AT)),
            id: i64::from_le_bytes(number_at(one, ID_AT)),
            folder: i64::from_le_bytes(number_at(one, FOLDER_AT)),
            name: &one[NAME_AT..NAME_AT + long],
        });
        let next = u32::from_le_bytes(number_at(one, NEXT_AT)) as usize;
        if next == 0 {
            return;
        }
        assert!(next >= NAME_AT + long, "reports do not overlap");
        at += next;
    }
}

/// Which changes were reported and at which place in the order, and where Windows told that it threw
/// reports away. Places count from 1.
#[derive(Default)]
struct Seen {
    last: u32,
    workers: BTreeMap<usize, [Vec<u32>; 2]>,
    breaks: Vec<u32>,
    twice: u32,
}

/// What became of a worker's changes: how many it made and how many of them were reported, how many
/// are missing with no break told where they belong and how many with one, and how many were reported
/// after a later one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Account {
    made: usize,
    reported: usize,
    untold: usize,
    told: usize,
    late: usize,
}

impl std::ops::AddAssign for Account {
    fn add_assign(&mut self, other: Self) {
        self.made += other.made;
        self.reported += other.reported;
        self.untold += other.untold;
        self.told += other.told;
        self.late += other.late;
    }
}

impl Seen {
    fn note(&mut self, mark: Option<(usize, Change)>) {
        self.last += 1;
        let Some((worker, change)) = mark else {
            return;
        };
        let places = &mut self.workers.entry(worker).or_default()[change.turn as usize];
        let number = change.number as usize;
        if places.len() <= number {
            places.resize(number + 1, 0);
        }
        if places[number] == 0 {
            places[number] = self.last;
        } else {
            self.twice += 1;
        }
    }

    fn broke(&mut self) {
        self.last += 1;
        self.breaks.push(self.last);
    }

    fn place(&self, worker: usize, change: Change) -> Option<u32> {
        let places = &self.workers.get(&worker)?[change.turn as usize];
        places
            .get(change.number as usize)
            .copied()
            .filter(|place| *place != 0)
    }

    /// Compares what a worker made with what was reported. A missing change counts as told only when
    /// a break lies between the reports around it. Inputs: the worker and its changes in order.
    fn account(&self, worker: usize, made: &[Change]) -> Account {
        let mut account = Account {
            made: made.len(),
            ..Account::default()
        };
        let mut before = 0;
        let mut missing = 0;
        for place in made
            .iter()
            .map(|change| self.place(worker, *change))
            .chain([Some(u32::MAX)])
        {
            let Some(place) = place else {
                missing += 1;
                continue;
            };
            let between = before.min(place)..=before.max(place);
            if missing > 0 && self.breaks.iter().any(|broke| between.contains(broke)) {
                account.told += missing;
            } else {
                account.untold += missing;
            }
            account.late += usize::from(place < before);
            missing = 0;
            before = place;
        }
        account.reported = account.made - account.untold - account.told;
        account
    }

    /// How many of a worker's first changes were reported after a marker that was made when they were
    /// done. Inputs: the worker, its changes, how many were done and the marker's number.
    fn behind(&self, worker: usize, done: &[Change], marker: u32) -> usize {
        let Some(mark) = self.place(MARKER, came(marker)) else {
            return 0;
        };
        done.iter()
            .filter_map(|change| self.place(worker, *change))
            .filter(|place| *place > mark)
            .count()
    }
}

/// A folder's number and a name in it.
type Place = (i64, Vec<u8>);

/// The names in folders as the reports tell them: a folder's number and a name lead to a file's
/// number. A moved folder keeps what is in it, since that is named by the folder's number.
#[derive(Default)]
struct Model(HashMap<Place, i64>);

impl Model {
    fn take(&mut self, report: &Report<'_>) {
        let key = (report.folder, report.last_part().to_vec());
        match report.turn() {
            Some(Turn::Came) => {
                self.0.insert(key, report.id);
            }
            Some(Turn::Went) => {
                self.0.remove(&key);
            }
            None => {}
        }
    }

    /// The names on which the disk and the reports differ. Input: the folders with what a listing finds
    /// in them. Output: each name with whether it is on the disk, where it leads to another file or is
    /// not reported, or else only in the reports.
    fn differs(&self, listed: &HashMap<Place, i64>) -> Vec<(bool, Place)> {
        let unknown = listed
            .iter()
            .filter(|(key, id)| self.0.get(*key) != Some(*id))
            .map(|(key, _)| (true, key.clone()));
        let gone = self
            .0
            .keys()
            .filter(|key| !listed.contains_key(*key))
            .map(|key| (false, key.clone()));
        unknown.chain(gone).collect()
    }
}

/// The largest number in each of some parts of a row of them, which shows whether they grow. Inputs: the
/// numbers in order and how many parts. Output: as many numbers, or one each when there are fewer.
fn largest_of(numbers: &[u128], parts: usize) -> Vec<u128> {
    let one = numbers.len().div_ceil(parts).max(1);
    numbers
        .chunks(one)
        .map(|part| part.iter().copied().max().unwrap_or(0))
        .collect()
}

/// One step of a box that makes and renames files without end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Make(u32),
    Rename(u32, u32),
}

/// The step at a place: each of the first files is made and renamed twice, then the last one is renamed
/// for ever. Inputs: the place, from 0, and how many files are made.
fn flood_step(at: u32, files: u32) -> Step {
    assert!(files > 0);
    if at < files * 3 && at.is_multiple_of(3) {
        Step::Make(at)
    } else {
        Step::Rename(at - 1, at)
    }
}

fn flood_changes(steps: u32, files: u32) -> Vec<Change> {
    let mut changes = Vec::with_capacity(steps as usize * 2);
    for at in 0..steps {
        match flood_step(at, files) {
            Step::Make(number) => changes.push(came(number)),
            Step::Rename(from, to) => changes.extend([went(from), came(to)]),
        }
    }
    changes
}

/// The entry a walk gives: who, which rights and the flags that say what passes it on.
#[derive(Clone, Copy)]
struct Entry<'a> {
    sid: &'a [u8],
    rights: u32,
    flags: u8,
}

/// An access list without the entries of some SID and with one allowing entry of another. An inherited
/// entry goes behind all others, one of the file's own in front of them but behind what is denied.
/// Output: the list, or none when it is so already.
fn with_entry(list: &[u8], gone: Option<&[u8]>, given: Option<Entry<'_>>) -> Option<Vec<u8>> {
    let size = usize::from(u16::from_le_bytes(number_at(list, 2)));
    let count = u16::from_le_bytes(number_at(list, 4));
    assert!((LIST_HEAD..=list.len()).contains(&size));
    let mut entries: Vec<&[u8]> = Vec::with_capacity(usize::from(count) + 1);
    let mut at = LIST_HEAD;
    for _ in 0..count {
        let long = usize::from(u16::from_le_bytes(number_at(list, at + 2)));
        assert!(long >= ENTRY_HEAD && at + long <= size);
        entries.push(&list[at..at + long]);
        at += long;
    }
    let before = entries.len();
    if let Some(gone) = gone {
        entries.retain(|entry| &entry[ENTRY_HEAD..] != gone);
    }
    let made = given.map(|given| {
        let long = u16::try_from(ENTRY_HEAD + given.sid.len()).expect("a short entry");
        let mut entry = vec![ALLOWED, given.flags];
        entry.extend(long.to_le_bytes());
        entry.extend(given.rights.to_le_bytes());
        entry.extend(given.sid);
        entry
    });
    match made.as_deref() {
        Some(made) if entries.contains(&made) => {
            if entries.len() == before {
                return None;
            }
        }
        Some(made) if made[1] & INHERITED != 0 => entries.push(made),
        Some(made) => {
            let denied = entries
                .iter()
                .take_while(|entry| entry[0] == DENIED && entry[1] & INHERITED == 0);
            entries.insert(denied.count(), made);
        }
        None if entries.len() == before => return None,
        None => {}
    }
    let whole = LIST_HEAD + entries.iter().map(|entry| entry.len()).sum::<usize>();
    let mut list = vec![list[0], 0];
    list.extend(u16::try_from(whole).expect("a list fits").to_le_bytes());
    list.extend((entries.len() as u16).to_le_bytes());
    list.extend([0, 0]);
    for entry in entries {
        list.extend(entry);
    }
    Some(list)
}

/// Whether any entry of a list names a SID that begins with these bytes behind its count of parts.
fn names_kind(list: &[u8], first: u32) -> bool {
    let sought: Vec<u8> = [0, 0, 0, 0, 0, 15]
        .into_iter()
        .chain(first.to_le_bytes())
        .collect();
    list.windows(sought.len()).any(|part| part == sought)
}

/// A SID as Windows writes it. Input: its bytes.
fn sid_text(sid: &[u8]) -> String {
    assert!(sid.len() == 8 + 4 * usize::from(sid[1]) && sid[0] == 1);
    let mut text = format!("S-1-{}", sid[7]);
    for part in sid[8..].as_chunks::<4>().0 {
        write!(text, "-{}", u32::from_le_bytes(*part)).unwrap();
    }
    text
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02x}").unwrap();
        text
    })
}

fn from_hex(text: &str) -> Vec<u8> {
    let digits = text.as_bytes().as_chunks::<2>().0;
    digits
        .iter()
        .map(|two| u8::from_str_radix(std::str::from_utf8(two).unwrap(), 16).unwrap())
        .collect()
}

mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn buffer(reports: &[(u32, i64, i64, &str)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (at, (action, id, folder, name)) in reports.iter().enumerate() {
            let name = wide(name);
            let long = (NAME_AT + name.len()).next_multiple_of(8);
            let mut one = vec![0u8; long];
            let next = if at + 1 == reports.len() { 0 } else { long };
            one[NEXT_AT..NEXT_AT + 4].copy_from_slice(&(next as u32).to_le_bytes());
            one[ACTION_AT..ACTION_AT + 4].copy_from_slice(&action.to_le_bytes());
            one[ID_AT..ID_AT + 8].copy_from_slice(&id.to_le_bytes());
            one[FOLDER_AT..FOLDER_AT + 8].copy_from_slice(&folder.to_le_bytes());
            let size = (name.len() as u32).to_le_bytes();
            one[NAME_BYTES_AT..NAME_BYTES_AT + 4].copy_from_slice(&size);
            one[NAME_AT..NAME_AT + name.len()].copy_from_slice(&name);
            bytes.extend(one);
        }
        bytes
    }

    fn seen(changes: &[Option<Change>]) -> Seen {
        let mut seen = Seen::default();
        for change in changes {
            match change {
                Some(change) => seen.note(Some((1, *change))),
                None => seen.broke(),
            }
        }
        seen
    }

    #[test]
    fn a_buffer_of_reports_is_read_one_by_one() {
        let bytes = buffer(&[
            (ADDED, 7, 5, r"deep\w3-41.js"),
            (MODIFIED, 8, 5, "w3-41"),
            (OLD_NAME, -9, 5, r"w1-2\other.txt"),
        ]);
        let mut read = Vec::new();
        each_report(&bytes, |report| {
            read.push((
                report.action,
                report.id,
                report.folder,
                report.mark(),
                report.turn(),
            ));
        });
        assert_eq!(
            read,
            [
                (ADDED, 7, 5, Some((3, 41)), Some(Turn::Came)),
                (MODIFIED, 8, 5, Some((3, 41)), None),
                (OLD_NAME, -9, 5, None, Some(Turn::Went)),
            ]
        );
    }

    #[test]
    fn only_names_a_worker_gives_are_read_as_its_own() {
        let marked = |text: &str| {
            let name = wide(text);
            let report = Report {
                action: ADDED,
                id: 1,
                folder: 1,
                name: &name,
            };
            report.mark()
        };
        assert_eq!(marked(&name(62, 1_234_567)), Some((62, 1_234_567)));
        for other in ["w-1", "w1-", "w1", "1-", "w64-1", "w1-1x", "x1-1", "w1-w1"] {
            assert_eq!(marked(other), None, "{other}");
        }
    }

    #[test]
    fn a_change_that_is_missing_is_untold_unless_a_break_lies_there() {
        let made = [came(0), came(1), went(1), came(2), came(3)];
        let whole = seen(&made.map(Some));
        let good = whole.account(1, &made);
        assert_eq!((good.reported, good.untold, good.told), (5, 0, 0));

        let lost = seen(&[Some(made[0]), Some(made[3]), Some(made[4])]);
        let account = lost.account(1, &made);
        assert_eq!((account.reported, account.untold, account.told), (3, 2, 0));

        let broke = seen(&[Some(made[0]), None, Some(made[3]), Some(made[4])]);
        let account = broke.account(1, &made);
        assert_eq!((account.reported, account.untold, account.told), (3, 0, 2));

        let elsewhere = seen(&[Some(made[0]), Some(made[3]), None, Some(made[4])]);
        assert_eq!(elsewhere.account(1, &made).untold, 2);

        let end = seen(&[Some(made[0]), Some(made[1])]);
        assert_eq!(end.account(1, &made).untold, 3);
        assert_eq!(seen(&[]).account(1, &made).untold, 5);
        assert_eq!(seen(&[None]).account(1, &made).told, 5);
    }

    #[test]
    fn reports_out_of_order_and_twice_are_counted() {
        let made = [came(0), came(1), came(2)];
        let mut mixed = seen(&[Some(made[1]), Some(made[0]), Some(made[2]), Some(made[2])]);
        let mut account = mixed.account(1, &made);
        assert_eq!((account.untold, account.late, mixed.twice), (0, 1, 1));
        account += account;
        assert_eq!((account.made, account.late), (6, 2));
        mixed.note(Some((MARKER, came(4))));
        mixed.note(None);
        mixed.note(Some((1, came(3))));
        assert_eq!(mixed.behind(1, &made, 4), 0);
        assert_eq!(mixed.behind(1, &[came(3)], 4), 1);
        assert_eq!(mixed.behind(1, &[came(3)], 5), 0);
    }

    #[test]
    fn the_names_in_a_moved_folder_stay_and_a_lost_report_shows() {
        let reports = [
            (ADDED, 10, 1, "stage"),
            (ADDED, 11, 10, r"stage\a.js"),
            (OLD_NAME, 10, 1, "stage"),
            (NEW_NAME, 10, 1, "place"),
            (ADDED, 12, 10, r"place\b.js"),
            (REMOVED, 11, 10, r"place\a.js"),
        ];
        let told = |reports: &[(u32, i64, i64, &str)]| {
            let mut model = Model::default();
            let bytes = buffer(reports);
            each_report(&bytes, |report| model.take(&report));
            model
        };
        let disk = HashMap::from([((1, wide("place")), 10), ((10, wide("b.js")), 12)]);
        assert_eq!(told(&reports).differs(&disk).len(), 0);
        let one = (false, (10, wide("a.js")));
        assert_eq!(told(&reports[..5]).differs(&disk), [one]);
        assert_eq!(told(&reports[..4]).differs(&disk).len(), 2);
    }

    #[test]
    fn a_row_of_times_shows_whether_it_grows() {
        assert_eq!(largest_of(&[3, 1, 2, 9, 4, 20, 7], 3), [3, 20, 7]);
        assert_eq!(largest_of(&[5], 10), [5]);
        assert!(largest_of(&[], 10).is_empty());
    }

    #[test]
    fn a_flood_makes_files_renames_each_twice_and_then_the_last_for_ever() {
        let steps: Vec<Step> = (0..8).map(|at| flood_step(at, 2)).collect();
        let (make, rename) = (Step::Make, Step::Rename);
        assert_eq!(
            steps,
            [
                make(0),
                rename(0, 1),
                rename(1, 2),
                make(3),
                rename(3, 4),
                rename(4, 5),
                rename(5, 6),
                rename(6, 7),
            ]
        );
        assert_eq!(flood_changes(2, 2), [came(0), went(0), came(1)]);
    }

    #[test]
    fn an_entry_takes_the_place_of_a_retired_one() {
        let (one, two) = (
            [1, 1, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0],
            [1, 1, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0],
        );
        let empty = [2, 0, 8, 0, 0, 0, 0, 0];
        let entry = |sid, flags| {
            Some(Entry {
                sid,
                rights: 0x0012_00A9,
                flags,
            })
        };
        let first = with_entry(&empty, None, entry(&one, 3)).unwrap();
        assert_eq!(first.len(), 28);
        assert_eq!(first[..8], [2, 0, 28, 0, 1, 0, 0, 0]);
        assert_eq!(first[8..16], [ALLOWED, 3, 20, 0, 0xA9, 0, 0x12, 0]);
        assert!(names_kind(&first, 3) && !names_kind(&first, 2));
        assert_eq!(with_entry(&first, None, entry(&one, 3)), None);
        assert_eq!(with_entry(&first, Some(&two), None), None);

        let both = with_entry(&first, None, entry(&two, INHERITED)).unwrap();
        assert_eq!(both[9], 3, "an inherited entry goes behind");
        let front = with_entry(&first, None, entry(&two, 0)).unwrap();
        assert_eq!(front[9], 0, "an own entry goes in front");
        let changed = with_entry(&both, Some(&one), entry(&two, INHERITED)).unwrap();
        assert!(!names_kind(&changed, 3) && names_kind(&changed, 2));
        assert_eq!(with_entry(&changed, Some(&two), None).unwrap(), empty);
        assert_eq!(sid_text(&one), "S-1-15-3");
        assert_eq!(from_hex(&hex(&two)), two);
    }
}
