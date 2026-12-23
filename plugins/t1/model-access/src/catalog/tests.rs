use super::{address, check, model_names};
use alloc::string::{String, ToString};
use sdk::generated::model::AccountDraft;

fn draft(provider: &str, method: &str, url: Option<&str>, model: Option<&str>) -> AccountDraft {
    AccountDraft {
        provider: provider.to_string(),
        method: method.to_string(),
        name: String::new(),
        url: url.map(ToString::to_string),
        model: model.map(ToString::to_string),
        with_key: method == "api_key",
    }
}

#[test]
fn an_address_is_https_or_plain_http_on_this_computer_only() {
    assert!(address("https://api.openai.com/v1").is_ok());
    assert!(address("http://127.0.0.1:11434/v1").unwrap().loopback);
    assert!(address("http://[::1]:8080").unwrap().loopback);
    for bad in [
        "http://example.com",
        "https://user@example.com",
        "https://example.com/?a=1",
        "https://example.com\\@evil",
        "file:///etc/passwd",
        "http://127.0.0.1.evil.com",
    ] {
        assert!(address(bad).is_err(), "{bad}");
    }
    assert_eq!(
        address("https://10.0.0.1:80"),
        Err("account_url_port_refused")
    );
}

#[test]
fn a_draft_is_checked_field_by_field() {
    let keyed = check(&draft("openrouter", "api_key", None, Some("a/b"))).unwrap();
    assert_eq!(keyed.name, "OpenRouter");
    assert!(keyed.keyed);
    assert_eq!(
        check(&draft("claude", "subscription", None, Some("x"))),
        Err("account_model_not_allowed")
    );
    assert_eq!(
        check(&draft(
            "local",
            "url",
            Some("https://example.com"),
            Some("m")
        )),
        Err("account_local_url_required")
    );
}

#[test]
fn model_names_come_from_id_and_name_keys_only() {
    let body = br#"{"object":"list","data":[{"id":"gpt-5","owned_by":"x"},{"name" : "qwen:1b"},{"id":"gpt-5"}]}"#;
    assert_eq!(model_names(body, 8), ["gpt-5", "qwen:1b"]);
    assert!(model_names(b"not json", 8).is_empty());
}
