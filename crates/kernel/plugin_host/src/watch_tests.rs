use crate::manifest;
use crate::tests::ui_text;

fn ui_holding(words: &[&str]) -> Result<(), &'static str> {
    let list = format!("[\"{}\"]", words.join("\", \""));
    let text = ui_text("\"t3\"", &list, "\"keys-help.js\"", "[\"keys-help.js\"]");
    manifest::parse(&text).map(|_| ()).map_err(|no| no.code)
}

#[test]
fn a_ui_manifest_watches_only_the_events_of_a_stem_it_reads() {
    for stem in ["harness", "installer", "questions", "setup", "workflow"] {
        let (read, events) = (format!("{stem}.read"), format!("{stem}.events"));
        assert_eq!(ui_holding(&[&read, &events]), Ok(()), "{stem}");
        for unread in [vec![events.as_str()], vec![&events, "projects.read"]] {
            assert_eq!(
                ui_holding(&unread),
                Err("plugin_manifest_not_allowed"),
                "{unread:?}"
            );
        }
    }
    assert_eq!(
        ui_holding(&["questions.answer", "questions.events"]),
        Err("plugin_manifest_not_allowed")
    );
    assert_eq!(
        ui_holding(&["keys.read", "keys.events"]),
        Err("plugin_manifest_not_allowed")
    );
}
