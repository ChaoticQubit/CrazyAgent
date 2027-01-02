use std::fs;
use std::os::unix::fs::symlink;
use std::time::{Duration, Instant};

use kernel_sandbox::profile::seatbelt::git_link;

/// A git link file that a link takes the place of while it is read is refused or read as it was,
/// and what the link names is never read for it.
#[test]
fn a_git_link_that_becomes_a_link_is_never_followed() {
    let folder = tempfile::tempdir().expect("a folder");
    let at = |name: &str| folder.path().join(name);
    fs::write(at("other"), "gitdir: /other\n").expect("the other file");
    fs::write(at(".git"), "gitdir: /kept\n").expect("the git link");
    let end = Instant::now() + Duration::from_secs(2);
    let (mut kept, mut refused) = (0, 0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while Instant::now() < end {
                symlink(at("other"), at("link")).expect("a link");
                fs::rename(at("link"), at(".git")).expect("in its place");
                fs::write(at("plain"), "gitdir: /kept\n").expect("a plain file");
                fs::rename(at("plain"), at(".git")).expect("back in its place");
            }
        });
        while Instant::now() < end {
            match git_link(&at(".git"), "gitdir: ") {
                Ok(target) => {
                    assert_eq!(target, "/kept", "after {kept} plain reads");
                    kept += 1;
                }
                Err(_) => refused += 1,
            }
        }
    });
    assert!(kept > 0 && refused > 0, "{kept} read, {refused} refused");
}
