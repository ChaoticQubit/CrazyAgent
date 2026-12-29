use crate::StorageError;
use crate::state_log::error;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::Serialize;
use ui::hidden_text;

#[cfg(test)]
mod tests;

/// The most bytes of one question's text.
pub const QUESTION_BYTES_MAX: usize = 2048;
/// The most options a choice question offers.
pub const OPTIONS_MAX: usize = 6;
/// The fewest options a choice question offers.
pub const OPTIONS_MIN: usize = 2;
/// The most bytes of one option, a single line.
pub const OPTION_BYTES_MAX: usize = 200;
/// The most bytes of the recommended answer, a single line.
pub const RECOMMENDED_BYTES_MAX: usize = 200;
/// The most bytes of the context an asker gives with a question.
pub const CONTEXT_BYTES_MAX: usize = 4096;
/// The most bytes of one stored answer.
pub const ANSWER_BYTES_MAX: usize = 4096;
/// The most bytes of the asker's name stored and sent with a question.
pub const ASKER_NAME_BYTES_MAX: usize = 512;
/// The most bytes of an ask's idempotency key.
pub const KEY_BYTES_MAX: usize = 128;
/// The most questions of one asker that wait for the owner in one project.
pub const PENDING_PER_ASKER_MAX: i64 = 8;
/// The most questions of one project that wait for the owner at once.
pub const PENDING_PER_PROJECT_MAX: i64 = 64;
/// How many questions one project keeps; the oldest settled ones are pruned first.
pub const KEPT_PER_PROJECT_MAX: i64 = 1024;
/// The most questions one page, or one bulk dismissal, holds.
pub const LISTED_MAX: usize = 50;
/// The most bytes of JSON the questions of one page hold, so a page fits one owner frame.
pub const LISTED_BYTES_MAX: usize = 48 * 1024;
/// The most projects the pending counts list over all their pages.
pub const COUNTED_PROJECTS_MAX: i64 = 256;
/// The most projects one page of pending counts holds.
pub const COUNT_PAGE_MAX: usize = 64;
/// The start of the asker name the host stamps on a workflow run's question. Such a single or
/// multi question may carry no recommended option, since a graph names none.
pub const WORKFLOW_ASKER_PREFIX: &str = "workflow:";

/// The asker prefix of one agent working alone; the agent's id follows it.
pub const AGENT_ASKER_PREFIX: &str = "agent:";

const STORED_BYTES_MAX: usize = QUESTION_BYTES_MAX
    + OPTIONS_MAX * OPTION_BYTES_MAX
    + RECOMMENDED_BYTES_MAX
    + CONTEXT_BYTES_MAX
    + ANSWER_BYTES_MAX
    + ASKER_NAME_BYTES_MAX
    + 256;
const JSON_ESCAPE_FACTOR: usize = 2;
const QUESTION_JSON_BYTES_MAX: usize = JSON_ESCAPE_FACTOR * STORED_BYTES_MAX + 1024;
const ID_MAX: u64 = (1 << 62) - 1;

const _: () = assert!(QUESTION_JSON_BYTES_MAX <= LISTED_BYTES_MAX);
const _: () = assert!(PENDING_PER_ASKER_MAX < PENDING_PER_PROJECT_MAX);
const _: () = assert!(PENDING_PER_PROJECT_MAX < KEPT_PER_PROJECT_MAX);
const _: () = assert!(OPTIONS_MIN <= OPTIONS_MAX);
const _: () = assert!(OPTIONS_MAX <= u8::MAX as usize);
const _: () = assert!(COUNT_PAGE_MAX as i64 <= COUNTED_PROJECTS_MAX);
const _: () = assert!(LISTED_BYTES_MAX + 4096 <= 64 * 1024);

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS questions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project TEXT NOT NULL CHECK(length(CAST(project AS BLOB)) BETWEEN 1 AND 128),
    key TEXT NOT NULL CHECK(length(CAST(key AS BLOB)) BETWEEN 1 AND 128),
    asker TEXT NOT NULL CHECK(length(CAST(asker AS BLOB)) BETWEEN 1 AND 512),
    question TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('single','multi','text')),
    options_json TEXT NOT NULL,
    recommended TEXT,
    context TEXT,
    status TEXT NOT NULL CHECK(status IN ('pending','answered','dismissed','answered_in_terminal')),
    version INTEGER NOT NULL CHECK(version >= 1),
    answer TEXT,
    created_ms INTEGER NOT NULL CHECK(created_ms >= 0),
    settled_ms INTEGER CHECK(settled_ms IS NULL OR settled_ms >= 0),
    closed_by TEXT CHECK(closed_by IS NULL OR closed_by IN ('asker','replaced','run_ended'))
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS questions_pending_key ON questions(project, asker, key) WHERE status = 'pending';
CREATE INDEX IF NOT EXISTS questions_status ON questions(project, status, id);
CREATE INDEX IF NOT EXISTS questions_asker ON questions(project, asker, status);";

const COLUMNS: &str = "id, project, asker, question, kind, options_json, recommended, context, \
    status, version, answer, created_ms, settled_ms, closed_by";

/// How a question is answered: one pick, several picks, or free text only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Single,
    Multi,
    Text,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Single => "single",
            Kind::Multi => "multi",
            Kind::Text => "text",
        }
    }

    fn parse(text: &str) -> Option<Kind> {
        match text {
            "single" => Some(Kind::Single),
            "multi" => Some(Kind::Multi),
            "text" => Some(Kind::Text),
            _ => None,
        }
    }
}

/// Where a question stands. `AnsweredInTerminal` is stored and read back but no call here
/// sets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Answered,
    Dismissed,
    AnsweredInTerminal,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Answered => "answered",
            Status::Dismissed => "dismissed",
            Status::AnsweredInTerminal => "answered_in_terminal",
        }
    }

    fn parse(text: &str) -> Option<Status> {
        match text {
            "pending" => Some(Status::Pending),
            "answered" => Some(Status::Answered),
            "dismissed" => Some(Status::Dismissed),
            "answered_in_terminal" => Some(Status::AnsweredInTerminal),
            _ => None,
        }
    }
}

/// Who closed a question that the owner neither answered nor dismissed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosedBy {
    Asker,
    Replaced,
    RunEnded,
}

impl ClosedBy {
    fn as_str(self) -> &'static str {
        match self {
            ClosedBy::Asker => "asker",
            ClosedBy::Replaced => "replaced",
            ClosedBy::RunEnded => "run_ended",
        }
    }

    fn parse(text: &str) -> Option<ClosedBy> {
        match text {
            "asker" => Some(ClosedBy::Asker),
            "replaced" => Some(ClosedBy::Replaced),
            "run_ended" => Some(ClosedBy::RunEnded),
            _ => None,
        }
    }
}

/// How a settling write ended: recorded, or refused because the question was settled or
/// changed since the writer read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settlement {
    Settled,
    Stale,
}

/// How a pending question settles: the owner's answer text, the owner's dismissal, or a
/// close by someone else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum How {
    Answer(String),
    Dismiss,
    Close(ClosedBy),
}

/// One question to ask: the project, the idempotency key, and the texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewQuestion {
    pub project: String,
    pub key: String,
    pub question: String,
    pub kind: Kind,
    pub options: Vec<String>,
    pub recommended: Option<String>,
    pub context: Option<String>,
}

/// One stored question as a page lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    pub id: u64,
    pub project: String,
    pub asker: String,
    pub question: String,
    pub kind: Kind,
    pub options: Vec<String>,
    pub recommended: Option<String>,
    pub context: Option<String>,
    pub status: Status,
    pub version: u64,
    pub answer: Option<String>,
    pub created: u64,
    pub settled: Option<u64>,
    pub closed_by: Option<ClosedBy>,
}

/// One page of a project's questions and the cursor of the next, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub items: Vec<Question>,
    pub next: Option<u64>,
}

/// The questions waiting in one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCount {
    pub project: String,
    pub pending: u32,
}

/// One page of pending counts and the project to pass back for the next, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountPage {
    pub counts: Vec<PendingCount>,
    pub next: Option<String>,
}

/// What a bulk dismissal did to each id: settled, already changed, or refused with a code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dismissed {
    pub settled: Vec<u64>,
    pub stale: Vec<u64>,
    pub refused: Vec<(u64, String)>,
}

fn invalid() -> StorageError {
    error("questions_ask_invalid")
}

fn column(id: u64) -> i64 {
    assert!(
        id <= i64::MAX as u64,
        "an id past the signed range reaches no row"
    );
    id as i64
}

fn unsigned(value: i64) -> Result<u64, StorageError> {
    u64::try_from(value).map_err(error)
}

fn plain(text: &str, max: usize, multiline: bool) -> Option<String> {
    let text = text.trim();
    let allowed = |c: char| !c.is_control() || (multiline && (c == '\n' || c == '\t'));
    (!text.is_empty() && text.len() <= max && text.chars().all(allowed)).then(|| text.to_owned())
}

fn check_asker(asker: &str) -> Result<(), StorageError> {
    let one_line = asker.trim() == asker
        && !asker.is_empty()
        && asker.len() <= ASKER_NAME_BYTES_MAX
        && !asker.chars().any(char::is_control)
        && !hidden_text(asker);
    if one_line { Ok(()) } else { Err(invalid()) }
}

struct Checked {
    question: String,
    options: Vec<String>,
    recommended: Option<String>,
    context: Option<String>,
}

fn check_ask(asker: &str, new: &NewQuestion) -> Result<Checked, StorageError> {
    check_asker(asker)?;
    if new.key.is_empty() || new.key.len() > KEY_BYTES_MAX {
        return Err(invalid());
    }
    if kernel_common::names::validate_identity(&new.project).is_err() {
        return Err(invalid());
    }
    if [
        Some(&new.question),
        new.recommended.as_ref(),
        new.context.as_ref(),
    ]
    .into_iter()
    .flatten()
    .chain(&new.options)
    .any(|text| hidden_text(text))
    {
        return Err(error("questions_text_invalid"));
    }
    if new.options.len() > OPTIONS_MAX {
        return Err(invalid());
    }
    let options = new
        .options
        .iter()
        .map(|option| plain(option, OPTION_BYTES_MAX, false))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(invalid)?;
    let mut distinct = options.clone();
    distinct.sort_unstable();
    distinct.dedup();
    if distinct.len() != options.len() {
        return Err(invalid());
    }
    let recommended = match &new.recommended {
        None => None,
        Some(text) => {
            let text = plain(text, RECOMMENDED_BYTES_MAX, false).ok_or_else(invalid)?;
            if !options.is_empty() && !options.contains(&text) {
                return Err(invalid());
            }
            Some(text)
        }
    };
    let fits = match new.kind {
        Kind::Text => options.is_empty(),
        Kind::Single | Kind::Multi => {
            options.len() >= OPTIONS_MIN
                && (recommended.is_some() || asker.starts_with(WORKFLOW_ASKER_PREFIX))
        }
    };
    if !fits {
        return Err(invalid());
    }
    let context = match &new.context {
        None => None,
        Some(text) => Some(plain(text, CONTEXT_BYTES_MAX, true).ok_or_else(invalid)?),
    };
    let question = plain(&new.question, QUESTION_BYTES_MAX, true).ok_or_else(invalid)?;
    Ok(Checked {
        question,
        options,
        recommended,
        context,
    })
}

/// Creates the `questions` table and its indexes when the store has none.
///
/// # Errors
///
/// Returns the store's refusal.
pub fn initialize(db: &Connection) -> Result<(), StorageError> {
    db.execute_batch(SCHEMA).map_err(error)
}

/// Counts the questions of one project that wait for the owner.
///
/// # Errors
///
/// Returns the store's refusal.
pub fn pending_count(db: &Connection, project: &str) -> Result<u32, StorageError> {
    let count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM questions WHERE project = ?1 AND status = 'pending'",
            [project],
            |row| row.get(0),
        )
        .map_err(error)?;
    assert!(count >= 0, "a count is never negative");
    u32::try_from(count).map_err(error)
}

/// Asks one question inside the caller's transaction. A pending question of the same
/// project, asker and key is returned instead of a new one. Every text is stored trimmed.
/// Inputs: the transaction, the asker's stored name (one visible line without padding), the
/// question and the clock in milliseconds. Output: the question id.
///
/// # Errors
///
/// `questions_text_invalid` for a text with hidden characters,
/// `questions_ask_invalid` for a text, key, project or asker out of bounds,
/// `questions_asker_full` at 8 pending questions of the asker in the project,
/// `questions_full` at 64 pending in the project, or the store's refusal.
pub fn ask(
    tx: &Transaction<'_>,
    asker: &str,
    new: &NewQuestion,
    now_ms: u64,
) -> Result<u64, StorageError> {
    let checked = check_ask(asker, new)?;
    let same: Option<i64> = tx
        .query_row(
            "SELECT id FROM questions WHERE project = ?1 AND asker = ?2 AND key = ?3 \
             AND status = 'pending'",
            params![new.project, asker, new.key],
            |row| row.get(0),
        )
        .optional()
        .map_err(error)?;
    if let Some(same) = same {
        return unsigned(same);
    }
    let mine: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM questions WHERE project = ?1 AND asker = ?2 AND status = 'pending'",
            params![new.project, asker],
            |row| row.get(0),
        )
        .map_err(error)?;
    if mine >= PENDING_PER_ASKER_MAX {
        return Err(error("questions_asker_full"));
    }
    if i64::from(pending_count(tx, &new.project)?) >= PENDING_PER_PROJECT_MAX {
        return Err(error("questions_full"));
    }
    assert!(
        new.kind != Kind::Text || checked.options.is_empty(),
        "a text question never has options"
    );
    let now = i64::try_from(now_ms).map_err(|_| invalid())?;
    let written = tx
        .execute(
            "INSERT INTO questions(project, key, asker, question, kind, options_json, \
             recommended, context, status, version, created_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', 1, ?9)",
            params![
                new.project,
                new.key,
                asker,
                checked.question,
                new.kind.as_str(),
                serde_json::to_string(&checked.options).map_err(error)?,
                checked.recommended,
                checked.context,
                now
            ],
        )
        .map_err(error)?;
    assert_eq!(written, 1, "an ask inserts one row");
    let id = unsigned(tx.last_insert_rowid())?;
    assert!(id > 0 && id <= ID_MAX, "an id fits a page cursor");
    prune(tx, &new.project)?;
    Ok(id)
}

fn prune(tx: &Transaction<'_>, project: &str) -> Result<(), StorageError> {
    let keep = KEPT_PER_PROJECT_MAX - i64::from(pending_count(tx, project)?);
    assert!(keep >= KEPT_PER_PROJECT_MAX - PENDING_PER_PROJECT_MAX);
    tx.execute(
        "DELETE FROM questions WHERE id IN (SELECT id FROM questions \
         WHERE project = ?1 AND status != 'pending' ORDER BY id DESC LIMIT -1 OFFSET ?2)",
        params![project, keep],
    )
    .map_err(error)?;
    Ok(())
}

/// Settles one pending question once, inside the caller's transaction: the write names the
/// version the writer read and changes the row only while that version and the pending
/// status still hold. Inputs: the transaction, the id, the version read, how it settles and
/// the clock in milliseconds. Output: Settled, or Stale when the question was settled or
/// changed since.
///
/// # Errors
///
/// `questions_not_found` for an id with no row, `questions_text_invalid` for an answer with
/// hidden characters, `questions_answer_invalid` for an answer that is blank or over 4096
/// bytes, or the store's refusal. An answer is stored trimmed.
pub fn settle(
    tx: &Transaction<'_>,
    id: u64,
    version: u64,
    how: How,
    now_ms: u64,
) -> Result<Settlement, StorageError> {
    let answer_text = match &how {
        How::Answer(text) => {
            if hidden_text(text) {
                return Err(error("questions_text_invalid"));
            }
            Some(
                plain(text, ANSWER_BYTES_MAX, true)
                    .ok_or_else(|| error("questions_answer_invalid"))?,
            )
        }
        How::Dismiss | How::Close(_) => None,
    };
    let Ok(row_id) = i64::try_from(id) else {
        return Err(error("questions_not_found"));
    };
    let known: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM questions WHERE id = ?1)",
            [row_id],
            |row| row.get(0),
        )
        .map_err(error)?;
    if !known {
        return Err(error("questions_not_found"));
    }
    let Ok(version) = i64::try_from(version) else {
        return Ok(Settlement::Stale);
    };
    let (status, answer, closed_by) = match &how {
        How::Answer(_) => (Status::Answered, answer_text.as_deref(), None),
        How::Dismiss => (Status::Dismissed, None, None),
        How::Close(by) => (Status::Dismissed, None, Some(by.as_str())),
    };
    let now = i64::try_from(now_ms).map_err(error)?;
    let written = tx
        .execute(
            "UPDATE questions SET status = ?3, answer = ?4, closed_by = ?5, settled_ms = ?6, \
             version = version + 1 WHERE id = ?1 AND version = ?2 AND status = 'pending'",
            params![row_id, version, status.as_str(), answer, closed_by, now],
        )
        .map_err(error)?;
    assert!(
        written <= 1,
        "a settle changes at most the one row it names"
    );
    Ok(if written == 1 {
        Settlement::Settled
    } else {
        Settlement::Stale
    })
}

/// Dismisses up to 50 questions the owner picked at once, each as `settle` does with
/// `How::Dismiss`; an id with no row is refused alone. Inputs: the transaction, each id with
/// the version read and the clock in milliseconds. Output: what happened to each id.
///
/// # Errors
///
/// `questions_bulk_invalid` for an empty list or one over 50, or the store's refusal.
pub fn dismiss_many(
    tx: &Transaction<'_>,
    items: &[(u64, u64)],
    now_ms: u64,
) -> Result<Dismissed, StorageError> {
    if items.is_empty() || items.len() > LISTED_MAX {
        return Err(error("questions_bulk_invalid"));
    }
    let mut told = Dismissed::default();
    for &(id, version) in items {
        match settle(tx, id, version, How::Dismiss, now_ms) {
            Ok(Settlement::Settled) => told.settled.push(id),
            Ok(Settlement::Stale) => told.stale.push(id),
            Err(refusal) if refusal.0 == "questions_not_found" => {
                told.refused.push((id, refusal.0));
            }
            Err(refusal) => return Err(refusal),
        }
    }
    let all = told.settled.len() + told.stale.len() + told.refused.len();
    assert_eq!(all, items.len(), "every id is told once");
    Ok(told)
}

fn question_from(row: &Row<'_>) -> Result<Question, StorageError> {
    let get = |index: usize| row.get::<_, String>(index).map_err(error);
    let kind = Kind::parse(&get(4)?).ok_or_else(|| error("questions_row_invalid"))?;
    let status = Status::parse(&get(8)?).ok_or_else(|| error("questions_row_invalid"))?;
    let closed_by = row
        .get::<_, Option<String>>(13)
        .map_err(error)?
        .map(|text| ClosedBy::parse(&text).ok_or_else(|| error("questions_row_invalid")))
        .transpose()?;
    Ok(Question {
        id: unsigned(row.get(0).map_err(error)?)?,
        project: get(1)?,
        asker: get(2)?,
        question: get(3)?,
        kind,
        options: serde_json::from_str(&get(5)?).map_err(error)?,
        recommended: row.get(6).map_err(error)?,
        context: row.get(7).map_err(error)?,
        status,
        version: unsigned(row.get(9).map_err(error)?)?,
        answer: row.get(10).map_err(error)?,
        created: unsigned(row.get(11).map_err(error)?)?,
        settled: row
            .get::<_, Option<i64>>(12)
            .map_err(error)?
            .map(unsigned)
            .transpose()?,
        closed_by,
    })
}

/// One read snapshot: a transaction of its own when the connection has none open, else
/// nothing, since the caller's transaction already is the snapshot. Input: the connection.
/// Output: the transaction to hold while reading, or the store's refusal.
fn snapshot(db: &Connection) -> Result<Option<Transaction<'_>>, StorageError> {
    db.is_autocommit()
        .then(|| db.unchecked_transaction())
        .transpose()
        .map_err(error)
}

/// Every pending question whose asker starts with a prefix. Inputs: the database and the
/// prefix. Output: each number with its asker, or the store's refusal.
pub fn pending_of(db: &Connection, prefix: &str) -> Result<Vec<(u64, String)>, StorageError> {
    let mut statement = db
        .prepare(
            "SELECT id, asker FROM questions WHERE status = 'pending' \
             AND substr(asker, 1, length(?1)) = ?1 ORDER BY id",
        )
        .map_err(error)?;
    let rows = statement
        .query_map(params![prefix], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(error)?;
    let mut found = Vec::new();
    for row in rows {
        let (id, asker) = row.map_err(error)?;
        found.push((unsigned(id)?, asker));
    }
    Ok(found)
}

/// The question with an id and the key it was asked under, or none.
///
/// # Errors
///
/// The store's failure, or `questions_row_invalid`.
pub fn find(db: &Connection, id: u64) -> Result<Option<(Question, String)>, StorageError> {
    let Ok(row_id) = i64::try_from(id) else {
        return Ok(None);
    };
    let mut statement = db
        .prepare_cached(&format!(
            "SELECT {COLUMNS}, key FROM questions WHERE id = ?1"
        ))
        .map_err(error)?;
    let mut rows = statement.query([row_id]).map_err(error)?;
    let Some(row) = rows.next().map_err(error)? else {
        return Ok(None);
    };
    let question = question_from(row)?;
    let key = row.get("key").map_err(error)?;
    Ok(Some((question, key)))
}

fn select(
    db: &Connection,
    sql: &str,
    values: &[&dyn rusqlite::ToSql],
) -> Result<Vec<Question>, StorageError> {
    let mut statement = db.prepare_cached(sql).map_err(error)?;
    let mut rows = statement.query(values).map_err(error)?;
    let mut found = Vec::new();
    while let Some(row) = rows.next().map_err(error)? {
        found.push(question_from(row)?);
    }
    Ok(found)
}

/// Reads one question by id.
///
/// # Errors
///
/// Returns the store's refusal, or `questions_row_invalid` for a stored value it cannot
/// read.
pub fn read(db: &Connection, id: u64) -> Result<Option<Question>, StorageError> {
    let Ok(row_id) = i64::try_from(id) else {
        return Ok(None);
    };
    let mut found = select(
        db,
        &format!("SELECT {COLUMNS} FROM questions WHERE id = ?1"),
        &[&row_id],
    )?;
    assert!(found.len() <= 1, "an id names one row");
    Ok(found.pop())
}

/// Reads one page of a project's questions: the pending ones oldest first, then the settled
/// ones newest first, at most 50 and 48 KiB of JSON. Pass `next` back as `after` for the
/// rest. Both reads run in one read transaction, so a question settled meanwhile is listed
/// once; the connection must not already be inside a transaction. Inputs: the project and
/// the `next` of the page before. Output: the page.
///
/// # Errors
///
/// `questions_page_invalid` for an `after` past the largest cursor a page gives; any cursor
/// in range is served as given, and lists only the project's own questions. Or the store's
/// refusal.
///
/// # Panics
///
/// When one stored question's JSON exceeds what the ask bounds allow, which no ask writes.
pub fn page(db: &Connection, project: &str, after: Option<u64>) -> Result<Page, StorageError> {
    let (settled_part, from) = match after {
        None => (false, 0),
        Some(cursor) => {
            let id = cursor >> 1;
            if id > ID_MAX {
                return Err(error("questions_page_invalid"));
            }
            (cursor & 1 == 1, column(id))
        }
    };
    let limit = (LISTED_MAX + 1) as i64;
    let snapshot = snapshot(db)?;
    let mut rows = Vec::new();
    if !settled_part {
        rows = select(
            db,
            &format!(
                "SELECT {COLUMNS} FROM questions WHERE project = ?1 AND status = 'pending' \
                 AND id > ?2 ORDER BY id LIMIT ?3"
            ),
            &[&project, &from, &limit],
        )?;
    }
    if rows.len() < LISTED_MAX + 1 {
        let below = if settled_part { from } else { i64::MAX };
        rows.extend(select(
            db,
            &format!(
                "SELECT {COLUMNS} FROM questions WHERE project = ?1 AND status != 'pending' \
                 AND id < ?2 ORDER BY id DESC LIMIT ?3"
            ),
            &[&project, &below, &limit],
        )?);
    }
    drop(snapshot);
    let mut items = Vec::new();
    let mut bytes = 0;
    let mut more = false;
    for question in rows {
        let size = serde_json::to_vec(&question).map_err(error)?.len();
        assert!(
            size <= QUESTION_JSON_BYTES_MAX,
            "one question fits one page"
        );
        if items.len() == LISTED_MAX || bytes + size > LISTED_BYTES_MAX {
            more = true;
            break;
        }
        bytes += size;
        items.push(question);
    }
    assert!(items.len() <= LISTED_MAX && bytes <= LISTED_BYTES_MAX);
    let next = items.last().filter(|_| more).map(|last| {
        assert!(last.id <= ID_MAX);
        (last.id << 1) | u64::from(last.status != Status::Pending)
    });
    Ok(Page { items, next })
}

/// Counts the pending questions of each project that has any, in project order, 64 projects
/// a page and 256 over all pages. Input: the last project of the page before. Output: the
/// page. Both reads run in one read transaction; the connection must not already be inside
/// a transaction.
///
/// # Errors
///
/// Returns the store's refusal.
pub fn counts(db: &Connection, after: Option<&str>) -> Result<CountPage, StorageError> {
    let after = after.unwrap_or("");
    let _snapshot = snapshot(db)?;
    let before: i64 = db
        .query_row(
            "SELECT COUNT(DISTINCT project) FROM questions WHERE status = 'pending' AND project <= ?1",
            [after],
            |row| row.get(0),
        )
        .map_err(error)?;
    let remaining = COUNTED_PROJECTS_MAX - before;
    if remaining <= 0 {
        return Ok(CountPage {
            counts: Vec::new(),
            next: None,
        });
    }
    let limit = remaining.min(COUNT_PAGE_MAX as i64);
    let mut statement = db
        .prepare_cached(
            "SELECT project, COUNT(*) FROM questions WHERE status = 'pending' AND project > ?1 \
             GROUP BY project ORDER BY project LIMIT ?2",
        )
        .map_err(error)?;
    let mut rows = statement.query(params![after, limit + 1]).map_err(error)?;
    let mut counts = Vec::new();
    let mut more = false;
    while let Some(row) = rows.next().map_err(error)? {
        if counts.len() as i64 == limit {
            more = true;
            break;
        }
        let pending: i64 = row.get(1).map_err(error)?;
        assert!(
            pending <= PENDING_PER_PROJECT_MAX,
            "a project holds at most 64 pending"
        );
        counts.push(PendingCount {
            project: row.get(0).map_err(error)?,
            pending: u32::try_from(pending).map_err(error)?,
        });
    }
    let next = counts
        .last()
        .filter(|_| more && before + limit < COUNTED_PROJECTS_MAX)
        .map(|last| last.project.clone());
    Ok(CountPage { counts, next })
}

/// Deletes every question of a removed project inside the removal's transaction. Inputs:
/// the transaction and the project. Output: how many rows were deleted.
///
/// # Errors
///
/// Returns the store's refusal.
pub fn forget_project(tx: &Transaction<'_>, project: &str) -> Result<u64, StorageError> {
    let deleted = tx
        .execute("DELETE FROM questions WHERE project = ?1", [project])
        .map_err(error)?;
    Ok(deleted as u64)
}
