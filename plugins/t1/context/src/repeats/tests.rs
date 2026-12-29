use super::{Repeated, render, repeated_line_numbers, repeated_lines, repeats_within, with_agent};
use alloc::string::String;
use alloc::vec::Vec;

const HEAD: &str = "# Instructions from CrazyAgent\n\n## App instructions\n\n";
const OWN: &str = "\n## Project instructions\n\n";

fn own(app: &str, project: &str) -> String {
    let text = render(app, project, Repeated::LeaveOut);
    text.split_once(OWN)
        .map_or_else(String::new, |(_, own)| own.into())
}

#[test]
fn blank_parts_are_left_out_of_the_joined_text() {
    assert_eq!(render(" \n", "\t", Repeated::Keep), "");
    assert_eq!(render(" a \n", "", Repeated::Keep), [HEAD, "a\n"].concat());
    assert_eq!(with_agent(String::new(), "  "), "");
    assert_eq!(
        with_agent(String::new(), " mine\n"),
        "# Instructions from CrazyAgent\n\n## Instructions for this agent\n\nmine\n"
    );
    assert_eq!(
        with_agent(render("a", "", Repeated::Keep), "b"),
        [HEAD, "a\n\n## Instructions for this agent\n\nb\n"].concat()
    );
    assert_eq!(
        render("same", "same", Repeated::Keep),
        [HEAD, "same\n", OWN, "same\n"].concat()
    );
}

#[test]
fn a_line_goes_only_from_the_same_place() {
    assert_eq!(own("# A\n- x", "# A\n- y\n- x"), "# A\n- y\n");
    assert_eq!(own("# A\nx", "# B\nx"), "# B\nx\n");
    assert_eq!(own("- p\n  x", "- q\n  x"), "- q\n  x\n");
    assert_eq!(own("lead\n- x\n- y", "lead\n- y\n- z"), "lead\n- z\n");
    assert_eq!(own("lead\n- x", "other\n- x"), "other\n- x\n");
    assert_eq!(own("- x  ", "- y\n- x"), "- y\n");
    assert_eq!(own("x", "  x\ny"), "x\ny\n");
    assert_eq!(own("T\n===\n- x", "T\n===\n- y\n- x"), "T\n===\n- y\n");
}

#[test]
fn a_line_stays_when_a_kept_line_hangs_on_it() {
    assert_eq!(own("lead", "lead\n- new"), "lead\n- new\n");
    assert_eq!(own("lead", "lead\n\n    code"), "lead\n\n    code\n");
    assert_eq!(own("a\nlead", "a\nlead\nmore"), "a\nlead\nmore\n");
}

#[test]
fn marks_fences_code_and_tables_always_stay() {
    let text = "---\n| a |\n```\nx\n\n```\n    x\nx";
    assert_eq!(own(text, text), "---\n| a |\n```\nx\n\n```\n    x\n");
    assert_eq!(repeated_line_numbers("x", "```\nx"), Vec::<usize>::new());
    let fenced = "~~~ a`\n~~~ b\nx\n~~~~ \nx";
    assert_eq!(repeated_line_numbers(fenced, fenced), [5]);
    assert_eq!(repeated_line_numbers("x", "``` a`\nx"), Vec::<usize>::new());
    assert_eq!(repeated_line_numbers("``` a`\nx", "``` a`\nx"), [1, 2]);
}

#[test]
fn headings_go_only_when_their_lines_went_and_blank_lines_do_not_double() {
    assert_eq!(own("# A\nx", "# A\nx"), "");
    assert_eq!(own("# A\nx\n# B\nz", "# A\nx\n# B\ny"), "# B\ny\n");
    assert_eq!(own("T\n---\nx", "T\n---\nx\n\nand\n-\nk"), "and\n-\nk\n");
    assert_eq!(own("- x", "- y\n\n- x\n\n- z"), "- y\n\n- z\n");
    assert_eq!(own("- x", "- a\n\n\n- x\n\n\n- b"), "- a\n\n\n- b\n");
    assert_eq!(own("x", "x\n\n---"), "");
}

#[test]
fn a_text_with_nothing_left_out_comes_back_as_it_is() {
    assert_eq!(own("q", "# A\r\nb"), "# A\r\nb\n");
    assert_eq!(own("b", "a\r\nb"), "a\r\nb\n");
    assert_eq!(own("- b", "- a\r\n- b"), "- a\n");
}

#[test]
fn counts_and_numbers_agree() {
    let (app, project) = ("- x\n- y", "- y\n- z\n- x\n## H\n- x");
    assert_eq!(repeated_line_numbers(app, project), [1, 3]);
    assert_eq!(repeated_lines(app, project), 2);
    assert_eq!(repeated_lines(" ", project), 0);
}

#[test]
fn repeats_within_one_text_name_the_first_line() {
    assert_eq!(
        repeats_within("- a\n- b\n- a \n# H\n- a\n- a"),
        [(3, 1), (6, 5)]
    );
    assert_eq!(repeats_within("- a\n- a\n- a"), [(2, 1), (3, 1)]);
    assert_eq!(repeats_within("1. a\n2) b\n+ c\n1. a"), [(4, 1)]);
    assert_eq!(repeats_within("lead\n-a\n-a"), []);
    assert_eq!(repeats_within("> q\n===\n> q\n==="), []);
    assert_eq!(repeats_within("#no\n#no"), []);
}
