use super::{failed, record};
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
/// one, short replies and ask first, before the first save or when the record cannot be read.
pub(super) fn read(tx: &Transaction<'_>) -> Result<Profile, Refusal> {
    let saved = record(tx, KEY).map_err(failed)?;
    let saved = saved.and_then(|bytes| serde_json::from_slice::<Profile>(&bytes).ok());
    Ok(saved
        .filter(|profile| check(profile).is_ok())
        .unwrap_or_else(|| Profile {
            name: String::new(),
            role: String::new(),
            bio: String::new(),
            preferred_stack: Vec::new(),
            detail: AnswerDetail::Terse,
            initiative: Initiative::AskFirst,
        }))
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
    let picture = |at: Option<&char>| {
        at.is_some_and(|&c| {
            matches!(c, '\u{2000}'..='\u{2bff}' | '\u{1f000}'..='\u{1faff}') && !hidden(c)
        })
    };
    chars.iter().enumerate().all(|(at, &c)| {
        let before = at.checked_sub(1).and_then(|at| chars.get(at));
        match c {
            '\n' => breaks,
            '\u{fe0f}' => picture(before),
            '\u{200d}' => {
                let shaped = picture(before) || before == Some(&'\u{fe0f}');
                shaped && picture(chars.get(at + 1))
            }
            other => !hidden(other),
        }
    })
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
