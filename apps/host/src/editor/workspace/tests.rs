use super::*;
use std::fs;

#[test]
fn a_projects_own_settings_stay_below_the_locked_workspace() {
    let held = tempfile::tempdir().unwrap();
    let project = held.path().join("project");
    let own = project.join(".vscode/settings.json");
    fs::create_dir_all(own.parent().unwrap()).unwrap();
    let theirs = r#"{"chat.disableAIFeatures":false,"extensions.allowed":{"*":true}}"#;
    fs::write(&own, theirs).unwrap();
    let written = write(held.path(), &project, &[]).unwrap();
    let body: Value = serde_json::from_slice(&fs::read(written).unwrap()).unwrap();
    assert_eq!(body["settings"]["chat.disableAIFeatures"], json!(true));
    assert_eq!(body["folders"].as_array().unwrap().len(), 1);
    assert_eq!(fs::read_to_string(own).unwrap(), theirs);
}

#[test]
fn only_folders_of_the_projects_worktrees_are_listed_read_only() {
    let held = tempfile::tempdir().unwrap();
    let project = held.path().join("project");
    let worktrees = project.join(".crazyagent/worktrees");
    let mine = worktrees.join("a1");
    fs::create_dir_all(&mine).unwrap();
    std::os::unix::fs::symlink(held.path(), worktrees.join("linked")).unwrap();
    let section = |name: &str, path: PathBuf| Section {
        name: name.into(),
        path,
    };
    let agents = [
        section("one\n", mine.clone()),
        section("gone", worktrees.join("a2")),
        section("linked", worktrees.join("linked")),
        section("climbing", worktrees.join("a1/..")),
        section("outside", held.path().to_path_buf()),
    ];
    let written = write(held.path(), &project, &agents).unwrap();
    let body: Value = serde_json::from_slice(&fs::read(written).unwrap()).unwrap();
    let names: Vec<_> = body["folders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|folder| folder["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Project", "one"]);
    let readonly = body["settings"]["files.readonlyInclude"]
        .as_object()
        .unwrap();
    let globs: Vec<_> = readonly.keys().cloned().collect();
    assert_eq!(globs, [format!("{}/**", mine.display())]);
}
