use super::tests::{Folders, build, folders};
use super::{LaunchPaths, launch_policy, untracked};
use crate::layout::{Checkout, LayoutScope, agent_sandbox_running, project_shell};
use kernel_sandbox::error::SandboxError;
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::shared_folders::{
    SHARED_WRITES_MAX, SharedAccess, SharedFolders, SharedScope, context_section,
};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

fn sandboxed(profile: &Path, program: &str, arguments: &[&Path]) -> bool {
    Command::new("/usr/bin/sandbox-exec")
        .arg("-f")
        .arg(profile)
        .arg(program)
        .args(arguments)
        .output()
        .unwrap()
        .status
        .success()
}

pub(super) fn reads(installed: &InstalledSandbox, path: &Path) -> bool {
    sandboxed(installed.profile(), "/bin/cat", &[path])
}

pub(super) fn writes(installed: &InstalledSandbox, path: &Path) -> bool {
    sandboxed(installed.profile(), "/usr/bin/touch", &[path])
}

pub(super) fn git(project: &Path, args: &[&str]) {
    let done = Command::new("git")
        .args(["-c", "user.name=row", "-c", "user.email=row@localhost"])
        .args(args)
        .current_dir(project)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

const LOCAL: [&str; 4] = ["data/x", "models/x", "src/cache/x", "loose"];

pub(super) fn prepared() -> Folders {
    let folders = folders();
    let project = &folders.project;
    for folder in ["data", "models", "src/cache"] {
        fs::create_dir_all(project.join(folder)).unwrap();
    }
    fs::write(project.join(".gitignore"), "data/\nmodels/\ncache/\n").unwrap();
    fs::write(project.join("src/main"), "value").unwrap();
    for file in LOCAL {
        fs::write(project.join(file), "value").unwrap();
    }
    fs::write(project.join(".env"), "value").unwrap();
    git(project, &["add", ".gitignore", "src/main"]);
    git(project, &["commit", "-q", "-m", "source"]);
    folders
}

pub(super) fn choice(scope: SharedScope, access: SharedAccess, chosen: &[&str]) -> LaunchPaths {
    LaunchPaths::under(AgentPolicy {
        shared_folders: SharedFolders {
            scope,
            access,
            chosen: chosen.iter().map(|name| (*name).to_owned()).collect(),
            secrets: Vec::new(),
        },
        ..AgentPolicy::default()
    })
}

fn readable(installed: &InstalledSandbox, project: &Path) -> Vec<&'static str> {
    LOCAL
        .into_iter()
        .chain(["late/x", "src/main", ".env"])
        .filter(|file| reads(installed, &project.join(file)))
        .collect()
}

fn late(project: &Path) {
    fs::create_dir(project.join("late")).unwrap();
    fs::write(project.join("late/x"), "value").unwrap();
}

fn refused(folders: &Folders, paths: &LaunchPaths) -> String {
    match build(folders, paths) {
        Err(SandboxError::Invalid(code)) => code,
        other => panic!("{:?}", other.map(drop)),
    }
}

#[test]
fn each_choice_gives_an_agent_exactly_the_folders_it_names() {
    let rows: [(SharedScope, &[&str]); 3] = [
        (
            SharedScope::All,
            &[
                "data/x",
                "models/x",
                "src/cache/x",
                "loose",
                "late/x",
                "src/main",
            ],
        ),
        (SharedScope::Chosen, &["data/x", "src/main"]),
        (SharedScope::None, &["src/main"]),
    ];
    for (scope, open) in rows {
        let folders = prepared();
        let project = folders.project.clone();
        let paths = choice(scope, SharedAccess::ReadOnly, &["data"]);
        let installed = build(&folders, &paths).unwrap();
        late(&project);

        assert_eq!(readable(&installed, &project), open, "{scope:?}");
        assert!(!writes(&installed, &project.join("data/x")), "{scope:?}");
        let own = project.join(".crazyagent/worktrees/w/own");
        assert!(writes(&installed, &own), "{scope:?}");
    }
}

#[test]
fn read_write_opens_only_the_shared_untracked_folders_to_writes() {
    for (scope, open) in [
        (SharedScope::All, [true, true]),
        (SharedScope::Chosen, [true, false]),
        (SharedScope::None, [false, false]),
    ] {
        let folders = prepared();
        let project = folders.project.clone();
        let paths = choice(scope, SharedAccess::ReadWrite, &["data"]);
        let installed = build(&folders, &paths).unwrap();

        for (file, expected) in ["data/x", "models/x"].into_iter().zip(open) {
            assert_eq!(
                writes(&installed, &project.join(file)),
                expected,
                "{scope:?}"
            );
        }
        assert!(!writes(&installed, &project.join("src/main")), "{scope:?}");
    }
}

#[test]
fn a_link_inside_a_shared_folder_opens_nothing_more() {
    let folders = prepared();
    let project = folders.project.clone();
    let outside = project.parent().unwrap().join("outside");
    fs::write(&outside, "value").unwrap();
    symlink(&outside, project.join("data/out")).unwrap();
    symlink(project.join("models/x"), project.join("data/sibling")).unwrap();
    let paths = choice(SharedScope::Chosen, SharedAccess::ReadOnly, &["data"]);
    let installed = build(&folders, &paths).unwrap();

    assert!(!reads(&installed, &project.join("data/out")));
    assert!(!reads(&installed, &project.join("data/sibling")));
}

#[test]
fn a_chosen_folder_spelled_otherwise_or_a_link_refuses_the_launch() {
    let folders = prepared();
    symlink(
        folders.project.join("models"),
        folders.project.join("alias"),
    )
    .unwrap();
    for (name, code) in [
        ("Data", "shared_folders_missing"),
        ("loose", "shared_folders_missing"),
        ("alias", "shared_folders_link"),
    ] {
        let paths = choice(SharedScope::Chosen, SharedAccess::ReadOnly, &[name]);
        assert_eq!(refused(&folders, &paths), code, "{name}");
    }
}

#[test]
fn a_listing_git_cannot_give_refuses_a_narrowed_choice() {
    let folders = prepared();
    fs::write(folders.project.join(".git/index"), "broken").unwrap();
    let paths = choice(SharedScope::None, SharedAccess::ReadOnly, &[]);

    assert_eq!(refused(&folders, &paths), "shared_folders_unlisted");
}

#[test]
fn a_saved_choice_nobody_knows_starts_nothing() {
    for saved in [
        r#"{"access":"sandboxed","toolchains":[],"shared_folders":{"scope":"most"}}"#,
        r#"{"access":"sandboxed","toolchains":[],"shared_folders":{"access":"write"}}"#,
        r#"{"access":"sandboxed","toolchains":[],"shared_folders":null}"#,
    ] {
        assert!(launch_policy(Some(saved)).is_err(), "{saved}");
    }
}

#[test]
fn a_saved_choice_that_lost_its_scope_shares_no_folder() {
    let scope = |shared: &str| {
        let saved = format!(r#"{{"access":"sandboxed","toolchains":[]{shared}}}"#);
        let policy = launch_policy(Some(&saved)).unwrap();
        policy.shared_folders.scope
    };

    assert_eq!(scope(""), SharedScope::All);
    let unsaved = launch_policy(Some(r#"{"access":"sandboxed","toolchains":[]}"#)).unwrap();
    assert_eq!(unsaved.shared_folders.access, SharedAccess::ReadOnly);
    assert_eq!(
        scope(r#","shared_folders":{"scope":"all"}"#),
        SharedScope::All
    );
    for lost in [r#"{}"#, r#"{"chosen":["data"]}"#] {
        let shared = format!(r#","shared_folders":{lost}"#);
        assert_eq!(scope(&shared), SharedScope::None, "{lost}");
    }
}

fn shell_reads(folders: &Folders, paths: &LaunchPaths) -> Vec<&'static str> {
    let _scope = LayoutScope::enter(&folders.layout);
    let command = project_shell(
        &folders.layout,
        "project",
        &folders.project,
        Path::new("/bin/zsh"),
        paths,
        SandboxNetwork::Open,
    )
    .unwrap();
    let profile = Path::new(command.get_args().nth(1).unwrap());
    LOCAL
        .into_iter()
        .chain(["src/main", ".env"])
        .filter(|file| sandboxed(profile, "/bin/cat", &[&folders.project.join(file)]))
        .collect()
}

#[test]
fn a_project_shell_reads_everything_whatever_agents_share() {
    let folders = prepared();
    let everything = [
        "data/x",
        "models/x",
        "src/cache/x",
        "loose",
        "src/main",
        ".env",
    ];

    for scope in [SharedScope::All, SharedScope::Chosen, SharedScope::None] {
        let paths = choice(scope, SharedAccess::ReadOnly, &["data"]);
        assert_eq!(shell_reads(&folders, &paths), everything, "{scope:?}");
    }
}

pub(super) fn repository(at: &Path, file: &str) {
    fs::create_dir_all(at.join(file).parent().unwrap()).unwrap();
    git(at, &["init", "-q"]);
    fs::write(at.join(file), "value").unwrap();
    git(at, &["add", file]);
    git(at, &["commit", "-q", "-m", "one"]);
}

#[test]
fn a_submodule_is_kept_out_unless_its_top_folder_is_shared() {
    let inside = ["mod/data/x", "libs/mod/data/x"];
    let rows: [(SharedScope, &[&str], [bool; 2]); 4] = [
        (SharedScope::None, &[], [false, false]),
        (SharedScope::Chosen, &["data"], [false, false]),
        (SharedScope::Chosen, &["mod", "libs"], [true, true]),
        (SharedScope::All, &[], [true, true]),
    ];
    for (scope, chosen, open) in rows {
        let folders = prepared();
        let project = folders.project.clone();
        for module in ["mod", "libs/mod"] {
            repository(&project.join(module), "tracked");
            git(&project, &["add", module]);
        }
        git(&project, &["commit", "-q", "-m", "modules"]);
        for file in inside {
            fs::create_dir_all(project.join(file).parent().unwrap()).unwrap();
            fs::write(project.join(file), "value").unwrap();
        }
        let paths = choice(scope, SharedAccess::ReadOnly, chosen);
        let installed = build(&folders, &paths).unwrap();

        let read = inside.map(|file| reads(&installed, &project.join(file)));
        assert_eq!(read, open, "{scope:?} {chosen:?}");
    }
}

#[test]
fn read_write_never_opens_a_folder_that_holds_another_checkout() {
    let folders = prepared();
    let project = folders.project.clone();
    git(&project, &["worktree", "add", "-q", "--detach", "wt"]);
    repository(&project.join("repo"), "code");
    repository(&project.join("data/repo"), "code");
    let paths = choice(SharedScope::All, SharedAccess::ReadWrite, &[]);
    let installed = build(&folders, &paths).unwrap();

    for file in ["wt/src/main", "repo/code", "data/repo/code", "data/x"] {
        assert!(reads(&installed, &project.join(file)), "{file}");
        assert!(!writes(&installed, &project.join(file)), "{file}");
    }
    assert!(writes(&installed, &project.join("models/x")));
}

pub(super) fn put(project: &Path, file: &str) {
    fs::create_dir_all(project.join(file).parent().unwrap()).unwrap();
    fs::write(project.join(file), "value").unwrap();
}

#[test]
fn a_missing_index_in_a_repository_with_commits_refuses_the_launch() {
    let folders = prepared();
    fs::remove_file(folders.project.join(".git/index")).unwrap();
    for (scope, access) in [
        (SharedScope::All, SharedAccess::ReadWrite),
        (SharedScope::None, SharedAccess::ReadOnly),
    ] {
        let paths = choice(scope, access, &[]);
        assert_eq!(refused(&folders, &paths), "shared_folders_unlisted");
    }
}

#[test]
fn a_repository_with_no_commit_lists_its_files_and_one_that_lost_its_index_lists_none() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path();
    git(project, &["init", "-q"]);
    put(project, "data/x");
    assert!(!project.join(".git/index").exists());
    assert_eq!(untracked(project), Some(vec!["data/".to_owned()]));

    git(project, &["add", "data/x"]);
    git(project, &["commit", "-q", "-m", "one"]);
    assert_eq!(untracked(project), Some(Vec::new()));
    fs::remove_file(project.join(".git/index")).unwrap();
    assert_eq!(untracked(project), None);
}

#[test]
fn many_local_folders_start_an_agent_under_every_choice() {
    let folders = folders();
    let project = folders.project.clone();
    for package in 0..300 {
        put(&project, &format!("packages/p{package}/package.json"));
        put(&project, &format!("packages/p{package}/node_modules/x"));
    }
    for top in 0..300 {
        put(&project, &format!("top{top:03}/x"));
    }
    put(&project, ".gitignore");
    fs::write(project.join(".gitignore"), "node_modules/\n").unwrap();
    git(&project, &["add", "packages", ".gitignore"]);
    git(&project, &["commit", "-q", "-m", "source"]);

    for scope in [SharedScope::None, SharedScope::Chosen] {
        let paths = choice(scope, SharedAccess::ReadOnly, &["top000"]);
        let installed = build(&folders, &paths).unwrap();
        let module = project.join("packages/p299/node_modules/x");
        assert!(!reads(&installed, &module), "{scope:?}");
        assert!(!reads(&installed, &project.join("top299/x")), "{scope:?}");
    }
    let paths = choice(SharedScope::All, SharedAccess::ReadWrite, &[]);
    let installed = build(&folders, &paths).unwrap();
    let last = format!("top{:03}/x", SHARED_WRITES_MAX - 2);
    let past = format!("top{SHARED_WRITES_MAX:03}/x");
    assert!(writes(&installed, &project.join(last)));
    assert!(reads(&installed, &project.join(&past)));
    assert!(!writes(&installed, &project.join(past)));
}

const ODD: [&str; 10] = [
    "it's",
    "12\" vinyl",
    "cr\rx",
    "tab\tx",
    "bell\u{1}x",
    "say \"x\"",
    "back\\slash",
    "new\nline",
    "x\") (literal \"",
    "y\"))\n(allow default)\n(deny file-read* (subpath \"",
];

#[test]
fn a_name_never_stops_a_start_or_changes_what_the_profile_means() {
    let folders = prepared();
    let project = folders.project.clone();
    let outside = project.parent().unwrap().join("outside");
    fs::write(&outside, "value").unwrap();
    let mut files = Vec::new();
    for name in ODD {
        files.push(format!("src/{name}"));
        files.push(format!("src/{name}.d/x"));
        put(&project, name);
        put(&project, &format!("{name}.d/x"));
    }
    for file in &files {
        put(&project, file);
    }
    for (scope, open) in [
        (SharedScope::None, false),
        (SharedScope::Chosen, false),
        (SharedScope::All, true),
    ] {
        let paths = choice(scope, SharedAccess::ReadOnly, &["data"]);
        let installed = build(&folders, &paths).unwrap();

        for file in &files {
            let read = reads(&installed, &project.join(file));
            assert_eq!(read, open, "{scope:?} {file:?}");
        }
        for name in ODD {
            let read = reads(&installed, &project.join(name));
            assert_eq!(read, open, "{scope:?} {name:?}");
        }
        assert!(reads(&installed, &project.join("src/main")));
        assert!(!reads(&installed, &project.join(".env")));
        assert!(!writes(&installed, &outside), "{scope:?}");
    }
    let paths = choice(SharedScope::All, SharedAccess::ReadWrite, &[]);
    let installed = build(&folders, &paths).unwrap();
    for name in ODD {
        let file = project.join(format!("{name}.d/x"));
        assert!(reads(&installed, &file), "{name:?}");
    }
    assert!(!writes(&installed, &project.join("it's.d/x")));
    assert!(writes(&installed, &project.join("data/x")));
}

#[test]
fn a_name_spelled_apart_on_disk_is_shared_and_kept_out_as_any_other() {
    let shared = "donne\u{301}es";
    let nested = "src/e\u{301}te\u{301}/x";
    let folders = prepared();
    let project = folders.project.clone();
    put(&project, &format!("{shared}/x"));
    put(&project, nested);
    let file = project.join(shared).join("x");

    let paths = choice(SharedScope::None, SharedAccess::ReadOnly, &[]);
    let installed = build(&folders, &paths).unwrap();
    assert!(!reads(&installed, &file));
    assert!(!reads(&installed, &project.join(nested)));

    let paths = choice(SharedScope::Chosen, SharedAccess::ReadWrite, &[shared]);
    let installed = build(&folders, &paths).unwrap();
    assert!(reads(&installed, &file));
    assert!(writes(&installed, &file));
    assert!(!reads(&installed, &project.join(nested)));
}

#[test]
fn a_chosen_folder_that_is_gone_shares_nothing_and_stops_nothing() {
    let folders = prepared();
    let project = folders.project.clone();
    let paths = choice(
        SharedScope::Chosen,
        SharedAccess::ReadWrite,
        &["data", "gone"],
    );
    let installed = build(&folders, &paths).unwrap();
    put(&project, "gone/x");

    assert!(reads(&installed, &project.join("data/x")));
    assert!(!reads(&installed, &project.join("gone/x")));
    assert!(!writes(&installed, &project.join("gone/x")));
}

#[test]
fn read_write_never_writes_a_hidden_folder_outside_build_folders() {
    let folders = prepared();
    let project = folders.project.clone();
    let kept = ["data/nested/.vscode/x", "data/.claude/x"];
    let built = [
        "data/node_modules/.bin/x",
        "models/target/debug/.fingerprint/x",
        "data/nested/.hidden-file",
    ];
    for file in kept.into_iter().chain(built) {
        put(&project, file);
    }
    let paths = choice(SharedScope::All, SharedAccess::ReadWrite, &[]);
    let installed = build(&folders, &paths).unwrap();

    for file in kept {
        assert!(!writes(&installed, &project.join(file)), "{file}");
    }
    for file in built {
        assert!(writes(&installed, &project.join(file)), "{file}");
    }
    let made = project.join("data/nested/.idea");
    assert!(!sandboxed(installed.profile(), "/bin/mkdir", &[&made]));
    let linked = project.join("data/nested/.zed");
    let target = project.join("data/nested");
    let link = [Path::new("-s"), target.as_path(), linked.as_path()];
    assert!(!sandboxed(installed.profile(), "/bin/ln", &link));
    let hidden = project.join("data/node_modules/.cache");
    assert!(sandboxed(installed.profile(), "/bin/mkdir", &[&hidden]));
}

fn random(seed: &mut u64, length: usize) -> String {
    (0..length)
        .map(|_| {
            *seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            char::from(b'a' + u8::try_from((*seed >> 33) % 26).unwrap())
        })
        .collect()
}

fn unlike_names(count: usize, length: usize, file: impl Fn(&str) -> String) -> Folders {
    let folders = folders();
    let project = &folders.project;
    let mut seed = 7;
    put(project, "src/main");
    git(project, &["add", "src/main"]);
    git(project, &["commit", "-q", "-m", "source"]);
    for _ in 0..count {
        put(project, &file(&random(&mut seed, length)));
    }
    folders
}

fn loads(installed: &InstalledSandbox) -> bool {
    sandboxed(installed.profile(), "/usr/bin/true", &[])
}

#[test]
fn a_plan_that_builds_loads_however_little_its_names_share() {
    let none = choice(SharedScope::None, SharedAccess::ReadOnly, &[]);
    let kept = |name: &str| format!("src/{name}");
    let folders = unlike_names(400, 100, kept);
    assert!(loads(&build(&folders, &none).unwrap()));
    let folders = unlike_names(500, 100, kept);
    assert_eq!(refused(&folders, &none), "shared_folders_too_many");

    let written = choice(SharedScope::All, SharedAccess::ReadWrite, &[]);
    let top = |name: &str| format!("{name}/x");
    for (count, length) in [(128, 60), (2, 200)] {
        let folders = unlike_names(count, length, top);
        assert!(loads(&build(&folders, &written).unwrap()), "{length}");
    }
}

#[test]
fn a_file_made_later_in_a_tracked_folder_is_outside_the_choice_and_the_text_says_so() {
    let folders = prepared();
    let project = folders.project.clone();
    let paths = choice(SharedScope::None, SharedAccess::ReadOnly, &[]);
    let installed = build(&folders, &paths).unwrap();
    put(&project, "src/late/x");

    assert!(reads(&installed, &project.join("src/late/x")));
    let text = context_section(None, AgentAccess::Sandboxed, &paths.policy.shared_folders);
    assert!(text.contains("covers what is in the project folder when you start"));
}

#[test]
fn a_submodule_git_spells_otherwise_than_the_disk_is_kept_out_as_any_other() {
    for scope in [SharedScope::None, SharedScope::Chosen] {
        let folders = prepared();
        let project = folders.project.clone();
        for module in ["Mod", "Libs/mod"] {
            repository(&project.join(module), "tracked");
            git(&project, &["add", module]);
        }
        git(&project, &["commit", "-q", "-m", "modules"]);
        fs::rename(project.join("Mod"), project.join("mod")).unwrap();
        fs::rename(project.join("Libs"), project.join("libs")).unwrap();
        let inside = ["mod/data/x", "libs/mod/data/x"];
        for file in inside {
            put(&project, file);
        }
        let paths = choice(scope, SharedAccess::ReadOnly, &["data"]);
        let installed = build(&folders, &paths).unwrap();

        for file in inside {
            assert!(!reads(&installed, &project.join(file)), "{scope:?} {file}");
        }
    }
}

fn bare_layout(at: &Path) {
    for folder in ["objects", "refs"] {
        fs::create_dir_all(at.join(folder)).unwrap();
    }
    fs::write(at.join("HEAD"), "ref: refs/heads/main\n").unwrap();
}

#[test]
fn read_write_never_opens_a_folder_that_holds_a_bare_repository() {
    let folders = prepared();
    let project = folders.project.clone();
    let bare = ["models/lib.git", "store.git"];
    for repository in bare {
        let path = project.join(repository);
        git(&project, &["init", "-q", "--bare", path.to_str().unwrap()]);
    }
    for folder in ["cased/r/OBJECTS", "cased/r/Refs", "linked/r/refs"] {
        fs::create_dir_all(project.join(folder)).unwrap();
    }
    put(&project, "cased/r/head");
    put(&project, "linked/r/config");
    symlink("refs/heads/main", project.join("linked/r/HEAD")).unwrap();
    symlink(project.join("models"), project.join("linked/r/objects")).unwrap();
    for half in ["half/objects/x", "half/refs/x"] {
        put(&project, half);
    }
    let paths = choice(SharedScope::All, SharedAccess::ReadWrite, &[]);
    let installed = build(&folders, &paths).unwrap();

    for repository in bare {
        let at = project.join(repository);
        assert!(reads(&installed, &at.join("config")), "{repository}");
        for file in ["config", "hooks/post-checkout", "refs/heads/main"] {
            let file = at.join(file);
            assert!(!writes(&installed, &file), "{}", file.display());
        }
    }
    for file in ["cased/r/new", "linked/r/config", "linked/r/new"] {
        assert!(!writes(&installed, &project.join(file)), "{file}");
    }
    assert!(writes(&installed, &project.join("half/objects/x")));
    assert!(writes(&installed, &project.join("data/x")));
    bare_layout(&project.join("data/late.git"));
    assert!(writes(&installed, &project.join("data/late.git/config")));
}

#[test]
fn a_hidden_folder_moved_in_is_outside_the_promise_and_the_texts_say_so() {
    let folders = prepared();
    let project = folders.project.clone();
    put(&project, "data/nested/.vscode/x");
    let paths = choice(SharedScope::All, SharedAccess::ReadWrite, &[]);
    let installed = build(&folders, &paths).unwrap();
    let own = project.join(".crazyagent/worktrees/w");
    let [hidden, holder] = [own.join(".idea"), own.join("pkg")];
    let within = holder.join(".idea");

    for made in [&hidden, &holder, &within] {
        assert!(sandboxed(installed.profile(), "/bin/mkdir", &[made]));
    }
    let bare = project.join("data/nested/.idea");
    assert!(!sandboxed(
        installed.profile(),
        "/bin/mv",
        &[&hidden, &bare]
    ));
    let moved = project.join("data/nested/pkg");
    assert!(sandboxed(
        installed.profile(),
        "/bin/mv",
        &[&holder, &moved]
    ));
    assert!(moved.join(".idea").is_dir());
    assert!(!writes(&installed, &moved.join(".idea/x")));
    let kept = project.join("data/nested/.vscode/x");
    assert!(!writes(&installed, &kept));
    let alias = project.join("data/alias");
    assert!(!sandboxed(installed.profile(), "/bin/ln", &[&kept, &alias]));
    let help = SharedAccess::ReadWrite.help();
    let text = context_section(None, AgentAccess::Sandboxed, &paths.policy.shared_folders);
    assert!(help.contains("move in a folder"), "{help}");
    assert!(text.contains("there when you start"), "{text}");
}

#[test]
fn a_run_reads_its_own_hook_folder_alone_and_nothing_writes_one() {
    let folders = prepared();
    let _scope = LayoutScope::enter(&folders.layout);
    let layout = &folders.layout;
    let worktree = folders.project.join(".crazyagent/worktrees/w");
    let run = |name: &str| {
        let home = layout.agents().join(name).join("home");
        let tmp = layout.agents().join(name).join("tmp");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&tmp).unwrap();
        let hooks = layout.make_hook_folder(&home).unwrap();
        fs::write(hooks.join("script"), "value").unwrap();
        (home, tmp, hooks)
    };
    let (home, tmp, own) = run("run");
    let (_, _, other) = run("other");
    let agent = |hooks: Option<&Path>| {
        agent_sandbox_running(
            layout,
            &folders.project,
            &worktree,
            &home,
            &tmp,
            SandboxNetwork::Only(Vec::new()),
            &layout
                .profiles()
                .join(format!("agent-{}.sb", hooks.is_some())),
            None,
            &Default::default(),
            Checkout::Linked,
            None,
            hooks,
        )
        .unwrap()
    };

    let hooked = agent(Some(&own));
    assert!(reads(&hooked, &own.join("script")));
    assert!(!reads(&hooked, &other.join("script")));
    let root = layout.hooks_root();
    assert!(!sandboxed(hooked.profile(), "/bin/ls", &[root]));
    for path in [own.join("new"), own.join("script"), other.join("new")] {
        assert!(!writes(&hooked, &path), "{path:?}");
    }
    for program in ["/bin/rm", "/bin/chmod"] {
        let script = own.join("script");
        let arguments = match program {
            "/bin/rm" => vec![Path::new("-f"), &script],
            _ => vec![Path::new("777"), &script],
        };
        assert!(
            !sandboxed(hooked.profile(), program, &arguments),
            "{program}"
        );
    }
    assert!(!sandboxed(hooked.profile(), "/bin/mv", &[&own, &other]));
    assert_eq!(fs::read_to_string(own.join("script")).unwrap(), "value");

    assert!(!reads(&agent(None), &own.join("script")));
    let shell = project_shell(
        layout,
        "project",
        &folders.project,
        Path::new("/bin/zsh"),
        &Default::default(),
        SandboxNetwork::Open,
    )
    .unwrap();
    let profile = Path::new(shell.get_args().nth(1).unwrap());
    assert!(sandboxed(
        profile,
        "/bin/cat",
        &[&folders.project.join("src/main")]
    ));
    for hooks in [&own, &other] {
        assert!(!sandboxed(profile, "/bin/cat", &[&hooks.join("script")]));
    }
}
