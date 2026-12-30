use super::*;

#[cfg(target_os = "macos")]
mod confined;
#[cfg(target_os = "macos")]
pub(crate) use confined::Desk;

const GIT: &str = "/usr/bin/git";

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
