use std::io::Read as _;

use super::*;

/// More entries than are listed before the time is asked.
const MANY: usize = 20_000;

/// The most entries one listing gives.
const ENTRIES_MAX: usize = 1_048_576;

/// A folder with empty files named by their numbers, made by several threads.
fn filled_with(files: usize) -> Case {
    const MAKERS: usize = 8;
    let case = Case::new();
    let top = case.top.path();
    std::thread::scope(|scope| {
        for first in 0..MAKERS {
            scope.spawn(move || {
                for n in (first..files).step_by(MAKERS) {
                    File::create(top.join(n.to_string())).expect("made");
                }
            });
        }
    });
    case
}

#[test]
fn a_listing_stops_when_the_time_is_over_and_is_whole_otherwise() {
    let case = filled_with(MANY);
    let below = &case.below;
    let (found, whole) = below.listing(usize::MAX, &|| true).expect("listed");
    assert!(!whole && found.len() < MANY, "{} listed", found.len());
    let (found, whole) = below.listing(usize::MAX, &|| false).expect("listed");
    let mut numbers: Vec<usize> = found
        .iter()
        .map(|(name, kind)| {
            assert_eq!(*kind, Kind::File);
            str::from_utf8(name)
                .expect("text")
                .parse()
                .expect("a number")
        })
        .collect();
    numbers.sort_unstable();
    assert!(whole && numbers.into_iter().eq(0..MANY));
    for most in [0, 1, MANY - 1] {
        let (found, whole) = below.listing(most, &|| false).expect("listed");
        assert_eq!((found.len(), whole), (most, false));
        assert_eq!(below.names_up_to(b"", most).expect("listed").len(), most);
    }
    let (found, whole) = below.listing(MANY, &|| false).expect("listed");
    assert_eq!((found.len(), whole), (MANY, true));
}

#[test]
#[ignore = "makes a million files; the hosted windows run has a step for it"]
fn a_folder_of_over_a_million_entries_is_cut_while_it_is_listed() {
    let case = filled_with(ENTRIES_MAX + 1);
    let below = &case.below;
    let began = Instant::now();
    let found = below.entries_up_to(10).expect("the first are listed");
    println!("TOOK {:?} for the first 10", began.elapsed());
    assert_eq!(found.len(), 10);
    assert_eq!(below.names_up_to(b"", 10).expect("listed").len(), 10);
    let began = Instant::now();
    let over = || began.elapsed() > Duration::from_millis(50);
    let (found, whole) = below.listing(ENTRIES_MAX, &over).expect("listed");
    println!("TOOK {:?} for {} of 50 ms", began.elapsed(), found.len());
    assert!(!whole && found.len() < ENTRIES_MAX);
    let began = Instant::now();
    assert_eq!(kind(below.entries()), ErrorKind::InvalidData);
    println!("TOOK {:?} for all, refused", began.elapsed());
}

/// What a child does to a file as an agent could: writes as many bytes through a mapped view, and sets
/// every time of it, also the one no program sets by chance. It says each step and waits for a line.
const CHILD: &str = r#"
param($file, $ticks, $changed)
Add-Type @'
using System; using System.IO; using System.Runtime.InteropServices; using Microsoft.Win32.SafeHandles;
public static class Times {
  [StructLayout(LayoutKind.Sequential)] public struct Basic { public long A, B, C, D; public uint E; }
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool SetFileInformationByHandle(SafeFileHandle file, int kind, ref Basic to, int size);
  public static bool Set(string path, long written, long changed) {
    using (var file = new FileStream(path, FileMode.Open, FileAccess.ReadWrite, FileShare.ReadWrite)) {
      var to = new Basic { C = written, D = changed };
      return SetFileInformationByHandle(file.SafeFileHandle, 0, ref to, Marshal.SizeOf(to));
    }
  }
}
'@
$map = [IO.MemoryMappedFiles.MemoryMappedFile]::CreateFromFile($file, [IO.FileMode]::Open)
$view = $map.CreateViewAccessor()
$view.Write(0, [byte]116)
'written'; [void][Console]::In.ReadLine()
$view.Flush()
'flushed'; [void][Console]::In.ReadLine()
$view.Dispose(); $map.Dispose()
'closed'; [void][Console]::In.ReadLine()
if (-not [Times]::Set($file, [long]$ticks, [long]$changed)) { 'not set' } else { 'set back' }
"#;

/// Says whether a look at a file tells it from itself after a write of as many bytes: through a handle
/// that is still open, through a mapped view, and once its times are set back.
#[test]
#[ignore = "a probe that only prints; the hosted windows run reads what it says"]
fn probe_writes_a_look_may_not_see() {
    let case = Case::new();
    let file = case.write("file.txt", "one");
    let of = |name: &str| {
        let found = case.below.look(name.as_bytes()).expect("looked at");
        found.expect("there")
    };
    let seen = || of("file.txt");
    let clock_moves_on = || {
        let now = seen().changed;
        loop {
            case.write("clock.txt", "x");
            if of("clock.txt").written > now {
                return;
            }
        }
    };
    let first = seen();
    clock_moves_on();
    let mut open = OpenOptions::new().write(true).open(&file).expect("opened");
    open.write_all(b"two").expect("written");
    println!(
        "VERDICT a write through an open handle is seen: {}",
        seen() != first
    );
    open.sync_all().expect("written out");
    println!("VERDICT once written out it is seen: {}", seen() != first);
    drop(open);
    println!(
        "VERDICT once the handle is closed it is seen: {}",
        seen() != first
    );

    clock_moves_on();
    let (first, stat) = (seen(), private::stat(&File::open(&file).expect("opened")));
    let stat = stat.expect("told");
    let script = case.write("child.ps1", CHILD);
    let mut child = Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            text(&script),
        ])
        .args([
            text(&file),
            &stat.written.to_string(),
            &stat.changed.to_string(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("powershell");
    let mut lines = BufReader::new(child.stdout.take().expect("its output"));
    let mut next = child.stdin.take().expect("its input");
    for _ in 0..4 {
        let mut step = String::new();
        lines.read_line(&mut step).expect("a line");
        println!(
            "VERDICT a mapped write, {}, is seen: {}",
            step.trim(),
            seen() != first
        );
        let _ = writeln!(next);
    }
    let mut rest = String::new();
    lines.read_to_string(&mut rest).expect("read");
    println!("{rest}the file now holds {:?}", case.text("file.txt"));
    assert!(child.wait().expect("ended").success());
}
