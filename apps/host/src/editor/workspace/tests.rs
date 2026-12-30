use super::*;
use std::fs;

#[test]
fn the_workspace_file_holds_every_key_above_a_folders_own_and_drops_what_the_editor_added() {
    let held = tempfile::tempdir().unwrap();
    let project = held.path().join("project");
    fs::create_dir(&project).unwrap();
    let theirs = r#"{"folders":[{"path":"/"}],"settings":{"chat.disableAIFeatures":false,"x":1}}"#;
    fs::write(held.path().join(FILE), theirs).unwrap();
    let written = write(held.path(), &project, &[]).unwrap();
    let body: Value = serde_json::from_slice(&fs::read(written).unwrap()).unwrap();
    assert_eq!(
        body,
        json!({
            "folders": [{ "name": "Project", "path": project }],
            "settings": {
                "chat.disableAIFeatures": true,
                "chat.mcp.access": "none",
                "chat.extensionTools.enabled": false,
                "workbench.settings.showAISearchToggle": false,
                "extensions.ignoreRecommendations": true,
                "workbench.startupEditor": "none",
                "diffEditor.ignoreTrimWhitespace": false,
                "git.detectSubmodules": false,
                "git.autoRepositoryDetection": false,
                "files.readonlyInclude": {},
            },
        })
    );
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
