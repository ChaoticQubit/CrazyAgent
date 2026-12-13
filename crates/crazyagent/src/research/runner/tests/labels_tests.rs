use super::*;

#[test]
fn kind_labels_are_plain() {
    assert_eq!(kind_label("market_research"), "Market research");
    assert_eq!(kind_label("front_end_design"), "Front-end design");
    assert_eq!(kind_label("pricing-study"), "Pricing study");
}

#[test]
fn links_are_collected_once_without_trailing_punctuation() {
    let links = links_in(
        "See [Vet](https://vet.example/a), https://vet.example/a. and <http://b.example/x>; https://",
    );
    assert_eq!(links, vec!["https://vet.example/a", "http://b.example/x"]);
}
