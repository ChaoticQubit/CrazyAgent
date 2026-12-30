use super::super::shape::Shape;
use super::super::{new_shape, steps};
use rusqlite::Connection;
use sha2::{Digest as _, Sha256};
use std::path::{Path, PathBuf};

/// The digest of [`steps::SHAPE_1`] without its spaces.
const SHAPE_1_DIGEST: &str = "123cd4ad46a7d311f33ba45d231fe9012374fc907294819bd9c2d095e0aac4b2";

#[test]
fn a_change_of_a_table_comes_with_a_step_that_makes_it() {
    let mut old = Connection::open_in_memory().unwrap();
    old.execute_batch(steps::SHAPE_1).unwrap();
    for step in steps::STEPS.iter().filter(|step| step.to > 1) {
        let tx = old.transaction().unwrap();
        (step.run)(&tx).unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(
        Shape::of(&old).unwrap(),
        new_shape().unwrap(),
        "the left is what the steps make of an older store and the right what a new one is: \
         when a table or index changes, add a step to apps/host/src/store/steps.rs that makes \
         the same change to a store that is there"
    );
}

#[test]
fn the_shape_of_version_1_never_changes() {
    let text: String = steps::SHAPE_1.split_whitespace().collect();
    let digest = Sha256::digest(text.as_bytes());
    let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(
        digest, SHAPE_1_DIGEST,
        "stores of version 1 are out there: leave shape_1.sql as it was and add a step"
    );
}

/// Every Rust file under a folder but the tests. Inputs: the folder and where to put them.
fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if name.contains("tests") {
            continue;
        }
        if path.is_dir() {
            sources(&path, found);
        } else if name.ends_with(".rs") {
            found.push(path);
        }
    }
}

/// The table an engine of 2.4.4 kept its assets in; no host opens a store that way.
const NOT_THE_HOSTS: [&str; 2] = ["asset_sources", "asset_snapshots"];

#[test]
fn no_table_of_the_host_is_made_apart_from_the_others() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/kernel");
    let mut files = Vec::new();
    for folder in [
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        crates.join("storage/src"),
        crates.join("plugin_host/src"),
    ] {
        sources(&folder, &mut files);
    }
    let shape = new_shape().unwrap();
    let mut seen = 0;
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for made in text.split("CREATE TABLE IF NOT EXISTS ").skip(1) {
            let end = made.find(|c: char| !c.is_ascii_alphanumeric() && c != '_');
            let name = &made[..end.unwrap_or(made.len())];
            seen += 1;
            assert!(
                shape.has(name) || NOT_THE_HOSTS.contains(&name),
                "{} makes {name}, which make_tables in apps/host/src/store.rs does not",
                file.display()
            );
        }
    }
    assert!(seen > 30, "the sources were not read: {seen}");
}
