#[cfg(unix)]
use super::*;
#[cfg(unix)]
use crate::coord::settings::CoordSettings;
#[cfg(unix)]
use crate::coord::tests::{
    NOW, OTHER, PROJECT, agent, agent_in, code, db, note, project, question,
};
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};

/// The message reads and writes are kernel permissions some capability needs, and no
/// bundled plugin but comms holds either one, and at most one plugin does.
#[test]
fn message_rows_is_granted_only_to_comms() {
    for needed in ["message_rows.read", "message_rows.write"] {
        assert!(
            PERMISSIONS
                .iter()
                .any(|permission| permission.needs == needed),
            "{needed} is no capability's needs"
        );
        let holders: Vec<&str> = BUNDLED_GRANTS
            .iter()
            .filter(|grant| grant.permissions.contains(&needed))
            .map(|grant| grant.plugin)
            .collect();
        assert!(holders.len() <= 1, "{needed} held by {holders:?}");
        assert!(
            holders.iter().all(|plugin| *plugin == "comms"),
            "{needed} held by {holders:?}"
        );
    }
}

#[cfg(unix)]
fn routed(connection: &Connection, message: NewMessage) -> Party {
    let id = send(connection, message, NOW).unwrap();
    super::message(connection, id).unwrap().to
}

#[cfg(unix)]
#[test]
fn a_prompt_goes_to_its_agent_and_only_reply_answers_it() {
    let connection = db();
    let sub = agent(&connection, "sub", None);
    let id = send(
        &connection,
        note(
            Party::Owner,
            Party::Agent(sub),
            MessageKind::Prompt,
            "Write the docs.",
        ),
        NOW,
    )
    .unwrap();
    let sent = super::message(&connection, id).unwrap();
    assert_eq!(
        (sent.from, sent.to, sent.kind, sent.receipt),
        (
            Party::Owner,
            Party::Agent(sub),
            MessageKind::Prompt,
            Receipt::Sent
        )
    );
    assert_eq!(pending(&connection, sub, 10).unwrap(), vec![sent]);
    assert_eq!(
        code(send(
            &connection,
            note(Party::Agent(sub), Party::Owner, MessageKind::Reply, "Done."),
            NOW
        )),
        "coord_reply_invalid"
    );
    let answer = reply(&connection, Party::Agent(sub), id, "Done.".into(), NOW + 1).unwrap();
    let answered = super::message(&connection, answer).unwrap();
    assert_eq!(
        (answered.to, answered.kind, answered.reply_to),
        (Party::Owner, MessageKind::Reply, Some(id))
    );
    assert_eq!(
        super::message(&connection, id).unwrap().receipt,
        Receipt::Replied
    );
    let noted = send(
        &connection,
        note(Party::Owner, Party::Agent(sub), MessageKind::Note, "FYI."),
        NOW,
    )
    .unwrap();
    assert_eq!(
        code(reply(
            &connection,
            Party::Agent(sub),
            noted,
            "Ok.".into(),
            NOW
        )),
        "coord_reply_invalid"
    );
    let other = agent(&connection, "sub", None);
    assert_eq!(
        code(reply(
            &connection,
            Party::Agent(other),
            id,
            "Me too.".into(),
            NOW
        )),
        "coord_reply_not_addressed"
    );
}

#[cfg(unix)]
#[test]
fn a_question_for_the_owner_is_answered_only_by_the_owner() {
    let connection = db();
    let lead = agent(&connection, "sub", None);
    let sub = agent(&connection, "sub", Some(lead));
    let asked = question(sub, QuestionFor::Me, Severity::Normal, "May I delete it?");
    assert_eq!(routed(&connection, asked.clone()), Party::Owner);
    let id = send(&connection, asked, NOW).unwrap();
    assert_eq!(
        code(reply(
            &connection,
            Party::Agent(lead),
            id,
            "Yes.".into(),
            NOW
        )),
        "coord_question_for_owner"
    );
    let answer = reply(&connection, Party::Owner, id, "Yes.".into(), NOW).unwrap();
    assert_eq!(
        super::message(&connection, answer).unwrap().to,
        Party::Agent(sub)
    );
    assert_eq!(
        super::message(&connection, id).unwrap().receipt,
        Receipt::Replied
    );
}

#[cfg(unix)]
#[test]
fn a_question_for_the_lead_goes_up_the_team_and_for_the_master_needs_one() {
    let connection = db();
    let lead = agent(&connection, "sub", None);
    let sub = agent(&connection, "sub", Some(lead));
    assert_eq!(
        code(send(
            &connection,
            question(lead, QuestionFor::Master, Severity::Low, "Which branch?"),
            NOW
        )),
        "coord_master_absent"
    );
    let stopped = agent_in(&connection, PROJECT, "master", None, "stopped");
    assert_eq!(
        code(send(
            &connection,
            question(lead, QuestionFor::Lead, Severity::Low, "Which branch?"),
            NOW
        )),
        "coord_master_absent",
        "a stopped master {stopped} is no master"
    );
    let master = agent(&connection, "master", None);
    assert_eq!(
        routed(
            &connection,
            question(sub, QuestionFor::Lead, Severity::Low, "Q1")
        ),
        Party::Agent(lead)
    );
    assert_eq!(
        routed(
            &connection,
            question(lead, QuestionFor::Lead, Severity::Low, "Q2")
        ),
        Party::Agent(master)
    );
    assert_eq!(
        routed(
            &connection,
            question(sub, QuestionFor::Master, Severity::Low, "Q3")
        ),
        Party::Agent(master)
    );
    assert_eq!(
        routed(
            &connection,
            question(master, QuestionFor::Lead, Severity::Low, "Q4")
        ),
        Party::Owner
    );
    assert_eq!(
        routed(
            &connection,
            question(master, QuestionFor::Master, Severity::Low, "Q5")
        ),
        Party::Owner
    );
    settings::write(
        &connection,
        &project(),
        &CoordSettings {
            questions_to: QuestionsTo::Me,
            ..CoordSettings::default()
        },
    )
    .unwrap();
    assert_eq!(
        routed(
            &connection,
            question(sub, QuestionFor::Lead, Severity::Low, "Q6")
        ),
        Party::Owner
    );
    assert_eq!(
        routed(
            &connection,
            question(lead, QuestionFor::Lead, Severity::Low, "Q7")
        ),
        Party::Agent(master)
    );
}

#[cfg(unix)]
#[test]
fn a_question_passed_up_keeps_its_severity_and_its_addressee() {
    let connection = db();
    let master = agent(&connection, "master", None);
    let lead = agent(&connection, "sub", None);
    let sibling = agent(&connection, "sub", None);
    let sub = agent(&connection, "sub", Some(lead));
    let first = send(
        &connection,
        question(
            sub,
            QuestionFor::Lead,
            Severity::High,
            "Can I drop the table?",
        ),
        NOW,
    )
    .unwrap();
    let passed = |from: AgentId, severity: Severity, earlier: MessageId| NewMessage {
        reply_to: Some(earlier),
        ..question(from, QuestionFor::Master, severity, "Passed up.")
    };
    assert_eq!(
        code(send(
            &connection,
            passed(lead, Severity::Normal, first),
            NOW
        )),
        "coord_question_severity_lowered"
    );
    assert_eq!(
        code(send(
            &connection,
            passed(sibling, Severity::High, first),
            NOW
        )),
        "coord_question_forward_invalid"
    );
    assert_eq!(
        routed(&connection, passed(lead, Severity::High, first)),
        Party::Agent(master)
    );
    let mine = send(
        &connection,
        question(sub, QuestionFor::Me, Severity::Low, "Owner only."),
        NOW,
    )
    .unwrap();
    assert_eq!(
        code(send(&connection, passed(lead, Severity::Low, mine), NOW)),
        "coord_question_for_owner"
    );
    let prompt = send(
        &connection,
        note(
            Party::Owner,
            Party::Agent(lead),
            MessageKind::Prompt,
            "Do it.",
        ),
        NOW,
    )
    .unwrap();
    assert_eq!(
        code(send(&connection, passed(lead, Severity::Low, prompt), NOW)),
        "coord_question_forward_invalid"
    );
}

#[cfg(unix)]
#[test]
fn a_message_is_checked_and_a_repeated_key_returns_the_first_id() {
    let connection = db();
    let sub = agent(&connection, "sub", None);
    let elsewhere = agent_in(&connection, OTHER, "sub", None, "working");
    let keyed = |from: Party, to: Party, key: &str| NewMessage {
        idempotency_key: Some(key.into()),
        ..note(from, to, MessageKind::Note, "Once.")
    };
    let first = send(
        &connection,
        keyed(Party::Agent(sub), Party::Owner, "k-1"),
        NOW,
    )
    .unwrap();
    assert_eq!(
        send(
            &connection,
            keyed(Party::Agent(sub), Party::Owner, "k-1"),
            NOW
        )
        .unwrap(),
        first
    );
    let owner = send(
        &connection,
        keyed(Party::Owner, Party::Agent(sub), "k-1"),
        NOW,
    )
    .unwrap();
    assert_ne!(owner, first);
    assert_eq!(
        send(
            &connection,
            keyed(Party::Owner, Party::Agent(sub), "k-1"),
            NOW
        )
        .unwrap(),
        owner
    );
    for key in ["", "has space", "k".repeat(KEY_BYTES_MAX + 1).as_str()] {
        assert_eq!(
            code(send(
                &connection,
                keyed(Party::Owner, Party::Agent(sub), key),
                NOW
            )),
            "coord_key_invalid"
        );
    }
    let tagged = NewMessage {
        question: Some((QuestionFor::Me, Severity::Low)),
        ..note(Party::Agent(sub), Party::Owner, MessageKind::Note, "Tags.")
    };
    assert_eq!(
        code(send(&connection, tagged, NOW)),
        "coord_question_tags_invalid"
    );
    assert_eq!(
        code(send(
            &connection,
            note(
                Party::Agent(sub),
                Party::Owner,
                MessageKind::Question,
                "No tags?"
            ),
            NOW
        )),
        "coord_question_tags_missing"
    );
    assert_eq!(
        code(send(
            &connection,
            note(
                Party::Agent(sub),
                Party::Agent(sub),
                MessageKind::Note,
                "Me."
            ),
            NOW
        )),
        "coord_message_self"
    );
    assert_eq!(
        code(send(
            &connection,
            note(
                Party::Agent(sub),
                Party::Engine,
                MessageKind::Note,
                "Engine."
            ),
            NOW
        )),
        "coord_recipient_invalid"
    );
    assert_eq!(
        code(send(
            &connection,
            note(
                Party::Owner,
                Party::Agent(elsewhere),
                MessageKind::Note,
                "Far."
            ),
            NOW
        )),
        "coord_agent_unknown"
    );
    for body in [
        String::new(),
        "  ".into(),
        "bell\u{7}".into(),
        "x".repeat(BODY_BYTES_MAX + 1),
    ] {
        assert_eq!(
            code(send(
                &connection,
                note(Party::Owner, Party::Agent(sub), MessageKind::Note, &body),
                NOW
            )),
            "coord_text_invalid"
        );
    }
    let unknown_work = NewMessage {
        work: Some(999),
        ..note(Party::Owner, Party::Agent(sub), MessageKind::Note, "Work.")
    };
    assert_eq!(
        code(send(&connection, unknown_work, NOW)),
        "coord_work_unknown"
    );
}

#[cfg(unix)]
#[test]
fn a_receipt_only_moves_forward_and_a_dead_agent_s_unread_mail_is_requeued() {
    let connection = db();
    let sub = agent(&connection, "sub", None);
    let post = |body: &str| {
        send(
            &connection,
            note(Party::Owner, Party::Agent(sub), MessageKind::Prompt, body),
            NOW,
        )
        .unwrap()
    };
    let receipt = |id| super::message(&connection, id).unwrap().receipt;
    let walked = post("Walk.");
    for next in [
        Receipt::Delivered,
        Receipt::Delivered,
        Receipt::Read,
        Receipt::Replied,
    ] {
        mark(&connection, walked, next, NOW).unwrap();
        assert_eq!(receipt(walked), next);
    }
    let read = post("Read.");
    mark(&connection, read, Receipt::Read, NOW).unwrap();
    assert_eq!(
        code(mark(&connection, read, Receipt::Delivered, NOW)),
        "coord_receipt_stale"
    );
    assert_eq!(
        code(mark(&connection, read, Receipt::Failed, NOW)),
        "coord_receipt_stale"
    );
    let failed = post("Failed.");
    mark(&connection, failed, Receipt::Failed, NOW).unwrap();
    assert_eq!(
        code(mark(&connection, failed, Receipt::Read, NOW)),
        "coord_receipt_stale"
    );
    let delivered = post("Delivered.");
    mark(&connection, delivered, Receipt::Delivered, NOW).unwrap();
    let typed = post("Typed.");
    mark(&connection, typed, Receipt::Typed, NOW).unwrap();
    let waiting = post("Waiting.");
    assert_eq!(requeue_dead(&connection, sub, NOW + 1).unwrap(), 2);
    for (id, expected) in [
        (delivered, Receipt::Sent),
        (typed, Receipt::Sent),
        (waiting, Receipt::Sent),
        (read, Receipt::Read),
        (walked, Receipt::Replied),
        (failed, Receipt::Failed),
    ] {
        assert_eq!(receipt(id), expected, "{id}");
    }
    assert!(Receipt::Sent.unread() && Receipt::Typed.unread() && !Receipt::Read.unread());
}

#[cfg(unix)]
#[test]
fn pending_lists_only_sent_mail_oldest_first_up_to_its_cap() {
    let connection = db();
    let sub = agent(&connection, "sub", None);
    let ids: Vec<MessageId> = (0..PENDING_MAX + 6)
        .map(|n| {
            send(
                &connection,
                note(
                    Party::Owner,
                    Party::Agent(sub),
                    MessageKind::Note,
                    &format!("n{n}"),
                ),
                NOW,
            )
            .unwrap()
        })
        .collect();
    mark(&connection, ids[0], Receipt::Delivered, NOW).unwrap();
    let listed: Vec<MessageId> = pending(&connection, sub, usize::MAX)
        .unwrap()
        .into_iter()
        .map(|message| message.id)
        .collect();
    assert_eq!(listed, ids[1..=PENDING_MAX].to_vec());
    assert_eq!(pending(&connection, sub, 3).unwrap().len(), 3);
    assert_eq!(unread(&connection, sub, usize::MAX).unwrap()[0].id, ids[0]);
}

/// The plan lines SQLite gives one statement, each placeholder bound to 1 so the
/// statement runs as prepared. Inputs: the connection and the statement. Output: each
/// plan line's detail.
#[cfg(unix)]
fn plan(connection: &Connection, sql: &str) -> Vec<String> {
    let mut statement = connection
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap();
    let bound = vec![1_i64; statement.parameter_count()];
    let lines = statement
        .query_map(rusqlite::params_from_iter(bound), |row| {
            row.get::<_, String>(3)
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(!lines.is_empty(), "no plan for {sql}");
    lines
}

/// Asserts that a statement searches `coord_messages` or `coord_work` through the named
/// access and never scans the whole table. Inputs: the connection, the statement and the
/// access text a plan line must hold.
#[cfg(unix)]
fn searches(connection: &Connection, sql: &str, access: &str) {
    let lines = plan(connection, sql);
    assert!(
        lines.iter().any(|line| line.contains(access)),
        "{access} not in {lines:?} for {sql}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.starts_with("SCAN coord_messages")
                || line.starts_with("SCAN coord_work")),
        "a full scan in {lines:?} for {sql}"
    );
}

/// The reads and the requeue for one recipient search the recipient index.
#[cfg(unix)]
#[test]
fn the_recipient_statements_search_the_recipient_index() {
    let connection = db();
    for sql in [
        select_messages(PENDING_FILTER),
        select_messages(UNREAD_FILTER),
        select_messages(UNSEEN_FILTER),
        REQUEUE_DEAD_SQL.to_owned(),
    ] {
        searches(
            &connection,
            &sql,
            "SEARCH coord_messages USING INDEX coord_messages_to",
        );
    }
}

/// The idempotency read and the outbox search the sender key index; the outbox may sort
/// its one agent's rows in a temporary tree.
#[cfg(unix)]
#[test]
fn the_sender_statements_search_the_sender_key_index() {
    let connection = db();
    for sql in [FIRST_BY_KEY_SQL.to_owned(), select_messages(OUTBOX_FILTER)] {
        searches(
            &connection,
            &sql,
            "SEARCH coord_messages USING INDEX sqlite_autoindex_coord_messages_1",
        );
    }
    println!(
        "outbox plan {:?}",
        plan(&connection, &select_messages(OUTBOX_FILTER))
    );
}

/// Every statement on one message or one unit of work searches its primary key.
#[cfg(unix)]
#[test]
fn the_by_id_statements_search_the_primary_key() {
    let connection = db();
    for sql in [
        WITHDRAW_SQL,
        DELIVERED_INTO_SQL,
        REQUEUE_ABORTED_SQL,
        SET_RECEIPT_SQL,
    ] {
        searches(
            &connection,
            sql,
            "SEARCH coord_messages USING INTEGER PRIMARY KEY",
        );
    }
    searches(
        &connection,
        WORK_IN_SQL,
        "SEARCH coord_work USING INTEGER PRIMARY KEY",
    );
}

/// The absent provider refuses every message store call with `cap_provider_absent`.
#[test]
fn absent_provider_refuses_every_message_rows_call() {
    use crate::security_caps::Absent;
    use sdk::Refusal;
    use sdk::generated::message_rows::{
        self as rows, MessageKind as Kind, Party as Who, PartyKind, Provide,
    };
    let owner = Who {
        kind: PartyKind::Owner,
        agent: None,
    };
    let refusals: [Result<(), Refusal>; 12] = [
        Absent
            .send(
                "comms",
                rows::NewMessage {
                    project: "p".to_owned(),
                    from: owner,
                    to: owner,
                    kind: Kind::Note,
                    question_for: None,
                    severity: None,
                    work: None,
                    reply_to: None,
                    body: "b".to_owned(),
                    idempotency_key: None,
                },
                1,
            )
            .map(drop),
        Absent.reply("comms", owner, 1, "b".to_owned(), 1).map(drop),
        Absent.withdraw("comms", 1, 1).map(drop),
        Absent.pending("comms", 1, 1).map(drop),
        Absent.unread("comms", 1, 1).map(drop),
        Absent.unseen("comms", 1, 1, 1).map(drop),
        Absent.outbox("comms", 1, 1).map(drop),
        Absent.mark("comms", 1, rows::Receipt::Read, 1),
        Absent.message("comms", 1).map(drop),
        Absent.requeue_dead("comms", 1, 1).map(drop),
        Absent.delivered_into("comms", vec![1], "t".to_owned()),
        Absent.requeue_aborted("comms", 1, 1, "t".to_owned(), 1),
    ];
    for refused in refusals {
        assert_eq!(
            refused,
            Err(Refusal::Failed {
                code: "cap_provider_absent".to_owned()
            })
        );
    }
}

#[cfg(unix)]
use bus_gateway::{AllOn, Grants, Switches};
#[cfg(unix)]
use kernel_plugin_host::permission::{BundledGrant, Tier};
#[cfg(unix)]
use sdk::generated::message_rows::Provide;

/// The comms grant the rows hand the gateway: both message permissions, no capability.
#[cfg(unix)]
static COMMS: [BundledGrant; 1] = [BundledGrant {
    plugin: COMMS_PLUGIN,
    tier: Tier::T1,
    permissions: &["message_rows.read", "message_rows.write"],
    essential: true,
    capabilities: &[],
    subscribes: &[],
}];

/// The grant table holding only the comms grant. Output: the table.
#[cfg(unix)]
fn comms_grants() -> Grants {
    Grants::from_table(&COMMS, &PERMISSIONS).unwrap()
}

/// Switches with only the comms plugin turned off.
#[cfg(unix)]
struct CommsOff;

#[cfg(unix)]
impl Switches for CommsOff {
    fn is_on(&self, plugin: &str) -> bool {
        plugin != COMMS_PLUGIN
    }
}

/// How many messages the store holds. Input: the database. Output: the count.
#[cfg(unix)]
fn stored(connection: &Connection) -> i64 {
    connection
        .query_row("SELECT COUNT(*) FROM coord_messages", [], |row| row.get(0))
        .unwrap()
}

/// A plugin send entry that returns an id without calling its host. Inputs: as the
/// plugin's send. Output: a made-up id.
#[cfg(unix)]
fn skips_its_host(_: &dyn sdk::Host, _: message_rows::NewMessage, _: u64) -> Result<u64, Refusal> {
    Ok(1)
}

/// A message to an agent from the owner, as the plugin carries it. Input: the agent and
/// the project. Output: the message.
#[cfg(unix)]
fn sdk_prompt(to: u64, project: &str) -> message_rows::NewMessage {
    message_rows::NewMessage {
        project: project.to_owned(),
        from: message_rows::Party {
            kind: message_rows::PartyKind::Owner,
            agent: None,
        },
        to: message_rows::Party {
            kind: message_rows::PartyKind::Agent,
            agent: Some(to),
        },
        kind: message_rows::MessageKind::Prompt,
        question_for: None,
        severity: None,
        work: None,
        reply_to: None,
        body: "Write the docs.".to_owned(),
        idempotency_key: None,
    }
}

/// The refusal code a provider call returned. Input: the result. Output: the code.
#[cfg(unix)]
fn rejected<T: std::fmt::Debug>(result: Result<T, Refusal>) -> String {
    match result {
        Err(Refusal::Rejected { code }) => code,
        other => panic!("expected a rejection, got {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn a_switched_off_comms_refuses_a_send_and_stores_nothing() {
    let connection = db();
    let sub = agent(&connection, "sub", None);
    let before = stored(&connection);
    let sent = send_with(
        message_rows::send,
        &comms_grants(),
        &CommsOff,
        &EngineRefusals::new(),
        &connection,
        note(
            Party::Owner,
            Party::Agent(sub),
            MessageKind::Prompt,
            "Write the docs.",
        ),
        NOW,
    );
    assert_eq!(sent, Err(EngineError("plugin_call_refused".to_owned())));
    assert_eq!(stored(&connection), before);
}

#[cfg(unix)]
#[test]
fn a_switched_off_comms_refuses_an_owner_answer_and_leaves_the_question_open() {
    let connection = db();
    let sub = agent(&connection, "sub", None);
    let id = send(
        &connection,
        question(sub, QuestionFor::Me, Severity::Normal, "May I delete it?"),
        NOW,
    )
    .unwrap();
    let answered = reply_with(
        message_rows::reply,
        &comms_grants(),
        &CommsOff,
        &EngineRefusals::new(),
        &connection,
        Party::Owner,
        id,
        "Yes.".into(),
        NOW,
    );
    assert_eq!(answered, Err(EngineError("plugin_call_refused".to_owned())));
    assert_eq!(
        super::message(&connection, id).unwrap().receipt,
        Receipt::Sent
    );
}

#[cfg(unix)]
#[test]
fn a_switched_off_comms_refuses_a_withdraw_and_leaves_the_question_open() {
    let connection = db();
    let sub = agent(&connection, "sub", None);
    let id = send(
        &connection,
        question(sub, QuestionFor::Me, Severity::Normal, "May I delete it?"),
        NOW,
    )
    .unwrap();
    let ended = withdraw_with(
        message_rows::withdraw,
        &comms_grants(),
        &CommsOff,
        &EngineRefusals::new(),
        &connection,
        id,
        NOW,
    );
    assert_eq!(ended, Err(EngineError("plugin_call_refused".to_owned())));
    assert_eq!(
        super::message(&connection, id).unwrap().receipt,
        Receipt::Sent
    );
}

#[cfg(unix)]
#[test]
fn an_entry_that_skips_its_host_call_is_plugin_call_invalid_and_stores_nothing() {
    let connection = db();
    let sub = agent(&connection, "sub", None);
    let before = stored(&connection);
    let sent = send_with(
        skips_its_host,
        &comms_grants(),
        &AllOn,
        &EngineRefusals::new(),
        &connection,
        note(
            Party::Owner,
            Party::Agent(sub),
            MessageKind::Prompt,
            "Write the docs.",
        ),
        NOW,
    );
    assert_eq!(sent, Err(EngineError("plugin_call_invalid".to_owned())));
    assert_eq!(stored(&connection), before);
}

#[cfg(unix)]
#[test]
fn a_send_through_comms_stores_the_same_row_as_the_direct_send() {
    let through = db();
    let direct = db();
    let message = |connection: &Connection| {
        let sub = agent(connection, "sub", None);
        note(
            Party::Owner,
            Party::Agent(sub),
            MessageKind::Prompt,
            "Write the docs.",
        )
    };
    let sent = message(&through);
    let id = send_with(
        message_rows::send,
        &comms_grants(),
        &AllOn,
        &EngineRefusals::new(),
        &through,
        sent,
        NOW,
    )
    .unwrap();
    let kept = send(&direct, message(&direct), NOW).unwrap();
    assert_eq!(
        super::message(&through, id).unwrap(),
        super::message(&direct, kept).unwrap()
    );
}

#[cfg(unix)]
#[test]
#[should_panic(expected = "the engine clock")]
fn a_send_at_a_time_before_1970_is_an_engine_bug() {
    let connection = db();
    let sub = agent(&connection, "sub", None);
    let _ = send_with(
        message_rows::send,
        &comms_grants(),
        &AllOn,
        &EngineRefusals::new(),
        &connection,
        note(
            Party::Owner,
            Party::Agent(sub),
            MessageKind::Prompt,
            "Write the docs.",
        ),
        -1,
    );
}

#[cfg(unix)]
#[test]
fn the_provider_refuses_an_id_over_i64() {
    let connection = db();
    let rows = MessageRows::new(&connection);
    assert_eq!(
        rejected(rows.withdraw(COMMS_PLUGIN, u64::MAX, 0)),
        "message_rows_id_invalid"
    );
    assert_eq!(
        rejected(rows.send(COMMS_PLUGIN, sdk_prompt(u64::MAX, PROJECT), 0)),
        "message_rows_id_invalid"
    );
}

/// A plugin time past i64 is refused at the provider with its code, whichever call carries
/// it, and nothing is stored.
#[cfg(unix)]
#[test]
fn the_provider_refuses_a_time_over_i64() {
    let connection = db();
    let rows = MessageRows::new(&connection);
    assert_eq!(
        rejected(rows.withdraw(COMMS_PLUGIN, 1, u64::MAX)),
        "message_rows_time_invalid"
    );
    assert_eq!(
        rejected(rows.send(COMMS_PLUGIN, sdk_prompt(1, PROJECT), u64::MAX)),
        "message_rows_time_invalid"
    );
    assert_eq!(stored(&connection), 0);
}

#[cfg(unix)]
#[test]
fn the_provider_refuses_a_question_with_one_tag() {
    let connection = db();
    let sub = agent(&connection, "sub", None);
    let rows = MessageRows::new(&connection);
    let half = message_rows::NewMessage {
        kind: message_rows::MessageKind::Question,
        question_for: Some(message_rows::QuestionFor::Me),
        severity: None,
        ..sdk_prompt(u64::try_from(sub).unwrap(), PROJECT)
    };
    assert_eq!(
        rejected(rows.send(COMMS_PLUGIN, half, 0)),
        "coord_question_tags_invalid"
    );
}

#[cfg(unix)]
#[test]
fn the_provider_refuses_a_party_whose_kind_and_agent_disagree() {
    let connection = db();
    let rows = MessageRows::new(&connection);
    let nobody = message_rows::NewMessage {
        to: message_rows::Party {
            kind: message_rows::PartyKind::Agent,
            agent: None,
        },
        ..sdk_prompt(1, PROJECT)
    };
    assert_eq!(
        rejected(rows.send(COMMS_PLUGIN, nobody, 0)),
        "message_rows_party_invalid"
    );
    let owner_with_id = message_rows::Party {
        kind: message_rows::PartyKind::Owner,
        agent: Some(1),
    };
    assert_eq!(
        rejected(rows.reply(COMMS_PLUGIN, owner_with_id, 1, "Yes.".into(), 0)),
        "message_rows_party_invalid"
    );
}

#[cfg(unix)]
#[test]
fn the_provider_refuses_a_project_id_the_engine_would_refuse() {
    let connection = db();
    let rows = MessageRows::new(&connection);
    assert_eq!(
        rejected(rows.send(COMMS_PLUGIN, sdk_prompt(1, ""), 0)),
        "message_rows_project_invalid"
    );
}

#[cfg(unix)]
#[test]
fn the_provider_refuses_a_carried_list_over_the_pending_cap() {
    let connection = db();
    let rows = MessageRows::new(&connection);
    let carried: Vec<u64> = (1..=u64::try_from(PENDING_MAX).unwrap() + 1).collect();
    assert_eq!(
        rejected(rows.delivered_into(COMMS_PLUGIN, carried, "turn-1".into())),
        "message_rows_carried_too_many"
    );
}

#[cfg(unix)]
#[test]
fn the_provider_refuses_a_turn_over_64_bytes_or_not_printable() {
    let connection = db();
    let rows = MessageRows::new(&connection);
    let long = "t".repeat(crate::coord::delivery::codex::TURN_ID_BYTES_MAX + 1);
    assert_eq!(
        rejected(rows.delivered_into(COMMS_PLUGIN, vec![1], long.clone())),
        "message_rows_turn_invalid"
    );
    assert_eq!(
        rejected(rows.delivered_into(COMMS_PLUGIN, vec![1], "turn\n1".into())),
        "message_rows_turn_invalid"
    );
    assert_eq!(
        rejected(rows.requeue_aborted(COMMS_PLUGIN, 1, 1, long, 0)),
        "message_rows_turn_invalid"
    );
}

/// A comms list entry that returns no messages without calling its host. Inputs: as the
/// plugin's unread. Output: an empty list.
#[cfg(unix)]
fn lists_without_its_host(
    _: &dyn sdk::Host,
    _: u64,
    _: u16,
) -> Result<Vec<message_rows::Message>, Refusal> {
    Ok(Vec::new())
}

/// A database holding one prompt from the owner to a sub-agent and one note the sub-agent
/// sent. Output: the database, the sub-agent and the prompt's id.
#[cfg(unix)]
fn one_prompt() -> (Connection, AgentId, MessageId) {
    let connection = db();
    let sub = agent(&connection, "sub", None);
    let other = agent(&connection, "other", None);
    let id = send(
        &connection,
        note(
            Party::Owner,
            Party::Agent(sub),
            MessageKind::Prompt,
            "Write the docs.",
        ),
        NOW,
    )
    .unwrap();
    send(
        &connection,
        note(
            Party::Agent(sub),
            Party::Agent(other),
            MessageKind::Note,
            "Docs are mine.",
        ),
        NOW,
    )
    .unwrap();
    (connection, sub, id)
}

#[cfg(unix)]
#[test]
fn the_reads_through_comms_equal_the_direct_reads() {
    let (connection, sub, id) = one_prompt();
    let grants = comms_grants();
    let sink = EngineRefusals::new();
    assert_eq!(
        unread_with(
            message_rows::unread,
            &grants,
            &AllOn,
            &sink,
            &connection,
            sub,
            20
        )
        .unwrap(),
        unread(&connection, sub, 20).unwrap()
    );
    assert_eq!(
        outbox_with(
            message_rows::outbox,
            &grants,
            &AllOn,
            &sink,
            &connection,
            sub,
            10
        )
        .unwrap(),
        outbox(&connection, sub, 10).unwrap()
    );
    assert_eq!(
        message_with(
            message_rows::message,
            &grants,
            &AllOn,
            &sink,
            &connection,
            id
        )
        .unwrap(),
        super::message(&connection, id).unwrap()
    );
    mark_with(
        message_rows::mark,
        &grants,
        &AllOn,
        &sink,
        &connection,
        MarkCall {
            message: id,
            receipt: Receipt::Read,
            now: NOW,
        },
    )
    .unwrap();
    assert_eq!(
        super::message(&connection, id).unwrap().receipt,
        Receipt::Read
    );
    assert_eq!(sink.count(COMMS_PLUGIN), 0);
}

#[cfg(unix)]
#[test]
fn a_switched_off_comms_refuses_every_read_and_marks_nothing() {
    let (connection, sub, id) = one_prompt();
    let grants = comms_grants();
    let sink = EngineRefusals::new();
    let refused = "plugin_call_refused";
    assert_eq!(
        unread_with(
            message_rows::unread,
            &grants,
            &CommsOff,
            &sink,
            &connection,
            sub,
            20
        )
        .unwrap_err()
        .0,
        refused
    );
    assert_eq!(
        outbox_with(
            message_rows::outbox,
            &grants,
            &CommsOff,
            &sink,
            &connection,
            sub,
            10
        )
        .unwrap_err()
        .0,
        refused
    );
    assert_eq!(
        message_with(
            message_rows::message,
            &grants,
            &CommsOff,
            &sink,
            &connection,
            id
        )
        .unwrap_err()
        .0,
        refused
    );
    assert_eq!(
        mark_with(
            message_rows::mark,
            &grants,
            &CommsOff,
            &sink,
            &connection,
            MarkCall {
                message: id,
                receipt: Receipt::Read,
                now: NOW,
            },
        )
        .unwrap_err()
        .0,
        refused
    );
    assert_eq!(
        super::message(&connection, id).unwrap().receipt,
        Receipt::Sent
    );
    assert_eq!(sink.count(COMMS_PLUGIN), 4);
    assert_eq!(sink.pending_len(), 0, "a plugin turned off is never queued");
}

#[cfg(unix)]
#[test]
fn a_read_entry_that_skips_its_host_call_is_plugin_call_invalid() {
    let (connection, sub, _) = one_prompt();
    assert_eq!(
        unread_with(
            lists_without_its_host,
            &comms_grants(),
            &AllOn,
            &EngineRefusals::new(),
            &connection,
            sub,
            20,
        )
        .unwrap_err()
        .0,
        "plugin_call_invalid"
    );
}

#[cfg(unix)]
#[test]
fn a_full_first_refusal_set_still_refuses_a_work_site_read() {
    let (connection, sub, _) = one_prompt();
    let refusals = EngineRefusals::new();
    let refusal = Refusal::NotGranted {
        capability: sdk::settings::SAVE_QUIT.name,
        needs: sdk::settings::SAVE_QUIT.needs,
    };
    for index in 0..crate::sdk_slice::REFUSALS_PENDING_MAX {
        let plugin: &'static str = Box::leak(format!("filler-{index}").into_boxed_str());
        bus_gateway::Refusals::refused(&refusals, plugin, &sdk::settings::SAVE_QUIT, &refusal);
    }
    assert_eq!(
        refusals.pending_len(),
        crate::sdk_slice::REFUSALS_PENDING_MAX
    );
    let ungranted = Grants::from_table(&[], &PERMISSIONS).unwrap();
    assert_eq!(
        unread_with(
            message_rows::unread,
            &ungranted,
            &AllOn,
            &refusals,
            &connection,
            sub,
            20
        )
        .unwrap_err()
        .0,
        "plugin_call_refused"
    );
    assert_eq!(refusals.count(COMMS_PLUGIN), 1);
    assert_eq!(
        refusals.pending_len(),
        crate::sdk_slice::REFUSALS_PENDING_MAX
    );
}
