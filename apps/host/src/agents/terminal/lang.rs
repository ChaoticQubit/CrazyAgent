use std::ffi::{OsStr, OsString};
use std::process::{Command, Stdio};

/// The language of a shell whose owner has none this system can show in UTF-8.
const UTF8: &str = "C.UTF-8";

/// The program that tells how a language is written.
const LOCALE: &str = "/usr/bin/locale";

/// The longest name of a language that is looked up.
const NAME_BYTES_MAX: usize = 64;

/// The `LANG` of a project's shell on this computer, from the owner's `LANG`.
#[cfg(target_os = "linux")]
pub(super) fn of_shell() -> String {
    chosen(std::env::var_os("LANG").as_deref(), is_utf8)
}

/// The `LANG` of a project's shell: the owner's when it is a plain name of a language that this
/// system has and writes in UTF-8, else [`UTF8`]. Inputs: the owner's and whether the system writes
/// one in UTF-8.
fn chosen(owners: Option<&OsStr>, utf8: impl Fn(&str) -> bool) -> String {
    let owners = owners.and_then(OsStr::to_str);
    let plain = |name: &&str| {
        let inside = |byte: u8| byte.is_ascii_alphanumeric() || b"_-.@".contains(&byte);
        name.len() <= NAME_BYTES_MAX
            && name.starts_with(|first: char| first.is_ascii_alphabetic())
            && name.bytes().all(inside)
    };
    let kept = owners.filter(plain).filter(|name| utf8(name));
    kept.unwrap_or(UTF8).to_owned()
}

/// Whether this system has a language and writes it in UTF-8. Input: its name.
fn is_utf8(name: &str) -> bool {
    let mut asked = Command::new(LOCALE);
    asked
        .arg("charmap")
        .env_clear()
        .env("LC_ALL", OsString::from(name))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    kernel_processes::spawn_gate::output(&mut asked)
        .is_ok_and(|told| told.status.success() && told.stdout.trim_ascii() == b"UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_keeps_the_owners_language_only_where_it_is_written_in_utf_8() {
        let has = |name: &str| ["de_DE.UTF-8", "ca_ES@valencia", "C.UTF-8"].contains(&name);
        let of = |owners: &str| chosen(Some(OsStr::new(owners)), has);
        assert_eq!(of("de_DE.UTF-8"), "de_DE.UTF-8");
        assert_eq!(of("ca_ES@valencia"), "ca_ES@valencia");
        for other in ["", "C", "POSIX", "de_DE", "fr_FR.UTF-8"] {
            assert_eq!(of(other), "C.UTF-8", "{other}");
        }
        assert_eq!(chosen(None, has), "C.UTF-8");
    }

    #[test]
    fn a_name_that_is_no_plain_language_is_never_looked_up() {
        let long = "a".repeat(NAME_BYTES_MAX + 1);
        for odd in [
            "/tmp/x",
            "../x.UTF-8",
            "-v",
            "a b",
            "a\nb",
            "é.UTF-8",
            &long,
        ] {
            let asked = |name: &str| panic!("{name} was looked up");
            assert_eq!(chosen(Some(OsStr::new(odd)), asked), "C.UTF-8");
        }
    }

    #[test]
    fn this_system_tells_which_language_it_writes_in_utf_8() {
        assert!(!is_utf8("C"));
        assert!(!is_utf8("xx_XX.UTF-8"), "it has no such language");
        let has = is_utf8("C.UTF-8") || is_utf8("en_US.UTF-8");
        assert!(has, "it writes none in UTF-8");
    }
}
