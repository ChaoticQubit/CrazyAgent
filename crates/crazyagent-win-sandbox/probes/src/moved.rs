use crate::case::{Case, bounded, text};
use crate::entries::{shown, unlabel};
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(60);

/// File steps made by this program inside the box: `make`, `folder`, `read` and `change`, each
/// with a path, and what Windows answered.
pub fn child(steps: &[&str]) {
    for [act, path] in steps.as_chunks::<2>().0 {
        let done = match *act {
            "make" => fs::write(path, "made in the box\n"),
            "folder" => fs::create_dir(path),
            "read" => fs::read(path).map(|_| ()),
            "change" => OpenOptions::new().append(true).open(path).map(|_| ()),
            _ => continue,
        };
        let answer = done.map_or_else(
            |error| format!("error-{}", error.raw_os_error().unwrap_or(-1)),
            |()| "yes".to_owned(),
        );
        print!("{act}={answer} ");
    }
}

fn list(number: &str, path: &Path, sid: &str) {
    let found = shown(&text(path));
    println!(
        "PROBE {number} names-the-container={} {}",
        found.contains(sid),
        found.replace(sid, "THE-CONTAINER")
    );
}

/// Question 3: what list a file made in the box carries once the unboxed side renames it into
/// a folder the box has nothing on, what the box may then do with it, and what puts it right.
pub fn all(helper: &str) {
    let case = Case::new("moved", &[]);
    println!("PROBE 3.box {}", case.warm(helper, LIMIT).line());
    let probe = case.place_probe();
    let (_, sid) = case.sid();
    let made = case.project.join("made.txt");
    let tree = case.project.join("tree");
    let ask = |number: &str, steps: &[(&str, &Path)]| {
        let paths: Vec<(&str, String)> =
            steps.iter().map(|(act, path)| (*act, text(path))).collect();
        let mut args = vec!["child-files"];
        for (act, path) in &paths {
            args.extend([*act, path.as_str()]);
        }
        let ran = bounded(case.command(helper, &probe, &args), LIMIT);
        println!("PROBE {number} {}", ran.line());
    };
    ask(
        "3.made-in-the-box",
        &[
            ("make", &made),
            ("folder", &tree),
            ("make", &tree.join("inner.txt")),
        ],
    );
    list("3.before.file", &made, &sid);
    let plain = case.owner.join("plain.txt");
    fs::write(&plain, "made by the owner\n").expect("the owner's own file");
    let (file, folder) = (case.owner.join("made.txt"), case.owner.join("tree"));
    let inner = folder.join("inner.txt");
    let copy = case.owner.join("copied.txt");
    println!("PROBE 3.copy {:?}", fs::copy(&made, &copy));
    println!("PROBE 3.rename.file {:?}", fs::rename(&made, &file));
    println!("PROBE 3.rename.folder {:?}", fs::rename(&tree, &folder));
    list("3.owners-own", &plain, &sid);
    list("3.after.file", &file, &sid);
    list("3.after.folder", &folder, &sid);
    list("3.after.inner", &inner, &sid);
    list("3.after.copy", &copy, &sid);
    let tries: [(&str, &Path); 8] = [
        ("read", &plain),
        ("change", &plain),
        ("read", &file),
        ("change", &file),
        ("read", &inner),
        ("change", &inner),
        ("read", &copy),
        ("change", &copy),
    ];
    ask("3.box-after-rename", &tries);
    for (label, path) in [("file", &file), ("folder", &folder)] {
        let mut command = Command::new(crate::case::system("icacls.exe"));
        command.arg(path).args(["/reset", "/T", "/Q"]);
        println!(
            "PROBE 3.list-taken-again.{label} {}",
            bounded(command, LIMIT).line()
        );
    }
    list("3.again.file", &file, &sid);
    list("3.again.folder", &folder, &sid);
    list("3.again.inner", &inner, &sid);
    for (label, path) in [("file", &file), ("folder", &folder), ("inner", &inner)] {
        println!("PROBE 3.unlabel.{label} {}", unlabel(&text(path)));
        list(&format!("3.unlabelled.{label}"), path, &sid);
    }
    ask("3.box-after-list-taken-again", &tries);
    println!("PROBE 3.box-after {}", case.release());
}
