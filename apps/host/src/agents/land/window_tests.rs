use std::path::Path;

use super::only_copy_tests::once;
use super::putback_tests::{accept, commit, file, finished, on_disk, put};
use super::steps::acting;
use crate::agents::tests::{Case, git};

#[test]
fn an_ignored_file_made_while_the_change_is_looked_at_stays() {
    for moment in ["locked", "seen", "cleared", "staging", "listed"] {
        let case = Case::new();
        put(&case.project, ".gitignore", "secret.txt\n");
        commit(&case);
        let (agent, copy) = finished(&case);
        put(&copy, ".gitignore", "\n");
        put(&copy, "secret.txt", "the agent's\n");
        let project = case.project.clone();
        let (write, wrote) = once(moment, move || put(&project, "secret.txt", "my secret\n"));
        let answer = acting(write, || accept(&case, &agent));
        assert!(wrote.get(), "{moment}");
        assert!(answer.is_err(), "{moment} {answer:?}");
        let now = on_disk(&case.project);
        assert_eq!(
            now[Path::new("secret.txt")],
            file("my secret\n"),
            "{moment}"
        );
        assert_eq!(
            now[Path::new(".gitignore")],
            file("secret.txt\n"),
            "{moment}"
        );
    }
}

#[test]
fn an_ignored_file_in_a_folder_spelled_two_ways_stays() {
    let case = Case::new();
    put(&case.project, ".gitignore", "secret.txt\n");
    put(&case.project, "Docs/a.txt", "a\n");
    commit(&case);
    if !case.project.join("docs").exists() {
        return;
    }
    let (agent, copy) = finished(&case);
    put(&copy, "Docs/b.txt", "the agent's\n");
    let blob = git(&copy, &["hash-object", "-w", "Docs/b.txt"]);
    let entry = format!("100644,{blob},docs/secret.txt");
    git(&copy, &["update-index", "--add", "--cacheinfo", &entry]);
    put(&copy, "Docs/secret.txt", "the agent's\n");
    let project = case.project.clone();
    let (write, wrote) = once("staging", move || {
        put(&project, "Docs/secret.txt", "my secret\n")
    });
    let answer = acting(write, || accept(&case, &agent));
    assert!(wrote.get());
    let now = on_disk(&case.project);
    assert_eq!(
        now[Path::new("Docs/secret.txt")],
        file("my secret\n"),
        "{answer:?}"
    );
}
