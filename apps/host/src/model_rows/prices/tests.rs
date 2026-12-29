use super::*;

fn priced_as(model: &str) -> Option<&'static str> {
    let found = rates(model)?;
    let listed = table().iter().find(|(_, one)| std::ptr::eq(*one, found));
    listed.map(|(name, _)| name.as_str())
}

#[test]
fn a_model_is_priced_by_its_name_or_the_longest_listed_name_it_extends() {
    for (model, listed) in [
        ("claude-opus-4", Some("claude-opus-4")),
        ("claude-opus-4-20250514", Some("claude-opus-4")),
        ("claude-opus-4@20250514", Some("claude-opus-4")),
        ("claude-opus-4[1m]", Some("claude-opus-4")),
        ("claude-opus-4-20250514[1m]", Some("claude-opus-4")),
        ("claude-opus-4-9", None),
        ("claude-opus-4-10", None),
        ("claude-opus-4-9.1", None),
        ("claude-opus-4-100", Some("claude-opus-4")),
        ("claude-opus-4-9x", Some("claude-opus-4")),
        ("claude-opus-4-turbo", Some("claude-opus-4")),
        ("claude-opus-4-2025051", Some("claude-opus-4")),
        ("claude-opus-5-5-preview", Some("claude-opus-5-5")),
        ("claude-opus-5-5-preview-long", Some("claude-opus-5-5")),
        ("claude-opus-4x", None),
        ("unlisted", None),
        ("-", None),
        ("", None),
    ] {
        assert_eq!(priced_as(model), listed, "{model}");
    }
}
