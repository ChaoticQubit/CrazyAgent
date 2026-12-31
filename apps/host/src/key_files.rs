//! Which files look like a key or a password by their names, so they stay out of what the app
//! copies, commits or hands on.

/// The endings, starts and names of files that hold a key or a password.
const ENDINGS: [&str; 16] = [
    ".asc",
    ".env",
    ".gpg",
    ".jks",
    ".kdbx",
    ".key",
    ".keystore",
    ".p12",
    ".p8",
    ".pem",
    ".pfx",
    ".ppk",
    "_dsa",
    "_ecdsa",
    "_ed25519",
    "_rsa",
];
const STARTS: [&str; 4] = ["id_dsa", "id_ecdsa", "id_ed25519", "id_rsa"];
const NAMES: [&str; 1] = ["auth.json"];

/// What a second copy or a variant of a file has after its name's last dot.
const COPIES: [&str; 12] = [
    "backup",
    "bak",
    "copy",
    "development",
    "local",
    "old",
    "orig",
    "production",
    "pub",
    "save",
    "staging",
    "swp",
];

/// The words that mark a key or a password in any file's name.
const WORDS: [&str; 9] = [
    "apikey",
    "credential",
    "credentials",
    "kubeconfig",
    "password",
    "passwords",
    "secret",
    "secrets",
    "serviceaccount",
];

/// The words that mark one too, but may be what a Markdown file writes about.
const TOPICS: [&str; 4] = ["key", "keys", "token", "tokens"];

/// What a folder is copied for. A Markdown file named by one of [`TOPICS`], as `api-keys.md`, is
/// a help page in a skill's or a hook's folder and stays there. A note's whole text is given to
/// agents, so among notes such a file is left out as any other named like a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyFor {
    Packs,
    Notes,
}

/// Two words that mark a key side by side, as in a service account's file.
const PAIR: [&str; 2] = ["service", "account"];

/// The lower-case words of a name, split at each mark that is no letter or digit and at each
/// capital that starts a word.
fn words(name: &str) -> Vec<String> {
    let marks: Vec<char> = name.chars().collect();
    let mut words = vec![String::new()];
    for (at, &mark) in marks.iter().enumerate() {
        let after_small = at > 0 && !marks[at - 1].is_uppercase();
        let before_small = marks.get(at + 1).is_some_and(|next| next.is_lowercase());
        if !mark.is_alphanumeric() || (mark.is_uppercase() && (after_small || before_small)) {
            words.push(String::new());
        }
        if mark.is_alphanumeric() {
            let word = words.last_mut().expect("one word at least");
            word.extend(mark.to_lowercase());
        }
    }
    words.retain(|word| !word.is_empty());
    words
}

/// A lower-case name without what marks a second copy or a variant of a file at its end.
fn original(name: &str) -> &str {
    let mut name = name.trim_end_matches('~');
    while let Some((before, end)) = name.rsplit_once('.') {
        let numbered = end.bytes().all(|byte| byte.is_ascii_digit());
        if before.is_empty() || !(numbered || COPIES.contains(&end)) {
            break;
        }
        name = before.trim_end_matches('~');
    }
    name
}

/// Whether a file's name is one keys and passwords are kept under, a second copy of such a file
/// included. Input: the name without its folder.
pub(crate) fn is_key_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    let first = original(&lower);
    NAMES.contains(&first)
        || STARTS.iter().any(|start| lower.starts_with(start))
        || ENDINGS.iter().any(|ending| first.ends_with(ending))
}

/// Whether a name is a key file's or holds a word for a key or a password, its words split at
/// its capitals or not. Inputs: the name without its folder and what its folder is copied for.
pub(crate) fn marks_a_key(name: &str, copied: CopyFor) -> bool {
    let lower = name.to_lowercase();
    let help = copied == CopyFor::Packs && lower.ends_with(".md");
    let marks = |word: &str| WORDS.contains(&word) || (!help && TOPICS.contains(&word));
    let parts = words(name);
    is_key_file(name)
        || parts.iter().any(|word| marks(word))
        || lower.split(|mark: char| !mark.is_alphanumeric()).any(marks)
        || parts.windows(2).any(|pair| pair == PAIR)
}

#[cfg(test)]
mod tests {
    use super::{CopyFor, is_key_file, marks_a_key};

    const EACH: [CopyFor; 2] = [CopyFor::Packs, CopyFor::Notes];

    #[test]
    fn a_key_file_is_known_by_its_name_and_so_is_a_copy_of_it() {
        for name in [
            "auth.json",
            "Auth.JSON",
            "auth.json.bak",
            "work_rsa",
            "work_rsa.pub",
            "deploy_ed25519.old",
            "server.pem.bak",
            "server.pem~",
            "tls.key.1",
            "prod.env.local",
            "app.env.production",
            "id_rsa",
            "store.p12.backup.2",
        ] {
            assert!(is_key_file(name), "{name}");
            assert!(
                EACH.iter().all(|&copied| marks_a_key(name, copied)),
                "{name}"
            );
        }
    }

    #[test]
    fn an_ordinary_file_is_no_key_file() {
        for name in [
            "authentication.md",
            "author.json",
            "oauth.json",
            "auth.json.md",
            "sign_rsa.py",
            "app.env.ts",
            "notes.old",
            "release-1.2",
            "keyboard.md",
            "local",
            "pub",
            "",
        ] {
            assert!(!is_key_file(name), "{name}");
            assert!(
                !EACH.iter().any(|&copied| marks_a_key(name, copied)),
                "{name}"
            );
        }
        for name in ["keys.txt", "secrets.md", "passwords.md", "myToken.json"] {
            assert!(
                EACH.iter().all(|&copied| marks_a_key(name, copied)),
                "{name}"
            );
        }
    }

    #[test]
    fn a_markdown_file_that_writes_about_keys_is_left_out_of_notes_alone() {
        for name in [
            "keys.md",
            "api-keys.md",
            "key-rotation.md",
            "token.md",
            "designTokens.MD",
        ] {
            assert!(!is_key_file(name), "{name}");
            assert!(!marks_a_key(name, CopyFor::Packs), "{name}");
            assert!(marks_a_key(name, CopyFor::Notes), "{name}");
        }
    }
}
