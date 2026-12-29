use super::{failed, record, rejected};
use rusqlite::Transaction;
use sdk::Refusal;
use sdk::generated::settings::{AnswerDetail, Initiative, Profile};

/// The host record the owner's profile is kept in.
pub(super) const KEY: &str = "settings/profile";

const NAME_BYTES_MAX: usize = 100;
const ROLE_BYTES_MAX: usize = 100;
const BIO_BYTES_MAX: usize = 1000;
const STACK_ITEMS_MAX: usize = 12;
const STACK_ITEM_BYTES_MAX: usize = 40;

/// The saved profile. Input: an open transaction on the host's state. Output: it; an empty
/// one, short replies and ask first, before the first save.
///
/// # Errors
///
/// `owner_profile_unreadable` when a record is kept but does not parse or fails the check, so
/// no page shows it as empty and saves over it; else the store's refusal of the read.
pub(super) fn read(tx: &Transaction<'_>) -> Result<Profile, Refusal> {
    let Some(bytes) = record(tx, KEY).map_err(failed)? else {
        return Ok(Profile {
            name: String::new(),
            role: String::new(),
            bio: String::new(),
            preferred_stack: Vec::new(),
            detail: AnswerDetail::Terse,
            initiative: Initiative::AskFirst,
        });
    };
    serde_json::from_slice::<Profile>(&bytes)
        .ok()
        .filter(|profile| check(profile).is_ok())
        .ok_or_else(|| rejected("owner_profile_unreadable"))
}

/// Checks every field of a typed profile. Input: the profile. Output: Ok, or the code of the
/// first field that is blank, too long, repeated or holds a character that does not show.
pub(super) fn check(profile: &Profile) -> Result<(), &'static str> {
    let line = |text: &str, most| text.len() <= most && shows(text, false);
    if profile.name.trim().is_empty() || !line(&profile.name, NAME_BYTES_MAX) {
        return Err("owner_profile_name");
    }
    if !line(&profile.role, ROLE_BYTES_MAX) {
        return Err("owner_profile_role");
    }
    if profile.bio.len() > BIO_BYTES_MAX || !shows(&profile.bio, true) {
        return Err("owner_profile_bio");
    }
    let stack = &profile.preferred_stack;
    let bad = |(at, item): (usize, &String)| {
        item.trim().is_empty() || !line(item, STACK_ITEM_BYTES_MAX) || stack[..at].contains(item)
    };
    if stack.len() > STACK_ITEMS_MAX || stack.iter().enumerate().any(bad) {
        return Err("owner_profile_stack");
    }
    Ok(())
}

/// Whether every character of a text can be seen. A line break passes where asked; an emoji
/// selector or joiner passes beside the pictures it shapes.
fn shows(text: &str, breaks: bool) -> bool {
    let chars: Vec<char> = text.chars().collect();
    chars.iter().enumerate().all(|(at, &c)| match c {
        '\n' => breaks,
        other => !hidden(other) || shapes(&chars, at),
    })
}

/// Whether the character at a place is an emoji's selector or joiner doing its work.
fn shapes(chars: &[char], at: usize) -> bool {
    let back = |by: usize| at.checked_sub(by).and_then(|at| chars.get(at).copied());
    let after = chars.get(at + 1).copied();
    match chars[at] {
        '\u{fe0e}' | '\u{fe0f}' => {
            back(1).is_some_and(picture)
                && !after.is_some_and(|c| matches!(c, '\u{fe00}'..='\u{fe0f}'))
        }
        '\u{200d}' => {
            let base = match back(1) {
                Some('\u{fe0f}') => back(2),
                other => other,
            };
            base.is_some_and(picture) && after.is_some_and(picture)
        }
        _ => false,
    }
}

/// Whether a character is one an emoji is drawn from.
fn picture(c: char) -> bool {
    matches!(
        c,
        '\u{a9}'
            | '\u{ae}'
            | '\u{203c}'
            | '\u{2049}'
            | '\u{2122}'
            | '\u{2139}'
            | '\u{2194}'..='\u{21aa}'
            | '\u{231a}'..='\u{23ff}'
            | '\u{24c2}'
            | '\u{25aa}'..='\u{27bf}'
            | '\u{2934}'
            | '\u{2935}'
            | '\u{2b05}'..='\u{2b55}'
            | '\u{3030}'
            | '\u{303d}'
            | '\u{3297}'
            | '\u{3299}'
            | '\u{1f000}'..='\u{1faff}'
    )
}

/// Whether a character draws as nothing or reorders what is drawn around it.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}'
                | '\u{34f}'
                | '\u{61c}'
                | '\u{115f}'..='\u{1160}'
                | '\u{17b4}'..='\u{17b5}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fffb}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}
