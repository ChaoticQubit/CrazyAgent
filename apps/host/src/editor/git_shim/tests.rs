use std::ffi::OsString;
use std::process::{Command, Output, Stdio};

use kernel_sandbox::editor::{self, Grants};
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::policy::{AgentAccess, AgentFilesRule, IdeAgentFiles};

use super::*;
use crate::editor::{env, lock};
use crate::layout::HOST_HOOKS;

const GIT: &str = "/Library/Developer/CommandLineTools/usr/bin/git";

/// A project with one commit and what one confined editor of it is started with.
pub(crate) struct Desk {
    held: tempfile::TempDir,
    project: PathBuf,
    pub(crate) tmp: PathBuf,
    profile: PathBuf,
    shim: PathBuf,
    env: Vec<(OsString, OsString)>,
}

fn made(folder: &Path) {
    fs::create_dir_all(folder).unwrap();
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
}

impl Desk {
    fn new() -> Self {
        let held = tempfile::Builder::new()
            .prefix("ca-gs-")
            .tempdir_in("/private/tmp")
            .unwrap();
        let project = fs::canonicalize(held.path()).unwrap().join("project");
        made(&project);
        let desk = Self::around(held, project, |_, _| Vec::new());
        desk.outside(&["init", "-q", "-b", "main"]);
        fs::write(desk.project.join("a.txt"), "one\n").unwrap();
        desk.outside(&["add", "."]);
        desk.outside(&["commit", "-q", "-m", "first"]);
        desk
    }

    /// What an editor of a project is started with. Inputs: a short temp folder, the project
    /// and what is put in place first, given the editor's own folder and its temp folder, which
    /// says the files the editor may read besides. The folder `build` is there to be read.
    pub(crate) fn around(
        held: tempfile::TempDir,
        project: PathBuf,
        before: impl FnOnce(&Path, &Path) -> Vec<PathBuf>,
    ) -> Self {
        let top = fs::canonicalize(held.path()).unwrap();
        let state = top.join("state");
        let (folder, tmp) = (state.join("ide/project/p1"), top.join("tmp"));
        let (data, build) = (folder.join("server-data"), state.join("build"));
        for each in [&data, &tmp, &build] {
            made(each);
        }
        let more = before(&folder, &tmp);
        let written =
            lock::write(&folder, &data, AgentAccess::Sandboxed, Some(Path::new(GIT))).unwrap();
        let machine = lock::machine_folder(&data);
        let config = folder.join("gitconfig");
        fs::write(&config, env::git_config(Some(("o", "o@example.invalid")))).unwrap();
        let mut readable = vec![written.locked.as_path(), &config];
        readable.extend(more.iter().map(PathBuf::as_path));
        let grants = Grants {
            data: &state,
            root: &project,
            build: &build,
            home: &data,
            tmp: &tmp,
            writable: &[],
            read_only: &[],
            readable: &readable,
            locked: &[machine.as_path()],
        };
        let rule = AgentFilesRule {
            choice: IdeAgentFiles::AllowAll,
            older_agents: false,
        };
        let closed = SandboxNetwork::Only(Vec::new());
        let profile =
            editor::install(&HOST_HOOKS, &folder, &grants, 45_732, closed, &[], rule).unwrap();
        let ceiling = env::ceiling(&project).unwrap();
        let git = env::Git {
            ceiling: &ceiling,
            config: &config,
            hooks: false,
        };
        let source = [("PATH", "/usr/bin:/bin"), ("HOME", "/var/empty")]
            .map(|(name, value)| (name.into(), value.into()));
        let mut env = env::server(source, &written.locked, AgentAccess::Sandboxed, Some(git));
        env.push(("TMPDIR".into(), tmp.clone().into()));
        Self {
            held,
            project,
            tmp,
            profile,
            shim: machine.join(LEAF),
            env,
        }
    }

    /// The program the editor starts as git.
    pub(crate) fn shim(&self) -> &Path {
        &self.shim
    }

    /// The folder of the editor's build, which it may read and never write.
    pub(crate) fn build(&self) -> PathBuf {
        self.held.path().join("state/build")
    }

    /// A program in the editor's sandbox, in the project, with the editor's variables and more.
    pub(crate) fn command(&self, program: &Path, more: &[(&str, &str)]) -> Command {
        let mut command = editor::command(&self.profile, program);
        command
            .env_clear()
            .envs(self.env.iter().cloned())
            .envs(more.iter().copied())
            .current_dir(&self.project);
        command
    }

    /// The owner's own git, outside any sandbox.
    fn outside(&self, args: &[&str]) -> String {
        let out = Command::new(GIT)
            .args(args)
            .current_dir(&self.project)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .envs([
                ("GIT_AUTHOR_NAME", "o"),
                ("GIT_COMMITTER_NAME", "o"),
                ("GIT_AUTHOR_EMAIL", "o@example.invalid"),
                ("GIT_COMMITTER_EMAIL", "o@example.invalid"),
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
    }

    /// The editor's git, in the editor's sandbox, with more variables.
    fn inside(&self, args: &[&str], more: &[(&str, &str)]) -> Output {
        let mut command = self.command(&self.shim, more);
        command.args(args).stdin(Stdio::null());
        kernel_processes::spawn_gate::output(command.stdout(Stdio::piped()).stderr(Stdio::piped()))
            .unwrap()
    }
}

fn said(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_confined_git_commits_on_an_index_of_its_own_and_never_on_the_owners() {
    let desk = Desk::new();
    let index = desk.project.join(".git/index");
    let before = fs::read(&index).unwrap();
    fs::write(desk.project.join("a.txt"), "two\n").unwrap();
    let refused = desk.inside(&["add", "a.txt"], &[]);
    assert!(!refused.status.success() && said(&refused).contains("index.lock"));

    let own = desk.tmp.join("index");
    fs::copy(&index, &own).unwrap();
    let own = [("GIT_INDEX_FILE", own.to_str().unwrap())];
    for args in [
        &["add", "a.txt"][..],
        &["commit", "-q", "-m", "second", "a.txt"],
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
        &["stash", "list"],
        &["branch", "side", "HEAD~1"],
    ] {
        let out = desk.inside(args, &own);
        assert!(out.status.success(), "{args:?}: {}", said(&out));
    }
    assert_eq!(desk.outside(&["log", "--format=%s"]), "second\nfirst");
    assert_eq!(fs::read(&index).unwrap(), before);

    let side = desk.inside(&["checkout", "-q", "side"], &own);
    assert!(side.status.success(), "{}", said(&side));
    fs::write(desk.project.join("b.txt"), "side\n").unwrap();
    assert!(desk.inside(&["add", "b.txt"], &own).status.success());
    let commit = desk.inside(&["commit", "-q", "-m", "side"], &own);
    assert!(commit.status.success(), "{}", said(&commit));
    let rebase = desk.inside(&["rebase", "main"], &own);
    assert_eq!(rebase.status.code(), Some(128));
    assert!(said(&rebase).starts_with("fatal: The editor may not write git's rebase files"));
    let merge = desk.inside(&["merge", "-q", "--no-edit", "main"], &own);
    assert!(merge.status.success(), "{}", said(&merge));
}

#[test]
fn a_confined_git_changes_no_setting_hook_or_lock_of_the_project() {
    let desk = Desk::new();
    let git = desk.project.join(".git");
    for args in [
        &["config", "remote.origin.url", "https://example.invalid/x"][..],
        &["remote", "add", "origin", "https://example.invalid/x"],
        &["config", "alias.x", "!touch ran"],
    ] {
        assert!(!desk.inside(args, &[]).status.success(), "{args:?}");
    }
    let config = fs::read_to_string(git.join("config")).unwrap();
    assert!(!config.contains("example") && !config.contains("alias"));
    let program = fs::read(&desk.shim).unwrap();
    let mut rewrite = editor::command(&desk.profile, Path::new("/bin/sh"));
    rewrite
        .args([
            "-c",
            "chmod 700 \"$1\"; echo x > \"$1\"; rm -f \"$1\"",
            "sh",
        ])
        .arg(&desk.shim)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _ = kernel_processes::spawn_gate::output(&mut rewrite).unwrap();
    assert_eq!(fs::read(&desk.shim).unwrap(), program);
}

#[test]
fn without_the_extension_no_verb_of_the_network_starts() {
    let desk = Desk::new();
    for args in [
        &["push"][..],
        &["-c", "x.y=z", "fetch", "origin"],
        &["-C", ".", "pull"],
        &["ls-remote", "ext::sh -c touch% ran"],
    ] {
        let out = desk.inside(args, &[]);
        assert_eq!(out.status.code(), Some(128));
        assert!(said(&out).starts_with("fatal: The editor is not connected to CrazyAgent"));
    }
    assert!(!desk.project.join("ran").exists());
}

#[test]
fn a_git_whose_path_would_end_the_quoted_word_is_refused() {
    for path in ["/a'b/git", "git", "/a\nb/git"] {
        assert_eq!(script(Path::new(path)), None);
    }
    assert!(
        script(Path::new(GIT))
            .unwrap()
            .contains("exec \"$git\" \"$@\"")
    );
}
