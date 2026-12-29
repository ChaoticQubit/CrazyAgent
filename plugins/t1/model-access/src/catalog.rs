use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;
use sdk::generated::model::{AccountDraft, MethodEntry, ProviderEntry};

#[cfg(test)]
mod tests;

/// The most characters of an account name.
pub const NAME_MAX: usize = 96;
/// The most bytes of an account address.
pub const URL_MAX: usize = 2048;
/// The most bytes of an account's model id.
pub const MODEL_MAX: usize = 256;
/// The model id of a sign-in account, whose harness chooses the model.
pub const NATIVE_MODEL: &str = "native-default";

/// Ports a cloud machine answers instance metadata on, refused away from this computer.
const METADATA_PORTS: [u16; 3] = [80, 32526, 988];

/// The providers in the order they are offered.
pub const PROVIDERS: [&str; 8] = [
    "chatgpt",
    "claude",
    "openrouter",
    "openai_api",
    "anthropic_api",
    "gemini",
    "openai_compatible",
    "local",
];

/// Whether a sign-in method asks for a field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Hidden,
    Optional,
    Required,
}

impl Field {
    /// Output: the wire word.
    pub fn word(self) -> &'static str {
        match self {
            Self::Hidden => "hidden",
            Self::Optional => "optional",
            Self::Required => "required",
        }
    }
}

/// What one provider and sign-in method ask for and the address preset they start from.
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    pub url: Field,
    pub preset: Option<&'static str>,
    pub key: Field,
    pub model: Field,
}

/// The display name of a provider. Input: its word. Output: the name, or the word itself.
pub fn provider_name(provider: &str) -> &str {
    match provider {
        "chatgpt" => "ChatGPT",
        "claude" => "Claude",
        "openrouter" => "OpenRouter",
        "openai_api" => "OpenAI API",
        "anthropic_api" => "Anthropic API",
        "gemini" => "Gemini",
        "openai_compatible" => "OpenAI-compatible URL",
        "local" => "Local models (Ollama)",
        other => other,
    }
}

/// The sign-in methods of a provider in order. Input: the provider. Output: the methods,
/// none for an unknown provider.
pub fn methods(provider: &str) -> &'static [&'static str] {
    match provider {
        "chatgpt" | "claude" => &["subscription", "api_key"],
        "openrouter" | "openai_api" | "anthropic_api" | "gemini" => &["api_key"],
        "openai_compatible" | "local" => &["url"],
        _ => &[],
    }
}

/// The label of a method. Inputs: the provider and the method. Output: the label.
pub fn method_label(provider: &str, method: &str) -> &'static str {
    match (provider, method) {
        ("chatgpt", "subscription") => "Sign in with ChatGPT",
        (_, "subscription") => "Sign in with your Claude subscription",
        (_, "api_key") => "Use an API key",
        _ => "Connect a URL",
    }
}

/// What one choice asks for. Inputs: the provider and the method. Output: the spec, none
/// for a method the provider does not offer.
pub fn spec(provider: &str, method: &str) -> Option<Spec> {
    if !methods(provider).contains(&method) {
        return None;
    }
    let (url, preset, key) = match provider {
        _ if method == "subscription" => (Field::Hidden, None, Field::Hidden),
        "chatgpt" | "openai_api" => (
            Field::Hidden,
            Some("https://api.openai.com/v1"),
            Field::Required,
        ),
        "claude" | "anthropic_api" => (
            Field::Hidden,
            Some("https://api.anthropic.com/v1"),
            Field::Required,
        ),
        "openrouter" => (
            Field::Hidden,
            Some("https://openrouter.ai/api/v1"),
            Field::Required,
        ),
        "gemini" => (
            Field::Hidden,
            Some("https://generativelanguage.googleapis.com"),
            Field::Required,
        ),
        "openai_compatible" => (Field::Required, None, Field::Optional),
        _ => (
            Field::Required,
            Some("http://127.0.0.1:11434/v1"),
            Field::Hidden,
        ),
    };
    let model = if method == "subscription" {
        Field::Hidden
    } else {
        Field::Required
    };
    Some(Spec {
        url,
        preset,
        key,
        model,
    })
}

/// The provider catalog a client renders. Output: every provider with its methods.
pub fn catalog() -> Vec<ProviderEntry> {
    PROVIDERS
        .iter()
        .map(|provider| ProviderEntry {
            provider: (*provider).to_owned(),
            name: provider_name(provider).to_owned(),
            methods: methods(provider)
                .iter()
                .filter_map(|method| {
                    spec(provider, method).map(|spec| MethodEntry {
                        method: (*method).to_owned(),
                        label: method_label(provider, method).to_owned(),
                        url: spec.url.word().to_owned(),
                        url_preset: spec.preset.map(str::to_owned),
                        key: spec.key.word().to_owned(),
                        model: spec.model.word().to_owned(),
                    })
                })
                .collect(),
        })
        .collect()
}

/// Checks an owner-entered account name: trimmed, bounded and free of control or
/// direction override characters. Input: the text. Output: the trimmed name, or
/// `account_name_invalid`.
pub fn account_name(raw: &str) -> Result<String, &'static str> {
    let name = raw.trim();
    let hidden = |value: char| {
        value.is_control()
            || matches!(
                value,
                '\u{061c}'
                    | '\u{200e}'
                    | '\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
            )
    };
    match name.chars().count() > NAME_MAX || name.chars().any(hidden) {
        true => Err("account_name_invalid"),
        false => Ok(name.to_owned()),
    }
}

/// The parts of an accepted address.
#[derive(Debug, PartialEq, Eq)]
pub struct Address {
    pub loopback: bool,
}

/// Parses an owner-entered address: https anywhere, plain http only on this computer, no
/// user, query or fragment, a plain host name, and on another computer no metadata port.
/// Input: the text. Output: where it points, `account_url_invalid` or
/// `account_url_port_refused`.
pub fn address(raw: &str) -> Result<Address, &'static str> {
    const INVALID: &str = "account_url_invalid";
    if raw.len() > URL_MAX || !raw.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(INVALID);
    }
    if raw.contains(['@', '?', '#', '\\']) {
        return Err(INVALID);
    }
    let (secure, rest) = match (raw.strip_prefix("https://"), raw.strip_prefix("http://")) {
        (Some(rest), _) => (true, rest),
        (_, Some(rest)) => (false, rest),
        _ => return Err(INVALID),
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let (host, port) = match authority.strip_prefix('[') {
        Some(inner) => {
            let (host, after) = inner.split_once(']').ok_or(INVALID)?;
            if !host.bytes().all(|b| b.is_ascii_hexdigit() || b == b':') {
                return Err(INVALID);
            }
            match after {
                "" => (host, None),
                _ => (host, Some(after.strip_prefix(':').ok_or(INVALID)?)),
            }
        }
        None => {
            let (host, port) = match authority.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            };
            if !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            {
                return Err(INVALID);
            }
            (host, port)
        }
    };
    if host.is_empty() {
        return Err(INVALID);
    }
    let port = match port {
        Some(port) => port.parse::<u16>().map_err(|_| INVALID)?,
        None if secure => 443,
        None => 80,
    };
    let loopback = host == "localhost" || host == "::1" || four_octets_from_127(host);
    if !secure && !loopback {
        return Err(INVALID);
    }
    if !loopback && METADATA_PORTS.contains(&port) {
        return Err("account_url_port_refused");
    }
    Ok(Address { loopback })
}

/// Whether a host is a dotted address of this computer, `127.x.x.x`. Input: the host.
/// Output: the answer.
fn four_octets_from_127(host: &str) -> bool {
    let octets: Vec<&str> = host.split('.').collect();
    octets.len() == 4
        && octets[0] == "127"
        && octets.iter().all(|octet| octet.parse::<u8>().is_ok())
}

/// A validated new account, ready to store.
#[derive(Debug, PartialEq, Eq)]
pub struct Checked {
    pub name: String,
    pub url: Option<String>,
    pub model: String,
    pub keyed: bool,
}

/// Checks one add-account choice. Input: the draft. Output: what to store, or the fixed
/// code of the first field that does not fit its method.
pub fn check(draft: &AccountDraft) -> Result<Checked, &'static str> {
    let spec = spec(&draft.provider, &draft.method).ok_or("account_method_unavailable")?;
    let name = account_name(&draft.name)?;
    let name = match name.is_empty() {
        true => provider_name(&draft.provider).to_owned(),
        false => name,
    };
    let given = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let url = given(&draft.url);
    let model = given(&draft.model);
    match (spec.url, &url) {
        (Field::Hidden, Some(_)) => return Err("account_url_not_allowed"),
        (Field::Required, None) if spec.preset.is_none() => return Err("account_url_required"),
        _ => {}
    }
    match (spec.model, &model) {
        (Field::Hidden, Some(_)) => return Err("account_model_not_allowed"),
        (Field::Required, None) => return Err("account_model_required"),
        _ => {}
    }
    if model.as_deref().is_some_and(|value| !model_id(value)) {
        return Err("account_model_invalid");
    }
    let keyed = match (spec.key, draft.with_key) {
        (Field::Hidden, true) => return Err("account_key_not_allowed"),
        (Field::Required, false) => return Err("account_key_required"),
        (_, with) => with,
    };
    let url = url.or_else(|| spec.preset.map(str::to_owned));
    if let Some(url) = &url {
        let found = address(url)?;
        if draft.provider == "local" && !(found.loopback && url.starts_with("http://")) {
            return Err("account_local_url_required");
        }
    }
    Ok(Checked {
        name,
        url,
        model: model.unwrap_or_else(|| NATIVE_MODEL.to_owned()),
        keyed,
    })
}

/// Whether text is a model id. Input: the text. Output: the answer.
pub fn model_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MODEL_MAX
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:/@+".contains(&byte))
}

/// The model ids a server's JSON list reply names: every string under an `id` or `name`
/// key that is a model id, at most `max`, without repeats. Inputs: the body and the bound.
/// Output: the ids.
pub fn model_names(body: &[u8], max: usize) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut strings: Vec<(usize, usize)> = Vec::new();
    let mut at = 0;
    while at < body.len() {
        if body[at] != b'"' {
            at += 1;
            continue;
        }
        let start = at + 1;
        let mut end = start;
        while end < body.len() && body[end] != b'"' {
            end += if body[end] == b'\\' { 2 } else { 1 };
        }
        if end >= body.len() {
            break;
        }
        strings.push((start, end));
        at = end + 1;
    }
    for pair in strings.windows(2) {
        let [(key_start, key_end), (start, end)] = [pair[0], pair[1]];
        let between = &body[key_end + 1..start - 1];
        let mut marks = between.iter().filter(|byte| !byte.is_ascii_whitespace());
        let keyed = marks.next() == Some(&b':') && marks.next().is_none();
        let key = &body[key_start..key_end];
        if !keyed || !(key == b"id" || key == b"name") {
            continue;
        }
        let Ok(value) = core::str::from_utf8(&body[start..end]) else {
            continue;
        };
        if names.len() < max && model_id(value) && !names.iter().any(|known| known == value) {
            names.push(value.to_owned());
        }
    }
    names
}

#[cfg(test)]
mod bounds_tests {
    use super::{Field, spec};

    #[test]
    fn each_offered_method_asks_for_its_own_fields() {
        let asks = |provider, method| {
            spec(provider, method).map(|spec| (spec.url, spec.preset, spec.key, spec.model))
        };
        let (hidden, required) = (Field::Hidden, Field::Required);
        let keyed = |preset| Some((hidden, Some(preset), required, required));
        for provider in ["chatgpt", "claude"] {
            assert_eq!(
                asks(provider, "subscription"),
                Some((hidden, None, hidden, hidden))
            );
        }
        for (provider, preset) in [
            ("chatgpt", "https://api.openai.com/v1"),
            ("openai_api", "https://api.openai.com/v1"),
            ("claude", "https://api.anthropic.com/v1"),
            ("anthropic_api", "https://api.anthropic.com/v1"),
            ("openrouter", "https://openrouter.ai/api/v1"),
            ("gemini", "https://generativelanguage.googleapis.com"),
        ] {
            assert_eq!(asks(provider, "api_key"), keyed(preset), "{provider}");
        }
        assert_eq!(
            asks("openai_compatible", "url"),
            Some((required, None, Field::Optional, required))
        );
        assert_eq!(
            asks("local", "url"),
            Some((
                required,
                Some("http://127.0.0.1:11434/v1"),
                hidden,
                required
            ))
        );
        for (provider, method) in [("gemini", "url"), ("local", "api_key"), ("x", "url")] {
            assert_eq!(asks(provider, method), None);
        }
    }
}
