use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

/// Why a manifest or a plugin request was refused: a stable code, the manifest line or
/// field it is about when there is one, and one plain sentence naming them. Never holds a
/// secret value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Problem {
    pub code: String,
    pub line: Option<u32>,
    pub field: Option<String>,
    pub message: String,
}

impl Problem {
    /// Builds a problem with its plain sentence. Inputs: a known code, the line (none for
    /// the whole file) and the field path (none when the line says enough). Output: the
    /// problem; an unknown code is a programming error.
    pub fn new(code: &'static str, line: Option<u32>, field: Option<&str>) -> Self {
        let plain = plain_problem(code).expect("every app plugin code has a plain sentence");
        let message = match (line, field) {
            (Some(line), _) if line > 0 => format!("Line {line}: {plain}"),
            (_, Some(field)) => format!("{field}: {plain}"),
            _ => upper_first(plain),
        };
        Self {
            code: code.to_owned(),
            line,
            field: field.map(str::to_owned),
            message,
        }
    }
}

impl Problem {
    /// A loopback plugin port inside the ports this Linux hands out by itself, where an agent
    /// could listen before the plugin's server does (Q-8): the field, the port and the range
    /// named, the same words on every screen. Inputs: the port and the range holding it.
    /// Output: the problem.
    pub fn port_handed_out(port: u16, handed: &RangeInclusive<u16>) -> Self {
        assert!(handed.contains(&port));
        let (low, high) = (handed.start(), handed.end());
        let mut problem = Self::new(PORT_HANDED_OUT, None, Some("http.url"));
        problem.message = format!(
            "http.url: port {port} is one this Linux hands out by itself (ports {low} to \
             {high}), so an agent could listen on it; run the plugin on a port outside that \
             range, or have an administrator move net.ipv4.ip_local_port_range away from port \
             {port}."
        );
        assert!(problem.message.starts_with("http.url: port "));
        problem
    }
}

/// The code of a loopback plugin port inside the ports this Linux hands out by itself.
pub const PORT_HANDED_OUT: &str = "app_plugin_port_handed_out";

fn upper_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The plain sentence for an app plugin code, for screens and the Problem message.
/// Input: the code. Output: the sentence, or none for a code this module does not own.
pub fn plain_problem(code: &str) -> Option<&'static str> {
    PLAIN
        .iter()
        .find(|(known, _)| *known == code)
        .map(|(_, plain)| *plain)
}

pub(crate) const PLAIN: &[(&str, &str)] = &[
    (
        "plugin_manifest_invalid",
        "the app cannot use this plugin.toml: it has a key the app does not read, misses one it needs, holds a value the app cannot use, or is not TOML text of at most 64 KiB.",
    ),
    (
        "plugin_id_invalid",
        "a plugin id is 1 to 64 lowercase letters, digits or hyphens.",
    ),
    (
        "plugin_manifest_not_allowed",
        "this plugin's tier, permissions or network settings hold something the app does not take.",
    ),
    (
        "plugin_subscribes_code",
        "only plugins built into the app can subscribe to events for now.",
    ),
    (
        "plugin_subscribes_ui",
        "a plugin that shows a page can't subscribe to events yet.",
    ),
    (
        "plugin_subscribes_malformed",
        "each subscribes entry is a capability name, a dot and an event name, like note.NoteWritten, with no *.",
    ),
    (
        "plugin_subscribes_too_many",
        "a plugin can subscribe to at most 64 events.",
    ),
    (
        "plugin_subscribes_duplicate",
        "this plugin lists the same event in subscribes twice.",
    ),
    (
        "plugin_net_without_permission",
        "this plugin lists network hosts without asking for network access, or asks for network access without listing its hosts.",
    ),
    (
        "app_plugin_schema_unknown",
        "this app reads version = 1 plugin files only.",
    ),
    (
        "app_plugin_kind_unknown",
        "the only kind this app reads is embedding.",
    ),
    (
        "app_plugin_field_unknown",
        "this field is not part of a plugin file.",
    ),
    ("app_plugin_field_missing", "this field is required."),
    (
        "app_plugin_field_invalid",
        "this value has the wrong type or length.",
    ),
    (
        "app_plugin_name_invalid",
        "a name is 1 to 40 lowercase letters, digits or -, starting with a letter.",
    ),
    (
        "app_plugin_url_invalid",
        "use a full URL with no user name, password or # part.",
    ),
    (
        "app_plugin_port_invalid",
        "the URL's port must be 1 to 65535.",
    ),
    (
        PORT_HANDED_OUT,
        "the URL's port is one this Linux hands out by itself, so an agent could listen on it; run the plugin on a port outside that range.",
    ),
    (
        "app_plugin_url_not_https",
        "the URL must use https; plain http is allowed only to 127.0.0.1, ::1 or localhost.",
    ),
    (
        "app_plugin_secret_needs_https",
        "a plugin that sends a secret must use https.",
    ),
    (
        "app_plugin_host_invalid",
        "a host is an exact lowercase name, with no * or port.",
    ),
    (
        "app_plugin_host_metadata",
        "the URL's host is a link-local or cloud metadata address, which no plugin may call.",
    ),
    (
        "app_plugin_host_undeclared",
        "the URL's host is not in hosts.",
    ),
    (
        "app_plugin_host_unused",
        "this host is declared but the plugin never calls it.",
    ),
    (
        "app_plugin_hosts_limit",
        "a plugin declares at most 4 hosts.",
    ),
    (
        "app_plugin_secret_invalid",
        "a secret name is 1 to 32 lowercase letters, digits or _, starting with a letter.",
    ),
    (
        "app_plugin_secrets_limit",
        "a plugin declares at most 4 secrets.",
    ),
    (
        "app_plugin_secret_duplicate",
        "each secret needs its own name.",
    ),
    (
        "app_plugin_secret_undeclared",
        "this secret is not in the plugin's secrets list.",
    ),
    (
        "app_plugin_secret_unused",
        "this secret is declared but no header uses it.",
    ),
    (
        "app_plugin_secret_outside_headers",
        "a secret may only be used inside a header value.",
    ),
    (
        "app_plugin_placeholder_unknown",
        "the only placeholders are {{inputs}}, {{purpose}} and {{secret.<name>}} in a header.",
    ),
    (
        "app_plugin_inputs_missing",
        "the body needs one value of exactly \"{{inputs}}\".",
    ),
    (
        "app_plugin_inputs_repeated",
        "use \"{{inputs}}\" only once.",
    ),
    (
        "app_plugin_header_invalid",
        "a header name is letters, digits or -, and its value one line of plain text.",
    ),
    (
        "app_plugin_header_reserved",
        "the app sets this header itself.",
    ),
    (
        "app_plugin_headers_limit",
        "a plugin sets at most 16 headers.",
    ),
    (
        "app_plugin_vectors_invalid",
        "vectors is a path like data.*.embedding with exactly one *.",
    ),
    (
        "app_plugin_dimensions_invalid",
        "dimensions is a whole number from 64 to 1024.",
    ),
    (
        "app_plugin_batch_invalid",
        "batch is a whole number from 1 to 128.",
    ),
    (
        "app_plugin_file_name_mismatch",
        "the folder name must be the plugin's id.",
    ),
    (
        "app_plugin_file_unsafe",
        "the plugin folder or its plugin.toml is not a plain folder or file owned by you; it was not read.",
    ),
    (
        "app_plugin_folder_unsafe",
        "the plugins folder is not a private folder owned by you.",
    ),
    (
        "app_plugin_folder_unavailable",
        "the plugins folder could not be read.",
    ),
    (
        "app_plugin_format_old",
        "this plugin is a .yaml file from an older version of the app; add it again as a folder with a plugin.toml.",
    ),
    (
        "plugin_folder_extra_entry",
        "a plugin folder holds its plugin.toml only; remove every other file or folder from it.",
    ),
    ("app_plugin_not_found", "no plugin has that name."),
    (
        "app_plugin_name_taken",
        "a built-in plugin already has this name; give this plugin another name.",
    ),
    (
        "app_plugin_name_used",
        "a plugin with this name was added after its trust screen; review it again to replace it.",
    ),
    (
        "app_plugin_bundled",
        "plugins that ship with the app can only be turned off.",
    ),
    (
        "app_plugin_changed",
        "the file changed after its trust screen was shown; review it again.",
    ),
    (
        "app_plugin_needs_review",
        "review this plugin's trust screen before turning it on.",
    ),
    (
        "app_plugin_refused",
        "this plugin's file is refused; fix it first.",
    ),
    (
        "app_plugin_past_cap",
        "the app reads only the first 64 plugins by name, old plugin files included; remove one of them to use this plugin.",
    ),
    ("app_plugin_off", "this plugin is turned off."),
    (
        "plugin_code_off",
        "code plugins are off. Turn on Advanced in Settings to run them.",
    ),
    (
        "plugin_code_file_unsafe",
        "this is a link, is not a plain file or folder, or has a second name on the disk, so it was not read.",
    ),
    (
        "plugin_code_file_missing",
        "this file is not in the plugin's folder.",
    ),
    (
        "plugin_code_too_large",
        "this file is too large: the page module may hold 1 MiB and plugin.toml 64 KiB.",
    ),
    (
        "plugin_code_needs_approval",
        "this code plugin has not been approved yet. Approve it to run it.",
    ),
    (
        "plugin_code_changed",
        "this code plugin's approved copy changed. Approve it again to run it.",
    ),
    (
        "plugin_code_store_unavailable",
        "the app could not reach its private copy of code plugins.",
    ),
    (
        "plugin_code_review_stale",
        "the copy you reviewed is gone or is not the one named here, so nothing was approved. Pick the folder again to review it.",
    ),
    (
        "plugin_code_hidden_text",
        "this holds a character that does not show, or is not UTF-8 text, so a review could not show what it says. In code, write such a character as an escape.",
    ),
    (
        "plugin_code_past_cap",
        "the app keeps at most 64 plugins added from a folder; remove one of them to add this plugin.",
    ),
    (
        "plugin_outside_kind",
        "only a plugin that shows a page, of kind ui and tier t3, can be added from a folder.",
    ),
    (
        "plugin_outside_files",
        "a plugin added from a folder lists one file, its page module.",
    ),
    (
        "plugin_outside_permission",
        "this plugin asks for something a plugin added from a folder never gets.",
    ),
    (
        "plugin_outside_name",
        "this name belongs to the app; give this plugin another name.",
    ),
    (
        "app_plugin_name_shared",
        "another plugin you added already has this name; remove that one or give this plugin another name.",
    ),
    (
        "app_plugin_essential",
        "the app relies on this plugin, so it stays on.",
    ),
    (
        "plugin_holders_capacity",
        "this plugin is in use by too many runs at once; wait for one to end.",
    ),
    (
        "app_plugin_needs_key",
        "this plugin needs a key: pick an account or enter a key for it.",
    ),
    (
        "app_plugin_secret_not_declared",
        "this plugin does not declare that secret.",
    ),
    (
        "app_plugin_account_not_found",
        "that account no longer exists.",
    ),
    (
        "app_plugin_account_has_no_key",
        "that account has no saved API key to use.",
    ),
    (
        "app_plugin_key_invalid",
        "enter the key on one line with no spaces, up to 1024 characters.",
    ),
    (
        "app_plugin_key_store_unavailable",
        "the key could not be saved; nothing was changed.",
    ),
    (
        "app_plugin_request_invalid",
        "the request could not be read.",
    ),
    ("app_plugin_request_bounds", "the request is too large."),
    (
        "app_plugin_outcome_unknown",
        "the engine did not answer in time; check the list again.",
    ),
    (
        "app_plugins_unavailable",
        "the engine could not be reached.",
    ),
];
