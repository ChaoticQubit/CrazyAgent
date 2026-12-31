use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use landing::Verb;
use sdk::generated::agents::{Agent, Provide as _};

use super::super::Git;
use super::{BYTES_MAX, UNREAD};
use crate::agents::AgentCaps;
use crate::agents::records::Record;
use crate::agents::tests::{Case, PLUGIN, finished, git};

/// A stopped agent with a new file, its record and the admin folder of its copy.
fn stopped() -> (Case, Agent, Record, PathBuf) {
    let case = Case::new();
    let agent = finished(&case);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    fs::write(case.worktree(&agent).join("more.txt"), "more\n").expect("a file");
    let record = AgentCaps::record(&case.caps.held(), &agent.id).expect("a record");
    let admin = AgentCaps::lease(&record).gitdir;
    (case, agent, record, admin)
}

fn tree(git: &Git<'_>, record: &Record) -> Result<String, &'static str> {
    AgentCaps::staged_copy(git, record)
}

fn index(admin: &Path) -> Vec<u8> {
    fs::read(admin.join("index")).expect("an index")
}

fn staged(case: &Case, agent: &Agent) -> String {
    let copy = case.worktree(agent);
    git(
        &copy,
        &["diff", "--cached", "--name-only", "--", "more.txt"],
    )
}

#[test]
fn a_look_goes_on_with_its_own_index_until_that_is_put_in_place() {
    for split in [false, true] {
        let (case, agent, record, admin) = stopped();
        if split {
            git(&case.worktree(&agent), &["update-index", "--split-index"]);
        }
        let before = index(&admin);
        let host = case.caps.git(&record.root);
        let made = tree(&host, &record).expect("a tree");
        let lease = AgentCaps::lease(&record);
        let again = host.id(&Verb::WriteTree {
            lease: lease.clone(),
        });
        assert_eq!(again.as_ref(), Ok(&made), "{split}");
        assert_eq!(index(&admin), before, "{split}");
        assert_eq!(staged(&case, &agent), "", "{split}");
        host.place_index(&lease).expect("placed");
        assert_eq!(staged(&case, &agent).trim(), "more.txt", "{split}");
        assert!(!admin.join("index.lock").exists());
        let copy = case.worktree(&agent);
        assert_eq!(git(&copy, &["write-tree"]).trim(), made, "{split}");
    }
}

#[test]
fn an_index_another_git_holds_is_neither_read_nor_replaced() {
    let (case, agent, record, admin) = stopped();
    let before = index(&admin);
    let host = case.caps.git(&record.root);
    tree(&host, &record).expect("a tree");
    let lock = admin.join("index.lock");
    fs::write(&lock, "held").expect("a lock");
    host.place_index(&AgentCaps::lease(&record))
        .expect_err("held");
    assert!(host.locked());
    assert_eq!(fs::read(&lock).expect("the lock"), b"held");
    assert_eq!(index(&admin), before);
    let other = case.caps.git(&record.root);
    assert_eq!(tree(&other, &record), Err("agents_copy_locked"));
    fs::remove_file(&lock).expect("freed");
    tree(&other, &record).expect("a tree");
    assert_eq!(staged(&case, &agent), "");
}

#[test]
fn an_index_that_is_no_plain_file_or_too_large_is_not_read() {
    let (case, _, record, admin) = stopped();
    let own = admin.join("index");
    let away = admin.join("away");
    fs::rename(&own, &away).expect("moved");
    symlink(&away, &own).expect("a link");
    let host = || case.caps.git(&record.root);
    assert_eq!(tree(&host(), &record), Err(UNREAD));
    fs::remove_file(&own).expect("removed");
    let large = fs::File::create(&own).expect("a file");
    large.set_len(BYTES_MAX + 1).expect("a size");
    assert_eq!(tree(&host(), &record), Err(UNREAD));
    fs::rename(&away, &own).expect("back");
    tree(&host(), &record).expect("a tree");
}
