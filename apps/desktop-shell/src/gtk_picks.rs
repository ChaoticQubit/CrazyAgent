//! What the Linux folder dialog's answer means, apart from the dialog itself.

use std::path::PathBuf;

use host_client::picker::FAILED;

/// The code of a picked folder whose path is not readable text.
const NAME_UNREADABLE: &str = "folder_name_unreadable";

/// Picks out what opened since a count was taken. Inputs: what was there before and what is there
/// now. Output: what is there now and was not before.
pub fn opened_since<T: PartialEq>(before: &[T], mut now: Vec<T>) -> Vec<T> {
    now.retain(|each| !before.contains(each));
    now
}

/// Reads the folder a dialog answered. Input: its path, none where the dialog named none.
/// Output: the path as text.
///
/// # Errors
///
/// [`NAME_UNREADABLE`] for a path that is no text, [`FAILED`] for no path.
pub fn picked_folder(path: Option<PathBuf>) -> Result<Option<String>, &'static str> {
    let path = path.ok_or(FAILED)?.into_os_string().into_string();
    path.map(Some).map_err(|_| NAME_UNREADABLE)
}

#[cfg(all(test, unix))]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    use super::*;

    #[test]
    fn only_what_was_not_there_before_counts_as_opened() {
        assert_eq!(opened_since(&["other"], vec!["other", "ours"]), ["ours"]);
        assert_eq!(opened_since(&[], vec!["ours"]), ["ours"]);
        assert_eq!(opened_since(&["other"], vec!["other"]), [""; 0]);
    }

    #[test]
    fn a_picked_folder_that_is_no_text_has_a_code_of_its_own() {
        let path = PathBuf::from(OsString::from_vec(b"/home/o/caf\xe9".to_vec()));
        assert_eq!(picked_folder(Some(path)), Err(NAME_UNREADABLE));
        assert_eq!(NAME_UNREADABLE, "folder_name_unreadable");
        assert_eq!(picked_folder(None), Err(FAILED));
        let plain = PathBuf::from("/home/o/café");
        assert_eq!(
            picked_folder(Some(plain)),
            Ok(Some("/home/o/café".to_owned()))
        );
    }
}
