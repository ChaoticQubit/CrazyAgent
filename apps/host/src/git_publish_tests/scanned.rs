use std::io::Write as _;
use std::process::Stdio;

use super::*;

fn wide(text: &str, bytes: fn(u16) -> [u8; 2]) -> Vec<u8> {
    text.encode_utf16().flat_map(bytes).collect()
}

/// Makes the raw commit the project's branch. Input: the commit as git stores it.
fn committed(case: &Case, raw: &[u8]) {
    let mut child = Command::new("/usr/bin/git")
        .args(["hash-object", "-t", "commit", "-w", "--stdin"])
        .current_dir(&case.project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("git starts");
    let mut stdin = child.stdin.take().expect("piped");
    stdin.write_all(raw).expect("written");
    drop(stdin);
    let out = child.wait_with_output().expect("git ends");
    assert!(out.status.success());
    let id = String::from_utf8(out.stdout).expect("an id");
    case.git(&["update-ref", "refs/heads/main", id.trim_end()]);
}

#[test]
fn a_mark_or_its_absence_hides_no_key() {
    let case = Case::repository();
    case.write(
        "marked.txt",
        [b"\xff\xfe\n".as_slice(), token().as_bytes()].concat(),
    );
    case.write("little.txt", wide(&token(), u16::to_le_bytes));
    case.write("big.txt", wide(&token(), u16::to_be_bytes));
    let scan = case.scan(&[]).expect("scanned");
    assert_eq!(
        found(&scan),
        [
            ("big.txt", 1, "token"),
            ("little.txt", 1, "token"),
            ("marked.txt", 2, "token"),
        ]
    );
}

#[test]
fn a_key_in_a_name_blocks_and_is_not_shown() {
    let case = Case::repository();
    case.write(&format!("keys/{}.txt", token()), "nothing here\n");
    let scan = case.scan(&[]).expect("scanned");
    assert_eq!(found(&scan), [("keys/ghp_***", 0, "token")]);
    assert_eq!(case.commit(&[]), Err("github_publish_secret_found".into()));

    let case = Case::repository();
    case.write("app.txt", "hello\n");
    case.git(&["checkout", "-q", "-b", &token()]);
    let scan = case.scan(&[]).expect("scanned");
    assert_eq!(found(&scan), [("ghp_***", 0, "token")]);
}

#[test]
fn a_key_anywhere_in_a_commit_blocks() {
    let person = "o <o@example.invalid> 1700000000 +0000";
    let secret = token();
    for (header, message) in [
        (format!("note {secret}\n"), "plain\n"),
        ("encoding UTF-16BE\n".to_owned(), secret.as_str()),
    ] {
        let case = Case::repository();
        case.write("app.txt", "hello\n");
        case.git(&["add", "app.txt"]);
        let tree = case.git(&["write-tree"]);
        let head = format!("tree {tree}\nauthor {person}\ncommitter {person}\n{header}\n");
        committed(&case, format!("{head}{message}").as_bytes());
        let scan = case.scan(&[]).expect("scanned");
        let found = found(&scan);
        assert_eq!(found.len(), 1, "{header}");
        assert!(found[0].0.starts_with("commit ") && found[0].2 == "token");
    }
}

#[test]
fn a_file_at_many_paths_is_looked_through_once() {
    let case = Case::repository();
    let text = format!("{}example\n", "token:".repeat((4 << 20) / 6));
    for number in 0..40 {
        case.write(&format!("f{number}.env"), &text);
    }
    let since = std::time::Instant::now();
    let stopping = || since.elapsed() > std::time::Duration::from_secs(120);
    let scan = case.with_stop(&stopping, |publish| {
        publish.scan(CALLER, PROJECT.into(), Vec::new(), false)
    });
    assert_eq!(scan.map(|scan| scan.findings.len()).map_err(code), Ok(0));
}
