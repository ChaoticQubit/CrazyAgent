use sdk::generated::projects::OverviewTabId;

use super::roles::{Brief, REPORT_BYTES_MAX, Reply, TEXT_BYTES_MAX, kinds, parse, prompt};
use crate::agents::TASK_BYTES_MAX;

fn full() -> Brief {
    let long = "x~~~\n\u{202e}é".repeat(20_000);
    Brief {
        about: long.clone(),
        tech_stack: vec!["rust".to_owned()],
        platforms: vec!["cli".to_owned()],
        reports: kinds()
            .map(|kind| (kind.to_owned(), long.clone()))
            .collect(),
        tabs: [OverviewTabId::QuickInfo, OverviewTabId::Features]
            .into_iter()
            .map(|tab| (tab, long.clone(), true))
            .collect(),
    }
}

#[test]
fn a_prompt_stays_within_a_task_and_its_data_cannot_close_a_fence() {
    for (role, item) in [
        ("researcher", Some("market_research")),
        ("overview", None),
        ("planner", None),
    ] {
        let text = prompt(role, item, &full()).expect("a prompt");
        assert!(text.len() <= TASK_BYTES_MAX, "{role} {}", text.len());
        assert!(!text.contains('\u{202e}'), "{role}");
        assert!(!text.contains("x~~~"), "{role}");
    }
    assert!(prompt("researcher", Some("rm -rf"), &full()).is_err());
    assert!(prompt("master", None, &full()).is_err());
}

#[test]
fn a_report_is_cut_to_its_bound() {
    let Ok(Reply::Report { text, .. }) =
        parse("researcher", Some("design_research"), &"é".repeat(20_000))
    else {
        panic!("a report");
    };
    assert_eq!(text.len(), REPORT_BYTES_MAX);
    assert!(parse("researcher", Some("design_research"), " \u{200b} ").is_err());
    assert!(parse("researcher", Some("other"), "text").is_err());
}

#[test]
fn an_overview_reply_keeps_only_closed_known_tabs() {
    let long = "a".repeat(TEXT_BYTES_MAX);
    let reply = format!(
        "intro\n~~~quick-info\nAn app.\n~~~\n~~~settings\nrm\n~~~\n~~~features\n{long}\n~~~\n~~~quick-info\nagain\n~~~\n~~~competitors\nopen"
    );
    assert_eq!(
        parse("overview", None, &reply),
        Ok(Reply::Tabs(vec![(
            OverviewTabId::QuickInfo,
            "An app.\n".to_owned()
        )]))
    );
    assert!(parse("overview", None, "no blocks").is_err());
}

#[test]
fn a_plan_needs_its_roadmap_and_release_process() {
    let reply = "hi\n# Roadmap\n## V1\nship\n# Release process\ntags\n# Open questions\n- which?";
    assert_eq!(
        parse("planner", None, reply),
        Ok(Reply::Roadmap(
            "# Roadmap\n\n## V1\nship\n\n# Release process\n\ntags\n\n## Open questions\n\n- which?\n"
                .to_owned()
        ))
    );
    assert!(parse("planner", None, "# Roadmap\nV1").is_err());
    assert!(parse("planner", None, "# Release process\ntags").is_err());
}

#[test]
fn a_fence_line_ends_the_block_before_it_and_a_name_opens_the_next() {
    let reply = "~~~quick-info  \r\nOne.\r\n~~~features\r\ntwo\r\n\r\n~~~ \n~~~ competitors\nthree\n~~~\n~~~competitors\n \n~~~\n~~~competitors\n ~~~\n~~~\n";
    assert_eq!(
        parse("overview", None, reply),
        Ok(Reply::Tabs(vec![
            (OverviewTabId::QuickInfo, "One.\n".to_owned()),
            (OverviewTabId::Features, "two\n".to_owned()),
            (OverviewTabId::Competitors, "~~~\n".to_owned()),
        ]))
    );
}
