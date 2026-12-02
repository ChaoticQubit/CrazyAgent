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
