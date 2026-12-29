use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use kernel_processes::spawn_gate;
use serde_json::{Value, json};
use tauri::test::{MockRuntime, mock_builder, mock_context, noop_assets};

use super::*;

const SHELL_CONFIG: &str = include_str!("../../tauri.conf.json");
const EXECUTABLE: &str = "Contents/MacOS/crazyagent-desktop-shell";

/// The answers of a fixture feed by path: the announced size and the bytes sent.
type Pages = Arc<Mutex<BTreeMap<&'static str, (usize, Vec<u8>)>>>;

pub(crate) struct Fixture {
    base: String,
    pages: Pages,
    pub(crate) app: tauri::App<MockRuntime>,
    pair: minisign::KeyPair,
    pub(crate) folder: tempfile::TempDir,
}

fn serve(pages: &Pages) -> String {
    let listener = spawn_gate::bind_tcp_std("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let pages = Arc::clone(pages);
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = spawn_gate::accept_tcp_std(&listener) {
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                request.push(byte[0]);
            }
            let request = String::from_utf8_lossy(&request).into_owned();
            let path = request.split(' ').nth(1).unwrap_or_default();
            let page = pages.lock().unwrap().get(path).cloned();
            let (status, size, body) = match page {
                Some((size, body)) => ("200 OK", size, body),
                None => ("404 Not Found", 0, Vec::new()),
            };
            let head =
                format!("HTTP/1.1 {status}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    base
}

/// The shipped updater settings, so a row proves what the release enforces, with plain http
/// allowed for the loopback feed only.
fn shipped_updater() -> Value {
    let config: Value = serde_json::from_str(SHELL_CONFIG).unwrap();
    let mut updater = config["plugins"]["updater"].clone();
    updater["dangerousInsecureTransportProtocol"] = json!(true);
    updater
}

pub(crate) fn fixture() -> Fixture {
    let pages = Pages::default();
    let base = serve(&pages);
    let mut context = mock_context(noop_assets());
    context
        .config_mut()
        .plugins
        .0
        .insert("updater".to_owned(), shipped_updater());
    let app = mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("CrazyAgent.app").join(EXECUTABLE);
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::write(program, b"old app").unwrap();
    Fixture {
        base,
        pages,
        app,
        pair: minisign::KeyPair::generate_unencrypted_keypair().unwrap(),
        folder,
    }
}

fn public(pair: &minisign::KeyPair) -> String {
    STANDARD.encode(pair.pk.to_box().unwrap().into_string())
}

fn signed(pair: &minisign::KeyPair, bytes: &[u8], version: Option<&str>) -> String {
    let mut trusted = "timestamp:1761400000\tfile:CrazyAgent.app.tar.gz".to_owned();
    if let Some(version) = version {
        trusted = format!("{trusted}\tversion:{version}");
    }
    let signature = minisign::sign(
        Some(&pair.pk),
        &pair.sk,
        std::io::Cursor::new(bytes),
        Some(&trusted),
        None,
    )
    .unwrap();
    STANDARD.encode(signature.into_string())
}

fn archive() -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    let mut header = tar::Header::new_gnu();
    header.set_size(7);
    header.set_mode(0o755);
    tar.append_data(
        &mut header,
        format!("CrazyAgent.app/{EXECUTABLE}"),
        &b"new app"[..],
    )
    .unwrap();
    tar.into_inner().unwrap().finish().unwrap()
}

impl Fixture {
    fn publish(&self, version: &str, signature: &str, size: usize, body: Vec<u8>) {
        let target = tauri_plugin_updater::target().unwrap();
        let platform = json!({ "url": format!("{}/archive", self.base), "signature": signature });
        let manifest = json!({ "version": version, "platforms": { target: platform } });
        let manifest = serde_json::to_vec(&manifest).unwrap();
        let mut pages = self.pages.lock().unwrap();
        pages.insert("/latest.json", (manifest.len(), manifest));
        pages.insert("/archive", (size, body));
    }

    /// A correctly signed release of `version`.
    pub(crate) fn release(&self, version: &str) {
        let bytes = archive();
        let signature = signed(&self.pair, &bytes, Some(version));
        self.publish(version, &signature, bytes.len(), bytes);
    }

    pub(crate) fn program(&self) -> PathBuf {
        self.folder.path().join("CrazyAgent.app").join(EXECUTABLE)
    }

    pub(crate) fn source(&self) -> Source {
        Source {
            channel: Channel::Dev,
            endpoint: format!("{}/latest.json", self.base),
            key: public(&self.pair),
            executable: Some(self.program()),
        }
    }

    fn found(&self) -> Result<Option<Update>, &'static str> {
        tauri::async_runtime::block_on(find(self.app.handle(), &self.source()))
    }

    fn fetched(&self) -> Result<(Update, Vec<u8>), &'static str> {
        let mut update = self.found()?.expect("a newer release is found");
        let bytes = tauri::async_runtime::block_on(download(&mut update, |_, _| {}))?;
        Ok((update, bytes))
    }

    fn refusal(&self) -> &'static str {
        let before = contents(self.folder.path());
        let code = self.fetched().err().expect("the release is refused");
        assert_eq!(contents(self.folder.path()), before, "{code}");
        code
    }
}

pub(crate) fn contents(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(contents(&path));
        } else {
            found.insert(path.clone(), std::fs::read(&path).unwrap());
        }
    }
    found
}

#[test]
fn the_shipped_settings_require_a_signed_version_and_allow_nothing_dangerous() {
    let config: Value = serde_json::from_str(SHELL_CONFIG).unwrap();
    let updater = config["plugins"]["updater"].as_object().unwrap();
    assert_eq!(updater["requireSignedVersion"], json!(true));
    assert!(updater.keys().all(|key| !key.starts_with("dangerous")));
    assert!(!updater.contains_key("allowDowngrades"));
}

#[test]
fn the_published_source_is_the_channels_feed_under_the_release_key() {
    for channel in [Channel::Stable, Channel::Dev] {
        let source = Source::published(channel).unwrap();
        assert_eq!(source.endpoint, channel.desktop_manifest_url());
        assert_eq!(source.key, feeds::public_key().unwrap());
        assert_eq!(source.executable, None);
    }
}

#[test]
fn a_correctly_signed_newer_release_downloads_its_exact_bytes() {
    let fixture = fixture();
    fixture.release("0.2.0");
    let before = contents(fixture.folder.path());
    let (update, bytes) = fixture.fetched().unwrap();
    assert_eq!(update.version, "0.2.0");
    assert_eq!(bytes, archive());
    assert_eq!(contents(fixture.folder.path()), before);
}

#[test]
fn a_release_signed_by_another_key_is_refused() {
    let fixture = fixture();
    let bytes = archive();
    let other = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let signature = signed(&other, &bytes, Some("0.2.0"));
    fixture.publish("0.2.0", &signature, bytes.len(), bytes);
    assert_eq!(fixture.refusal(), "update_signature_invalid");
}

#[test]
fn an_older_signed_archive_announced_as_newer_is_refused() {
    let fixture = fixture();
    let bytes = archive();
    let signature = signed(&fixture.pair, &bytes, Some("0.0.9"));
    fixture.publish("0.2.0", &signature, bytes.len(), bytes);
    assert_eq!(fixture.refusal(), "update_signed_version_mismatch");
}

#[test]
fn a_signature_that_names_no_version_is_refused() {
    let fixture = fixture();
    let bytes = archive();
    let signature = signed(&fixture.pair, &bytes, None);
    fixture.publish("0.2.0", &signature, bytes.len(), bytes);
    assert_eq!(fixture.refusal(), "update_signature_unversioned");
}

#[test]
fn a_release_no_newer_than_the_app_is_not_offered() {
    for version in ["0.1.0", "0.0.9"] {
        let fixture = fixture();
        fixture.release(version);
        assert!(fixture.found().unwrap().is_none(), "{version}");
    }
}

#[test]
fn a_cut_off_download_is_refused() {
    let fixture = fixture();
    let bytes = archive();
    let signature = signed(&fixture.pair, &bytes, Some("0.2.0"));
    let cut = bytes[..bytes.len() / 2].to_vec();
    fixture.publish("0.2.0", &signature, bytes.len(), cut);
    assert_eq!(fixture.refusal(), "update_download_failed");
}

#[test]
fn a_changed_download_is_refused() {
    let fixture = fixture();
    let mut bytes = archive();
    let signature = signed(&fixture.pair, &bytes, Some("0.2.0"));
    bytes[20] ^= 1;
    fixture.publish("0.2.0", &signature, bytes.len(), bytes);
    assert_eq!(fixture.refusal(), "update_signature_invalid");
}

#[test]
fn a_download_announced_past_the_cap_is_refused() {
    let fixture = fixture();
    let size = usize::try_from(feeds::DOWNLOAD_BYTES_MAX).unwrap() + 1;
    fixture.publish("0.2.0", "unused", size, b"start".to_vec());
    assert_eq!(fixture.refusal(), "update_too_large");
}

#[test]
fn a_channel_with_no_release_says_so() {
    let fixture = fixture();
    assert_eq!(fixture.found().err(), Some("update_dev_not_published"));
}

#[cfg(target_os = "macos")]
#[test]
fn installing_verified_bytes_replaces_the_named_app() {
    let fixture = fixture();
    fixture.release("0.2.0");
    let (update, bytes) = fixture.fetched().unwrap();
    install(&update, &bytes).unwrap();
    assert_eq!(std::fs::read(fixture.program()).unwrap(), b"new app");
}

#[test]
fn bytes_changed_after_the_download_are_never_installed() {
    let fixture = fixture();
    fixture.release("0.2.0");
    let (update, mut bytes) = fixture.fetched().unwrap();
    bytes[20] ^= 1;
    let before = contents(fixture.folder.path());
    assert_eq!(install(&update, &bytes), Err("update_signature_invalid"));
    assert_eq!(contents(fixture.folder.path()), before);
}

#[test]
fn only_a_missing_feed_says_the_channel_has_no_release() {
    let fixture = fixture();
    let said = |source: &Source| tauri::async_runtime::block_on(unpublished(source));
    let mut source = fixture.source();
    assert_eq!(said(&source), "update_dev_not_published");
    fixture.release("9.9.9");
    assert_eq!(said(&source), "update_check_failed");
    source.endpoint = "http://127.0.0.1:1/latest.json".to_owned();
    assert_eq!(said(&source), "update_check_failed");
}
