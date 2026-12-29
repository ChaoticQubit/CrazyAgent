//! Making one empty repository on GitHub, once, and knowing it again after a lost answer.

use alloc::format;
use alloc::string::String;

use sdk::json::{self, Json};
use sdk::net::{self, Method};

use crate::account::{Account, Kernel, number_of, text_of};
use crate::repos::{self, NAME_INVALID, REPLY_INVALID};

/// How far before the request GitHub's clock may say the repository was made.
pub(crate) const MADE_SKEW_MS: u64 = 5 * 60 * 1000;
pub(crate) const NAME_TAKEN: &str = "github_repo_name_taken";
/// A repository of the name is there, and an earlier request of the publish may have made it.
const MAYBE_OURS: &str = "github_repo_maybe_ours";
const REFUSED: &str = "github_repo_create_refused";
const VISIBILITY: &str = "github_repo_visibility_mismatch";
pub(crate) const CHANGED: &str = "github_repo_changed";

/// The repository a publish makes.
pub(crate) struct Wanted<'a> {
    pub(crate) owner: &'a str,
    pub(crate) name: &'a str,
    pub(crate) description: &'a str,
    pub(crate) is_private: bool,
}

/// A repository on GitHub that is the publish's own.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Made {
    pub(crate) full_name: String,
    pub(crate) id: u64,
}

/// Why no repository is known to be made: surely none, or one may be there.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unmade {
    Surely(String),
    Maybe(String),
}

fn surely(code: &str) -> Unmade {
    Unmade::Surely(code.into())
}

impl Wanted<'_> {
    fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// The repository of a reply, when it has the name and the visibility asked for.
    fn made(&self, body: &Json) -> Result<Made, &'static str> {
        let full_name = text_of(body, "full_name");
        let id = number_of(body, "id");
        if !full_name.eq_ignore_ascii_case(&self.full_name())
            || repos::split(&full_name).is_none()
            || id == 0
        {
            return Err(REPLY_INVALID);
        }
        match body.field("private").and_then(Json::as_bool) {
            Some(is_private) if is_private == self.is_private => Ok(Made { full_name, id }),
            Some(_) => Err(VISIBILITY),
            None => Err(REPLY_INVALID),
        }
    }
}

/// The milliseconds since 1970 of a time as GitHub writes it, `2026-12-29T10:00:00Z`, also with
/// a fraction of a second or an offset such as `+02:00`.
pub(crate) fn time_ms(text: &str) -> Option<u64> {
    let (text, rest) = text.split_at_checked(19)?;
    let bytes = text.as_bytes();
    let marks = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if marks.iter().any(|(at, mark)| bytes[*at] != *mark) {
        return None;
    }
    let zone = match rest.strip_prefix('.') {
        Some(rest) => rest.trim_start_matches(|digit: char| digit.is_ascii_digit()),
        None => rest,
    };
    let number = |digits: &[u8]| {
        digits.iter().try_fold(0_u64, |sum, digit| {
            digit
                .is_ascii_digit()
                .then(|| sum * 10 + u64::from(digit - b'0'))
        })
    };
    let part = |from: usize, to: usize| number(bytes.get(from..to)?);
    let offset = match zone.as_bytes() {
        b"Z" => 0,
        [sign @ (b'+' | b'-'), hours @ .., b':', m, n] if hours.len() == 2 => {
            let minutes = i64::try_from(number(hours)? * 60 + number(&[*m, *n])?).ok()?;
            if *sign == b'+' { minutes } else { -minutes }
        }
        _ => return None,
    };
    let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
    let (hour, minute, second) = (part(11, 13)?, part(14, 16)?, part(17, 19)?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (year, month) = match month > 2 {
        true => (year, month - 3),
        false => (year - 1, month + 9),
    };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 1;
    let days = days.checked_sub(719_468)?;
    let minutes = ((days * 24 + hour) * 60 + minute).checked_add_signed(-offset)?;
    Some((minutes * 60 + second) * 1000)
}

fn maybe(code: &str) -> Unmade {
    Unmade::Maybe(code.into())
}

/// Why a name that is in use stops the publish: another has it, or, after a request whose
/// answer was lost, the publish itself may.
fn in_use(tried: Option<u64>) -> Unmade {
    match tried {
        Some(_) => maybe(MAYBE_OURS),
        None => surely(NAME_TAKEN),
    }
}

/// The repository an earlier request of this publish made: the name, visibility and
/// description asked for, no older than that request, and with no branch yet. Inputs: the
/// kernel, what was asked, the repository found and when the first request went out. Output:
/// it, or why not: surely another's when it is older, else maybe the publish's own, which the
/// owner may have changed since.
fn own(
    kernel: &mut dyn Kernel,
    wanted: &Wanted<'_>,
    found: &Json,
    sent_ms: u64,
) -> Result<Made, Unmade> {
    let created_ms = time_ms(&text_of(found, "created_at")).ok_or_else(|| maybe(REPLY_INVALID))?;
    if created_ms < sent_ms.saturating_sub(MADE_SKEW_MS) {
        return Err(surely(NAME_TAKEN));
    }
    let made = wanted.made(found).map_err(|code| match code {
        VISIBILITY => maybe(MAYBE_OURS),
        code => maybe(code),
    })?;
    if text_of(found, "description") != wanted.description {
        return Err(maybe(MAYBE_OURS));
    }
    let path = format!("repos/{}/branches?per_page=1", made.full_name);
    let branches = repos::read(kernel, &path).map_err(Unmade::Maybe)?;
    match branches.length() {
        Some(0) => Ok(made),
        Some(_) => Err(maybe(MAYBE_OURS)),
        None => Err(maybe(REPLY_INVALID)),
    }
}

/// Looks for the repository before it is made. A name that leads elsewhere is in use. Inputs:
/// the kernel, what to make and when an earlier request went out. Output: the publish's own
/// repository, none while the name is free, or why not.
fn found(
    kernel: &mut dyn Kernel,
    wanted: &Wanted<'_>,
    tried: Option<u64>,
) -> Result<Option<Made>, Unmade> {
    let unsure = |code: String| match tried {
        Some(_) => Unmade::Maybe(code),
        None => Unmade::Surely(code),
    };
    let path = format!("repos/{}", wanted.full_name());
    let reply = repos::ask(kernel, Method::Get, &path, None).map_err(unsure)?;
    let found = match reply.status {
        200 => json::read(&reply.body).map_err(|_| unsure(REPLY_INVALID.into()))?,
        404 => return Ok(None),
        301 => return Err(in_use(tried)),
        _ => return Err(unsure(repos::status_code(&reply).into())),
    };
    match tried {
        Some(sent_ms) => own(kernel, wanted, &found, sent_ms).map(Some),
        None => Err(in_use(tried)),
    }
}

/// Makes the repository, empty and with the app's standard settings, or finds the one an
/// earlier request of the same publish made. Inputs: the kernel, the signed in account, what
/// to make and, when a request went out before, its time. Output: the repository, which has
/// the name and visibility asked for, or why there is none.
pub(crate) fn repository(
    kernel: &mut dyn Kernel,
    account: &Account,
    wanted: &Wanted<'_>,
    tried: Option<u64>,
) -> Result<Made, Unmade> {
    if repos::split(&wanted.full_name()).is_none() {
        return Err(surely(NAME_INVALID));
    }
    if let Some(made) = found(kernel, wanted, tried)? {
        return Ok(made);
    }
    let path = match wanted.owner.eq_ignore_ascii_case(&account.login) {
        true => "user/repos".into(),
        false => format!("orgs/{}/repos", wanted.owner),
    };
    let [on, off] = [true, false].map(Json::bool);
    let body = Json::object([
        ("name", Json::text(wanted.name)),
        ("description", Json::text(wanted.description)),
        ("private", Json::bool(wanted.is_private)),
        ("has_issues", on.clone()),
        ("has_wiki", off.clone()),
        ("has_projects", off.clone()),
        ("allow_squash_merge", on.clone()),
        ("allow_merge_commit", off.clone()),
        ("allow_rebase_merge", off.clone()),
        ("delete_branch_on_merge", on),
        ("allow_auto_merge", off.clone()),
        ("auto_init", off),
    ]);
    let reply = repos::ask(kernel, Method::Post, &path, Some(&body)).map_err(|code| {
        match code == repos::NOT_SIGNED_IN && tried.is_none() {
            true => Unmade::Surely(code),
            false => Unmade::Maybe(code),
        }
    })?;
    match reply.status {
        201 => {
            let body = json::read(&reply.body).map_err(|_| Unmade::Maybe(REPLY_INVALID.into()))?;
            wanted
                .made(&body)
                .map_err(|code| Unmade::Maybe(code.into()))
        }
        422 if taken(&reply) => Err(in_use(tried)),
        300..=399 | 400 | 403 | 404 | 422 if !repos::limited(&reply) => Err(surely(REFUSED)),
        401 | 403 | 429 => Err(surely(repos::status_code(&reply))),
        _ => Err(Unmade::Maybe(repos::status_code(&reply).into())),
    }
}

fn taken(reply: &net::Reply) -> bool {
    let body = json::read(&reply.body).unwrap_or_else(|_| Json::null());
    let mut errors = body
        .field("errors")
        .and_then(Json::items)
        .into_iter()
        .flatten();
    errors.any(|error| {
        text_of(error, "field") == "name" && text_of(error, "message").contains("already exists")
    })
}

/// Checks that a made repository is still the one made, with the visibility asked for, right
/// before something is sent to it. Inputs: the kernel, the repository and the visibility.
/// Output: nothing, or a fixed code.
pub(crate) fn still(kernel: &mut dyn Kernel, made: &Made, is_private: bool) -> Result<(), String> {
    let found = repos::read(kernel, &format!("repos/{}", made.full_name))?;
    let same = number_of(&found, "id") == made.id
        && text_of(&found, "full_name").eq_ignore_ascii_case(&made.full_name)
        && found.field("private").and_then(Json::as_bool) == Some(is_private);
    same.then_some(()).ok_or_else(|| CHANGED.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_of_github_reads_as_milliseconds() {
        for (text, seconds) in [
            ("1970-01-01T00:00:00Z", 0),
            ("2000-02-29T12:00:01Z", 951_825_601),
            ("2024-03-01T00:00:00Z", 1_709_251_200),
            ("2026-12-31T23:59:59Z", 1_798_761_599),
            ("2026-12-31T23:59:59.123Z", 1_798_761_599),
            ("2027-01-01T01:59:59.1+02:00", 1_798_761_599),
            ("2026-12-31T18:29:59-05:30", 1_798_761_599),
        ] {
            assert_eq!(time_ms(text), Some(seconds * 1000), "{text}");
        }
        for text in [
            "",
            "2026-12-31",
            "2026-12-31T23:59:59",
            "2026-12-31T23:59:59+02",
            "2026-13-01T00:00:00Z",
            "1969-12-31T23:59:59Z",
        ] {
            assert_eq!(time_ms(text), None, "{text}");
        }
    }
}
