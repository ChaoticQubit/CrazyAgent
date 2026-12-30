use super::super::editor::address::address;
use super::super::editor::plan::{Fetch, Plan, Push, plan};
use super::super::editor::remote::{Remote, Scheme, followed, names, plain_settings, remote};

fn words(line: &str) -> Vec<String> {
    line.split(' ').map(str::to_owned).collect()
}

fn settings(pairs: &[(&str, &str)]) -> Vec<(String, Option<String>)> {
    let own = |(key, value): &(&str, &str)| ((*key).to_owned(), Some((*value).to_owned()));
    pairs.iter().map(own).collect()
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

#[test]
fn an_address_in_a_plain_form_is_read_into_its_parts() {
    for (text, scheme, shown) in [
        ("https://example.invalid/x.git", Scheme::Https, None),
        (
            "https://o%40a.invalid:word@example.invalid:8443/a%20b/x_y",
            Scheme::Https,
            Some("https://example.invalid:8443/a%20b/x_y"),
        ),
        ("ssh://git@example.invalid:22/~o/x", Scheme::Ssh, None),
        ("ssh://my_work/x", Scheme::Ssh, None),
        ("git@example.invalid:x/y.git", Scheme::Ssh, None),
        ("work:/x/y.git", Scheme::Ssh, None),
    ] {
        let read = address(text).expect(text);
        assert_eq!(read.scheme(), scheme, "{text}");
        assert_eq!(read.given(), text);
        assert_eq!(read.shown(), shown.unwrap_or(text));
    }
}

#[test]
fn an_address_that_is_not_plain_leads_nowhere() {
    for text in [
        "",
        "ext::sh -c touch% ran",
        "ext::sh",
        "fd::7",
        "https::https://example.invalid/x",
        "file:///tmp/x",
        "/tmp/x",
        "../x",
        "./a:b",
        "x",
        "http://example.invalid/x",
        "git://example.invalid/x",
        "HTTPS://example.invalid/x",
        "ssh://-oProxyCommand=x/y",
        "ssh://a@-oProxyCommand=x/y",
        "-oProxyCommand=x:y",
        "a@-oProxyCommand=x:y",
        "https:///x",
        "https://example.invalid",
        "https://example.invalid/",
        "https://elsewhere.invalid?x@example.invalid/y",
        "https://elsewhere.invalid#x@example.invalid/y",
        "https://elsewhere.invalid\\@example.invalid/y",
        "https://a@elsewhere.invalid@example.invalid/y",
        "https://example.invalid/x\ny",
        "https://example.invalid/x?y",
        "https://example.invalid/a/../x",
        "https://example.invalid/a/%2E./x",
        "https://example.invalid/%0ax",
        "https://example.invalid/%zz",
        "https://example.invalid/%",
        "ssh://git:word@example.invalid/x",
        "git@example.invalid:-x",
        "git@example.invalid:",
    ] {
        assert!(address(text).is_err(), "{text}");
    }
}

#[test]
fn a_setting_that_changes_where_a_remote_is_stops_the_command() {
    let own = [
        ("remote.origin.url", "https://example.invalid/x"),
        ("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"),
        ("branch.main.remote", "origin"),
        ("branch.main.merge", "refs/heads/trunk"),
        ("filter.x.clean", "touch ran"),
        ("alias.fetch", "!touch ran"),
    ];
    let held = settings(&own);
    plain_settings(&held).unwrap();
    assert_eq!(names(&held), ["origin"]);
    assert_eq!(
        followed(&held, "main"),
        Some(("origin".into(), "trunk".into()))
    );
    assert_eq!(followed(&held, "side"), None);
    let wanted = Remote {
        name: "origin".into(),
        from: "https://example.invalid/x".into(),
        to: "https://example.invalid/x".into(),
        branches: None,
    };
    assert_eq!(remote(&held, "origin"), Ok(wanted));
    assert!(remote(&held, "other").is_err());

    for key in [
        "include.path",
        "includeif.gitdir:/x/.path",
        "extensions.worktreeconfig",
        "url.https://elsewhere.invalid/.insteadof",
        "remote.origin.vcs",
        "remote.origin.uploadpack",
        "remote.origin.receivepack",
        "remote.origin.proxy",
        "http.proxy",
        "http.https://example.invalid/.extraheader",
        "credential.helper",
        "credential.https://example.invalid.helper",
        "core.sshcommand",
        "core.askpass",
        "core.gitproxy",
    ] {
        let mut changed = own.to_vec();
        changed.push((key, "x"));
        let refused = plain_settings(&settings(&changed)).expect_err(key);
        assert!(refused.contains(key), "{refused}");
    }
    for more in [
        ("remote.origin.url", "https://second.invalid/x"),
        ("remote.origin.fetch", "+refs/*:refs/*"),
        ("remote.origin.fetch", "+refs/heads/*:refs/heads/*"),
    ] {
        let mut changed = own.to_vec();
        changed.push(more);
        assert!(remote(&settings(&changed), "origin").is_err(), "{more:?}");
    }
    let odd = settings(&[("remote.../heads.url", "https://example.invalid/x")]);
    assert!(remote(&odd, "../heads").is_err());
}
