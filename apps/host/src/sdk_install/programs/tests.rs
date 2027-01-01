use super::*;
use crate::gateway::{bundled_grants, host_refusals};
use crate::layout::LayoutScope;
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::switches::HostSwitches;
use bus_gateway::Gateway;
use sdk::generated::harness::{self, Serve as _};
use sdk_host::{Bound, Providers};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

fn stated(program: &Path, _: FindingSeed) -> Option<String> {
    program
        .parent()?
        .file_name()?
        .to_str()
        .map(|folder| format!("in-{folder}"))
}

struct Case {
    dir: tempfile::TempDir,
    base: PathBuf,
    layout: HostLayout,
    _scope: LayoutScope,
}

impl Case {
    fn new() -> Case {
        let dir = tempfile::tempdir().expect("a temp folder");
        let base = kernel_sandbox::paths::canonical(dir.path()).expect("the temp folder");
        for name in ["home", "data"] {
            fs::create_dir_all(base.join(name)).expect("a fixture folder");
        }
        let env = {
            let base = base.clone();
            move |name: &str| match name {
                "HOME" => Some(base.join("home").into_os_string()),
                "LOCALAPPDATA" => Some(base.join("data").into_os_string()),
                _ => None,
            }
        };
        let layout = HostLayout::from_env(&env).expect("the fixture layout");
        layout.prepare().expect("the fixture folders");
        let _scope = LayoutScope::enter(&layout);
        Case {
            dir,
            base,
            layout,
            _scope,
        }
    }

    fn program(&self, folder: &str, name: &str) -> PathBuf {
        let folder = self.base.join(folder);
        fs::create_dir_all(&folder).expect("a program folder");
        let file = folder.join(name);
        fs::write(&file, "#!/bin/sh\nexit 0\n").expect("a program");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).expect("executable");
        file
    }

    fn over(&self, folders: &[&str]) -> Programs {
        assert!(self.dir.path().exists());
        let seed = layout::host_finding_seed(&self.layout);
        let mut read = seed.clone();
        read.hooks.registered_projects = |_| Some(Vec::new());
        let places = Places::new(Vec::new(), Some(self.base.join("home")), read);
        let folders = folders.iter().map(|name| self.base.join(name)).collect();
        Programs::over(places, seed, folders, stated)
    }
}

fn paths(found: &[Program]) -> Vec<&str> {
    found.iter().map(|one| one.path.as_str()).collect()
}

#[test]
fn every_usable_file_of_the_name_is_found_in_folder_order() {
    let case = Case::new();
    let one = case.program("a", "codex");
    let two = case.program("b", "codex");
    case.program("b", "other");
    let found = case
        .over(&["a", "missing", "b", "a"])
        .find("harnesses", "codex".to_owned())
        .expect("a search");
    assert_eq!(
        paths(&found),
        [one.to_str().unwrap(), two.to_str().unwrap()]
    );
    assert_eq!(found[0].version.as_deref(), Some("in-a"));
}

/// Each folder's files get their version from that folder's own reader, and one that reads none
/// leaves the version unknown with the file still listed.
#[test]
fn a_version_is_read_as_the_folder_of_the_file_says() {
    let case = Case::new();
    for folder in ["own", "bare", "other"] {
        case.program(folder, "claude");
    }
    let Programs { places, seed, .. } = case.over(&[]);
    let noted: VersionOf = |_, _| Some("1.0.1".to_owned());
    let folders = [("own", noted), ("bare", |_, _| None), ("other", stated)];
    let folders = folders.map(|(name, version)| (case.base.join(name), version));
    let found = Programs::over_each(places, seed, folders.into())
        .find("harnesses", "claude".to_owned())
        .expect("a search");
    let versions: Vec<Option<&str>> = found.iter().map(|one| one.version.as_deref()).collect();
    assert_eq!(versions, [Some("1.0.1"), None, Some("in-other")]);
}

#[test]
fn a_file_the_host_would_not_start_is_not_found() {
    let case = Case::new();
    let plain = case.program("plain", "claude");
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).expect("not executable");
    let inside = case.program("work/.crazyagent/bin", "claude");
    fs::create_dir_all(case.base.join("linked")).expect("a folder");
    symlink(&inside, case.base.join("linked/claude")).expect("a link into an agent folder");
    let found = case
        .over(&["plain", "work/.crazyagent/bin", "linked"])
        .find("harnesses", "claude".to_owned())
        .expect("a search");
    assert_eq!(paths(&found), Vec::<&str>::new());
}

#[test]
fn only_the_listed_program_names_are_searched() {
    let case = Case::new();
    case.program("a", "sh");
    for name in ["sh", "", "../codex", "/bin/sh"] {
        assert_eq!(
            case.over(&["a"]).find("harnesses", name.to_owned()),
            Err(Refusal::Rejected {
                code: UNKNOWN.to_owned()
            }),
            "{name}"
        );
    }
}

/// A tool the app installs with uv is found only where the app links it, so the copies this
/// computer's owner has on a search path are never listed, and its pin carries no hash.
#[test]
fn a_uv_tool_is_looked_for_only_where_the_app_links_it() {
    let case = Case::new();
    let host = HostPrograms::new(case.layout.clone());
    let find = || {
        host.find("installers", "graphify".to_owned())
            .expect("a listed name")
    };
    assert_eq!(find(), Vec::new());

    let setup = case.layout.setup();
    setup.prepare().expect("the setup folders");
    let environment = setup.uv.join("tools/graphifyy/env/venv/bin");
    fs::create_dir_all(&environment).expect("an environment");
    fs::create_dir_all(setup.setup.join("bin")).expect("the links folder");
    let program = environment.join("graphify");
    fs::write(&program, "#!/bin/sh\necho 0.9.9\n").expect("a program");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).expect("executable");
    let link = setup.setup.join("bin/graphify");
    symlink(&program, &link).expect("a link");
    assert_eq!(paths(&find()), [link.to_str().expect("a UTF-8 path")]);

    let pin = host
        .pin("installers", "graphify".to_owned())
        .expect("a listed name")
        .expect("a pinned tool");
    assert_eq!((pin.version.as_str(), pin.sha256.as_str()), ("0.9.9", ""));
}

/// The installs run the app's own uv and Node and no other, so another copy on this computer
/// does not count as the one they need.
#[test]
fn uv_and_node_are_looked_for_only_where_the_app_keeps_its_own() {
    let case = Case::new();
    let setup = case.layout.setup();
    let own = |program: &str| own_folders(&case.layout, program);
    assert_eq!(own("uv"), Some(vec![setup.uv.clone()]));
    assert_eq!(own("node"), Some(vec![setup.node.join("bin")]));
    for program in ["git", "claude", "codex"] {
        assert_eq!(own(program), None, "{program}");
    }
}

#[test]
fn a_uv_or_node_of_the_owners_is_told_apart_and_never_run() {
    let case = Case::new();
    let uv = case.program("brew", "uv");
    case.program("brew", "git");
    let own = case.program(".", "node");
    fs::remove_file(own).expect("removed");
    let seed = layout::host_finding_seed(&case.layout);
    let mut read = seed.clone();
    read.hooks.registered_projects = |_| Some(Vec::new());
    let folders = vec![case.layout.setup().uv, case.base.join("brew")];
    let places = Places::new(folders, Some(case.base.join("home")), read);
    let theirs = Programs::of_owner(&case.layout, places, seed);
    assert_eq!(
        theirs.elsewhere("test", "uv".into()),
        Ok(uv.to_str().map(String::from))
    );
    assert_eq!(theirs.elsewhere("test", "node".into()), Ok(None));
    assert_eq!(
        theirs.elsewhere("test", "git".into()),
        Ok(None),
        "git is used where it is"
    );
    assert_eq!(theirs.find("test", "uv".into()).unwrap()[0].version, None);
}

/// Through the bundled grant table the harnesses plugin lists what this search finds in a
/// temp folder, and holds `programs.find` to do it.
#[test]
fn the_harnesses_plugin_lists_what_the_host_search_finds() {
    let case = Case::new();
    let codex = case.program("a", "codex");
    let search = case.over(&["a"]);
    let db = crate::store::open(case.layout.state_root()).expect("the store");
    let mut reader = crate::store::reader(case.layout.state_root()).expect("a reader");
    let tx = reader.transaction().expect("a transaction");
    let log = HostLog::reading(&tx);
    let storage = StorageCaps::new(&log, 1);
    let switches = HostSwitches::load(&db);
    let gateway = Gateway::new(bundled_grants(), host_refusals(), &switches);
    let providers = Providers {
        storage: &storage,
        programs: &search,
        ..Providers::NONE
    };
    let rows = gateway
        .bind_for("harnesses", &harness::LIST, |caller| {
            crazyagent_plugin_harnesses::HARNESS.list(&Bound::new(caller, &providers), "test")
        })
        .expect("the harness rows");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].path, None);
    assert_eq!(rows[1].path.as_deref(), codex.to_str());
    assert_eq!(rows[1].version.as_deref(), Some("in-a"));
}
