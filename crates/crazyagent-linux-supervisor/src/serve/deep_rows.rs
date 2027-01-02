use super::*;

const FOLDER: OFlags = OFlags::PATH.union(OFlags::DIRECTORY).union(OFlags::CLOEXEC);

/// A folder of this row's own and the last of the folders made in it, one in the other, which are
/// removed again when it drops.
pub(super) struct Deep {
    pub(super) top: PathBuf,
    pub(super) last: OwnedFd,
}

impl Deep {
    /// Inputs: a name for the folder and how many folders below the root the last one is to lie.
    pub(super) fn new(name: &str, depth: usize) -> Self {
        let made = format!("crazyagent-{name}-{}", std::process::id());
        let top = std::env::temp_dir().canonicalize().unwrap().join(made);
        std::fs::create_dir(&top).unwrap();
        let mut last = rustix::fs::openat(CWD, &top, FOLDER, Mode::empty()).unwrap();
        for _ in top.components().count() - 1..depth {
            rustix::fs::mkdirat(&last, "d", Mode::RWXU).unwrap();
            last = rustix::fs::openat(&last, "d", FOLDER, Mode::empty()).unwrap();
        }
        Self { top, last }
    }
}

impl Drop for Deep {
    fn drop(&mut self) {
        while let Ok(above) = rustix::fs::openat(&self.last, "..", FOLDER, Mode::empty()) {
            if rustix::fs::unlinkat(&above, "d", AtFlags::REMOVEDIR).is_err() {
                break;
            }
            self.last = above;
        }
        let _ = std::fs::remove_dir_all(&self.top);
    }
}

#[test]
fn a_folder_as_deep_as_a_path_may_name_is_known_with_all_above_it() {
    let deep = Deep::new("deep-known", FOLDER_DEPTH_MAX);
    std::fs::write(deep.top.join("held"), "").unwrap();
    let held = node_at_path(&deep.top.join("held")).unwrap();
    let node = node_at_path(&deep.top).unwrap().unwrap();
    let root = node_at_path(Path::new("/")).unwrap().unwrap();
    let levels = FOLDER_DEPTH_MAX + 1 - deep.top.components().count();
    let last = deep.last.as_fd();
    let asked = std::time::Instant::now();
    let chain = chain_of(last).unwrap();
    println!("{} folders took {:?}", chain.len(), asked.elapsed());
    assert_eq!(chain.len(), FOLDER_DEPTH_MAX + 1);
    assert_eq!((chain[levels], chain[FOLDER_DEPTH_MAX]), (node, root));
    let seen = |name: &str| seen_above(last, levels, OsStr::new(name));
    assert_eq!(seen("held"), Ok(held));
    assert_eq!(seen("none"), Ok(None));
    let second = seen_above(last, levels - 1, OsStr::new("d"));
    assert_eq!(second, Ok(Some(chain[levels - 2])));
}

#[test]
fn a_folder_past_the_bound_is_refused() {
    let deep = Deep::new("deep-refused", FOLDER_DEPTH_MAX + 1);
    assert_eq!(chain_of(deep.last.as_fd()), Err(Errno::LOOP));
}
