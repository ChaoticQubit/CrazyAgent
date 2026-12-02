use super::*;

#[test]
fn render_puts_app_text_first_and_project_text_last_under_headings() {
    assert_eq!(render("", " \n", Repeated::LeaveOut), "");
    assert_eq!(
        render("Use TDD.\n", "Run make check.\n", Repeated::LeaveOut),
        "# Instructions from CrazyAgent\n\n## App instructions\n\nUse TDD.\n\n## Project instructions\n\nRun make check.\n"
    );
    assert_eq!(
        render("", "Only project.\n", Repeated::LeaveOut),
        "# Instructions from CrazyAgent\n\n## Project instructions\n\nOnly project.\n"
    );
}

#[test]
fn render_leaves_out_project_lines_the_app_text_already_has() {
    let app = "## Rules\n\n- Use TDD.\n- No em dash.\n";
    let project = "## Rules\n\n- Use TDD.\n- Run make check.\n";
    assert_eq!(
        render(app, project, Repeated::LeaveOut),
        "# Instructions from CrazyAgent\n\n## App instructions\n\n## Rules\n\n- Use TDD.\n- No em dash.\n\n## Project instructions\n\n## Rules\n\n- Run make check.\n"
    );
    assert_eq!(repeated_lines(app, project), 1);
}

#[test]
fn render_keeps_headings_fences_and_rules_even_when_repeated() {
    let app = "## Build\n\n```\nmake\n```\n\n---\n";
    let project = "## Build\n\n```\nmake test\n```\n\n---\n";
    let joined = render(app, project, Repeated::LeaveOut);
    assert!(
        joined.ends_with("## Project instructions\n\n## Build\n\n```\nmake test\n```\n\n---\n")
    );
    assert_eq!(repeated_lines(app, project), 0);
}

#[test]
fn render_keeps_every_line_when_the_setting_says_keep() {
    let joined = render("- Use TDD.\n", "- Use TDD.\n", Repeated::Keep);
    assert_eq!(joined.matches("- Use TDD.").count(), 2);
}

#[test]
fn render_keeps_every_line_of_a_code_block_and_every_table_row() {
    let app = "## Tools\n\n- Use TDD.\n- Run it.\n\n```\nmake\n\n\nmake test\n```\n\n| Tool | Use |\n|---|---|\n| make | build |\n";
    let project = "## Tools\n\n- Run it.\n- Use TDD.\n- Own rule.\n\n\n\n~~~sh\nmake\n\n\nmake test\n~~~\n\n| Tool | Use |\n|---|---|\n| make | build |\n";
    let joined = render(app, project, Repeated::LeaveOut);
    assert!(
        joined.ends_with(
            "## Project instructions\n\n## Tools\n\n- Own rule.\n\n\n\n~~~sh\nmake\n\n\nmake test\n~~~\n\n| Tool | Use |\n|---|---|\n| make | build |\n"
        ),
        "{joined}"
    );
    assert_eq!(repeated_lines(app, project), 2);
}
