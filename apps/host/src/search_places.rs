use kernel_processes::finding::{FindingSeed, Places};

use crate::layout::{HostLayout, host_finding_seed};

/// The variable in which a test names the folders its host searches, as a PATH value. No
/// release build reads it.
#[cfg(any(test, all(feature = "test-support", debug_assertions)))]
const TEST_SEARCH: &str = "CRAZYAGENT_TEST_SEARCH";

/// Whether this build's host searches only the folders a test names, and asks no login shell:
/// a unit test, or a debug build with `test-support`.
pub(crate) const NARROWED: bool = cfg!(any(test, all(feature = "test-support", debug_assertions)));

/// Where this host looks for programs. Input: the layout. Output: the places.
pub(crate) fn places(layout: &HostLayout) -> Places {
    places_over(layout, host_finding_seed(layout))
}

#[cfg(not(any(test, all(feature = "test-support", debug_assertions))))]
fn places_over(layout: &HostLayout, seed: FindingSeed) -> Places {
    Places::from_environment(Some(layout.state_root()), seed)
}

#[cfg(any(test, all(feature = "test-support", debug_assertions)))]
fn places_over(_layout: &HostLayout, seed: FindingSeed) -> Places {
    named(std::env::var_os(TEST_SEARCH), seed)
}

/// Places holding the named folders and no other, none when nothing is named. Inputs: the
/// folders as a PATH value and the seed. Output: the places.
#[cfg(any(test, all(feature = "test-support", debug_assertions)))]
fn named(folders: Option<std::ffi::OsString>, seed: FindingSeed) -> Places {
    let folders = folders
        .map(|folders| std::env::split_paths(&folders).collect())
        .unwrap_or_default();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    Places::new(folders, home, seed)
}

#[cfg(all(test, unix))]
mod tests {
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    use kernel_processes::finding;

    use super::*;
    use crate::layout::LayoutScope;

    const STAND_IN: &str = "ptest-real-agent";
    static SYSTEM_ROOT: OnceLock<PathBuf> = OnceLock::new();

    #[test]
    fn a_test_host_searches_no_system_folder_it_was_not_given() {
        let temp = tempfile::tempdir().expect("a folder");
        let root = temp.path().canonicalize().expect("real");
        let system = SYSTEM_ROOT.get_or_init(|| root.clone());
        let folder = system.join("opt/homebrew/bin");
        fs::create_dir_all(&folder).expect("a system folder");
        let program = folder.join(STAND_IN);
        fs::write(&program, "#!/bin/sh\n: > \"$0.ran\"\n").expect("a stand-in");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
        let env = [
            ("HOME", OsString::from(root.join("home"))),
            ("LOCALAPPDATA", OsString::from(root.join("data"))),
        ];
        let layout = HostLayout::from_env(|name| {
            env.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.clone())
        })
        .expect("the fixture layout");
        layout.prepare().expect("prepared");
        let _scope = LayoutScope::enter(&layout);
        let mut seed = host_finding_seed(&layout);
        seed.hooks.gate_root = || SYSTEM_ROOT.get().cloned();

        let places = places_over(&layout, seed);

        let searched: Vec<_> = places
            .folders()
            .iter()
            .filter(|folder| folder.starts_with(system) || folder.starts_with("/opt/homebrew"))
            .collect();
        assert_eq!(searched, Vec::<&PathBuf>::new());
        assert!(finding::resolve(STAND_IN, &places).is_err());

        let places = named(Some(folder.into()), host_finding_seed(&layout));

        let found = finding::resolve(STAND_IN, &places).expect("the named folder is searched");
        assert_eq!(found.program, program);
        assert!(places.folders().len() == 1);
    }
}
