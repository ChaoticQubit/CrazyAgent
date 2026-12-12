use super::*;

const KEY_MARKER: &[u8] = b"sk-h1-marker-5f0c2a9e41d7b386";

/// The config lines that send a secret header, whatever its name. Input: the config.
/// Output: those lines.
fn secret_header_lines(config: &str) -> Vec<&str> {
    config
        .lines()
        .filter(|line| {
            line.starts_with("header = \"x-api-key:")
                || line.starts_with("header = \"x-goog-api-key:")
        })
        .collect()
}

/// A GET to the API host carrying one secret header per given name, each behind the same
/// handle. Inputs: the handle and the names. Output: the request.
fn with_secret_headers(secret: u64, names: &[SecretHeader]) -> Request {
    let mut request = get("https://api.github.com/user");
    request.secret_headers = names
        .iter()
        .map(|&name| SecretHeaderField { name, secret })
        .collect();
    request
}

/// Whether a store read or a send was recorded. Input: the rig. Output: the answer.
fn read_or_sent(rig: &Rig) -> bool {
    rig.events()
        .iter()
        .any(|event| event == "get" || event == "send")
}

#[test]
fn a_secret_header_is_sent_under_its_fixed_name_and_never_appears_in_errors() {
    for (name, wire) in [
        (SecretHeader::XApiKey, "x-api-key"),
        (SecretHeader::XGoogApiKey, "x-goog-api-key"),
    ] {
        let rig = Rig::new(b"{}");
        let secrets = rig.secrets();
        let token = secrets.put_from_owner("github", "token").unwrap();
        let requests = Requests::new(&secrets, &rig.egress, &rig.rules);
        requests
            .request("github", with_secret_headers(token, &[name]))
            .unwrap();
        let expected = format!(
            "header = \"{wire}: {}\"",
            std::str::from_utf8(TOKEN).unwrap()
        );
        let config = rig.config();
        assert!(
            config.lines().filter(|line| *line == expected).count() == 1,
            "{wire}: no single fixed-name line"
        );
        assert_eq!(secret_header_lines(&config).len(), 1, "{wire}");
        let refused = requests
            .request("github", with_secret_headers(token, &[name, name]))
            .unwrap_err();
        assert!(!holds(TOKEN, refused.to_string().as_bytes()), "{wire}");
        assert!(!holds(TOKEN, format!("{refused:?}").as_bytes()), "{wire}");
    }
}

#[test]
fn each_secret_header_entry_writes_exactly_one_config_line() {
    let rig = Rig::new(b"{}");
    let secrets = rig.secrets();
    let token = secrets.put_from_owner("github", "token").unwrap();
    let requests = Requests::new(&secrets, &rig.egress, &rig.rules);
    let request = with_secret_headers(token, &[SecretHeader::XApiKey, SecretHeader::XGoogApiKey]);
    let entries = request.secret_headers.len();
    requests.request("github", request).unwrap();
    let config = rig.config();
    let lines = secret_header_lines(&config);
    assert_eq!(lines.len(), entries);
    assert!(lines.iter().all(|line| holds(TOKEN, line.as_bytes())));
    assert_eq!(
        config
            .lines()
            .filter(|line| holds(TOKEN, line.as_bytes()))
            .count(),
        entries
    );
}

#[test]
fn a_reserved_plain_header_name_is_refused_before_any_store_read() {
    for name in [
        "authorization",
        "AUTHORIZATION",
        "Proxy-Authorization",
        "proxy-authorization",
        "x-api-key",
        "X-Api-Key",
        " x-api-key ",
        "x-goog-api-key",
        "X-GOOG-API-KEY",
        "\tx-goog-api-key",
        "x-api-key\r\n",
        "\r\nauthorization",
        "x-goog-api-key\n",
    ] {
        let rig = Rig::new(b"{}");
        let secrets = rig.secrets();
        let token = secrets.put_from_owner("github", "token").unwrap();
        rig.egress.events.lock().unwrap().clear();
        let requests = Requests::new(&secrets, &rig.egress, &rig.rules);
        let mut request = get("https://api.github.com/user");
        request.bearer = Some(token);
        request.headers = vec![Field {
            name: name.to_owned(),
            value: "plain".to_owned(),
        }];
        assert_eq!(
            requests.request("github", request),
            Err(StoreError::code("net_header_name_reserved")),
            "{name:?}"
        );
        assert!(!read_or_sent(&rig), "{name:?}");
    }
}

#[test]
fn a_duplicate_secret_header_is_refused_before_any_store_read() {
    let rig = Rig::new(b"{}");
    let secrets = rig.secrets();
    let token = secrets.put_from_owner("github", "token").unwrap();
    let other = secrets
        .hold(
            "github",
            SecretString::new(KEY_MARKER.to_vec()).unwrap(),
            &["api.github.com".to_owned()],
        )
        .unwrap();
    rig.egress.events.lock().unwrap().clear();
    let requests = Requests::new(&secrets, &rig.egress, &rig.rules);
    for name in [SecretHeader::XApiKey, SecretHeader::XGoogApiKey] {
        assert_eq!(
            requests.request("github", with_secret_headers(token, &[name, name])),
            Err(StoreError::code("net_header_duplicate")),
            "{name:?} same handle"
        );
        let mut mixed = with_secret_headers(token, &[name]);
        mixed.secret_headers.push(SecretHeaderField {
            name,
            secret: other,
        });
        let refused = requests.request("github", mixed);
        assert_eq!(
            refused,
            Err(StoreError::code("net_header_duplicate")),
            "{name:?} two secrets"
        );
        assert!(!holds(KEY_MARKER, format!("{refused:?}").as_bytes()));
    }
    assert!(!read_or_sent(&rig));
}

#[test]
fn a_secret_header_value_never_adds_a_config_line() {
    for bytes in [
        [KEY_MARKER, b"\r\nX-Evil: 1"].concat(),
        [KEY_MARKER, b"\nurl = \"https://evil"].concat(),
        [b"a\r".as_slice(), KEY_MARKER].concat(),
    ] {
        for refused in [
            SecretString::new(bytes.clone()).err(),
            SecretString::bearer(bytes.clone()).err(),
        ] {
            let refused = refused.expect("a line break is never a secret");
            assert_eq!(refused, StoreError::code("credential_secret_invalid"));
            assert!(!holds(KEY_MARKER, refused.to_string().as_bytes()));
            assert!(!holds(KEY_MARKER, format!("{refused:?}").as_bytes()));
        }
    }
    for value in [b"sk-q\"uote".as_slice(), b"sk-back\\slash", b"sk-\\\"both"] {
        let rig = Rig::new(b"{}");
        let secrets = rig.secrets();
        let held = secrets
            .hold(
                "github",
                SecretString::new(value.to_vec()).unwrap(),
                &["api.github.com".to_owned()],
            )
            .unwrap();
        let requests = Requests::new(&secrets, &rig.egress, &rig.rules);
        let plain = get("https://api.github.com/user");
        requests.request("github", plain).unwrap();
        let plain_lines = rig.config().lines().count();
        let later = Rig::new(b"{}");
        let requests = Requests::new(&secrets, &later.egress, &later.rules);
        requests
            .request(
                "github",
                with_secret_headers(held, &[SecretHeader::XApiKey]),
            )
            .unwrap();
        let config = later.config();
        assert_eq!(config.lines().count(), plain_lines + 1);
        assert_eq!(secret_header_lines(&config).len(), 1);
    }
}

#[test]
fn a_secret_header_handle_is_refused_for_another_plugin_or_host_before_send() {
    let rig = Rig::new(b"{}");
    let secrets = rig.secrets();
    let token = secrets.put_from_owner("github", "token").unwrap();
    rig.egress.events.lock().unwrap().clear();
    let requests = Requests::new(&secrets, &rig.egress, &rig.rules);
    assert_eq!(
        requests.request(
            "notes",
            with_secret_headers(token, &[SecretHeader::XApiKey])
        ),
        Err(StoreError::code("secret_handle_refused"))
    );
    let mut elsewhere = with_secret_headers(token, &[SecretHeader::XGoogApiKey]);
    elsewhere.url = "https://uploads.github.com/v1".to_owned();
    assert_eq!(
        requests.request("github", elsewhere),
        Err(StoreError::code("secret_handle_refused"))
    );
    assert!(!rig.events().contains(&"send".to_owned()));
}

#[test]
fn every_secret_header_wire_name_is_a_reserved_token() {
    for name in [SecretHeader::XApiKey, SecretHeader::XGoogApiKey] {
        assert_eq!(secret_header_name(name.wire()), name.wire());
    }
}

#[test]
#[should_panic(expected = "a secret header name is not a reserved token")]
fn a_wire_name_that_is_not_a_reserved_token_trips_the_header_assert() {
    secret_header_name("x api-key");
}
