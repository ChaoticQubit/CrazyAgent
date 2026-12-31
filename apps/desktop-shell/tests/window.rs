use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::Value;

const PERMISSIONS_ALLOWED: [&str; 24] = [
    "allow-shell-status",
    "allow-engine-start",
    "allow-host-call",
    "allow-session-close",
    "allow-session-feed",
    "allow-owner-answer",
    "allow-owner-choose",
    "allow-terminal-open",
    "allow-terminal-plan",
    "allow-terminal-place",
    "allow-terminal-ask",
    "allow-terminal-close",
    "allow-terminal-list",
    "allow-terminal-menu",
    "allow-terminal-fonts",
    "allow-terminal-style",
    "allow-terminal-input",
    "allow-terminal-send",
    "allow-window-theme",
    "allow-editor-ask",
    "allow-editor-open",
    "allow-editor-place",
    "allow-editor-leave",
    "allow-editor-window",
];
const CONNECT_ALLOWED: [&str; 3] = ["'self'", "ipc:", "http://ipc.localhost"];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn json(relative: &str) -> Value {
    let text = std::fs::read_to_string(root().join(relative)).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn source(relative: &str) -> String {
    std::fs::read_to_string(root().join(relative)).unwrap()
}

fn frontend_scripts() -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    for folder in ["frontend", "frontend/sdk"] {
        for entry in std::fs::read_dir(root().join(folder)).unwrap() {
            let file = entry.unwrap().file_name().to_string_lossy().into_owned();
            if file.ends_with(".js") {
                let name = folder
                    .strip_prefix("frontend/")
                    .map_or(file.clone(), |dir| format!("{dir}/{file}"));
                let text = source(&format!("{folder}/{file}"));
                found.push((name, text));
            }
        }
    }
    found.sort();
    found
}

fn worker_csp(text: &str) -> String {
    let after = &text[text
        .find("PLUGIN_WORKER_CSP: &str =")
        .expect("the policy constant")..];
    let open = after.find('"').unwrap() + 1;
    let close = open + after[open..].find('"').unwrap();
    after[open..close].to_owned()
}

fn csp() -> Vec<(String, Vec<String>)> {
    let config = json("tauri.conf.json");
    let text = config["app"]["security"]["csp"].as_str().unwrap();
    text.split(';')
        .map(|directive| {
            let mut words = directive.split_whitespace().map(str::to_owned);
            (words.next().unwrap(), words.collect())
        })
        .collect()
}

fn directive(name: &str) -> Vec<String> {
    csp()
        .into_iter()
        .find(|(found, _)| found == name)
        .unwrap_or_else(|| panic!("the CSP sets {name}"))
        .1
}

#[test]
fn the_capability_grants_only_the_allowlist_and_never_core_default() {
    let capability = json("capabilities/main.json");
    let granted: Vec<&str> = capability["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|permission| permission.as_str().expect("a permission is a plain id"))
        .collect();
    assert!(!granted.is_empty());
    for permission in &granted {
        assert!(
            PERMISSIONS_ALLOWED.contains(permission),
            "{permission} is outside the allowlist"
        );
        assert!(!permission.starts_with("core:"), "{permission}");
    }
    assert_eq!(capability["local"], true);
    assert!(capability.get("remote").is_none());
    assert_eq!(capability["webviews"], serde_json::json!(["main"]));
}

#[test]
fn only_the_capability_named_in_the_config_is_loaded() {
    let config = json("tauri.conf.json");
    let capability = json("capabilities/main.json");
    assert_eq!(
        config["app"]["security"]["capabilities"],
        serde_json::json!([capability["identifier"]])
    );
    let files = std::fs::read_dir(root().join("capabilities"))
        .unwrap()
        .count();
    assert_eq!(
        files, 1,
        "no capability file beside the one the config names"
    );
}

#[test]
fn the_window_loads_a_bundled_asset_and_no_dev_server() {
    let config = json("tauri.conf.json");
    assert!(config["build"].get("devUrl").is_none());
    assert!(config["build"].get("beforeDevCommand").is_none());
    assert_eq!(config["build"]["frontendDist"], "frontend");
    assert!(
        config["app"].get("windows").is_none(),
        "the window opens from setup, after the host start, with the worker policy handler"
    );
    let main = source("src/main.rs");
    assert!(
        main.contains("WebviewWindowBuilder::new(app, \"main\", WebviewUrl::App(\"index.html\"")
    );
    assert!(main.contains(".on_web_resource_request(secure)"));
    assert!(main.contains(".min_inner_size(760.0, 560.0)"));
    assert!(root().join("frontend/index.html").is_file());
}

#[test]
fn the_csp_forbids_remote_script_and_any_connect_beyond_the_app() {
    assert_eq!(directive("default-src"), ["'self'"]);
    assert_eq!(directive("script-src"), ["'self'"]);
    let connect: BTreeSet<String> = directive("connect-src").into_iter().collect();
    let allowed: BTreeSet<String> = CONNECT_ALLOWED
        .iter()
        .map(|word| (*word).to_owned())
        .collect();
    assert!(connect.is_subset(&allowed), "{connect:?}");
    assert_eq!(directive("object-src"), ["'none'"]);
    assert_eq!(directive("frame-src"), ["'none'"]);
    assert_eq!(directive("base-uri"), ["'none'"]);
    for (name, words) in csp() {
        for word in words {
            assert!(!word.contains('*'), "{name} {word}");
            assert!(!word.contains("unsafe-eval"), "{name} {word}");
            assert!(
                !word.starts_with("ws:") && !word.starts_with("wss:"),
                "{name} {word}"
            );
            let remote = word.starts_with("http") && word != "http://ipc.localhost";
            assert!(!remote, "{name} {word}");
        }
    }
}

#[test]
fn the_shell_has_one_tauri_plugin_it_grants_the_page_nothing_of_and_no_webview_socket_feature() {
    let manifest = std::fs::read_to_string(root().join("Cargo.toml")).unwrap();
    let plugins: Vec<&str> = manifest
        .lines()
        .filter(|line| line.contains("tauri-plugin"))
        .collect();
    assert_eq!(plugins, [r#"tauri-plugin-updater = "=2.14.0""#]);
    for entry in std::fs::read_dir(root().join("capabilities")).unwrap() {
        let capability = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!capability.contains("updater"), "{capability}");
    }
    let tauri_line = manifest
        .lines()
        .find(|line| line.starts_with("tauri = "))
        .expect("the shell depends on tauri");
    assert!(tauri_line.contains("=2.12.4"), "{tauri_line}");
    assert!(!tauri_line.contains("devtools"), "{tauri_line}");
}

fn t3_names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root().join("../../plugins/t3"))
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn the_frontend_pulls_no_remote_script_and_ships_every_t3_bundle_with_an_index() {
    let page = std::fs::read_to_string(root().join("frontend/index.html")).unwrap();
    assert!(!page.contains("http://") && !page.contains("https://"));
    assert!(!page.contains("<script>"), "no inline script");
    let names = t3_names();
    assert!(names.iter().any(|name| name == "keys-help"), "{names:?}");
    for name in &names {
        let built = std::fs::read(root().join(format!("frontend/plugins/{name}.js"))).unwrap();
        let source =
            std::fs::read(root().join(format!("../../plugins/t3/{name}/dist/plugin.js"))).unwrap();
        assert_eq!(
            built, source,
            "the window ships the {name} plugin's own bundle"
        );
    }
    let listed: Vec<String> = std::fs::read_dir(root().join("frontend/plugins"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|file| file != "index.js")
        .map(|file| file.trim_end_matches(".js").to_owned())
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect();
    assert_eq!(
        listed, names,
        "the folder holds exactly the t3 bundles and the index"
    );
    let quoted: Vec<String> = names.iter().map(|name| format!("\"{name}\"")).collect();
    assert_eq!(
        source("frontend/plugins/index.js"),
        format!("export const PLUGINS = [{}];\n", quoted.join(", "))
    );
}

fn word_at(bytes: &[u8], at: usize, word: &str) -> bool {
    let end = at + word.len();
    let ident = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$';
    bytes[at..].starts_with(word.as_bytes())
        && (at == 0 || !ident(bytes[at - 1]))
        && bytes.get(end).is_none_or(|byte| !ident(*byte))
}

fn skip_space(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    at
}

/// Every module specifier a script names through `import` or `from`.
fn import_specifiers(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    for at in 0..bytes.len() {
        let keyword = ["import", "from"]
            .into_iter()
            .find(|word| word_at(bytes, at, word));
        let Some(keyword) = keyword else { continue };
        let open = skip_space(bytes, at + keyword.len());
        let Some(&quote) = bytes.get(open).filter(|byte| matches!(byte, b'"' | b'\'')) else {
            continue;
        };
        if let Some(len) = bytes[open + 1..].iter().position(|byte| *byte == quote) {
            found.push(text[open + 1..open + 1 + len].to_string());
        }
    }
    found
}

fn loads_at_run_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    (0..bytes.len()).any(|at| {
        word_at(bytes, at, "import") && bytes.get(skip_space(bytes, at + 6)) == Some(&b'(')
    })
}

#[test]
fn the_import_scan_reads_every_static_and_dynamic_form() {
    assert_eq!(import_specifiers("import{a}from\"./x.js\";"), ["./x.js"]);
    assert_eq!(import_specifiers("export { a } from './y.js';"), ["./y.js"]);
    assert_eq!(import_specifiers("export * from \"./z.js\";"), ["./z.js"]);
    assert_eq!(import_specifiers("import \"./w.js\";"), ["./w.js"]);
    assert_eq!(import_specifiers("import a from \"./v.js\";"), ["./v.js"]);
    assert!(loads_at_run_time("import(\"./x.js\")"));
    assert!(loads_at_run_time("await import (\"./x.js\")"));
    assert!(!loads_at_run_time("import a from \"./x.js\";"));
}

fn quoted_list(text: &str, name: &str) -> Vec<String> {
    let after = &text[text.find(&format!("{name} =")).expect("the list is named")..];
    let open = after.find('[').unwrap() + 1;
    let close = open + after[open..].find(']').unwrap();
    after[open..close]
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

#[test]
fn no_page_script_imports_or_loads_a_plugin_bundle() {
    let scripts = frontend_scripts();
    let names: Vec<&str> = scripts.iter().map(|(name, _)| name.as_str()).collect();
    assert!(names.contains(&"plugin.worker.js"), "{names:?}");
    assert!(!names.contains(&"keys-help.worker.js"), "{names:?}");
    assert!(names.contains(&"sdk/ui.js"), "{names:?}");
    assert!(
        names.contains(&"view.js")
            && names.contains(&"view-inputs.js")
            && names.contains(&"mount.js")
            && names.contains(&"frame.js")
            && names.contains(&"places.js")
            && names.contains(&"route.js")
            && names.contains(&"keys.js")
            && names.contains(&"goto.js")
            && names.contains(&"switched.js")
            && names.contains(&"view-rich.js")
            && names.contains(&"icons.js")
            && names.contains(&"markdown.js")
            && names.contains(&"inline.js")
            && names.contains(&"extent.js")
            && names.contains(&"url.js"),
        "{names:?}"
    );
    for (name, text) in &scripts {
        if name.ends_with(".worker.js") {
            continue;
        }
        assert!(
            !loads_at_run_time(text),
            "{name} loads a module at run time"
        );
        assert!(!text.contains("importScripts"), "{name}");
        assert!(!text.contains("plugins/"), "{name} names a plugin bundle");
        assert!(!text.contains("keys-help.js"), "{name}");
        let allowed: &[&str] = if name.starts_with("sdk/") {
            &["./ui_shape.js", "./plain.js", "./utf8.js"]
        } else if name == "plugin.js" {
            &["./sdk/ui.js"]
        } else if name == "view.js" {
            &[
                "./ask.js",
                "./view-chart.js",
                "./view-inputs.js",
                "./view-rich.js",
            ]
        } else if name == "view-chart.js" {
            &["./icons.js", "./view-inputs.js"]
        } else if name == "sections.js" {
            &[
                "./icons.js",
                "./places.js",
                "./route.js",
                "./settings.js",
                "./terminal-settings.js",
                "./theme.js",
            ]
        } else if name == "go.js" {
            &["./route.js"]
        } else if name == "copy.js" {
            &["./go.js"]
        } else if name == "goto-live.js" {
            &["./go.js", "./goto.js", "./tag.js"]
        } else if name == "mount.js" {
            &["./icons.js", "./match.js", "./view-inputs.js"]
        } else if name == "view-rich.js" {
            &["./icons.js", "./markdown.js", "./view-inputs.js"]
        } else if name == "markdown.js" {
            &["./inline.js"]
        } else if name == "inline.js" {
            &["./extent.js", "./url.js"]
        } else if name == "extent.js" {
            &["./url.js"]
        } else if name == "view-inputs.js"
            || name == "session.js"
            || name == "icons.js"
            || name == "keep.js"
            || name == "url.js"
            || name == "places.js"
            || name == "route.js"
            || name == "keys.js"
            || name == "goto.js"
            || name == "match.js"
            || name == "press.js"
            || name == "settings.js"
            || name == "theme.js"
            || name == "context-menu.js"
            || name == "ask-fit.js"
            || name == "ask-seen.js"
            || name == "tag.js"
            || name == "dom.js"
            || name == "held-picks.js"
            || name == "freshness.js"
            || name == "pull.js"
        {
            &[]
        } else if name == "switched.js" {
            &["./route.js", "./settings.js"]
        } else if name == "ask.js" {
            &["./ask-fit.js", "./ask-seen.js"]
        } else if name == "answers.js" {
            &["./ask.js"]
        } else if name == "notices.js" {
            &["./answers.js", "./dom.js"]
        } else if name == "pool.js" {
            &[
                "./answers.js",
                "./held-picks.js",
                "./plugin.js",
                "./press.js",
            ]
        } else if name == "pages.js" {
            &[
                "./dom.js",
                "./go.js",
                "./mount.js",
                "./route.js",
                "./view.js",
            ]
        } else if name == "page-acts.js" {
            &["./copy.js", "./go.js", "./tag.js", "./terminals.js"]
        } else if name == "overlays.js" {
            &["./dom.js", "./route.js"]
        } else if name == "address.js" {
            &["./places.js", "./route.js", "./settings.js"]
        } else if name == "new-project.js" {
            &["./route.js"]
        } else if name == "shortcuts.js" {
            &["./keys.js", "./places.js", "./route.js"]
        } else if name == "frame.js" {
            &[
                "./address.js",
                "./ask.js",
                "./dom.js",
                "./freshness.js",
                "./go.js",
                "./goto.js",
                "./goto-live.js",
                "./keep.js",
                "./keys.js",
                "./new-project.js",
                "./notices.js",
                "./overlays.js",
                "./page-acts.js",
                "./pages.js",
                "./places.js",
                "./pool.js",
                "./pull.js",
                "./route.js",
                "./sections.js",
                "./settings.js",
                "./shortcuts.js",
                "./switched.js",
                "./terminal-settings.js",
                "./theme.js",
            ]
        } else if name == "terminals.js" {
            &["./terminal-words.js"]
        } else if name == "terminal-box.js" {
            &["./terminals.js"]
        } else if name == "editor-box.js" {
            &["./editor-push.js", "./editor-words.js", "./terminal-box.js"]
        } else if name == "editor-asks.js" {
            &["./editor-words.js", "./terminals.js"]
        } else if name == "editor-push.js"
            || name == "editor-words.js"
            || name == "terminal-words.js"
        {
            &[]
        } else if name == "terminal-settings.js" {
            &["./theme.js"]
        } else {
            assert_eq!(name, "shell.js", "an unexpected page script");
            &[
                "./context-menu.js",
                "./editor-asks.js",
                "./editor-box.js",
                "./frame.js",
                "./session.js",
                "./terminal-box.js",
                "./terminal-settings.js",
                "./theme.js",
            ]
        };
        for specifier in import_specifiers(text) {
            assert!(
                allowed.contains(&specifier.as_str()),
                "{name} imports only its allowed files: {specifier}"
            );
        }
        assert!(!text.contains("innerHTML"), "{name}");
        assert!(!text.contains("<script"), "{name}");
    }
    let page = source("frontend/index.html");
    assert!(!page.contains("keys-help"), "the page names no plugin");
    assert_eq!(page.matches("<script").count(), 1);
    assert!(page.contains("src=\"shell.js\""));
    let shell = source("frontend/shell.js");
    assert!(shell.contains("new Worker(\"plugin.worker.js\", { type: \"module\", name })"));
    assert!(shell.contains("createFrame("));
    let frame = source("frontend/frame.js");
    assert!(source("frontend/pool.js").contains("openPlugin("));
    assert!(frame.contains("createPool("));
    assert!(source("frontend/pages.js").contains("entry.mount.update(view(shown, entry.scope))"));
    assert!(source("frontend/overlays.js").contains("event.isTrusted === true"));
    assert!(source("frontend/keys.js").contains("event.isTrusted !== true"));
    assert!(source("frontend/dom.js").contains("node.textContent = text"));
    assert!(source("frontend/notices.js").contains("event.isTrusted === true"));
    assert!(
        !shell.contains("createElement(\"h1\")"),
        "shell.js draws no page node itself"
    );
    let runner = source("frontend/plugin.js");
    assert!(runner.contains("checkReply(message.reply)"));
    assert!(runner.contains("PLUGIN_WALL_MS_MAX"));
    assert!(runner.contains("HOST_CALLS_PER_CALL_MAX"));
}

#[test]
fn only_the_session_script_calls_a_host_command() {
    for (name, text) in frontend_scripts() {
        for command in [
            "engine_start",
            "host_call",
            "owner_answer",
            "owner_choose",
            "session_close",
            "session_feed",
            "shell_status",
        ] {
            let invoked = text.contains(&format!("invoke(\"{command}\""));
            assert_eq!(invoked, name == "session.js", "{name} {command}");
        }
    }
}

const REMOVED_GLOBALS: [&str; 13] = [
    "fetch",
    "XMLHttpRequest",
    "WebSocket",
    "WebSocketStream",
    "EventSource",
    "WebTransport",
    "importScripts",
    "indexedDB",
    "caches",
    "Worker",
    "SharedWorker",
    "BroadcastChannel",
    "StorageManager",
];
const REMOVED_NAVIGATOR: [&str; 2] = ["storage", "serviceWorker"];

#[test]
fn the_plugin_worker_is_locked_down() {
    let worker = source("frontend/plugin.worker.js");
    let pinned = [
        ("REMOVED_GLOBALS", &REMOVED_GLOBALS[..]),
        ("REMOVED_NAVIGATOR", &REMOVED_NAVIGATOR[..]),
    ];
    for (list, expected) in pinned {
        assert_eq!(quoted_list(&worker, list), expected, "{list}");
    }
    assert!(worker.contains("remove(globalThis, REMOVED_GLOBALS, \"\")"));
    assert!(worker.contains("remove(globalThis.navigator, REMOVED_NAVIGATOR, \"navigator.\")"));
    assert!(worker.contains("import(\"./plugins/index.js\")"));
    assert!(worker.contains("import(`./plugins/${name}.js`)"));
    let lock_at = worker.find("remove(globalThis, REMOVED_GLOBALS").unwrap();
    let load_at = worker.find("const loaded = load()").unwrap();
    assert!(
        lock_at < load_at,
        "the lockdown runs before any plugin loads"
    );
    assert!(!worker.contains("__TAURI"));
    assert!(!worker.contains("blob:") && !worker.contains("Blob"));
    assert!(!worker.contains("new Worker"));
}

#[test]
fn the_plugin_worker_is_served_under_its_own_policy() {
    let shell_policy = worker_csp(&source("src/main.rs"));
    assert_eq!(
        shell_policy,
        "default-src 'none'; script-src 'self'; connect-src 'none'; worker-src 'none'; base-uri 'none'"
    );
    let directives: Vec<&str> = shell_policy.split("; ").collect();
    for required in [
        "default-src 'none'",
        "connect-src 'none'",
        "worker-src 'none'",
        "script-src 'self'",
        "base-uri 'none'",
    ] {
        assert!(directives.contains(&required), "{required}");
    }
    assert!(!shell_policy.contains("ipc") && !shell_policy.contains("unsafe"));
    assert!(!shell_policy.contains("blob:"));
    let page_policy = csp();
    assert!(
        !page_policy
            .iter()
            .any(|(_, words)| words.iter().any(|word| word == "blob:")),
        "the page policy refuses a Blob worker, so the worker is a served file"
    );
}

fn run_checker(cases: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    for name in ["ui.js", "plain.js", "ui_shape.js", "utf8.js"] {
        std::fs::copy(
            root().join("frontend/sdk").join(name),
            dir.path().join(name),
        )
        .unwrap();
    }
    let script = dir.path().join("probe.mjs");
    let text = format!(
        "import {{ checkReply }} from \"./ui.js\";\nconst page = (nodes, root = 0) => ({{ page: {{ nodes, root }}, kinds: [] }});\nconst dialog = (children) => ({{ component: {{ kind: \"dialog\", title: \"t\" }}, children }});\nconst keys = {{ component: {{ kind: \"key_list\", title: \"\", rows: [{{ keys: \"a\", meaning: \"b\" }}] }} }};\nconst out = {{}};\nconst cases = {{\n{cases}\n}};\nfor (const [name, reply] of Object.entries(cases)) {{ const v = checkReply(reply); out[name] = v.ok ? \"ok\" : v.code; }}\nconsole.log(JSON.stringify(out));\n"
    );
    std::fs::write(&script, text).unwrap();
    let output = std::process::Command::new("node")
        .arg(&script)
        .output()
        .expect("node runs the reply checker rows");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn the_reply_checker_bounds_depth_nodes_text_and_cycles() {
    let verdicts = run_checker(
        r#"
  good: page([dialog([1]), keys]),
  cycle: page([dialog([0])]),
  reused: page([dialog([1, 1]), keys]),
  deep_ok: page(Array.from({ length: 16 }, (_, i) => i === 15 ? keys : dialog([i + 1]))),
  deep_over: page(Array.from({ length: 17 }, (_, i) => i === 16 ? keys : dialog([i + 1]))),
  many_nodes: page(Array.from({ length: 2049 }, () => keys)),
  long_text: page([{ component: { kind: "dialog", title: "x".repeat(8193) } }]),
  multibyte_text: page([{ component: { kind: "dialog", title: "é".repeat(4097) } }]),
  control: page([{ component: { kind: "dialog", title: "a\u0007" } }]),
  bidi: page([{ component: { kind: "dialog", title: "a\u202e" } }]),
  unsupported: page([{ component: { kind: "button", label: "x" } }]),
  leaf_children: page([{ component: keys.component, children: [0] }]),
  root_out: page([keys], 5),
  child_out: page([dialog([9])]),
  too_many_rows: page([{ component: { kind: "key_list", title: "", rows: Array.from({ length: 65 }, () => ({ keys: "a", meaning: "b" })) } }]),
  not_object: 7,
  no_page: { kinds: [] },
  kinds_over: { page: { nodes: [keys], root: 0 }, kinds: Array.from({ length: 65 }, () => "k") },
"#,
    );
    let expected = serde_json::json!({
        "good": "ok",
        "cycle": "ui_cycle",
        "reused": "ui_shared_child",
        "deep_ok": "ok",
        "deep_over": "ui_too_deep",
        "many_nodes": "ui_too_many_nodes",
        "long_text": "ui_text_too_long",
        "multibyte_text": "ui_text_too_long",
        "control": "ui_text_control",
        "bidi": "ui_text_bidi",
        "unsupported": "ui_malformed",
        "leaf_children": "ui_leaf_has_children",
        "root_out": "ui_root_out_of_range",
        "child_out": "ui_child_out_of_range",
        "too_many_rows": "ui_too_many_items",
        "not_object": "ui_malformed",
        "no_page": "ui_malformed",
        "kinds_over": "ui_too_many_items"
    });
    assert_eq!(verdicts, expected);
}

const FONT_FILES: [&str; 2] = ["InstrumentSans.woff2", "JetBrainsMono.woff2"];

fn css_urls(css: &str) -> Vec<String> {
    css.split("url(")
        .skip(1)
        .map(|rest| {
            let end = rest.find(')').expect("url( closes");
            rest[..end]
                .trim_matches(|c| c == '"' || c == '\'')
                .to_owned()
        })
        .collect()
}

#[test]
fn the_stylesheet_is_local_and_loads_only_the_two_bundled_fonts() {
    let css = source("frontend/page.css");
    let urls = css_urls(&css);
    let mut files: Vec<&str> = urls.iter().map(String::as_str).collect();
    files.sort_unstable();
    assert_eq!(
        files, FONT_FILES,
        "the stylesheet's only url( are the two fonts"
    );
    for font in FONT_FILES {
        let bytes = std::fs::read(root().join("frontend").join(font)).unwrap();
        assert_eq!(&bytes[..4], b"wOF2", "{font} is a woff2 file");
    }
    for url in &urls {
        assert!(
            !url.contains(':') && !url.contains('/') && !url.contains(".."),
            "{url}"
        );
    }
    assert!(!css.contains("@import"));
    assert!(!css.contains("http://") && !css.contains("https://") && !css.contains("data:"));
    assert!(!css.contains("/*"), "no comment in the stylesheet");
    for class in [
        ".ui-stack",
        ".ui-split",
        ".ui-table",
        ".ui-kv",
        ".shortcuts",
        ".notice",
        ".badge",
        ".empty-state",
        ".dialog",
        ".drawer",
        ".markdown",
        ".markdown-table",
        ".ui-diff",
        ".icon",
    ] {
        assert!(css.contains(class), "the 2.4.4 look keeps {class}");
    }
    let page = source("frontend/index.html");
    assert!(page.contains("<link rel=\"stylesheet\" href=\"page.css\">"));
    assert!(
        !page.contains("style=") && !page.contains("<style"),
        "no inline style in the page"
    );
}

#[test]
fn no_page_script_sets_a_style_attribute_or_writes_markup() {
    for (name, text) in frontend_scripts() {
        for banned in [
            "setAttribute(\"style\"",
            "setAttribute('style'",
            "cssText",
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "document.write",
        ] {
            assert!(!text.contains(banned), "{name} uses {banned}");
        }
    }
    let mount = source("frontend/mount.js");
    assert!(mount.contains("style.setProperty("));
    assert!(mount.contains("textContent"));
}

#[test]
fn icons_draw_from_a_fixed_table_with_no_link_script_or_image() {
    let icons = source("frontend/icons.js");
    for banned in [
        "href",
        "xlink",
        "foreignObject",
        "<use",
        "\"use\"",
        "\"image\"",
        "\"script\"",
        "style",
        "onload",
        "innerHTML",
        "fetch(",
        "import ",
    ] {
        assert!(!icons.contains(banned), "icons.js names {banned}");
    }
    assert!(icons.contains("Object.hasOwn(ICONS, name)"));
    assert!(icons.contains("Object.freeze"));
    let mount = source("frontend/mount.js");
    assert!(mount.contains("createElementNS("));
    assert!(mount.contains("SVG_NS"));
    assert!(mount.contains("setAttribute(\"class\""));
    let rich = source("frontend/view-rich.js");
    assert!(
        !rich.contains("createElementNS"),
        "the view makes no element"
    );
}

#[test]
fn no_page_script_reads_or_writes_the_clipboard() {
    for (name, text) in frontend_scripts() {
        for reach in [
            "navigator.clipboard",
            "clipboardData",
            "readText",
            "execCommand",
        ] {
            assert!(!text.contains(reach), "{name} {reach}");
        }
    }
}

#[test]
fn only_the_terminal_script_calls_a_terminal_command() {
    for (name, text) in frontend_scripts() {
        for command in [
            "terminal_open",
            "terminal_plan",
            "terminal_place",
            "terminal_ask",
            "terminal_close",
            "terminal_list",
            "terminal_menu",
            "terminal_fonts",
            "terminal_style",
            "terminal_input",
            "terminal_send",
        ] {
            if text.contains(&format!("\"{command}\"")) {
                let owner =
                    if ["terminal_fonts", "terminal_style", "terminal_input"].contains(&command) {
                        "terminal-settings.js"
                    } else {
                        "terminals.js"
                    };
                assert_eq!(name, owner, "{name} {command}");
            }
        }
    }
}
