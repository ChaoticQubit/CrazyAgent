use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use sdk::generated::agents::Agent;
use serde_json::{Value, json};

use super::*;
use crate::editor::bridge::{Agents, Bridge};

/// Every file and link under a folder by its path below it, a link by its target.
fn under(folder: &Path, below: &Path, found: &mut BTreeMap<String, Vec<u8>>) {
    for entry in fs::read_dir(folder.join(below)).unwrap() {
        let below = below.join(entry.unwrap().file_name());
        let path = folder.join(&below);
        let kind = fs::symlink_metadata(&path).unwrap().file_type();
        if kind.is_dir() {
            under(folder, &below, found);
        } else {
            let bytes = if kind.is_symlink() {
                format!("link to {}", fs::read_link(&path).unwrap().display()).into_bytes()
            } else {
                fs::read(&path).unwrap()
            };
            found.insert(below.display().to_string(), bytes);
        }
    }
}

fn tree(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    under(folder, Path::new(""), &mut found);
    found
}

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ide-extension")
}

/// What the editor must hold: the extension's files as the repository has them.
fn expected() -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    files.insert(
        "package.json".to_owned(),
        fs::read(source().join("package.json")).unwrap(),
    );
    for part in ["out", "themes"] {
        for (name, bytes) in tree(&source().join(part)) {
            files.insert(format!("{part}/{name}"), bytes);
        }
    }
    files
        .into_iter()
        .map(|(name, bytes)| (format!("{FOLDER}/{name}"), bytes))
        .collect()
}

fn installed() -> (tempfile::TempDir, PathBuf) {
    let held = tempfile::tempdir().unwrap();
    let extensions = fs::canonicalize(held.path()).unwrap().join("extensions");
    fs::create_dir(&extensions).unwrap();
    install(&extensions).unwrap();
    (held, extensions)
}

#[test]
fn the_folder_holds_the_built_extension_and_a_profile_naming_only_it() {
    let (_held, extensions) = installed();
    let manifest: Value =
        serde_json::from_slice(&fs::read(source().join("package.json")).unwrap()).unwrap();
    let id = format!(
        "{}.{}",
        manifest["publisher"].as_str().unwrap(),
        manifest["name"].as_str().unwrap()
    );
    let version = manifest["version"].as_str().unwrap();
    assert_eq!(FOLDER, format!("{id}-{version}"));
    let mut found = tree(&extensions);
    let profile: Value = serde_json::from_slice(&found.remove(PROFILE).unwrap()).unwrap();
    assert_eq!(
        profile,
        json!([{
            "identifier": {"id": id},
            "version": version,
            "location": {"$mid": 1, "path": extensions.join(FOLDER), "scheme": "file"},
            "relativeLocation": FOLDER,
        }])
    );
    assert_eq!(found, expected());
    assert!(shipped(&extensions));
}

#[test]
fn anything_else_in_the_folder_is_noticed_and_replaced() {
    let (held, extensions) = installed();
    let outside = held.path().join("outside");
    fs::write(&outside, "kept").unwrap();
    let entry = extensions.join(FOLDER).join("out/extension.js");
    let spoilers: [&dyn Fn(); 6] = [
        &|| fs::write(&entry, "planted").unwrap(),
        &|| fs::write(extensions.join(FOLDER).join("out/more.js"), "planted").unwrap(),
        &|| fs::create_dir(extensions.join("other.extension-1.0.0")).unwrap(),
        &|| fs::write(extensions.join(PROFILE), "[]").unwrap(),
        &|| {
            fs::remove_file(&entry).unwrap();
            symlink(&outside, &entry).unwrap();
        },
        &|| {
            fs::remove_dir_all(extensions.join(FOLDER)).unwrap();
            symlink(held.path(), extensions.join(FOLDER)).unwrap();
        },
    ];
    for spoil in spoilers {
        spoil();
        assert!(!shipped(&extensions));
        install(&extensions).unwrap();
        assert!(shipped(&extensions));
    }
    assert_eq!(fs::read_to_string(outside).unwrap(), "kept");
}

#[test]
fn a_folder_that_cannot_be_cleared_refuses_the_start() {
    use std::os::unix::fs::PermissionsExt;
    let (_held, extensions) = installed();
    let stuck = extensions.join("stuck");
    fs::create_dir(&stuck).unwrap();
    fs::write(stuck.join("file"), "").unwrap();
    let mode = |bits| fs::set_permissions(&stuck, fs::Permissions::from_mode(bits)).unwrap();
    mode(0o500);
    let refused = install(&extensions);
    mode(0o700);
    assert_eq!(refused, Err("editor_extension_unavailable"));
}

#[derive(Default)]
struct Heard(Mutex<Vec<(String, String)>>);

impl Agents for Heard {
    fn listed(&self, project: &str) -> Result<Vec<Agent>, String> {
        Ok(vec![Agent {
            id: "a1".into(),
            project: project.into(),
            harness: "claude".into(),
            task: "Fix the parser".into(),
            state: "running".into(),
            branch: String::new(),
            base: String::new(),
            target: String::new(),
            terminal: true,
            started_ms: 1,
            session: true,
            refused: None,
            copy_left: false,
        }])
    }

    fn sent(&self, id: &str, text: String) -> Result<(), String> {
        self.0.lock().unwrap().push((id.into(), text));
        Ok(())
    }
}

/// Runs the installed client under node, as the editor's extension host would.
const CLIENT: &str = r#"
const { connectHost } = require(process.argv[1]);
const held = new Map();
const secrets = { get: async (name) => held.get(name), store: async (name, value) => void held.set(name, value) };
const call = connectHost(process.env, secrets, () => process.exit(9));
(async () => {
  const listed = await call("ide.agents", {});
  const sent = await call("ide.agent_message", { agent: listed.data[0].id, text: "h\u00e9llo\nthere" });
  console.log(JSON.stringify([listed, sent]));
})();
"#;

#[test]
fn the_installed_extension_talks_with_the_hosts_bridge() {
    let held = tempfile::Builder::new()
        .prefix("ca-bi-")
        .tempdir_in("/tmp")
        .unwrap();
    let top = fs::canonicalize(held.path()).unwrap();
    let (folder, tmp, root) = (top.join("folder"), top.join("tmp"), top.join("root"));
    let extensions = folder.join("extensions");
    for made in [&extensions, &tmp, &root] {
        fs::create_dir_all(made).unwrap();
    }
    install(&extensions).unwrap();
    let heard = Arc::new(Heard::default());
    let bridge = Bridge::open(&folder, &tmp, "p1", &root, heard.clone()).unwrap();
    let ran = Command::new("node")
        .args(["-e", CLIENT])
        .arg(extensions.join(FOLDER).join("out/session.js"))
        .env(crate::editor::bridge::SOCKET_VARIABLE, bridge.socket())
        .env(
            crate::editor::bridge::CAPABILITY_VARIABLE,
            bridge.capability(),
        )
        .output()
        .unwrap();
    assert!(ran.status.success(), "{ran:?}");
    let replies: Value = serde_json::from_slice(&ran.stdout).unwrap();
    assert_eq!(replies[0]["data"][0]["name"], "Fix the parser");
    assert_eq!(replies[1], json!({"kind": "ok", "data": {"agent": "a1"}}));
    let sent = heard.0.lock().unwrap();
    assert!(sent[0].1.ends_with("\n> h\u{e9}llo\n> there"), "{sent:?}");
    assert!(!bridge.capability().exists());
}
