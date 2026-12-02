use crate::coord::settings::{self, QuestionsTo};
use crate::coord::{
    AgentId, BODY_BYTES_MAX, Change, KEY_BYTES_MAX, MESSAGE_COLUMNS, Message, MessageId,
    MessageKind, NewMessage, PENDING_MAX, Party, QuestionFor, Receipt, Severity, agent_in,
    check_text, failure, master_of, message, message_from_row, party_columns, party_in, seen,
    state,
};
use crate::engine::EngineError;
use crate::protocol::ProjectId;
use crate::sdk_slice::{CallRecord, EngineRefusals, bundled_grants, engine_refusals};
use crate::security_caps::Absent;
use bus_gateway::{Gateway, Grants, Switches};
use crazyagent_plugin_comms as comms;
use rusqlite::{Connection, OptionalExtension, params};
use sdk::Refusal;
use sdk::generated::message_rows;
use sdk_host::{Bound, Providers};
use std::cell::{Cell, RefCell};

/// Names the turn one delivered message went into, by id.
const DELIVERED_INTO_SQL: &str =
    "UPDATE coord_messages SET turn=?2 WHERE id=?1 AND receipt='delivered'";

/// The first message one sender sent under one idempotency key, by the sender's unique
/// key index.
const FIRST_BY_KEY_SQL: &str = "SELECT id FROM coord_messages WHERE project=?1 AND from_kind=?2
                 AND from_agent IS ?3 AND idem_key=?4";

/// Stores one message with receipt Sent.
const INSERT_SQL: &str =
    "INSERT INTO coord_messages(project,from_kind,from_agent,to_kind,to_agent,kind,q_for,
         q_severity,work,reply_to,body,idem_key,receipt,created,receipt_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'sent',?13,?13)";

/// The messages one agent sent, newest first.
const OUTBOX_FILTER: &str = "WHERE from_kind='agent' AND from_agent=?1 ORDER BY id DESC LIMIT ?2";

/// The messages waiting for one agent, oldest first: receipt Sent.
const PENDING_FILTER: &str =
    "WHERE to_kind='agent' AND to_agent=?1 AND receipt='sent' ORDER BY id LIMIT ?2";

/// Puts one message of an aborted turn back to Sent, by id.
const REQUEUE_ABORTED_SQL: &str =
    "UPDATE coord_messages SET receipt='sent', receipt_at=?4, turn=NULL
         WHERE id=?1 AND to_kind='agent' AND to_agent=?2 AND receipt='delivered' AND turn=?3";

/// Puts one agent's delivered or typed messages back to Sent, by recipient.
const REQUEUE_DEAD_SQL: &str = "UPDATE coord_messages SET receipt='sent', receipt_at=?2, turn=NULL
             WHERE to_kind='agent' AND to_agent=?1 AND receipt IN ('delivered','typed')";

/// Sets one message's receipt, by id.
const SET_RECEIPT_SQL: &str =
    "UPDATE coord_messages SET receipt=?2, receipt_at=?3, turn=NULL WHERE id=?1";

/// The messages one agent has not read, oldest first.
const UNREAD_FILTER: &str =
    "WHERE to_kind='agent' AND to_agent=?1 AND receipt IN ('sent','delivered','typed')
             ORDER BY id LIMIT ?2";

/// The messages one agent has not read that a conversation started at `?3` has not
/// seen, oldest first.
const UNSEEN_FILTER: &str = "WHERE to_kind='agent' AND to_agent=?1
               AND (receipt='sent' OR (receipt IN ('delivered','typed') AND receipt_at<=?3))
             ORDER BY id LIMIT ?2";

/// Ends one open owner question: receipt Expired, by id.
const WITHDRAW_SQL: &str = "UPDATE coord_messages SET receipt='expired', receipt_at=?2, turn=NULL
             WHERE id=?1 AND kind='question' AND to_kind='owner'
               AND receipt IN ('sent','delivered','typed','read')";

/// Finds one unit of work in a project, by id.
const WORK_IN_SQL: &str = "SELECT 1 FROM coord_work WHERE id=?1 AND project=?2";

/// Builds one message read: every message column from `coord_messages` under one filter.
/// Input: the filter, from `WHERE` on. Output: the statement text.
fn select_messages(filter: &str) -> String {
    format!("SELECT {MESSAGE_COLUMNS} FROM coord_messages\n             {filter}")
}

/// Sends one message and returns its id with receipt Sent. A question (both tags
/// required) goes where its tags send it: For: Me to the owner; For: Lead to the
/// asker's lead, or the owner when the "Sub-agent questions go to" setting is Me, a lead
/// asking the master and the master the owner; For: Master to the running master, the
/// master asking the owner. A question re-sent up the chain names the one it passes on
/// in `reply_to`: only its recipient may pass it, never a For: Me one, and never at a
/// lower severity. Other kinds go to `to`; Reply only through `reply`. The same
/// idempotency key from the same sender returns the first id. Takes the database, the
/// message and the time in ms. Returns the id or a plain refusal.
pub fn send(db: &Connection, message: NewMessage, now: i64) -> Result<MessageId, EngineError> {
    check_text(&message.body, BODY_BYTES_MAX)?;
    if let Some(key) = &message.idempotency_key {
        check_key(key)?;
    }
    if message.kind == MessageKind::Reply {
        return Err(failure("coord_reply_invalid"));
    }
    let change = Change::begin(db)?;
    let tx = change.db();
    party_in(tx, &message.project, message.from)?;
    let (from_kind, from_agent) = party_columns(message.from);
    if let Some(key) = &message.idempotency_key {
        let first: Option<MessageId> = tx
            .query_row(
                FIRST_BY_KEY_SQL,
                params![message.project.as_str(), from_kind, from_agent, key],
                |row| row.get(0),
            )
            .optional()
            .map_err(state)?;
        if let Some(id) = first {
            change.commit()?;
            return Ok(id);
        }
    }
    let to = match (message.kind, message.question) {
        (MessageKind::Question, Some((target, severity))) => route(
            tx,
            &message.project,
            message.from,
            target,
            severity,
            message.reply_to,
        )?,
        (MessageKind::Question, None) => return Err(failure("coord_question_tags_missing")),
        (_, Some(_)) => return Err(failure("coord_question_tags_invalid")),
        (_, None) => {
            party_in(tx, &message.project, message.to)?;
            message.to
        }
    };
    if to == message.from {
        return Err(failure("coord_message_self"));
    }
    if to == Party::Engine {
        return Err(failure("coord_recipient_invalid"));
    }
    if let Some(work) = message.work {
        work_in(tx, &message.project, work)?;
    }
    if let Some(earlier) = message.reply_to
        && crate::coord::message(tx, earlier)?.project != message.project
    {
        return Err(failure("coord_message_unknown"));
    }
    let id = insert(tx, &message, to, now)?;
    if let Party::Agent(agent) = message.from {
        seen(tx, agent, now)?;
    }
    change.commit()?;
    Ok(id)
}

/// Answers one prompt or question. A For: Me question takes the owner's answer only;
/// any other is answered by its recipient, and the owner may answer anything in the
/// project. The answer goes back to the asker and the original becomes Replied.
/// Takes the database, who answers, the message answered, the text and the time in ms.
/// Returns the answer's id or a plain refusal.
pub fn reply(
    db: &Connection,
    from: Party,
    to_message: MessageId,
    body: String,
    now: i64,
) -> Result<MessageId, EngineError> {
    check_text(&body, BODY_BYTES_MAX)?;
    let change = Change::begin(db)?;
    let tx = change.db();
    let original = message(tx, to_message)?;
    party_in(tx, &original.project, from)?;
    if !matches!(original.kind, MessageKind::Prompt | MessageKind::Question) {
        return Err(failure("coord_reply_invalid"));
    }
    match (original.question, from) {
        (Some((QuestionFor::Me, _)), Party::Agent(_)) => {
            return Err(failure("coord_question_for_owner"));
        }
        (_, Party::Owner) => {}
        _ if original.to == from => {}
        _ => return Err(failure("coord_reply_not_addressed")),
    }
    if original.from == from {
        return Err(failure("coord_message_self"));
    }
    let answer = NewMessage {
        project: original.project.clone(),
        from,
        to: original.from,
        kind: MessageKind::Reply,
        question: None,
        work: original.work,
        reply_to: Some(original.id),
        body,
        idempotency_key: None,
    };
    let id = insert(tx, &answer, original.from, now)?;
    if original.receipt.may_become(Receipt::Replied) {
        set_receipt(tx, original.id, Receipt::Replied, now)?;
    }
    if let Party::Agent(agent) = from {
        seen(tx, agent, now)?;
    }
    change.commit()?;
    Ok(id)
}

/// Ends a question put to the owner that nobody answers any more: the master withdrew
/// it, or the owner's answer reached its asker another way. It becomes Expired from any
/// open receipt, Read included, which `may_become` never allows for a message an agent
/// read; an owner question has no reader that could still answer it. Takes the database,
/// the message and the time in ms. Returns whether it ended; an answered, ended or other
/// message is left alone.
pub fn withdraw(db: &Connection, message: MessageId, now: i64) -> Result<bool, EngineError> {
    let changed = db
        .execute(WITHDRAW_SQL, params![message, now])
        .map_err(state)?;
    assert!(changed <= 1);
    Ok(changed == 1)
}

/// Lists the messages waiting for delivery to one agent, oldest first: receipt Sent.
/// Takes the database, the agent and the most to return, capped at `PENDING_MAX`.
/// Returns the messages.
pub fn pending(db: &Connection, to: AgentId, limit: usize) -> Result<Vec<Message>, EngineError> {
    let limit = i64::try_from(limit.min(PENDING_MAX)).map_err(state)?;
    let mut statement = db
        .prepare(&select_messages(PENDING_FILTER))
        .map_err(state)?;
    let rows = statement
        .query_map(params![to, limit], message_from_row)
        .map_err(state)?;
    let found = rows.collect::<Result<Vec<_>, _>>().map_err(state)?;
    assert!(found.len() <= PENDING_MAX);
    Ok(found)
}

/// Lists the messages one agent has not read yet, oldest first: receipt Sent,
/// Delivered or Typed. Takes the database, the agent and the most to return, capped at
/// `PENDING_MAX`. Returns the messages.
pub fn unread(db: &Connection, to: AgentId, limit: usize) -> Result<Vec<Message>, EngineError> {
    let limit = i64::try_from(limit.min(PENDING_MAX)).map_err(state)?;
    let mut statement = db.prepare(&select_messages(UNREAD_FILTER)).map_err(state)?;
    let rows = statement
        .query_map(params![to, limit], message_from_row)
        .map_err(state)?;
    let found = rows.collect::<Result<Vec<_>, _>>().map_err(state)?;
    assert!(found.len() <= PENDING_MAX);
    Ok(found)
}

/// Lists the messages one agent has not read that a harness conversation started at
/// `started` has not seen, oldest first: receipt Sent, and Delivered or Typed only when
/// that receipt was set at or before `started`, so a message typed into this conversation
/// is not given to it again. Takes the database, the agent, the conversation's start in ms
/// and the most to return, capped at `PENDING_MAX`. Returns the messages.
pub fn unseen(
    db: &Connection,
    to: AgentId,
    started: i64,
    limit: usize,
) -> Result<Vec<Message>, EngineError> {
    let limit = i64::try_from(limit.min(PENDING_MAX)).map_err(state)?;
    let mut statement = db.prepare(&select_messages(UNSEEN_FILTER)).map_err(state)?;
    let rows = statement
        .query_map(params![to, limit, started], message_from_row)
        .map_err(state)?;
    let found = rows.collect::<Result<Vec<_>, _>>().map_err(state)?;
    assert!(found.len() <= PENDING_MAX);
    Ok(found)
}

/// Lists the messages one agent sent, newest first, with how far each got. Takes the
/// database, the agent and the most to return, capped at `PENDING_MAX`. Returns them.
pub fn outbox(db: &Connection, from: AgentId, limit: usize) -> Result<Vec<Message>, EngineError> {
    let limit = i64::try_from(limit.min(PENDING_MAX)).map_err(state)?;
    let mut statement = db.prepare(&select_messages(OUTBOX_FILTER)).map_err(state)?;
    let rows = statement
        .query_map(params![from, limit], message_from_row)
        .map_err(state)?;
    let found = rows.collect::<Result<Vec<_>, _>>().map_err(state)?;
    assert!(found.len() <= PENDING_MAX);
    Ok(found)
}

/// Moves a message's receipt forward (`Receipt::may_become`). The same receipt again is
/// a no-op, since delivery is at least once. Takes the database, the message, the new
/// receipt and the time in ms. Returns Ok, `coord_message_unknown` or, for a receipt
/// that would move back or leave an ending, `coord_receipt_stale`.
pub fn mark(
    db: &Connection,
    message: MessageId,
    receipt: Receipt,
    now: i64,
) -> Result<(), EngineError> {
    let change = Change::begin(db)?;
    let current = crate::coord::message(change.db(), message)?.receipt;
    if current == receipt {
        return change.commit();
    }
    if !current.may_become(receipt) {
        return Err(failure("coord_receipt_stale"));
    }
    set_receipt(change.db(), message, receipt, now)?;
    change.commit()
}

/// Puts back every message delivered or typed to an agent whose session died before
/// reading it, so the next session gets it; it never goes to another agent. Takes the
/// database, the agent and the time in ms. Returns how many went back to Sent.
pub fn requeue_dead(db: &Connection, agent: AgentId, now: i64) -> Result<u32, EngineError> {
    let moved = db
        .execute(REQUEUE_DEAD_SQL, params![agent, now])
        .map_err(state)?;
    u32::try_from(moved).map_err(state)
}

/// Names the Codex turn a bridge delivery put messages into, kept only while
/// each stays Delivered since every later receipt change clears it, so an abort of that
/// turn can put back what it dropped. Takes the database, the messages and the turn id.
/// Returns Ok or a SQLite failure.
pub(crate) fn delivered_into(
    db: &Connection,
    carried: &[MessageId],
    turn: &str,
) -> Result<(), EngineError> {
    for message in carried {
        db.execute(DELIVERED_INTO_SQL, params![message, turn])
            .map_err(state)?;
    }
    Ok(())
}

/// Puts back to Sent one message the bridge delivered to an agent into a Codex turn that
/// ended aborted and dropped it before its session recorded it, so the agent's
/// next turn gets it; one that went into another turn, to another agent, or whose receipt
/// moved on, is left alone. Takes the database, the message, the agent, the turn id and
/// the time in ms. Returns Ok or a SQLite failure.
pub(crate) fn requeue_aborted(
    db: &Connection,
    id: MessageId,
    agent: AgentId,
    turn: &str,
    now: i64,
) -> Result<(), EngineError> {
    db.execute(REQUEUE_ABORTED_SQL, params![id, agent, turn, now])
        .map_err(state)?;
    Ok(())
}

/// Finds whom a question goes to from its tags and the asker's place, and
/// checks a passed-on question against the one it passes on. Takes the transaction, the
/// project, the asker, both tags and the question passed on, if any. Returns the
/// recipient or a plain refusal.
fn route(
    tx: &Connection,
    project: &ProjectId,
    from: Party,
    target: QuestionFor,
    severity: Severity,
    passed: Option<MessageId>,
) -> Result<Party, EngineError> {
    let Party::Agent(asker) = from else {
        return Err(failure("coord_question_from_agent"));
    };
    let row = agent_in(tx, project, asker)?;
    if let Some(earlier) = passed {
        let earlier = message(tx, earlier)?;
        let Some((earlier_for, earlier_severity)) = earlier.question else {
            return Err(failure("coord_question_forward_invalid"));
        };
        if earlier_for == QuestionFor::Me {
            return Err(failure("coord_question_for_owner"));
        }
        if earlier.project != *project || earlier.to != from {
            return Err(failure("coord_question_forward_invalid"));
        }
        if severity.rank() < earlier_severity.rank() {
            return Err(failure("coord_question_severity_lowered"));
        }
    }
    let master = || -> Result<Party, EngineError> {
        if row.master() {
            return Ok(Party::Owner);
        }
        master_of(tx, project)?
            .map(Party::Agent)
            .ok_or_else(|| failure("coord_master_absent"))
    };
    match target {
        QuestionFor::Me => Ok(Party::Owner),
        QuestionFor::Master => master(),
        QuestionFor::Lead => match row.parent {
            Some(_) if settings::read(tx, project)?.questions_to == QuestionsTo::Me => {
                Ok(Party::Owner)
            }
            Some(lead) => Ok(Party::Agent(lead)),
            None => master(),
        },
    }
}

/// Stores one message with receipt Sent. Takes the transaction, the message, its routed
/// recipient and the time in ms. Returns the new id.
fn insert(
    tx: &Connection,
    message: &NewMessage,
    to: Party,
    now: i64,
) -> Result<MessageId, EngineError> {
    let (from_kind, from_agent) = party_columns(message.from);
    let (to_kind, to_agent) = party_columns(to);
    let (target, severity) = match message.question {
        Some((target, severity)) => (Some(target.as_str()), Some(severity.as_str())),
        None => (None, None),
    };
    tx.execute(
        INSERT_SQL,
        params![
            message.project.as_str(),
            from_kind,
            from_agent,
            to_kind,
            to_agent,
            message.kind.as_str(),
            target,
            severity,
            message.work,
            message.reply_to,
            message.body,
            message.idempotency_key,
            now
        ],
    )
    .map_err(state)?;
    Ok(tx.last_insert_rowid())
}

fn set_receipt(
    tx: &Connection,
    message: MessageId,
    receipt: Receipt,
    now: i64,
) -> Result<(), EngineError> {
    let changed = tx
        .execute(SET_RECEIPT_SQL, params![message, receipt.as_str(), now])
        .map_err(state)?;
    assert_eq!(changed, 1);
    Ok(())
}

/// Checks that a unit of work belongs to the project. Returns Ok or `coord_work_unknown`.
fn work_in(tx: &Connection, project: &ProjectId, work: i64) -> Result<(), EngineError> {
    let found: Option<i64> = tx
        .query_row(WORK_IN_SQL, params![work, project.as_str()], |row| {
            row.get(0)
        })
        .optional()
        .map_err(state)?;
    found
        .map(|_| ())
        .ok_or_else(|| failure("coord_work_unknown"))
}

/// Checks an idempotency key: 1 to `KEY_BYTES_MAX` bytes of letters, digits, `-`, `_`,
/// `.` and `:`. Returns Ok or `coord_key_invalid`.
fn check_key(key: &str) -> Result<(), EngineError> {
    let fine = !key.is_empty()
        && key.len() <= KEY_BYTES_MAX
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
    fine.then_some(())
        .ok_or_else(|| failure("coord_key_invalid"))
}

/// The bundled plugin that holds the message reads and writes.
pub(crate) const COMMS_PLUGIN: &str = "comms";

/// A comms plugin entry that sends one message through its bound host. Inputs: the host
/// and the call's inputs. Output: the stored id, or the bus refusal.
pub(crate) type SendEntry =
    fn(&dyn sdk::Host, message_rows::NewMessage, u64) -> Result<u64, Refusal>;

/// A comms plugin entry that answers one message through its bound host. Inputs: the
/// host and the call's inputs. Output: the answer's id, or the bus refusal.
pub(crate) type ReplyEntry =
    fn(&dyn sdk::Host, message_rows::Party, u64, String, u64) -> Result<u64, Refusal>;

/// A comms plugin entry that withdraws one message through its bound host. Inputs: the
/// host and the call's inputs. Output: whether it ended, or the bus refusal.
pub(crate) type WithdrawEntry = fn(&dyn sdk::Host, u64, u64) -> Result<bool, Refusal>;

/// A comms plugin entry that lists messages through its bound host. Inputs: the host,
/// the agent and the most to list. Output: the messages, or the bus refusal.
pub(crate) type ListEntry =
    fn(&dyn sdk::Host, u64, u16) -> Result<Vec<message_rows::Message>, Refusal>;

/// A comms plugin entry that moves one receipt through its bound host. Inputs: the host,
/// the message, the receipt and the time. Output: Ok, or the bus refusal.
pub(crate) type MarkEntry =
    fn(&dyn sdk::Host, u64, message_rows::Receipt, u64) -> Result<(), Refusal>;

/// A comms plugin entry that reads one message through its bound host. Inputs: the host
/// and the id. Output: the message, or the bus refusal.
pub(crate) type MessageEntry = fn(&dyn sdk::Host, u64) -> Result<message_rows::Message, Refusal>;

/// One receipt move a comms entry carries: the message, the new receipt and the time in
/// ms.
pub(crate) struct MarkCall {
    pub(crate) message: MessageId,
    pub(crate) receipt: Receipt,
    pub(crate) now: i64,
}

/// A list bound as the SDK carries it. The engine's own bounds are far below `u16::MAX`.
/// Input: the most to list. Output: the same bound.
fn sdk_limit(limit: usize) -> u16 {
    u16::try_from(limit).expect("an engine list bound fits u16")
}

/// Lists one agent's unread messages through a comms plugin entry with a given grant
/// table, switches and refusal sink. Inputs: the entry, the grants, the switches, the
/// sink, the database, the agent and the most to list. Output: the messages, or the
/// engine refusal.
pub(crate) fn unread_with(
    entry: ListEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    db: &Connection,
    to: AgentId,
    limit: usize,
) -> Result<Vec<Message>, EngineError> {
    let (to, limit) = (sdk_id(to), sdk_limit(limit));
    let listed = through(grants, switches, refusals, db, |host| {
        entry(host, to, limit)
    })?;
    Ok(listed.into_iter().map(engine_message).collect())
}

/// Lists the messages one agent sent through a comms plugin entry with a given grant
/// table, switches and refusal sink. Inputs: the entry, the grants, the switches, the
/// sink, the database, the agent and the most to list. Output: the messages, or the
/// engine refusal.
pub(crate) fn outbox_with(
    entry: ListEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    db: &Connection,
    from: AgentId,
    limit: usize,
) -> Result<Vec<Message>, EngineError> {
    let (from, limit) = (sdk_id(from), sdk_limit(limit));
    let listed = through(grants, switches, refusals, db, |host| {
        entry(host, from, limit)
    })?;
    Ok(listed.into_iter().map(engine_message).collect())
}

/// Moves one receipt through a comms plugin entry with a given grant table, switches and
/// refusal sink. Inputs: the entry, the grants, the switches, the sink, the database
/// and the move. Output: Ok, or the engine refusal.
pub(crate) fn mark_with(
    entry: MarkEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    db: &Connection,
    call: MarkCall,
) -> Result<(), EngineError> {
    let message = sdk_id(call.message);
    let receipt = sdk_receipt(call.receipt);
    let now = engine_time(call.now);
    through(grants, switches, refusals, db, |host| {
        entry(host, message, receipt, now)
    })
}

/// Reads one message through a comms plugin entry with a given grant table, switches and
/// refusal sink. Inputs: the entry, the grants, the switches, the sink, the database and
/// the id. Output: the message, or the engine refusal.
pub(crate) fn message_with(
    entry: MessageEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    db: &Connection,
    id: MessageId,
) -> Result<Message, EngineError> {
    let id = sdk_id(id);
    let read = through(grants, switches, refusals, db, |host| entry(host, id))?;
    Ok(engine_message(read))
}

/// Lists one agent's unread messages through the bundled comms plugin. Inputs: the
/// database, the agent and the most to list. Output: the messages, the 2.4.4 refusal, or
/// a plugin refusal.
pub(crate) fn unread_through(
    db: &Connection,
    to: AgentId,
    limit: usize,
) -> Result<Vec<Message>, EngineError> {
    let switches = crate::app_plugins::comms_switches();
    unread_with(
        comms::unread,
        bundled_grants(),
        switches,
        engine_refusals(),
        db,
        to,
        limit,
    )
}

/// Lists the messages one agent sent through the bundled comms plugin. Inputs: the
/// database, the agent and the most to list. Output: the messages, the 2.4.4 refusal, or
/// a plugin refusal.
pub(crate) fn outbox_through(
    db: &Connection,
    from: AgentId,
    limit: usize,
) -> Result<Vec<Message>, EngineError> {
    let switches = crate::app_plugins::comms_switches();
    outbox_with(
        comms::outbox,
        bundled_grants(),
        switches,
        engine_refusals(),
        db,
        from,
        limit,
    )
}

/// Moves one receipt through the bundled comms plugin. Inputs: the database and the
/// move. Output: Ok, the 2.4.4 refusal, or a plugin refusal.
pub(crate) fn mark_through(db: &Connection, call: MarkCall) -> Result<(), EngineError> {
    let switches = crate::app_plugins::comms_switches();
    mark_with(
        comms::mark,
        bundled_grants(),
        switches,
        engine_refusals(),
        db,
        call,
    )
}

/// Reads one message through the bundled comms plugin. Inputs: the database and the id.
/// Output: the message, the 2.4.4 refusal, or a plugin refusal.
pub(crate) fn message_through(db: &Connection, id: MessageId) -> Result<Message, EngineError> {
    let switches = crate::app_plugins::comms_switches();
    message_with(
        comms::message,
        bundled_grants(),
        switches,
        engine_refusals(),
        db,
        id,
    )
}

/// Sends one message through the bundled comms plugin, the gateway's switch and grant
/// checks and the message store. Inputs: the database, the message and the time in ms.
/// Output: the id, the 2.4.4 refusal, or `plugin_call_refused`.
pub(crate) fn send_through(
    db: &Connection,
    message: NewMessage,
    now: i64,
) -> Result<MessageId, EngineError> {
    send_with(
        comms::send,
        bundled_grants(),
        crate::app_plugins::comms_switches(),
        engine_refusals(),
        db,
        message,
        now,
    )
}

/// Answers one message through the bundled comms plugin. Inputs: the database, who
/// answers, the message answered, the text and the time in ms. Output: the answer's id,
/// the 2.4.4 refusal, or `plugin_call_refused`.
pub(crate) fn reply_through(
    db: &Connection,
    from: Party,
    to_message: MessageId,
    body: String,
    now: i64,
) -> Result<MessageId, EngineError> {
    reply_with(
        comms::reply,
        bundled_grants(),
        crate::app_plugins::comms_switches(),
        engine_refusals(),
        db,
        from,
        to_message,
        body,
        now,
    )
}

/// Ends one open message through the bundled comms plugin. Inputs: the database, the
/// message and the time in ms. Output: whether it ended, the 2.4.4 refusal, or
/// `plugin_call_refused`.
pub(crate) fn withdraw_through(
    db: &Connection,
    message: MessageId,
    now: i64,
) -> Result<bool, EngineError> {
    withdraw_with(
        comms::withdraw,
        bundled_grants(),
        crate::app_plugins::comms_switches(),
        engine_refusals(),
        db,
        message,
        now,
    )
}

/// Sends one message through a comms plugin entry with a given grant table, switches and
/// refusal sink. Inputs: the entry, the grants, the switches, the sink, the database,
/// the message and the time in ms. Output: the id, or the engine refusal.
pub(crate) fn send_with(
    entry: SendEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    db: &Connection,
    message: NewMessage,
    now: i64,
) -> Result<MessageId, EngineError> {
    let now = engine_time(now);
    let message = sdk_new_message(message);
    let id = through(grants, switches, refusals, db, |host| {
        entry(host, message, now)
    })?;
    Ok(engine_id(id))
}

/// Answers one message through a comms plugin entry with a given grant table, switches
/// and refusal sink. Inputs: the entry, the grants, the switches, the sink, the database,
/// who answers, the message answered, the text and the time in ms. Output: the answer's
/// id, or the engine refusal.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reply_with(
    entry: ReplyEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    db: &Connection,
    from: Party,
    to_message: MessageId,
    body: String,
    now: i64,
) -> Result<MessageId, EngineError> {
    let now = engine_time(now);
    let from = sdk_party(from);
    let to_message = sdk_id(to_message);
    let id = through(grants, switches, refusals, db, |host| {
        entry(host, from, to_message, body, now)
    })?;
    Ok(engine_id(id))
}

/// Withdraws one message through a comms plugin entry with a given grant table, switches
/// and refusal sink. Inputs: the entry, the grants, the switches, the sink, the database,
/// the message and the time in ms. Output: whether it ended, or the engine refusal.
pub(crate) fn withdraw_with(
    entry: WithdrawEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    db: &Connection,
    message: MessageId,
    now: i64,
) -> Result<bool, EngineError> {
    let now = engine_time(now);
    let message = sdk_id(message);
    through(grants, switches, refusals, db, |host| {
        entry(host, message, now)
    })
}

/// Runs one comms call with a host bound to comms over the caller's connection and reads
/// its result as input: a refusal the gateway recorded is `plugin_call_refused`; a call
/// that reached the store more or less than once is `plugin_call_invalid`; a refusal the
/// provider gave is the engine error it kept, byte-equal. Inputs: the grants, the
/// switches, the sink, the database and the call. Output: the call's value or the refusal.
fn through<T>(
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    db: &Connection,
    call: impl FnOnce(&dyn sdk::Host) -> Result<T, Refusal>,
) -> Result<T, EngineError> {
    let provider = MessageRows::new(db);
    let record = CallRecord {
        sink: refusals,
        refused: Cell::new(false),
    };
    let gateway = Gateway::new(grants, &record, switches);
    let providers = Providers {
        context_rows: &Absent,
        editor: &Absent,
        events: &Absent,
        fs: &Absent,
        net: &Absent,
        process: &Absent,
        message_rows: &provider,
        model_rows: &Absent,
        project_rows: &Absent,
        sandbox: &Absent,
        secrets: &Absent,
        settings: &Absent,
        service: &Absent,
        storage: &Absent,
        update: &Absent,
        workflow_graphs: &Absent,
    };
    let host = Bound::new(gateway.bind(COMMS_PLUGIN), &providers);
    let result = call(&host);
    if record.refused.get() {
        return Err(EngineError("plugin_call_refused".to_owned()));
    }
    let invalid = || Err(EngineError("plugin_call_invalid".to_owned()));
    if provider.calls.get() != 1 {
        return invalid();
    }
    match (result, provider.error.take()) {
        (Ok(value), None) => Ok(value),
        (Err(Refusal::Rejected { code } | Refusal::Failed { code }), Some(error))
            if code == error.0 =>
        {
            Err(error)
        }
        _ => invalid(),
    }
}

/// An engine time in ms as the SDK carries it. Input: the time. Output: the same time.
fn engine_time(now: i64) -> u64 {
    assert!(now >= 0, "the engine clock is never before 1970: {now}");
    u64::try_from(now).expect("a time at or after 1970 fits u64")
}

/// An engine row id as the SDK carries it; SQLite row ids start at 1. Input: the id.
/// Output: the same id.
fn sdk_id(id: i64) -> u64 {
    assert!(id >= 0, "a row id is never negative: {id}");
    u64::try_from(id).expect("a non-negative id fits u64")
}

/// An id the provider handed back to the engine, which it took from SQLite. Input: the id.
/// Output: the same id.
fn engine_id(id: u64) -> i64 {
    i64::try_from(id).expect("an id the store gave back fits i64")
}

/// An engine party as the SDK carries it. Input: the party. Output: the same party.
fn sdk_party(party: Party) -> message_rows::Party {
    let (kind, agent) = match party {
        Party::Owner => (message_rows::PartyKind::Owner, None),
        Party::Agent(agent) => (message_rows::PartyKind::Agent, Some(sdk_id(agent))),
        Party::Engine => (message_rows::PartyKind::Engine, None),
    };
    message_rows::Party { kind, agent }
}

/// An engine message to send as the SDK carries it. Input: the message. Output: the same
/// message, the two question tags split into their own fields.
fn sdk_new_message(message: NewMessage) -> message_rows::NewMessage {
    let (question_for, severity) = match message.question {
        Some((target, severity)) => (Some(sdk_question_for(target)), Some(sdk_severity(severity))),
        None => (None, None),
    };
    message_rows::NewMessage {
        project: message.project.as_str().to_owned(),
        from: sdk_party(message.from),
        to: sdk_party(message.to),
        kind: sdk_kind(message.kind),
        question_for,
        severity,
        work: message.work.map(sdk_id),
        reply_to: message.reply_to.map(sdk_id),
        body: message.body,
        idempotency_key: message.idempotency_key,
    }
}

/// An engine message kind as the SDK names it. Input: the kind. Output: the same kind.
fn sdk_kind(kind: MessageKind) -> message_rows::MessageKind {
    match kind {
        MessageKind::Prompt => message_rows::MessageKind::Prompt,
        MessageKind::Reply => message_rows::MessageKind::Reply,
        MessageKind::Question => message_rows::MessageKind::Question,
        MessageKind::Note => message_rows::MessageKind::Note,
    }
}

/// An SDK message kind as the engine names it. Input: the kind. Output: the same kind.
fn engine_kind(kind: message_rows::MessageKind) -> MessageKind {
    match kind {
        message_rows::MessageKind::Prompt => MessageKind::Prompt,
        message_rows::MessageKind::Reply => MessageKind::Reply,
        message_rows::MessageKind::Question => MessageKind::Question,
        message_rows::MessageKind::Note => MessageKind::Note,
    }
}

/// An engine question addressee as the SDK names it. Input: the addressee. Output: the
/// same addressee.
fn sdk_question_for(target: QuestionFor) -> message_rows::QuestionFor {
    match target {
        QuestionFor::Me => message_rows::QuestionFor::Me,
        QuestionFor::Master => message_rows::QuestionFor::Master,
        QuestionFor::Lead => message_rows::QuestionFor::Lead,
    }
}

/// An SDK question addressee as the engine names it. Input: the addressee. Output: the
/// same addressee.
fn engine_question_for(target: message_rows::QuestionFor) -> QuestionFor {
    match target {
        message_rows::QuestionFor::Me => QuestionFor::Me,
        message_rows::QuestionFor::Master => QuestionFor::Master,
        message_rows::QuestionFor::Lead => QuestionFor::Lead,
    }
}

/// An engine severity as the SDK names it. Input: the severity. Output: the same severity.
fn sdk_severity(severity: Severity) -> message_rows::Severity {
    match severity {
        Severity::High => message_rows::Severity::High,
        Severity::Normal => message_rows::Severity::Normal,
        Severity::Low => message_rows::Severity::Low,
    }
}

/// An SDK severity as the engine names it. Input: the severity. Output: the same severity.
fn engine_severity(severity: message_rows::Severity) -> Severity {
    match severity {
        message_rows::Severity::High => Severity::High,
        message_rows::Severity::Normal => Severity::Normal,
        message_rows::Severity::Low => Severity::Low,
    }
}

/// An engine receipt as the SDK names it. Input: the receipt. Output: the same receipt.
fn sdk_receipt(receipt: Receipt) -> message_rows::Receipt {
    match receipt {
        Receipt::Sent => message_rows::Receipt::Sent,
        Receipt::Delivered => message_rows::Receipt::Delivered,
        Receipt::Typed => message_rows::Receipt::Typed,
        Receipt::Read => message_rows::Receipt::Read,
        Receipt::Replied => message_rows::Receipt::Replied,
        Receipt::Failed => message_rows::Receipt::Failed,
        Receipt::Expired => message_rows::Receipt::Expired,
    }
}

/// An SDK receipt as the engine names it. Input: the receipt. Output: the same receipt.
fn engine_receipt(receipt: message_rows::Receipt) -> Receipt {
    match receipt {
        message_rows::Receipt::Sent => Receipt::Sent,
        message_rows::Receipt::Delivered => Receipt::Delivered,
        message_rows::Receipt::Typed => Receipt::Typed,
        message_rows::Receipt::Read => Receipt::Read,
        message_rows::Receipt::Replied => Receipt::Replied,
        message_rows::Receipt::Failed => Receipt::Failed,
        message_rows::Receipt::Expired => Receipt::Expired,
    }
}

/// A stored message as the SDK carries it. Input: the message. Output: the same message.
fn sdk_message(message: Message) -> message_rows::Message {
    let (question_for, severity) = match message.question {
        Some((target, severity)) => (Some(sdk_question_for(target)), Some(sdk_severity(severity))),
        None => (None, None),
    };
    assert!(
        message.created >= 0,
        "a stored message time is never before 1970"
    );
    message_rows::Message {
        id: sdk_id(message.id),
        project: message.project.as_str().to_owned(),
        from: sdk_party(message.from),
        to: sdk_party(message.to),
        kind: sdk_kind(message.kind),
        question_for,
        severity,
        work: message.work.map(sdk_id),
        reply_to: message.reply_to.map(sdk_id),
        body: message.body,
        receipt: sdk_receipt(message.receipt),
        created: sdk_id(message.created),
    }
}

/// A message the provider read back from the store, as the engine holds it. Every field
/// came from a stored row, so none can be out of range. Input: the message. Output: the
/// same message.
fn engine_message(message: message_rows::Message) -> Message {
    let party = |party| row_party(party).expect("a stored party is well formed");
    Message {
        id: engine_id(message.id),
        project: ProjectId::new(message.project).expect("a stored project id is valid"),
        from: party(message.from),
        to: party(message.to),
        kind: engine_kind(message.kind),
        question: message
            .question_for
            .zip(message.severity)
            .map(|(target, severity)| (engine_question_for(target), engine_severity(severity))),
        work: message.work.map(engine_id),
        reply_to: message.reply_to.map(engine_id),
        body: message.body,
        receipt: engine_receipt(message.receipt),
        created: engine_id(message.created),
    }
}

/// The message reads and writes the gateway hands an admitted comms call to, over the
/// caller's connection, so each write keeps its own change as the engine's direct calls
/// do. It counts every call and keeps the exact engine refusal for the caller.
pub(crate) struct MessageRows<'c> {
    db: &'c Connection,
    calls: Cell<u32>,
    error: RefCell<Option<EngineError>>,
}

impl<'c> MessageRows<'c> {
    /// A provider over one connection that has served no call. Input: the connection.
    /// Output: the provider.
    pub(crate) fn new(db: &'c Connection) -> Self {
        Self {
            db,
            calls: Cell::new(0),
            error: RefCell::new(None),
        }
    }

    /// Counts one call and runs it, keeping a refusal as the engine error and handing it
    /// to the gateway by its code. Input: the call. Output: its value or the refusal.
    fn serve<T>(&self, call: impl FnOnce() -> Result<T, EngineError>) -> Result<T, Refusal> {
        self.calls.set(self.calls.get().saturating_add(1));
        call().map_err(|error| {
            let code = error.0.clone();
            *self.error.borrow_mut() = Some(error);
            Refusal::Failed { code }
        })
    }

    /// Passes one call's checked input on, or counts the call and refuses it, keeping the
    /// engine error and handing it to the gateway as a rejection by its code. Input: the
    /// checked input. Output: the input or the rejection.
    fn admit<T>(&self, input: Result<T, EngineError>) -> Result<T, Refusal> {
        input.map_err(|error| {
            self.calls.set(self.calls.get().saturating_add(1));
            let code = error.0.clone();
            *self.error.borrow_mut() = Some(error);
            Refusal::Rejected { code }
        })
    }
}

/// A row id from a plugin, refused when it does not fit SQLite's i64. Input: the id.
/// Output: the id, or `message_rows_id_invalid`.
fn row_id(id: u64) -> Result<i64, EngineError> {
    i64::try_from(id).map_err(|_| EngineError("message_rows_id_invalid".to_owned()))
}

/// A time in ms from a plugin, refused when it does not fit the engine's i64. Input: the
/// time. Output: the time, or `message_rows_time_invalid`.
fn row_time(now: u64) -> Result<i64, EngineError> {
    i64::try_from(now).map_err(|_| EngineError("message_rows_time_invalid".to_owned()))
}

/// A party from a plugin, refused when its kind and its agent id disagree. Input: the
/// party. Output: the engine party, or `message_rows_party_invalid` or
/// `message_rows_id_invalid`.
fn row_party(party: message_rows::Party) -> Result<Party, EngineError> {
    match (party.kind, party.agent) {
        (message_rows::PartyKind::Owner, None) => Ok(Party::Owner),
        (message_rows::PartyKind::Engine, None) => Ok(Party::Engine),
        (message_rows::PartyKind::Agent, Some(agent)) => Ok(Party::Agent(row_id(agent)?)),
        _ => Err(EngineError("message_rows_party_invalid".to_owned())),
    }
}

/// A message to send from a plugin, refused when its project id, a party, an id or its
/// two question tags are not what the engine accepts. Input: the message. Output: the
/// engine message or the refusal.
fn row_new_message(message: message_rows::NewMessage) -> Result<NewMessage, EngineError> {
    let project = ProjectId::new(message.project)
        .map_err(|_| EngineError("message_rows_project_invalid".to_owned()))?;
    let question = match (message.question_for, message.severity) {
        (Some(target), Some(severity)) => {
            Some((engine_question_for(target), engine_severity(severity)))
        }
        (None, None) => None,
        _ => return Err(failure("coord_question_tags_invalid")),
    };
    Ok(NewMessage {
        project,
        from: row_party(message.from)?,
        to: row_party(message.to)?,
        kind: engine_kind(message.kind),
        question,
        work: message.work.map(row_id).transpose()?,
        reply_to: message.reply_to.map(row_id).transpose()?,
        body: message.body,
        idempotency_key: message.idempotency_key,
    })
}

/// A Codex turn id from a plugin, refused unless it is 1 to `TURN_ID_BYTES_MAX` printable
/// ASCII bytes, the bound the bridge keeps. Input: the id. Output: Ok, or
/// `message_rows_turn_invalid`.
fn row_turn(turn: &str) -> Result<(), EngineError> {
    let fits = !turn.is_empty()
        && turn.len() <= crate::coord::delivery::codex::TURN_ID_BYTES_MAX
        && turn.bytes().all(|byte| byte.is_ascii_graphic());
    if fits {
        Ok(())
    } else {
        Err(EngineError("message_rows_turn_invalid".to_owned()))
    }
}

/// The messages one delivery carried into a turn, from a plugin: at most `PENDING_MAX`
/// ids into one bounded turn id. Inputs: the ids and the turn id. Output: the engine ids,
/// or `message_rows_carried_too_many`, `message_rows_turn_invalid` or
/// `message_rows_id_invalid`.
fn row_carried(carried: Vec<u64>, turn: &str) -> Result<Vec<MessageId>, EngineError> {
    if carried.len() > PENDING_MAX {
        return Err(EngineError("message_rows_carried_too_many".to_owned()));
    }
    row_turn(turn)?;
    carried.into_iter().map(row_id).collect()
}

/// A list of messages handed back to a plugin. Input: the messages. Output: the same
/// messages as the SDK carries them.
fn sdk_messages(messages: Vec<Message>) -> Vec<message_rows::Message> {
    messages.into_iter().map(sdk_message).collect()
}

impl message_rows::Provide for MessageRows<'_> {
    fn send(
        &self,
        _caller: &'static str,
        message: message_rows::NewMessage,
        now: u64,
    ) -> Result<u64, Refusal> {
        let (message, now) =
            self.admit(row_new_message(message).and_then(|message| Ok((message, row_time(now)?))))?;
        self.serve(|| send(self.db, message, now).map(sdk_id))
    }

    fn reply(
        &self,
        _caller: &'static str,
        by: message_rows::Party,
        message: u64,
        body: String,
        now: u64,
    ) -> Result<u64, Refusal> {
        let (by, message, now) =
            self.admit(row_party(by).and_then(|by| Ok((by, row_id(message)?, row_time(now)?))))?;
        self.serve(|| reply(self.db, by, message, body, now).map(sdk_id))
    }

    fn withdraw(&self, _caller: &'static str, message: u64, now: u64) -> Result<bool, Refusal> {
        let (message, now) =
            self.admit(row_id(message).and_then(|message| Ok((message, row_time(now)?))))?;
        self.serve(|| withdraw(self.db, message, now))
    }

    fn pending(
        &self,
        _caller: &'static str,
        agent: u64,
        limit: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        let agent = self.admit(row_id(agent))?;
        self.serve(|| pending(self.db, agent, usize::from(limit)).map(sdk_messages))
    }

    fn unread(
        &self,
        _caller: &'static str,
        agent: u64,
        limit: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        let agent = self.admit(row_id(agent))?;
        self.serve(|| unread(self.db, agent, usize::from(limit)).map(sdk_messages))
    }

    fn unseen(
        &self,
        _caller: &'static str,
        agent: u64,
        started: u64,
        limit: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        let (agent, started) =
            self.admit(row_id(agent).and_then(|agent| Ok((agent, row_time(started)?))))?;
        self.serve(|| unseen(self.db, agent, started, usize::from(limit)).map(sdk_messages))
    }

    fn outbox(
        &self,
        _caller: &'static str,
        agent: u64,
        limit: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        let agent = self.admit(row_id(agent))?;
        self.serve(|| outbox(self.db, agent, usize::from(limit)).map(sdk_messages))
    }

    fn mark(
        &self,
        _caller: &'static str,
        message: u64,
        receipt: message_rows::Receipt,
        now: u64,
    ) -> Result<(), Refusal> {
        let (message, now) =
            self.admit(row_id(message).and_then(|message| Ok((message, row_time(now)?))))?;
        self.serve(|| mark(self.db, message, engine_receipt(receipt), now))
    }

    fn message(&self, _caller: &'static str, id: u64) -> Result<message_rows::Message, Refusal> {
        let id = self.admit(row_id(id))?;
        self.serve(|| message(self.db, id).map(sdk_message))
    }

    fn requeue_dead(&self, _caller: &'static str, agent: u64, now: u64) -> Result<u32, Refusal> {
        let (agent, now) =
            self.admit(row_id(agent).and_then(|agent| Ok((agent, row_time(now)?))))?;
        self.serve(|| requeue_dead(self.db, agent, now))
    }

    fn delivered_into(
        &self,
        _caller: &'static str,
        carried: Vec<u64>,
        turn: String,
    ) -> Result<(), Refusal> {
        let carried = self.admit(row_carried(carried, &turn))?;
        self.serve(|| delivered_into(self.db, &carried, &turn))
    }

    fn requeue_aborted(
        &self,
        _caller: &'static str,
        id: u64,
        agent: u64,
        turn: String,
        now: u64,
    ) -> Result<(), Refusal> {
        let (id, agent, now) = self.admit(
            row_turn(&turn).and_then(|()| Ok((row_id(id)?, row_id(agent)?, row_time(now)?))),
        )?;
        self.serve(|| requeue_aborted(self.db, id, agent, &turn, now))
    }
}

#[cfg(test)]
mod tests;
