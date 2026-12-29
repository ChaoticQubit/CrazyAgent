use super::{changed_block, changed_sections};

#[test]
fn a_bare_heading_line_is_a_section_not_a_panic() {
    let limit = 4_096;
    assert_eq!(
        changed_sections("## \nold\n", "## \nnew\n", limit),
        ["## \nnew"]
    );
    assert!(changed_sections("## \nsame\n", "## \nsame\n", limit).is_empty());
    assert_eq!(
        changed_sections("## \nold\n", "", limit),
        ["##\n\nThis section was removed."]
    );
    assert_eq!(changed_sections("", "text\n## ", limit), ["text", "##"]);
    let block = changed_block("## \nold\n", "## \nnew\n", 8_192, limit).unwrap();
    assert!(block.ends_with("\n\n## \nnew\n\n"));
    assert!(changed_block("## ", "## \n## \nnew", 8_192, limit).is_some());
}

#[test]
fn parts_are_told_apart_by_heading_and_place_and_read_without_blank_lines() {
    let limit = 4_096;
    let before = "intro\n## A\none\n## A\ntwo\n## B\nx";
    assert!(
        changed_sections(
            before,
            "intro  \n\n## A\n\none\n## A\ntwo \n## B\nx\n",
            limit
        )
        .is_empty()
    );
    assert_eq!(
        changed_sections(
            before,
            "## A\none\n## A\n2\n## C\n```\n## in a fence\n",
            limit
        ),
        [
            "## A\n2",
            "## C\n```",
            "## in a fence",
            "The text before the first section was removed.",
            "## B\n\nThis section was removed.",
        ]
    );
    assert_eq!(
        changed_sections("## A \r\nx", "### A\n## A\ny", limit),
        ["### A", "## A\ny"]
    );
}

#[test]
fn parts_that_do_not_fit_are_cut_at_the_first_that_does_not() {
    let cut =
        "More sections changed than one message carries; they apply in full when you next start.";
    let now = "## A\n1\n## B\nlong long long\n## C\n3";
    assert_eq!(
        changed_sections("", now, 4_096),
        ["## A\n1", "## B\nlong long long", "## C\n3"]
    );
    let many = "## A\n1\n".repeat(30);
    let kept = changed_sections("", &many, cut.len() + 2 + 6 + 2 + 6);
    assert_eq!(kept, ["## A\n1", "## A\n1", cut]);
    assert_eq!(changed_sections("", &many, cut.len() + 2), [cut]);
}

#[test]
fn a_block_holds_the_header_and_plain_parts_within_its_bytes() {
    let header = "Your instructions changed since you started. The changed sections now read:";
    let cut =
        "More sections changed than one message carries; they apply in full when you next start.";
    assert_eq!(
        changed_block("a", "a\u{1b}\r\tb", 8_192, 4_096).unwrap(),
        [header, "\n\na\tb\n\n"].concat()
    );
    assert_eq!(
        changed_block("a", "a", 8_192, 4_096).unwrap(),
        [header, "\n\n", cut, "\n\n"].concat()
    );
    let least = header.len() + 4 + cut.len() + 2;
    assert!(changed_block("a", "b", least, 4_096).is_some());
    assert_eq!(changed_block("a", "b", least - 1, 4_096), None);
    assert_eq!(changed_block("a", "b", 10, 4_096), None);
    assert_eq!(changed_block("a", "b", 8_192, cut.len() + 1), None);
}
