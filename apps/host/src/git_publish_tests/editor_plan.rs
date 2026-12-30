use super::super::editor::plan::{Fetch, Plan, Push, plan};

fn words(line: &str) -> Vec<String> {
    line.split(' ').map(str::to_owned).collect()
}

#[test]
fn the_buttons_of_the_editor_are_understood() {
    let fetch = |fetch: Fetch| Ok(Plan::Fetch(fetch));
    let push = |push: Push| Ok(Plan::Push(push));
    let named = |name: &str| Some(name.to_owned());
    let origin = named("origin");
    let cases = [
        ("fetch", fetch(Fetch::default())),
        (
            "fetch --all --prune",
            fetch(Fetch {
                every: true,
                ..Fetch::default()
            }),
        ),
        (
            "pull --tags origin main",
            fetch(Fetch {
                remote: origin.clone(),
                branch: named("main"),
                tags: true,
                pull: true,
                every: false,
            }),
        ),
        ("push", push(Push::default())),
        (
            "push -u origin feat/x",
            push(Push {
                remote: origin.clone(),
                branches: named("feat/x").zip(named("feat/x")),
                follow: true,
                force: false,
            }),
        ),
        (
            "push --force-with-lease --force-if-includes origin a:refs/heads/b",
            push(Push {
                remote: origin,
                branches: named("a").zip(named("b")),
                follow: false,
                force: true,
            }),
        ),
    ];
    for (line, wanted) in cases {
        assert_eq!(plan(&words(line)), wanted, "{line}");
    }
}

#[test]
fn a_word_that_starts_a_program_or_moves_git_is_refused() {
    for line in [
        "-c core.sshCommand=x fetch",
        "fetch -c x=y",
        "fetch --upload-pack=/tmp/x origin",
        "fetch --upload-pack /tmp/x",
        "pull --upload-pack=/tmp/x",
        "push --receive-pack=/tmp/x origin main",
        "push --exec=/tmp/x origin main",
        "--exec-path=/tmp fetch",
        "-C /tmp fetch",
        "--git-dir=/tmp/x fetch",
        "fetch ext::sh origin",
        "fetch /tmp/other",
        "fetch file:///tmp/other",
        "fetch https://example.invalid/x",
        "fetch origin +main:main",
        "fetch --recurse-submodules",
        "fetch --multiple a b",
        "push --mirror origin",
        "push --tags origin",
        "push --delete origin main",
        "push origin :main",
        "push origin +main",
        "push origin HEAD",
        "push --force origin main",
        "push --push-option=x origin main",
        "push origin main other",
        "push -- origin main",
        "submodule update",
        "clone https://example.invalid/x",
        "lg",
    ] {
        let refused = plan(&words(line)).expect_err(line);
        assert!(
            refused.contains("Use your own terminal"),
            "{line}: {refused}"
        );
    }
    for long in [vec!["fetch".to_owned(); 17], vec!["x".repeat(1025)], vec![]] {
        assert!(plan(&long).is_err());
    }
}
