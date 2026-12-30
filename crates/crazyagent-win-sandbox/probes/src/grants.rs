use crate::case::{Case, Ran, bounded, exit};
use std::fs;
use std::hint::black_box;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(600);
/// No new sample starts after this long, so the largest tree cannot use up the whole run.
const BUDGET: Duration = Duration::from_secs(40 * 60);
const SAMPLES: usize = 3;
const PER_FOLDER: usize = 100;
const SIZES: [usize; 3] = [0, 5_000, 50_000];
const BLOCK: usize = 1024 * 1024;

/// Fills a project with small files, a hundred to a folder, ten folders to a parent.
fn fill(project: &Path, files: usize) -> Duration {
    let started = Instant::now();
    for at in 0..files {
        let folder = at / PER_FOLDER;
        let place = project
            .join(format!("part{}", folder / 10))
            .join(format!("folder{folder}"));
        if at % PER_FOLDER == 0 {
            fs::create_dir_all(&place).expect("a folder of the project");
        }
        fs::write(place.join(format!("file{at}.txt")), "one line of text\n").expect("a file");
    }
    started.elapsed()
}

/// Keeps every core and the disk busy until the flag falls.
fn busy(on: &Arc<AtomicBool>, scratch: &Path) -> Vec<std::thread::JoinHandle<()>> {
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    let mut workers: Vec<_> = (0..cores)
        .map(|seed| {
            let on = Arc::clone(on);
            std::thread::spawn(move || {
                let mut value = seed as u64;
                while on.load(Ordering::Relaxed) {
                    value = black_box(
                        value
                            .wrapping_mul(6_364_136_223_846_793_005)
                            .wrapping_add(1),
                    );
                }
            })
        })
        .collect();
    let (on, target) = (Arc::clone(on), scratch.join("busy.bin"));
    workers.push(std::thread::spawn(move || {
        let block = vec![7u8; BLOCK];
        while on.load(Ordering::Relaxed) {
            let Ok(mut file) = fs::File::create(&target) else {
                break;
            };
            for _ in 0..64 {
                if !on.load(Ordering::Relaxed) || file.write_all(&block).is_err() {
                    break;
                }
            }
            let _ = file.sync_all();
        }
    }));
    workers
}

fn spread(times: &mut [u128]) -> String {
    times.sort_unstable();
    match (times.first(), times.get(times.len() / 2), times.last()) {
        (Some(low), Some(middle), Some(high)) => format!("low={low} middle={middle} high={high}"),
        _ => "none".into(),
    }
}

/// Samples one tree in one state: the first start, which writes the entries, a second start,
/// which finds them there, and taking them back.
fn sample(helper: &str, case: &Case, files: usize, load: &str, begun: Instant) {
    let number = format!("5.{files}.{load}");
    let (mut first, mut second, mut back) = (Vec::new(), Vec::new(), Vec::new());
    for at in 0..SAMPLES {
        if begun.elapsed() > BUDGET {
            println!(
                "PROBE {number}.stopped after {at} samples, the time for this question is used"
            );
            break;
        }
        let wrote = case.warm(helper, LIMIT);
        let again = case.warm(helper, LIMIT);
        let started = Instant::now();
        let released = case.release();
        let took = started.elapsed().as_millis();
        println!(
            "PROBE {number}.sample{at} first-ms={} first-exit={} second-ms={} second-exit={} back-ms={took} {released}",
            wrote.took.as_millis(),
            exit(wrote.code),
            again.took.as_millis(),
            exit(again.code)
        );
        if [&wrote, &again].iter().any(|ran| ran.code != Some(0)) {
            let said = |ran: &Ran| ran.line();
            println!(
                "PROBE {number}.failed{at} {} | {}",
                said(&wrote),
                said(&again)
            );
            continue;
        }
        first.push(wrote.took.as_millis());
        second.push(again.took.as_millis());
        back.push(took);
    }
    println!(
        "PROBE {number} samples={} first-ms {} | second-ms {} | back-ms {}",
        first.len(),
        spread(&mut first),
        spread(&mut second),
        spread(&mut back)
    );
}

/// Question 5: how long the real helper takes to put its entries on a project of no files, of
/// 5,000 and of 50,000, on a quiet runner and with every core and the disk busy.
pub fn all(helper: &str) {
    let begun = Instant::now();
    let cores = std::thread::available_parallelism().map_or(0, usize::from);
    println!("PROBE 5.shape cores={cores} files-per-folder={PER_FOLDER} samples={SAMPLES}");
    for files in SIZES {
        let case = Case::new(&format!("grants-{files}"), &[]);
        let made = fill(&case.project, files);
        println!(
            "PROBE 5.{files}.tree made-ms={} at {}",
            made.as_millis(),
            case.project.display()
        );
        sample(helper, &case, files, "quiet", begun);
        let on = Arc::new(AtomicBool::new(true));
        let workers = busy(&on, &case.owner);
        sample(helper, &case, files, "loaded", begun);
        on.store(false, Ordering::Relaxed);
        for worker in workers {
            let _ = worker.join();
        }
    }
}

/// The cost, and what the box may do with such a file, when the box is started on an empty project first and the files come after, made
/// by the unboxed side, and the cost of the end when the project is deleted before the entries
/// are taken back; quiet once, then with every core and the disk busy.
pub fn filled(helper: &str) {
    filled_once(helper, "quiet");
    let on = Arc::new(AtomicBool::new(true));
    let beside = Case::new("filled-beside", &[]);
    let workers = busy(&on, &beside.owner);
    for at in 0..SAMPLES {
        filled_once(helper, &format!("loaded{at}"));
    }
    on.store(false, Ordering::Relaxed);
    for worker in workers {
        let _ = worker.join();
    }
}

fn filled_once(helper: &str, name: &str) {
    let case = Case::new(&format!("filled-{name}"), &[]);
    let empty = case.warm(helper, LIMIT);
    let made = fill(&case.project, SIZES[2]);
    let full = case.warm(helper, LIMIT);
    let last = case.project.join("part0").join("folder0").join("file0.txt");
    let (_, sid) = case.sid();
    let file = crate::case::text(&last);
    let probe = case.place_probe();
    let steps = ["child-files", "read", &file, "change", &file];
    let box_may = bounded(case.command(helper, &probe, &steps), LIMIT);
    let held = crate::entries::shown(&file).contains(&sid);
    let started = Instant::now();
    let gone = fs::remove_dir_all(&case.project);
    let deleted = started.elapsed().as_millis();
    let started = Instant::now();
    let released = case.release();
    println!(
        "PROBE 5.filled.{name} empty-start-ms={} exit={} fill-ms={} full-start-ms={} exit={} \
         file-has-the-entry={held} box-may=\"{}\" delete-ms={deleted} {gone:?} back-ms={} {released}",
        empty.took.as_millis(),
        exit(empty.code),
        made.as_millis(),
        full.took.as_millis(),
        exit(full.code),
        box_may.out.trim(),
        started.elapsed().as_millis()
    );
}
