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
