use super::*;
use rusqlite::Connection;

fn store() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    initialize(&db).unwrap();
    db
}

fn new(project: &str, key: &str) -> NewQuestion {
    NewQuestion {
        project: project.into(),
        key: key.into(),
        question: "Land these changes?".into(),
        kind: Kind::Single,
        options: vec!["Yes".into(), "No".into()],
        recommended: Some("Yes".into()),
        context: None,
    }
}

fn text(project: &str, key: &str) -> NewQuestion {
    NewQuestion {
        kind: Kind::Text,
        options: Vec::new(),
        recommended: None,
        ..new(project, key)
    }
}

fn ask_one(db: &mut Connection, asker: &str, ask_new: &NewQuestion) -> Result<u64, StorageError> {
    let tx = db.transaction().unwrap();
    let id = ask(&tx, asker, ask_new, 1_000)?;
    tx.commit().unwrap();
    Ok(id)
}

fn settle_one(
    db: &mut Connection,
    id: u64,
    version: u64,
    how: How,
) -> Result<Settlement, StorageError> {
    let tx = db.transaction().unwrap();
    let settled = settle(&tx, id, version, how, 2_000)?;
    tx.commit().unwrap();
    Ok(settled)
}

fn row_count(db: &Connection) -> i64 {
    db.query_row("SELECT COUNT(*) FROM questions", [], |row| row.get(0))
        .unwrap()
}

fn refused(result: Result<u64, StorageError>) -> String {
    result.unwrap_err().0
}

#[test]
fn the_bounds_are_the_2_4_4_values() {
    assert_eq!(PENDING_PER_ASKER_MAX, 8);
    assert_eq!(PENDING_PER_PROJECT_MAX, 64);
    assert_eq!(KEPT_PER_PROJECT_MAX, 1024);
    assert_eq!(LISTED_MAX, 50);
    assert_eq!(LISTED_BYTES_MAX, 48 * 1024);
    assert_eq!(COUNTED_PROJECTS_MAX, 256);
    assert_eq!(QUESTION_BYTES_MAX, 2048);
    assert_eq!(OPTIONS_MAX, 6);
    assert_eq!(OPTIONS_MIN, 2);
    assert_eq!(OPTION_BYTES_MAX, 200);
    assert_eq!(RECOMMENDED_BYTES_MAX, 200);
    assert_eq!(CONTEXT_BYTES_MAX, 4096);
    assert_eq!(ANSWER_BYTES_MAX, 4096);
    assert_eq!(ASKER_NAME_BYTES_MAX, 512);
}

#[test]
fn an_ask_with_a_pending_key_returns_the_same_id() {
    let mut db = store();
    let first = ask_one(&mut db, "workflow:r1.fix", &new("p1", "r1.s1")).unwrap();
    let again = ask_one(&mut db, "workflow:r1.fix", &new("p1", "r1.s1")).unwrap();
    assert_eq!(first, again);
    assert_eq!(row_count(&db), 1);
    let other = ask_one(&mut db, "workflow:r1.fix", &new("p1", "r1.s2")).unwrap();
    assert_ne!(first, other);
    let elsewhere = ask_one(&mut db, "workflow:r1.fix", &new("p2", "r1.s1")).unwrap();
    assert_ne!(first, elsewhere);
    assert_eq!(row_count(&db), 3);
}

#[test]
fn a_settled_key_asks_a_new_question() {
    let mut db = store();
    let first = ask_one(&mut db, "workflow:r1.fix", &new("p1", "r1.s1")).unwrap();
    assert_eq!(
        settle_one(&mut db, first, 1, How::Dismiss),
        Ok(Settlement::Settled)
    );
    let second = ask_one(&mut db, "workflow:r1.fix", &new("p1", "r1.s1")).unwrap();
    assert_ne!(first, second);
}

#[test]
fn a_full_asker_still_gets_the_pending_id_for_a_known_key() {
    let mut db = store();
    let mut ids = Vec::new();
    for step in 0..8 {
        ids.push(ask_one(&mut db, "a", &new("p1", &format!("r.{step}"))).unwrap());
    }
    assert_eq!(ask_one(&mut db, "a", &new("p1", "r.3")), Ok(ids[3]));
}

#[test]
fn an_answer_stores_the_text_and_moves_the_version_once() {
    let mut db = store();
    let id = ask_one(&mut db, "a", &new("p1", "k")).unwrap();
    let before = read(&db, id).unwrap().unwrap();
    assert_eq!(before.status, Status::Pending);
    assert_eq!(before.version, 1);
    assert_eq!(before.created, 1_000);
    assert_eq!(before.asker, "a");
    assert_eq!(
        settle_one(&mut db, id, 1, How::Answer("Yes".into())),
        Ok(Settlement::Settled)
    );
    let after = read(&db, id).unwrap().unwrap();
    assert_eq!(after.status, Status::Answered);
    assert_eq!(after.answer.as_deref(), Some("Yes"));
    assert_eq!(after.version, 2);
    assert_eq!(after.settled, Some(2_000));
    assert_eq!(after.closed_by, None);
}

#[test]
fn an_answer_naming_an_old_version_is_stale_and_changes_nothing() {
    let mut db = store();
    let id = ask_one(&mut db, "a", &new("p1", "k")).unwrap();
    let before = read(&db, id).unwrap().unwrap();
    for version in [0, 2, 99] {
        assert_eq!(
            settle_one(&mut db, id, version, How::Answer("Yes".into())),
            Ok(Settlement::Stale)
        );
    }
    assert_eq!(read(&db, id).unwrap().unwrap(), before);
}

#[test]
fn a_second_answer_is_stale_and_the_first_stays() {
    let mut db = store();
    let id = ask_one(&mut db, "a", &new("p1", "k")).unwrap();
    assert_eq!(
        settle_one(&mut db, id, 1, How::Answer("Yes".into())),
        Ok(Settlement::Settled)
    );
    let settled = read(&db, id).unwrap().unwrap();
    for how in [
        How::Answer("No".into()),
        How::Dismiss,
        How::Close(ClosedBy::Asker),
    ] {
        for version in [1, settled.version] {
            assert_eq!(
                settle_one(&mut db, id, version, how.clone()),
                Ok(Settlement::Stale)
            );
        }
    }
    assert_eq!(read(&db, id).unwrap().unwrap(), settled);
}

#[test]
fn a_dismiss_and_each_close_set_the_status_and_who_closed() {
    let mut db = store();
    let cases = [
        (How::Dismiss, Status::Dismissed, None),
        (
            How::Close(ClosedBy::Asker),
            Status::Dismissed,
            Some(ClosedBy::Asker),
        ),
        (
            How::Close(ClosedBy::Replaced),
            Status::Dismissed,
            Some(ClosedBy::Replaced),
        ),
        (
            How::Close(ClosedBy::RunEnded),
            Status::Dismissed,
            Some(ClosedBy::RunEnded),
        ),
    ];
    for (index, (how, status, closed_by)) in cases.into_iter().enumerate() {
        let id = ask_one(&mut db, "a", &new("p1", &format!("k{index}"))).unwrap();
        assert_eq!(settle_one(&mut db, id, 1, how), Ok(Settlement::Settled));
        let question = read(&db, id).unwrap().unwrap();
        assert_eq!(question.status, status);
        assert_eq!(question.closed_by, closed_by);
        assert_eq!(question.answer, None);
    }
}

#[test]
fn settling_a_missing_question_is_not_found() {
    let mut db = store();
    assert_eq!(
        settle_one(&mut db, 41, 1, How::Dismiss),
        Err(error("questions_not_found"))
    );
    assert_eq!(read(&db, 41), Ok(None));
}

#[test]
fn the_9th_pending_ask_of_one_asker_is_refused_and_a_settle_frees_a_slot() {
    let mut db = store();
    let mut ids = Vec::new();
    for step in 0..8 {
        ids.push(ask_one(&mut db, "a", &new("p1", &format!("r.{step}"))).unwrap());
    }
    assert_eq!(
        refused(ask_one(&mut db, "a", &new("p1", "r.8"))),
        "questions_asker_full"
    );
    assert!(ask_one(&mut db, "b", &new("p1", "r.8")).is_ok());
    assert!(ask_one(&mut db, "a", &new("p2", "r.8")).is_ok());
    settle_one(&mut db, ids[0], 1, How::Dismiss).unwrap();
    assert!(ask_one(&mut db, "a", &new("p1", "r.9")).is_ok());
}

#[test]
fn the_65th_pending_in_a_project_is_refused() {
    let mut db = store();
    for asker in 0..8 {
        for step in 0..8 {
            ask_one(
                &mut db,
                &format!("a{asker}"),
                &new("p1", &format!("k{asker}.{step}")),
            )
            .unwrap();
        }
    }
    assert_eq!(pending_count(&db, "p1"), Ok(64));
    assert_eq!(
        refused(ask_one(&mut db, "a9", &new("p1", "k9.0"))),
        "questions_full"
    );
    assert!(ask_one(&mut db, "a9", &new("p2", "k9.0")).is_ok());
}

#[test]
fn a_refused_ask_writes_no_row() {
    let mut db = store();
    for step in 0..8 {
        ask_one(&mut db, "a", &new("p1", &format!("r.{step}"))).unwrap();
    }
    let rows = row_count(&db);
    assert!(ask_one(&mut db, "a", &new("p1", "r.8")).is_err());
    assert!(
        ask_one(
            &mut db,
            "b",
            &NewQuestion {
                question: String::new(),
                ..new("p1", "x")
            }
        )
        .is_err()
    );
    assert_eq!(row_count(&db), rows);
}

#[test]
fn a_store_keeps_1024_questions_per_project_and_prunes_the_oldest_settled() {
    let mut db = store();
    let mut first = 0;
    for step in 0..1024 {
        let id = ask_one(&mut db, "a", &new("p1", &format!("k{step}"))).unwrap();
        if step == 0 {
            first = id;
        }
        settle_one(&mut db, id, 1, How::Dismiss).unwrap();
    }
    assert_eq!(row_count(&db), 1024);
    assert!(read(&db, first).unwrap().is_some());
    let id = ask_one(&mut db, "a", &new("p1", "k1024")).unwrap();
    assert_eq!(row_count(&db), 1024);
    assert_eq!(read(&db, first), Ok(None));
    assert!(read(&db, id).unwrap().is_some());
    let other = ask_one(&mut db, "a", &new("p2", "k0")).unwrap();
    assert_eq!(row_count(&db), 1025);
    assert!(read(&db, other).unwrap().is_some());
}

#[test]
fn pruning_never_drops_a_pending_question() {
    let mut db = store();
    let pending = ask_one(&mut db, "keeper", &new("p1", "k")).unwrap();
    for step in 0..1030 {
        let id = ask_one(&mut db, "a", &new("p1", &format!("s{step}"))).unwrap();
        settle_one(&mut db, id, 1, How::Dismiss).unwrap();
    }
    assert_eq!(row_count(&db), 1024);
    assert_eq!(read(&db, pending).unwrap().unwrap().status, Status::Pending);
}

fn many(db: &mut Connection, project: &str, count: usize, asker_prefix: &str) -> Vec<u64> {
    (0..count)
        .map(|index| {
            let asker = format!("{asker_prefix}{}", index / 8);
            ask_one(
                db,
                &asker,
                &text(project, &format!("{asker_prefix}{index}")),
            )
            .unwrap()
        })
        .collect()
}

#[test]
fn a_page_lists_pending_first_oldest_first_then_settled_newest_first() {
    let mut db = store();
    let ids = many(&mut db, "p1", 6, "a");
    settle_one(&mut db, ids[1], 1, How::Dismiss).unwrap();
    settle_one(&mut db, ids[4], 1, How::Answer("x".into())).unwrap();
    let listed = page(&db, "p1", None).unwrap();
    let order: Vec<u64> = listed.items.iter().map(|q| q.id).collect();
    assert_eq!(order, vec![ids[0], ids[2], ids[3], ids[5], ids[4], ids[1]]);
    assert_eq!(listed.next, None);
    assert_eq!(page(&db, "p2", None).unwrap().items.len(), 0);
}

#[test]
fn a_page_holds_at_most_50_items_and_the_next_cursor_walks_the_rest() {
    let mut db = store();
    let ids = many(&mut db, "p1", 60, "a");
    for id in &ids[..5] {
        settle_one(&mut db, *id, 1, How::Dismiss).unwrap();
    }
    many(&mut db, "p1", 4, "b");
    let first = page(&db, "p1", None).unwrap();
    assert_eq!(first.items.len(), 50);
    assert!(first.next.is_some());
    let mut seen: Vec<u64> = first.items.iter().map(|q| q.id).collect();
    let mut after = first.next;
    while let Some(cursor) = after {
        let next = page(&db, "p1", Some(cursor)).unwrap();
        assert!(!next.items.is_empty());
        assert!(next.items.len() <= LISTED_MAX);
        seen.extend(next.items.iter().map(|q| q.id));
        after = next.next;
    }
    assert_eq!(seen.len(), 64);
    let mut distinct = seen.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), seen.len());
}

#[test]
fn exactly_50_items_end_the_list_with_no_next() {
    let mut db = store();
    many(&mut db, "p1", 50, "a");
    let listed = page(&db, "p1", None).unwrap();
    assert_eq!(listed.items.len(), 50);
    assert_eq!(listed.next, None);
}

fn big(project: &str, key: &str) -> NewQuestion {
    NewQuestion {
        project: project.into(),
        key: key.into(),
        question: "q".repeat(QUESTION_BYTES_MAX),
        kind: Kind::Multi,
        options: (0..OPTIONS_MAX)
            .map(|index| format!("{index}{}", "o".repeat(OPTION_BYTES_MAX - 1)))
            .collect(),
        recommended: Some(format!("0{}", "o".repeat(OPTION_BYTES_MAX - 1))),
        context: Some("c".repeat(CONTEXT_BYTES_MAX)),
    }
}

#[test]
fn a_page_holds_at_most_48_kib_and_the_cursor_walks_every_question() {
    let mut db = store();
    let mut ids = Vec::new();
    for index in 0..40 {
        let asker = format!("a{}", index / 8);
        ids.push(ask_one(&mut db, &asker, &big("p1", &format!("k{index}"))).unwrap());
    }
    let mut seen = Vec::new();
    let mut after = None;
    let mut pages = 0;
    loop {
        let listed = page(&db, "p1", after).unwrap();
        let bytes: usize = listed
            .items
            .iter()
            .map(|q| serde_json::to_vec(q).unwrap().len())
            .sum();
        assert!(bytes <= LISTED_BYTES_MAX, "{bytes}");
        assert!(!listed.items.is_empty());
        assert!(listed.items.len() < LISTED_MAX);
        seen.extend(listed.items.iter().map(|q| q.id));
        pages += 1;
        after = listed.next;
        if after.is_none() {
            break;
        }
    }
    assert!(pages > 1);
    assert_eq!(seen, ids);
}

#[test]
fn a_stored_row_over_the_page_size_trips_the_page_assertion() {
    let db = store();
    let huge = "x".repeat(LISTED_BYTES_MAX);
    db.execute(
        "INSERT INTO questions(project,key,asker,question,kind,options_json,status,version,created_ms)
         VALUES ('p1','k','a',?1,'text','[]','pending',1,0)",
        [huge],
    )
    .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| page(&db, "p1", None)));
    assert!(result.is_err());
}

#[test]
fn a_page_after_cursor_that_names_no_row_is_refused_or_empty() {
    let mut db = store();
    many(&mut db, "p1", 3, "a");
    assert_eq!(
        page(&db, "p1", Some(u64::MAX)),
        Err(error("questions_page_invalid"))
    );
    assert_eq!(page(&db, "p1", Some(1 << 40)).unwrap().items.len(), 0);
}

#[test]
fn counts_list_each_project_with_pending_questions_in_pages_of_64() {
    let mut db = store();
    for index in 0..70 {
        let project = format!("p{index:03}");
        ask_one(&mut db, "a", &new(&project, "k")).unwrap();
        if index % 2 == 0 {
            ask_one(&mut db, "a", &new(&project, "j")).unwrap();
        }
    }
    let settled = ask_one(&mut db, "a", &new("settled", "k")).unwrap();
    settle_one(&mut db, settled, 1, How::Dismiss).unwrap();
    let first = counts(&db, None).unwrap();
    assert_eq!(first.counts.len(), COUNT_PAGE_MAX);
    assert_eq!(
        first.counts[0],
        PendingCount {
            project: "p000".into(),
            pending: 2
        }
    );
    assert_eq!(
        first.counts[1],
        PendingCount {
            project: "p001".into(),
            pending: 1
        }
    );
    assert_eq!(first.next.as_deref(), Some("p063"));
    let second = counts(&db, first.next.as_deref()).unwrap();
    assert_eq!(second.counts.len(), 6);
    assert_eq!(second.next, None);
    assert!(second.counts.iter().all(|c| c.project != "settled"));
}

#[test]
fn counts_stop_at_256_projects() {
    let mut db = store();
    for index in 0..257 {
        ask_one(&mut db, "a", &new(&format!("p{index:03}"), "k")).unwrap();
    }
    let mut total = 0;
    let mut after: Option<String> = None;
    loop {
        let listed = counts(&db, after.as_deref()).unwrap();
        total += listed.counts.len();
        after = listed.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(total as i64, COUNTED_PROJECTS_MAX);
}

#[test]
fn forgetting_a_project_deletes_its_rows_and_leaves_the_others() {
    let mut db = store();
    let gone = ask_one(&mut db, "a", &new("p1", "k")).unwrap();
    let settled = ask_one(&mut db, "a", &new("p1", "j")).unwrap();
    settle_one(&mut db, settled, 1, How::Dismiss).unwrap();
    let kept = ask_one(&mut db, "a", &new("p2", "k")).unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(forget_project(&tx, "p1"), Ok(2));
    tx.commit().unwrap();
    assert_eq!(read(&db, gone), Ok(None));
    assert_eq!(pending_count(&db, "p1"), Ok(0));
    assert!(read(&db, kept).unwrap().is_some());
    let tx = db.transaction().unwrap();
    assert_eq!(forget_project(&tx, "p1"), Ok(0));
}

#[test]
fn dismiss_many_tells_settled_stale_and_refused_ids() {
    let mut db = store();
    let ids = many(&mut db, "p1", 4, "a");
    settle_one(&mut db, ids[1], 1, How::Dismiss).unwrap();
    let tx = db.transaction().unwrap();
    let told = dismiss_many(
        &tx,
        &[(ids[0], 1), (ids[1], 1), (ids[2], 9), (777, 1)],
        3_000,
    )
    .unwrap();
    tx.commit().unwrap();
    assert_eq!(told.settled, vec![ids[0]]);
    assert_eq!(told.stale, vec![ids[1], ids[2]]);
    assert_eq!(told.refused, vec![(777, "questions_not_found".to_string())]);
    assert_eq!(
        read(&db, ids[0]).unwrap().unwrap().status,
        Status::Dismissed
    );
    assert_eq!(read(&db, ids[2]).unwrap().unwrap().status, Status::Pending);
}

#[test]
fn dismiss_many_takes_1_to_50_items() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    assert_eq!(
        dismiss_many(&tx, &[], 1),
        Err(error("questions_bulk_invalid"))
    );
    let fifty: Vec<(u64, u64)> = (1..=50).map(|id| (id, 1)).collect();
    let told = dismiss_many(&tx, &fifty, 1).unwrap();
    assert_eq!(told.refused.len(), 50);
    let over: Vec<(u64, u64)> = (1..=51).map(|id| (id, 1)).collect();
    assert_eq!(
        dismiss_many(&tx, &over, 1),
        Err(error("questions_bulk_invalid"))
    );
}

fn invalid(ask_new: NewQuestion) {
    let mut db = store();
    assert_eq!(
        refused(ask_one(&mut db, "a", &ask_new)),
        "questions_ask_invalid",
        "{ask_new:?}"
    );
    assert_eq!(row_count(&db), 0);
}

fn valid(ask_new: NewQuestion) {
    let mut db = store();
    assert!(ask_one(&mut db, "a", &ask_new).is_ok(), "{ask_new:?}");
    assert_eq!(row_count(&db), 1);
}

#[test]
fn the_question_text_is_1_to_2048_bytes() {
    valid(NewQuestion {
        question: "q".repeat(2048),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        question: "q".repeat(2049),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        question: "  \n".into(),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        question: String::new(),
        ..new("p1", "k")
    });
}

#[test]
fn the_context_is_at_most_4096_bytes() {
    valid(NewQuestion {
        context: Some("c".repeat(4096)),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        context: Some("c".repeat(4097)),
        ..new("p1", "k")
    });
}

#[test]
fn a_choice_question_takes_2_to_6_distinct_options() {
    let options = |count: usize| -> Vec<String> { (0..count).map(|i| format!("o{i}")).collect() };
    let with = |count: usize| NewQuestion {
        options: options(count),
        recommended: Some("o0".into()),
        ..new("p1", "k")
    };
    invalid(with(1));
    valid(with(2));
    valid(NewQuestion {
        kind: Kind::Multi,
        ..with(6)
    });
    invalid(with(7));
    invalid(NewQuestion {
        options: vec!["same".into(), "same".into()],
        recommended: Some("same".into()),
        ..new("p1", "k")
    });
}

#[test]
fn an_option_and_the_recommendation_are_at_most_200_single_line_bytes() {
    let long = |count: usize| "o".repeat(count);
    valid(NewQuestion {
        options: vec![long(200), "b".into()],
        recommended: Some(long(200)),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        options: vec![long(201), "b".into()],
        recommended: Some("b".into()),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        options: vec!["a\nb".into(), "b".into()],
        recommended: Some("b".into()),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        options: vec![String::new(), "b".into()],
        recommended: Some("b".into()),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        recommended: Some("Maybe".into()),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        recommended: None,
        ..new("p1", "k")
    });
}

#[test]
fn a_text_question_takes_no_options_and_a_short_recommendation() {
    valid(NewQuestion {
        recommended: Some("r".repeat(200)),
        ..text("p1", "k")
    });
    invalid(NewQuestion {
        recommended: Some("r".repeat(201)),
        ..text("p1", "k")
    });
    invalid(NewQuestion {
        options: vec!["a".into(), "b".into()],
        ..text("p1", "k")
    });
}

#[test]
fn hidden_characters_are_refused() {
    hidden_ask(NewQuestion {
        question: "a\u{0}b".into(),
        ..new("p1", "k")
    });
    hidden_ask(NewQuestion {
        question: "a\u{1b}[31mb".into(),
        ..new("p1", "k")
    });
    valid(NewQuestion {
        question: "two\nlines\tand a tab".into(),
        ..new("p1", "k")
    });
}

#[test]
fn the_key_the_project_and_the_asker_are_bounded() {
    valid(NewQuestion {
        key: "k".repeat(128),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        key: "k".repeat(129),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        key: String::new(),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        project: String::new(),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        project: "p".repeat(129),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        project: "../up".into(),
        ..new("p1", "k")
    });
    let mut db = store();
    assert!(ask_one(&mut db, &"a".repeat(512), &new("p1", "k")).is_ok());
    assert_eq!(
        refused(ask_one(&mut db, &"a".repeat(513), &new("p1", "j"))),
        "questions_ask_invalid"
    );
    assert_eq!(
        refused(ask_one(&mut db, "", &new("p1", "j"))),
        "questions_ask_invalid"
    );
}

#[test]
fn an_answer_is_1_to_4096_bytes() {
    let mut db = store();
    let ids = many(&mut db, "p1", 3, "a");
    assert_eq!(
        settle_one(&mut db, ids[0], 1, How::Answer("a".repeat(4096))),
        Ok(Settlement::Settled)
    );
    assert_eq!(
        settle_one(&mut db, ids[1], 1, How::Answer("a".repeat(4097))),
        Err(error("questions_answer_invalid"))
    );
    assert_eq!(
        settle_one(&mut db, ids[2], 1, How::Answer(String::new())),
        Err(error("questions_answer_invalid"))
    );
    assert_eq!(read(&db, ids[1]).unwrap().unwrap().status, Status::Pending);
}

#[test]
fn a_version_past_the_signed_range_is_stale_not_a_panic() {
    let mut db = store();
    let id = ask_one(&mut db, "a", &new("p1", "k")).unwrap();
    assert_eq!(
        settle_one(&mut db, id, u64::MAX, How::Dismiss),
        Ok(Settlement::Stale)
    );
}

#[test]
fn initialize_twice_keeps_the_rows() {
    let mut db = store();
    let id = ask_one(&mut db, "a", &new("p1", "k")).unwrap();
    initialize(&db).unwrap();
    assert!(read(&db, id).unwrap().is_some());
}

const HIDDEN: [char; 23] = [
    '\u{00ad}',
    '\u{034f}',
    '\u{061c}',
    '\u{115f}',
    '\u{1160}',
    '\u{17b4}',
    '\u{17b5}',
    '\u{180e}',
    '\u{2028}',
    '\u{2029}',
    '\u{202e}',
    '\u{206a}',
    '\u{3164}',
    '\u{fe0f}',
    '\u{feff}',
    '\u{ffa0}',
    '\u{fffb}',
    '\u{1bca0}',
    '\u{1d173}',
    '\u{e0041}',
    '\u{200b}',
    '\u{85}',
    '\u{7f}',
];

fn hidden_ask(ask_new: NewQuestion) {
    let mut db = store();
    assert_eq!(
        refused(ask_one(&mut db, "a", &ask_new)),
        "questions_text_invalid",
        "{ask_new:?}"
    );
    assert_eq!(row_count(&db), 0);
}

#[test]
fn every_hidden_character_class_2_4_4_refuses_is_refused_in_each_text() {
    for hidden in HIDDEN {
        let word = format!("a{hidden}b");
        hidden_ask(NewQuestion {
            question: word.clone(),
            ..new("p1", "k")
        });
        hidden_ask(NewQuestion {
            context: Some(word.clone()),
            ..new("p1", "k")
        });
        hidden_ask(NewQuestion {
            options: vec![word.clone(), "No".into()],
            recommended: Some("No".into()),
            ..new("p1", "k")
        });
        hidden_ask(NewQuestion {
            recommended: Some(word.clone()),
            ..text("p1", "k")
        });
        let mut db = store();
        let id = ask_one(&mut db, "a", &new("p1", "k")).unwrap();
        assert_eq!(
            settle_one(&mut db, id, 1, How::Answer(word)),
            Err(error("questions_text_invalid")),
            "{hidden:?}"
        );
        assert_eq!(read(&db, id).unwrap().unwrap().status, Status::Pending);
    }
}

#[test]
fn a_zwj_emoji_sequence_is_accepted_in_every_text() {
    let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
    let mut db = store();
    let id = ask_one(
        &mut db,
        "a",
        &NewQuestion {
            question: format!("Ship {family}?"),
            options: vec![family.into(), "No".into()],
            recommended: Some(family.into()),
            context: Some(format!("for {family}")),
            ..new("p1", "k")
        },
    )
    .unwrap();
    assert_eq!(
        settle_one(&mut db, id, 1, How::Answer(family.into())),
        Ok(Settlement::Settled)
    );
    assert_eq!(
        read(&db, id).unwrap().unwrap().answer.as_deref(),
        Some(family)
    );
}

#[test]
fn options_are_compared_after_trimming() {
    invalid(NewQuestion {
        options: vec!["Yes".into(), "Yes ".into(), " Yes".into()],
        recommended: Some("Yes".into()),
        ..new("p1", "k")
    });
    invalid(NewQuestion {
        options: vec!["Yes".into(), "Yes ".into()],
        recommended: Some("Yes ".into()),
        ..new("p1", "k")
    });
}

#[test]
fn every_text_is_stored_trimmed() {
    let mut db = store();
    let id = ask_one(
        &mut db,
        "a",
        &NewQuestion {
            question: " Deploy now? \n".into(),
            options: vec![" Yes".into(), "No ".into()],
            recommended: Some(" Yes ".into()),
            context: Some("\twhy\n".into()),
            ..new("p1", "k")
        },
    )
    .unwrap();
    let stored = read(&db, id).unwrap().unwrap();
    assert_eq!(stored.question, "Deploy now?");
    assert_eq!(stored.options, vec!["Yes".to_string(), "No".to_string()]);
    assert_eq!(stored.recommended.as_deref(), Some("Yes"));
    assert_eq!(stored.context.as_deref(), Some("why"));
    assert_eq!(
        settle_one(&mut db, id, 1, How::Answer("  Yes \n".into())),
        Ok(Settlement::Settled)
    );
    assert_eq!(
        read(&db, id).unwrap().unwrap().answer.as_deref(),
        Some("Yes")
    );
}

#[test]
fn the_bounds_count_trimmed_bytes() {
    valid(NewQuestion {
        question: format!("q{}", " ".repeat(2048)),
        ..new("p1", "k")
    });
    valid(NewQuestion {
        options: vec![format!("{}o", " ".repeat(300)), "No".into()],
        recommended: Some("No".into()),
        ..new("p1", "k")
    });
}

#[test]
fn two_askers_with_one_key_each_get_their_own_question() {
    let mut db = store();
    let first = ask_one(&mut db, "workflow:run1.w", &new("p1", "run1.s1")).unwrap();
    let other = NewQuestion {
        question: "Another question?".into(),
        ..new("p1", "run1.s1")
    };
    let second = ask_one(&mut db, "workflow:run2.w", &other).unwrap();
    assert_ne!(first, second);
    assert_eq!(read(&db, first).unwrap().unwrap().asker, "workflow:run1.w");
    let theirs = read(&db, second).unwrap().unwrap();
    assert_eq!(theirs.asker, "workflow:run2.w");
    assert_eq!(theirs.question, "Another question?");
    assert_eq!(ask_one(&mut db, "workflow:run2.w", &other), Ok(second));
    assert_eq!(row_count(&db), 2);
}

#[test]
fn an_asker_is_one_visible_line_without_padding() {
    let mut db = store();
    for (index, asker) in [
        "\u{1}".to_string(),
        "a\nb".to_string(),
        "a\tb".to_string(),
        "a\u{202e}b".to_string(),
        "a\u{3164}b".to_string(),
        " a".to_string(),
        "a ".to_string(),
        "\u{1}".repeat(ASKER_NAME_BYTES_MAX),
        "\u{1}".repeat(344),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            refused(ask_one(&mut db, &asker, &new("p1", &format!("k{index}")))),
            "questions_ask_invalid",
            "{asker:?}"
        );
    }
    assert_eq!(row_count(&db), 0);
    assert!(ask_one(&mut db, "workflow:run1.fix-it_2", &new("p1", "k")).is_ok());
}

#[test]
fn a_page_of_rows_with_every_field_at_its_maximum_never_panics() {
    let mut db = store();
    let worst = |index: usize, ch: char| NewQuestion {
        project: "p1".into(),
        key: format!("k{index}"),
        question: ch.to_string().repeat(QUESTION_BYTES_MAX),
        kind: Kind::Multi,
        options: (0..OPTIONS_MAX)
            .map(|n| format!("{n}{}", ch.to_string().repeat(OPTION_BYTES_MAX - 1)))
            .collect(),
        recommended: Some(format!("0{}", ch.to_string().repeat(OPTION_BYTES_MAX - 1))),
        context: Some(ch.to_string().repeat(CONTEXT_BYTES_MAX)),
    };
    let mut ids = Vec::new();
    for (index, ch) in ['"', '\\', '\n', '\t'].into_iter().enumerate() {
        let asker = format!("{}{index}", ch.to_string().repeat(ASKER_NAME_BYTES_MAX - 1));
        if let Ok(id) = ask_one(&mut db, &asker, &worst(index, ch)) {
            assert_eq!(
                settle_one(
                    &mut db,
                    id,
                    1,
                    How::Answer(ch.to_string().repeat(ANSWER_BYTES_MAX))
                ),
                Ok(Settlement::Settled)
            );
            ids.push(id);
        }
    }
    assert!(!ids.is_empty());
    let mut seen = 0;
    let mut after = None;
    loop {
        let listed = page(&db, "p1", after).unwrap();
        seen += listed.items.len();
        after = listed.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(seen, ids.len());
}

#[test]
fn a_page_serves_a_cursor_in_range_and_lists_nothing_of_other_projects() {
    let mut db = store();
    many(&mut db, "p1", 3, "a");
    many(&mut db, "p2", 3, "b");
    let listed = page(&db, "p1", Some(1 << 3)).unwrap();
    assert!(listed.items.iter().all(|q| q.project == "p1"));
}

#[test]
fn page_and_counts_read_inside_an_open_transaction() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let id = ask(&tx, "agent:one", &new("proj", "k1"), 1).unwrap();
    assert_eq!(page(&tx, "proj", None).unwrap().items[0].id, id);
    assert_eq!(counts(&tx, None).unwrap().counts[0].pending, 1);
    assert_eq!(find(&tx, id).unwrap().unwrap().1, "k1");
    assert_eq!(find(&tx, id + 1).unwrap(), None);
    assert!(!tx.is_autocommit(), "the caller's transaction stays open");
}

#[test]
fn only_a_workflow_asker_may_ask_a_choice_with_no_recommendation() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let plain = NewQuestion {
        recommended: None,
        ..new("proj", "k1")
    };
    assert_eq!(
        ask(&tx, "agent:one", &plain, 1).unwrap_err().0,
        "questions_ask_invalid"
    );
    ask(&tx, "workflow:1.fix", &plain, 1).unwrap();
}

#[test]
fn the_pending_questions_of_a_prefix_are_listed_and_no_other() {
    let mut db = store();
    let first = ask_one(&mut db, "agent:a", &new("p", "one")).unwrap();
    let second = ask_one(&mut db, "agent:b", &new("q", "two")).unwrap();
    ask_one(&mut db, "workflow:a", &new("p", "three")).unwrap();
    let settled = ask_one(&mut db, "agent:c", &new("p", "four")).unwrap();
    settle_one(&mut db, settled, 1, How::Dismiss).unwrap();

    let listed = pending_of(&db, "agent:").unwrap();
    assert_eq!(
        listed,
        [
            (first, "agent:a".to_owned()),
            (second, "agent:b".to_owned())
        ]
    );
}
