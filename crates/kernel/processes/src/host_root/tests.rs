use super::*;

fn vars(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
    move |name: &str| {
        pairs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| OsString::from(value))
    }
}

#[test]
fn the_host_data_root_is_the_vendor_folders_host_leaf() {
    #[cfg(target_os = "macos")]
    {
        assert_eq!(
            host_data_root_from(vars(&[("HOME", "/Users/mira")])),
            Some(PathBuf::from(
                "/Users/mira/Library/Application Support/CrazyAgent/host"
            ))
        );
        assert_eq!(host_data_root_from(vars(&[("HOME", "relative")])), None);
    }
    #[cfg(target_os = "linux")]
    {
        assert_eq!(
            host_data_root_from(vars(&[("HOME", "/home/mira")])),
            Some(PathBuf::from("/home/mira/.local/share/crazyagent/host"))
        );
        assert_eq!(
            host_data_root_from(vars(&[("HOME", "/home/mira"), ("XDG_DATA_HOME", "/data")])),
            Some(PathBuf::from("/data/crazyagent/host"))
        );
    }
    #[cfg(target_os = "windows")]
    assert_eq!(
        host_data_root_from(vars(&[("LOCALAPPDATA", "C:\\Users\\mira\\AppData\\Local")])),
        Some(PathBuf::from(
            "C:\\Users\\mira\\AppData\\Local\\CrazyAgent\\host"
        ))
    );
    assert_eq!(host_data_root_from(vars(&[])), None);
}

#[test]
fn the_engine_override_never_moves_the_host_root() {
    #[cfg(unix)]
    {
        let with = host_data_root_from(vars(&[
            ("HOME", "/Users/mira"),
            ("CRAZYAGENT_HOME", "/srv/crazy"),
        ]));
        assert_eq!(with, host_data_root_from(vars(&[("HOME", "/Users/mira")])));
        assert!(with.is_some_and(|root| root.ends_with("host")));
    }
}

#[test]
fn a_base_with_a_climb_refuses() {
    #[cfg(unix)]
    assert_eq!(
        vendor_folders_from(vars(&[("HOME", "/Users/mira/../x")])),
        Err("layout_base_missing")
    );
}
