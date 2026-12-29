use super::*;

const DETAIL: &str = "GET /usage?cedar_ember=1&skip_spend=1 ";

fn read(detail: &'static str, source: &str) -> (Option<(i64, Option<i64>)>, Vec<String>) {
    let host = Host::new();
    let account = host.claude(FAR_MS);
    host.db()
        .execute(
            "INSERT INTO model_settings VALUES ('resets_source', ?1)",
            [source],
        )
        .unwrap();
    let claude = server(move |request| {
        if request.starts_with(DETAIL) {
            reply("200 OK", detail)
        } else {
            reply("200 OK", &claude_body(5))
        }
    });
    let mut poller = host.poller(&claude.url, &claude.url);
    ask_once(&mut poller, Duration::ZERO);
    let held = host
        .db()
        .query_row(
            "SELECT count, expires_ms FROM model_reset_counts WHERE account=?1",
            [account],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok();
    assert_eq!(host.code(account), None);
    (held, claude.asked.try_iter().collect())
}

#[test]
fn claude_free_resets_are_never_asked_for_while_the_source_is_off() {
    let (held, asked) = read("{}", "off");
    assert_eq!(held, None);
    assert_eq!(asked.len(), 1);
    assert!(asked[0].starts_with("GET /usage "), "{}", asked[0]);
}

#[test]
fn a_chosen_source_asks_as_claude_code_and_counts_the_live_grants() {
    let grants = r#"{"cedar_ember":{"eligible":true,"grants":[
        {"resets_left":2,"ends_at":"2100-01-01T00:00:00Z"},
        {"resets_left":1,"ends_at":"2099-01-01T00:00:00Z"},
        {"resets_left":4,"paused":true},
        {"resets_left":8,"ends_at":"2001-01-01T00:00:00Z"}]}}"#;
    for source in ["through_claude_code", "as_claude_code"] {
        let (held, asked) = read(grants, source);
        assert_eq!(held, Some((3, Some(4_070_908_800_000))), "{source}");
        assert_eq!(asked.len(), 2);
        assert!(
            asked[1].contains("User-Agent: claude-cli/2.1.322 (external, cli)\r\n"),
            "{}",
            asked[1]
        );
    }
}

#[test]
fn only_a_reply_that_says_none_reads_as_none() {
    let none = r#"{"cedar_ember":{"eligible":false,"ineligible_reason":"no_grant"}}"#;
    assert_eq!(read(none, "as_claude_code").0, Some((0, None)));
    for unclear in [
        "{}",
        "not json",
        r#"{"cedar_ember":{"eligible":false}}"#,
        r#"{"cedar_ember":{"eligible":false,"ineligible_reason":"cli_version"}}"#,
        r#"{"cedar_ember":{"eligible":true}}"#,
        r#"{"cedar_ember":{"eligible":true,"grants":[{"resets_left":-1}]}}"#,
        r#"{"cedar_ember":{"eligible":true,"grants":[{"resets_left":1,"paused":"no"}]}}"#,
        r#"{"cedar_ember":{"eligible":true,"grants":[{"resets_left":1,"ends_at":5}]}}"#,
    ] {
        assert_eq!(read(unclear, "as_claude_code").0, None, "{unclear}");
    }
}

#[test]
fn an_old_claude_count_is_dropped_when_it_is_no_longer_read() {
    for (source, detail) in [("off", "{}"), ("as_claude_code", "not json")] {
        let host = Host::new();
        let account = host.claude(FAR_MS);
        host.db()
            .execute_batch(&format!(
                "INSERT INTO model_settings VALUES ('resets_source','{source}');
                 INSERT INTO model_reset_counts VALUES ({account},3,NULL,1);"
            ))
            .unwrap();
        let claude = server(move |request| {
            let body = if request.starts_with(DETAIL) {
                detail.to_owned()
            } else {
                claude_body(5)
            };
            reply("200 OK", &body)
        });
        ask_once(&mut host.poller(&claude.url, &claude.url), Duration::ZERO);
        let left: i64 = host
            .db()
            .query_row("SELECT COUNT(*) FROM model_reset_counts", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(left, 0, "{source}");
    }
}
