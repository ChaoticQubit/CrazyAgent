use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use kernel_processes::finding::{self, Places};
use kernel_storage::fs_home::home;
use rusqlite::{Connection, params};

use crate::layout::{HOST_FINDING_HOOKS, HostLayout, LayoutScope, host_finding_seed};
use crate::projects_ns_tests::record;
use crate::sdk_exec::ExecCaps;

/// Set in the child that runs a row with a made-up HOME.
const CHILD: &str = "CRAZYAGENT_SEARCH_ROW";

struct Case {
    home: PathBuf,
    layout: HostLayout,
    db: Connection,
    _scope: LayoutScope,
}

/// Runs one row in a child process whose HOME is a made-up folder, so the host's own hooks
/// read only that. Inputs: the row's name and its body.
fn in_made_up_home(row: &str, body: fn(Case)) {
    if std::env::var_os(CHILD).is_some() {
        let home = PathBuf::from(std::env::var_os("HOME").expect("the child's HOME"));
        assert!(home.ends_with("made-up-home"));
        return body(Case::new(home));
    }
    let temp = tempfile::tempdir().expect("a temp folder");
    in_home_below(temp.path(), &[Path::new(".volta/bin")], row);
}

/// A new folder that lies in no temp folder: beside the test binary, else in the home of who runs
/// the row. A checkout is none, since agents may write where one is.
fn away_from_temp() -> tempfile::TempDir {
    let built = std::env::current_exe().expect("the test binary");
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let beside = built.parent().map(Path::to_owned);
    let temps = finding::temp_roots(&HOST_FINDING_HOOKS);
    let base = [beside, home].into_iter().flatten().find(|folder| {
        folder.is_dir() && !finding::in_temp_of(&HOST_FINDING_HOOKS, folder, &temps)
    });
    tempfile::tempdir_in(base.expect("a folder outside every temp folder")).expect("a folder")
}

/// Starts one row's child with a made-up HOME. Inputs: the folder HOME is made in, the folders
/// of its PATH before the system's, from HOME when they are not whole, and the row's name.
fn in_home_below(base: &Path, looked_in: &[&Path], row: &str) {
    let base = kernel_sandbox::paths::canonical(base).expect("the folder of the home");
    let home = base.join("made-up-home");
    fs::create_dir_all(&home).expect("a home");
    let looked_in = looked_in.iter().map(|folder| home.join(folder));
    let system = ["/usr/bin", "/bin"].map(PathBuf::from);
    let path = std::env::join_paths(looked_in.chain(system)).expect("a PATH");
    let row = format!("layout::search::tests::{row}");
    let child = Command::new(std::env::current_exe().expect("the test binary"))
        .args([row.as_str(), "--exact", "--nocapture"])
        .env(CHILD, "1")
        .env("HOME", &home)
        .env("PATH", path)
        .output()
        .expect("the child runs");
    let said = String::from_utf8_lossy(&child.stdout);
    let errors = String::from_utf8_lossy(&child.stderr);
    assert!(child.status.success(), "{said}{errors}");
    assert!(said.contains("1 passed"), "{said}");
}

impl Case {
    fn new(home: PathBuf) -> Self {
        let env = {
            let home = home.clone();
            move |name: &str| (name == "HOME").then(|| home.clone().into_os_string())
        };
        let layout = HostLayout::from_env(&env).expect("the layout");
        layout.prepare().expect("the host folders");
        let scope = LayoutScope::enter(&layout);
        let db = crate::store::open(layout.state_root()).expect("the host's store");
        Case {
            home,
            layout,
            db,
            _scope: scope,
        }
    }

    /// A stand-in program below HOME. Inputs: the path and its first line. Output: the file.
    fn program(&self, at: &str, first: &str) -> PathBuf {
        let file = self.home.join(at);
        fs::create_dir_all(file.parent().expect("a folder")).expect("a program folder");
        fs::write(&file, format!("{first}\nexit 0\n")).expect("a program");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).expect("executable");
        file
    }

    fn link(&self, at: &str, to: &Path) -> PathBuf {
        let link = self.home.join(at);
        fs::create_dir_all(link.parent().expect("a folder")).expect("a link folder");
        symlink(to, &link).expect("a link");
        link
    }

    fn places(&self) -> Places {
        let root = self.layout.state_root();
        Places::from_environment(Some(root), host_finding_seed(&self.layout))
    }

    /// The files of a name the host would start from the folders below HOME, in order.
    fn found(&self, name: &str) -> Vec<PathBuf> {
        let places = self.places();
        places
            .folders()
            .iter()
            .filter(|folder| folder.starts_with(&self.home))
            .map(|folder| folder.join(name))
            .filter(|file| finding::resolve_entry(file, &places).is_ok())
            .collect()
    }

    fn projects_home(&mut self) -> PathBuf {
        let folder = self.home.join("Projects");
        fs::create_dir_all(&folder).expect("the projects home");
        let tx = self.db.transaction().expect("a transaction");
        home::set_home(&tx, &folder).expect("the home is saved");
        tx.commit().expect("committed");
        folder
    }

    fn add(&self, id: &str, name: &str) {
        self.record(&format!("p/{id}"), &record(id, name, 0));
    }

    fn record(&self, key: &str, value: &[u8]) {
        let put = "INSERT INTO plugin_records(plugin, key, value, put_seq)
                   VALUES ('projects', ?1, ?2, 1)";
        self.db.execute(put, params![key, value]).expect("a record");
    }

    fn remove(&self, id: &str) {
        let remove = "DELETE FROM plugin_records WHERE plugin='projects' AND key=?1";
        let gone = self.db.execute(remove, [format!("p/{id}")]);
        assert_eq!(gone.expect("removed"), 1);
    }

    fn keep_in_place(&self, name: &str, folder: &Path) {
        let keep = "INSERT INTO fs_home_places(name, path) VALUES (?1, ?2)";
        let folder = folder.to_str().expect("a UTF-8 path");
        self.db.execute(keep, [name, folder]).expect("a place");
    }
}

#[test]
fn a_harness_where_its_own_installer_put_it_is_found() {
    in_made_up_home(
        "a_harness_where_its_own_installer_put_it_is_found",
        |case| {
            let native = case.program(".local/share/claude/versions/2.0.0", "#!/bin/sh");
            let native = case.link(".local/bin/claude", &native);
            let local = case.program(".claude/local/claude", "#!/bin/sh");
            assert_eq!(case.found("claude"), [native, local]);
            let nvm = ".nvm/versions/node";
            for version in ["v22.1.0", "v24.0.0"] {
                case.program(&format!("{nvm}/{version}/bin/node"), "#!/bin/sh");
            }
            fs::create_dir_all(case.home.join(".nvm/alias")).expect("the alias folder");
            fs::write(case.home.join(".nvm/alias/default"), "24\n").expect("the alias");
            let package = "v22.1.0/lib/node_modules/@openai/codex/bin/codex.js";
            let script = case.program(&format!("{nvm}/{package}"), "#!/usr/bin/env node");
            let codex = case.link(&format!("{nvm}/v22.1.0/bin/codex"), &script);
            assert_eq!(case.found("codex"), std::slice::from_ref(&codex));
            let run = finding::resolve_entry(&codex, &case.places()).expect("codex resolves");
            let own = case.home.join(nvm).join("v22.1.0/bin/node");
            assert_eq!(run.argv().first(), Some(&own.into_os_string()));
        },
    );
}

#[test]
fn a_version_manager_shim_is_not_a_harness() {
    in_made_up_home("a_version_manager_shim_is_not_a_harness", |case| {
        let shim = case.program(".volta/bin/codex", "#!/bin/sh");
        case.link(".local/bin/claude", &shim);
        let program = case.program("bin/volta-shim", "#!/bin/sh");
        case.link(".local/bin/codex", &program);
        let real = case.program(".claude/local/claude", "#!/bin/sh");
        assert_eq!(case.found("claude"), [real]);
        assert_eq!(case.found("codex"), Vec::<PathBuf>::new());
    });
}

#[test]
fn a_file_in_a_listed_project_is_never_found() {
    in_made_up_home("a_file_in_a_listed_project_is_never_found", |mut case| {
        let projects = case.projects_home();
        let inside = case.program("Projects/alpha/bin/standin", "#!/bin/sh");
        let link = case.link(".local/bin/standin", &inside);
        assert_eq!(case.found("standin"), std::slice::from_ref(&link));

        case.add("alpha-1", "alpha");
        assert_eq!(case.found("standin"), Vec::<PathBuf>::new());
        assert!(case.places().agent_writable(&projects.join("alpha")));
        assert!(!case.places().agent_writable(&projects.join("beta")));
        case.remove("alpha-1");
        assert_eq!(case.found("standin"), std::slice::from_ref(&link));

        let elsewhere = case.home.join("code/beta");
        fs::create_dir_all(&elsewhere).expect("an added folder");
        case.keep_in_place("beta", &elsewhere);
        case.add("beta-1", "beta");
        assert!(case.places().agent_writable(&elsewhere.join("x")));
        assert!(!case.places().agent_writable(&projects.join("beta")));
        fs::remove_dir(&elsewhere).expect("the folder goes");
        assert!(case.places().agent_writable(&elsewhere.join("x")));
        assert_eq!(case.found("standin"), [link]);
    });
}

#[test]
fn a_project_being_moved_is_covered_at_both_ends() {
    in_made_up_home(
        "a_project_being_moved_is_covered_at_both_ends",
        |mut case| {
            let from = case.projects_home();
            let to = case.home.join("Moved");
            case.add("alpha-1", "alpha");
            let (origin, target) = (case.home.join("work/one"), case.home.join("other/one"));
            let tx = case.db.transaction().expect("a transaction");
            let one = home::ProjectPending {
                request: "request".to_owned(),
                exchange: 2,
                project: "alpha-1".to_owned(),
                origin: origin.clone(),
                target: target.clone(),
                mode: home::MoveMode::Move,
            };
            home::record_project_pending(&tx, &one).expect("a pending project move");
            let pending = home::PendingHome {
                request: "request".to_owned(),
                exchange: 1,
                origin: from.clone(),
                target: to.clone(),
                folders: vec!["alpha".to_owned()],
            };
            home::record_pending(&tx, &pending).expect("a pending move");
            tx.commit().expect("committed");
            assert!(case.places().agent_writable(&from.join("alpha")));
            assert!(case.places().agent_writable(&to.join("alpha")));
            assert!(case.places().agent_writable(&origin));
            assert!(case.places().agent_writable(&target));
        },
    );
}

#[test]
fn a_list_that_cannot_be_read_refuses_the_home() {
    in_made_up_home("a_list_that_cannot_be_read_refuses_the_home", |case| {
        let real = case.program(".claude/local/claude", "#!/bin/sh");
        assert_eq!(case.found("claude"), [real]);
        case.record("p/alpha-1", b"not a record");
        assert_eq!(case.found("claude"), Vec::<PathBuf>::new());
    });
}

#[test]
fn every_page_of_the_list_is_read() {
    in_made_up_home("every_page_of_the_list_is_read", |mut case| {
        let projects = case.projects_home();
        for number in 0..150 {
            let id = format!("p{number:03}");
            case.add(&id, &id);
        }
        for prefix in ["c", "e", "i", "n", "o", "q", "r", "s", "w", "x"] {
            case.record(&format!("{prefix}/p000"), b"not a head");
        }
        let places = case.places();
        assert!(places.agent_writable(&projects.join("p149")));
        assert!(!places.agent_writable(&projects.join("p150")));
    });
}

#[test]
fn a_launch_sees_a_project_added_while_the_host_runs() {
    in_made_up_home(
        "a_launch_sees_a_project_added_while_the_host_runs",
        |mut case| {
            case.projects_home();
            let inside = case.program("Projects/alpha/standin-tool", "#!/bin/sh");
            case.link(".local/bin/standin-tool", &inside);
            let exec = ExecCaps::new(case.layout.clone(), case.places());
            assert!(exec.found("standin-tool").is_ok());
            case.add("alpha-1", "alpha");
            assert!(exec.found("standin-tool").is_err());
            case.remove("alpha-1");
            assert!(exec.found("standin-tool").is_ok());
        },
    );
}

#[test]
fn a_temp_folder_on_the_path_is_not_looked_in_by_the_git_that_signs_in() {
    const ROW: &str = "a_temp_folder_on_the_path_is_not_looked_in_by_the_git_that_signs_in";
    if std::env::var_os(CHILD).is_none() {
        let away = away_from_temp();
        let temp = tempfile::tempdir().expect("a temp folder");
        return in_home_below(away.path(), &[Path::new("tools"), temp.path()], ROW);
    }
    in_made_up_home(ROW, |case| {
        let path = std::env::var_os("PATH").expect("the child's PATH");
        let temp = std::env::split_paths(&path)
            .nth(1)
            .expect("the temp folder");
        let kept = case.program("tools/ssh", "#!/bin/sh");
        let linked = case.link(".local/bin", &temp);
        fs::write(temp.join("ssh"), "#!/bin/sh\n").expect("a program");

        let places = case.places();
        assert!(places.folders().contains(&linked));
        let closed = [Path::new("/nowhere"), case.layout.state_root()];
        let looked = crate::git_publish::editor::mirror::looked_in(&places, closed);

        assert!(looked.contains(&kept.parent().expect("a folder").to_owned()));
        for folder in [&temp, &linked] {
            assert!(!looked.contains(folder), "{}", folder.display());
        }
    });
}
