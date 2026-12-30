use crate::engine_scratch::EngineScratch;
use crate::linux::launch::*;
use crate::net::SandboxNetwork;
use crate::profile::{ProjectSandbox, command::Sandbox};
use crate::test_hooks::STAND_IN;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// An engine folder with a scratch in it that holds a bare repository's pack folder and one file,
/// beside another folder of the engine, and the policy of a run in the scratch.
struct Site {
    root: PathBuf,
    engine: PathBuf,
    made: EngineScratch,
    sandbox: ProjectSandbox,
    _temp: tempfile::TempDir,
}

fn site() -> Site {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let [engine, home, tmp] = ["engine", "home", "tmp"].map(|name| root.join(name));
    for folder in [&engine, &home, &tmp, &engine.join("beside")] {
        fs::create_dir(folder).unwrap();
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let made = EngineScratch::make(&STAND_IN, &engine, &["publish"], "run").unwrap();
    fs::create_dir_all(made.path().join("store.git/objects/pack")).unwrap();
    fs::write(made.path().join("config"), "").unwrap();
    let network = SandboxNetwork::Only(Vec::new());
    let sandbox =
        ProjectSandbox::in_engine_scratch(&STAND_IN, &made, &home, &tmp, network).unwrap();
    Site {
        root,
        engine,
        made,
        sandbox,
        _temp: temp,
    }
}

/// The scratch is written whole. A supervisor holds the names of the run's home alone, as the
/// macOS profile denies them to every run, and none in the scratch.
#[test]
fn an_engine_scratch_is_one_written_folder_and_a_plain_project_is_not() {
    let site = site();
    let scratch = site.made.path().to_path_buf();
    for supervised in [false, true] {
        let grants = Grants::for_launch(&site.sandbox, supervised).unwrap();
        assert!(grants.write.contains(&scratch));
        assert_eq!(grants.git_write, Vec::<PathBuf>::new());
        let held = &grants.guarded;
        assert_eq!(held.is_empty(), !supervised);
        let mut paths = held.entries.iter().chain(&held.trees);
        assert!(paths.all(|path| path.starts_with(site.root.join("home"))));
        assert!(held.stores.is_empty() && !held.pins(&scratch.join("config")));
        assert!(
            grants
                .write
                .iter()
                .all(|path| !site.engine.starts_with(path))
        );
    }
    let [home, tmp] = ["home", "tmp"].map(|name| site.root.join(name));
    let network = SandboxNetwork::Only(Vec::new());
    let plain = ProjectSandbox::new(&STAND_IN, &scratch, &home, &tmp, network).unwrap();
    let grants = Grants::for_launch(&plain, true).unwrap();
    assert!(!grants.write.contains(&scratch));
}

/// What publishing's git does at the top of its scratch: it moves a finished pack there out of
/// the store's own pack folder and rewrites a settings file through a lock beside it. Nothing
/// beside the scratch is written.
#[test]
fn a_run_in_an_engine_scratch_moves_a_pack_to_its_top_and_writes_nothing_beside_it() {
    let site = site();
    let script = "set -e; echo pack > store.git/objects/pack/tmp_pack; \
                  perl -e 'rename($ARGV[0], $ARGV[1]) or die $!' \
                  store.git/objects/pack/tmp_pack kept-1.pack; \
                  git config --file config row.key value; echo new > new; echo ended; \
                  if echo x > ../made; then echo beside; fi; \
                  if echo x > \"$1/made\"; then echo engine; fi";
    let mut harness = Command::new("/bin/bash");
    harness
        .args(["-c", script, "row"])
        .arg(site.engine.join("beside"))
        .current_dir(site.made.path());
    let helper = helper_beside_engine().unwrap();
    let launch = LinuxSandbox::detect(site.sandbox.clone(), &helper).unwrap();
    let mut wrapped = launch.wrap(&harness).unwrap();
    wrapped.stdin(Stdio::null());
    let ran = kernel_processes::spawn_gate::collected(&mut wrapped).unwrap();
    let said = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "ended\n", "{said}");
    let read = |name: &str| fs::read_to_string(site.made.path().join(name)).unwrap();
    assert_eq!(read("kept-1.pack"), "pack\n");
    assert_eq!(read("config"), "[row]\n\tkey = value\n");
    assert!(!site.engine.join("beside/made").exists());
    assert!(!site.made.path().with_file_name("made").exists());
}
