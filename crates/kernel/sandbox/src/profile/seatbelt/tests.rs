#[cfg(target_os = "macos")]
use super::{hfs_ignored_deny, priming_profile, unread_name_deny};
use super::{regex_bodies, root_pin, sbpl_overlong};
use crate::profile::consts::SBPL_STRING_MAX;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};

/// Alternatives too many for one regex string pack into several bodies, each within the
/// Seatbelt string bound and each alternative in exactly one, and a profile of those bodies
/// and a root pin holds no string its reader refuses.
#[test]
fn packed_regex_bodies_and_a_root_pin_stay_within_the_string_bound() {
    let alternatives: Vec<String> = (0..200).map(|at| format!("name{at:04}")).collect();
    let bodies = regex_bodies("^/private/tmp/agent/", &alternatives, "$");
    assert!(bodies.len() >= 2, "{bodies:?}");
    assert!(bodies.iter().all(|body| body.len() <= SBPL_STRING_MAX));
    for alternative in &alternatives {
        let holding = bodies
            .iter()
            .filter(|body| {
                body.contains(&format!("({alternative}|"))
                    || body.contains(&format!("|{alternative}|"))
                    || body.contains(&format!("|{alternative})"))
                    || body.contains(&format!("({alternative})"))
            })
            .count();
        assert_eq!(holding, 1, "{alternative}");
    }
    let mut profile: String = bodies
        .iter()
        .map(|body| format!("(deny file-write*\n  (regex #\"{body}\"))\n"))
        .collect();
    profile.push_str(&root_pin(Path::new("/private/tmp/agent")));
    assert!(sbpl_overlong(&profile).is_empty());
    assert!(profile.contains("(literal \"/private/tmp/agent\")"));
}

/// The uv priming profile denies by default, writes only in the priming folder, reads the uv
/// binary and holds no string its reader refuses.
#[cfg(target_os = "macos")]
#[test]
fn the_priming_profile_writes_only_in_its_folder_and_reads_uv() {
    let text = priming_profile(Path::new("/private/tmp/prime"), Path::new("/opt/uv/bin/uv"));
    assert!(text.starts_with("(version 1)\n(deny default)\n"));
    assert!(text.contains("(allow file-read* file-write*\n  (subpath \"/private/tmp/prime\"))"));
    assert!(text.contains("(literal \"/opt/uv/bin/uv\")"));
    assert_eq!(text.matches("file-write*").count(), 1);
    assert!(sbpl_overlong(&text).is_empty());
}

/// What a program reads and spends under one rule added to a profile that allows the rest.
#[cfg(target_os = "macos")]
struct Under {
    root: tempfile::TempDir,
    profile: std::path::PathBuf,
}

#[cfg(target_os = "macos")]
impl Under {
    fn new(rule: &str) -> Self {
        let root = tempfile::tempdir().expect("a temp folder");
        let profile = root.path().join("rule.sb");
        let text = format!("(version 1)\n(allow default)\n{rule}");
        std::fs::write(&profile, text).expect("the profile");
        Self { root, profile }
    }

    fn file(&self, name: &str) -> std::path::PathBuf {
        let file = self.root.path().join(name);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("the folder");
        std::fs::write(&file, "text").expect("a file");
        file
    }

    fn reads(&self, file: &Path) -> bool {
        let mut cat = Command::new(crate::profile::command::SANDBOX_EXEC);
        cat.arg("-f")
            .args([&self.profile, Path::new("/bin/cat"), file])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let out = kernel_processes::spawn_gate::output(&mut cat).expect("cat runs");
        out.status.success() && out.stdout == b"text"
    }

    /// The processor seconds one program spends reading some files.
    fn spent(&self, files: &[std::path::PathBuf]) -> f64 {
        let mut cat = Command::new("/usr/bin/time");
        cat.args(["-p", crate::profile::command::SANDBOX_EXEC, "-f"])
            .args([&self.profile, Path::new("/bin/cat")])
            .args(files)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let out = kernel_processes::spawn_gate::output(&mut cat).expect("cat runs");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.stdout.len(), 4 * files.len());
        String::from_utf8_lossy(&out.stderr)
            .lines()
            .filter_map(|line| line.strip_prefix("user").or(line.strip_prefix("sys")))
            .map(|seconds| seconds.trim().parse::<f64>().expect("seconds"))
            .sum()
    }
}

/// A part of ASCII with a code point HFS+ ignores is refused at any depth, and a plain part,
/// a part in another script and a part beside such a one are read.
#[cfg(target_os = "macos")]
#[test]
fn a_name_with_an_ignored_code_point_is_refused_and_every_other_is_read() {
    let under = Under::new(&hfs_ignored_deny());
    for refused in [
        ".g\u{200c}it",
        "deep/.g\u{200c}it/config",
        "deep/config\u{feff}",
        "\u{65e5}/a\u{200f}/\u{65e5}",
        "\u{17f}\u{206a}",
    ] {
        assert!(!under.reads(&under.file(refused)), "{refused:?}");
    }
    for read in [
        "plain.txt",
        "deep/.git/config",
        "\u{65e5}\u{672c}/a.txt",
        "\u{645}\u{6cc}\u{200c}\u{62e}/a.txt",
        "deep/\u{e9}\u{200d}.txt",
    ] {
        assert!(under.reads(&under.file(read)), "{read:?}");
    }
}

/// The rules on names cost a program little for each file it opens, on a long path too.
#[cfg(target_os = "macos")]
#[test]
fn a_rule_on_names_costs_little_for_each_file() {
    const FILES: usize = 400;
    let folders = ["packages-of-a-large-project"; 18].join("/");
    let spent = |rule: &str| {
        let under = Under::new(rule);
        let file = |at| under.file(&format!("{folders}/source-file-{at}.txt"));
        under.spent(&(0..FILES).map(file).collect::<Vec<_>>())
    };
    let without = spent("");
    for rule in [hfs_ignored_deny(), unread_name_deny(".codex", &[])] {
        let with = spent(&rule);
        assert!(
            with < without + 0.2,
            "{with} s, not {without} s, under {rule}"
        );
    }
}
