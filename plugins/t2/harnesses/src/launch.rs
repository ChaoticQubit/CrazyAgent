use crate::spec::{Harness, Shape, UNKNOWN, checked, components, same_path, under};
use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::slice;

/// A caller value starts with `-`, so a CLI could read it as an option.
pub const OPTION_SHAPED: &str = "launch_value_option_shaped";
/// A path that is not absolute, climbs, holds a `.` component or a control byte, or is too
/// long.
pub const PATH_INVALID: &str = "launch_path_invalid";
/// An agent home outside the 2.5 data root, or in the owner's or 2.4.4's harness homes.
pub const HOME_FORBIDDEN: &str = "launch_home_forbidden";
/// A model id that is empty, too long or holds a byte outside its shape.
pub const MODEL_INVALID: &str = "launch_model_invalid";
/// A base URL that is not https, or http on a loopback host, or is too long or ill spelled.
pub const URL_INVALID: &str = "launch_url_invalid";
/// A key file path that a harness could not read as one quoted word, or that lies in the
/// owner's or 2.4.4's harness homes.
pub const KEY_FILE_INVALID: &str = "launch_key_file_invalid";
/// A git identity value that is blank, too long, or holds a control byte, `<` or `>`.
pub const IDENTITY_INVALID: &str = "launch_identity_invalid";
/// A start word or trust folder list that is empty or over its bound.
pub const TOO_MANY: &str = "launch_too_many";

/// The most start words: an interpreter, its script and their flags.
pub const START_WORDS_MAX: usize = 4;
/// The most trust folders a Codex launch records.
pub const TRUST_FOLDERS_MAX: usize = 64;
/// The most bytes of a model id.
pub const MODEL_BYTES_MAX: usize = 256;
/// The most bytes of a base URL.
pub const URL_BYTES_MAX: usize = 2048;
/// The most bytes of a git identity name or email.
pub const IDENTITY_BYTES_MAX: usize = 256;

/// The Claude Code settings every launch passes: no commit or PR attribution, no auto
/// memory, no hooks and no co-author line.
const CLAUDE_SETTINGS: &str = "{\"attribution\":{\"commit\":\"\",\"pr\":\"\"},\"autoMemoryEnabled\":false,\"disableAllHooks\":true,\"includeCoAuthoredBy\":false}";
/// The Claude Code words every launch starts with: stream-json in and out, only the MCP
/// servers named here, no setting files, the fixed settings and no saved transcript.
const CLAUDE_COMMON: [&str; 12] = [
    "--print",
    "--verbose",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--strict-mcp-config",
    "--setting-sources",
    "",
    "--settings",
    CLAUDE_SETTINGS,
    "--no-session-persistence",
];
/// The empty MCP server list every Claude Code launch names.
const CLAUDE_NO_MCP: [&str; 2] = ["--mcp-config", "{\"mcpServers\":{}}"];
/// The system prompt of a tools-off Claude Code launch, which offers no tool.
const CLAUDE_NO_TOOLS_PROMPT: &str = "You are Claude, answering inside CrazyAgent with no tools. You cannot run commands, read or write files, browse or call any tool, and no tool results will ever come back. Never write tool calls, function call markup or commands for yourself to run. Answer directly in plain text from the conversation and the text you are given.";
/// The Claude Code words of a tools-off launch.
const CLAUDE_TOOLS_OFF: [&str; 5] = [
    "--tools",
    "",
    "--disable-slash-commands",
    "--system-prompt",
    CLAUDE_NO_TOOLS_PROMPT,
];
/// The Claude Code words of a tools-on launch.
const CLAUDE_TOOLS_ON: [&str; 4] = [
    "--tools",
    "default",
    "--permission-mode",
    "bypassPermissions",
];
/// Claude Code's own sub-agent tools, denied on every tools-on launch so sub-agents start
/// only through the app.
const CLAUDE_BUILT_IN_AGENTS: [&str; 3] = ["Agent", "Workflow", "TeamCreate"];
/// The Codex settings of a tools-off launch: a read-only sandbox and no tool, sub-agent,
/// app, plugin, goal, web search or MCP server.
const CODEX_TOOLS_OFF: [&str; 14] = [
    "sandbox_mode=\"read-only\"",
    "approval_policy=\"never\"",
    "features.shell_tool=false",
    "features.apply_patch_freeform=false",
    "features.unified_exec=false",
    "features.view_image=false",
    "features.multi_agent=false",
    "features.multi_agent_v2=false",
    "features.code_mode=false",
    "features.apps=false",
    "features.plugins=false",
    "features.goals=false",
    "web_search=\"disabled\"",
    "mcp_servers={}",
];
/// The Codex settings of a tools-on launch: full access in its boundary, no app, plugin,
/// goal, sub-agent or MCP server.
const CODEX_TOOLS_ON: [&str; 8] = [
    "sandbox_mode=\"danger-full-access\"",
    "approval_policy=\"never\"",
    "features.apps=false",
    "features.plugins=false",
    "features.goals=false",
    "features.multi_agent=false",
    "features.multi_agent_v2=false",
    "mcp_servers={}",
];
/// The OpenAI address a keyed Codex account with no URL of its own uses.
const CODEX_DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
/// The relay placeholder a keyless Claude Code endpoint carries as its key. It is a fixed
/// word the relay knows, never a secret.
const LOCAL_PLACEHOLDER: &str = "crazyagent-local";
/// The owner's harness folders, under the owner's home.
const OWNER_FOLDERS: [&str; 3] = [".claude", ".claude.json", ".codex"];

/// The git identity an agent commits with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitIdentity {
    pub name: String,
    pub email: String,
}

/// The account a launch runs as: the harness's own sign-in, a key read from a file with
/// an optional address, or an address with an optional key file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Account {
    Subscription,
    Keyed {
        key_file: String,
        base_url: Option<String>,
    },
    Endpoint {
        base_url: String,
        key_file: Option<String>,
    },
}

/// How Codex treats the folders it reads a project's settings from. Claude Code takes none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trust {
    /// The working folder alone is trusted, so Codex asks nothing about it.
    Working,
    /// Each named folder is untrusted, so Codex loads no settings from it.
    Untrusted(Vec<String>),
}

/// What one harness launch is built from: the harness, the resolver's start words, the
/// working folder and how Codex treats it, the agent's home with the roots
/// it is checked against, the model, the tools switch, the account and the git identity.
#[derive(Debug, Clone)]
pub struct Launch<'a> {
    pub harness: &'a Harness,
    pub start: Vec<String>,
    pub working_dir: String,
    pub trust: Trust,
    pub agent_home: String,
    pub owner_home: String,
    pub data_root_244: String,
    pub data_root_25: String,
    pub model: Option<String>,
    pub tools: bool,
    pub account: Account,
    pub git_identity: GitIdentity,
}

/// Every variable a harness launch may set, by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvName {
    Home,
    Tmpdir,
    Path,
    Lang,
    LcAll,
    CargoHome,
    RustupHome,
    RustupAutoInstall,
    UvPythonDownloads,
    CorepackEnableNetwork,
    HomebrewNoAutoUpdate,
    Sdkroot,
    GitAuthorName,
    GitAuthorEmail,
    GitCommitterName,
    GitCommitterEmail,
    ClaudeConfigDir,
    ClaudeSecurestorageConfigDir,
    ClaudeCodeTmpdir,
    Term,
    DisableTelemetry,
    ClaudeCodeDisableNonessentialTraffic,
    ClaudeCodeDisableAutoMemory,
    Shell,
    ClaudeCodeDisableBackgroundTasks,
    McpTimeout,
    AnthropicApiKey,
    AnthropicBaseUrl,
    AnthropicSmallFastModel,
    CodexHome,
}

impl EnvName {
    /// Every name, in the order a launch sets them.
    pub const ALL: [EnvName; 30] = [
        Self::Home,
        Self::Tmpdir,
        Self::Path,
        Self::Lang,
        Self::LcAll,
        Self::CargoHome,
        Self::RustupHome,
        Self::RustupAutoInstall,
        Self::UvPythonDownloads,
        Self::CorepackEnableNetwork,
        Self::HomebrewNoAutoUpdate,
        Self::Sdkroot,
        Self::GitAuthorName,
        Self::GitAuthorEmail,
        Self::GitCommitterName,
        Self::GitCommitterEmail,
        Self::ClaudeConfigDir,
        Self::ClaudeSecurestorageConfigDir,
        Self::ClaudeCodeTmpdir,
        Self::Term,
        Self::DisableTelemetry,
        Self::ClaudeCodeDisableNonessentialTraffic,
        Self::ClaudeCodeDisableAutoMemory,
        Self::Shell,
        Self::ClaudeCodeDisableBackgroundTasks,
        Self::McpTimeout,
        Self::AnthropicApiKey,
        Self::AnthropicBaseUrl,
        Self::AnthropicSmallFastModel,
        Self::CodexHome,
    ];

    /// The variable's name as the process sees it. Input: the name. Output: the text.
    pub fn name(self) -> &'static str {
        match self {
            Self::Home => "HOME",
            Self::Tmpdir => "TMPDIR",
            Self::Path => "PATH",
            Self::Lang => "LANG",
            Self::LcAll => "LC_ALL",
            Self::CargoHome => "CARGO_HOME",
            Self::RustupHome => "RUSTUP_HOME",
            Self::RustupAutoInstall => "RUSTUP_AUTO_INSTALL",
            Self::UvPythonDownloads => "UV_PYTHON_DOWNLOADS",
            Self::CorepackEnableNetwork => "COREPACK_ENABLE_NETWORK",
            Self::HomebrewNoAutoUpdate => "HOMEBREW_NO_AUTO_UPDATE",
            Self::Sdkroot => "SDKROOT",
            Self::GitAuthorName => "GIT_AUTHOR_NAME",
            Self::GitAuthorEmail => "GIT_AUTHOR_EMAIL",
            Self::GitCommitterName => "GIT_COMMITTER_NAME",
            Self::GitCommitterEmail => "GIT_COMMITTER_EMAIL",
            Self::ClaudeConfigDir => "CLAUDE_CONFIG_DIR",
            Self::ClaudeSecurestorageConfigDir => "CLAUDE_SECURESTORAGE_CONFIG_DIR",
            Self::ClaudeCodeTmpdir => "CLAUDE_CODE_TMPDIR",
            Self::Term => "TERM",
            Self::DisableTelemetry => "DISABLE_TELEMETRY",
            Self::ClaudeCodeDisableNonessentialTraffic => {
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"
            }
            Self::ClaudeCodeDisableAutoMemory => "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
            Self::Shell => "SHELL",
            Self::ClaudeCodeDisableBackgroundTasks => "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS",
            Self::McpTimeout => "MCP_TIMEOUT",
            Self::AnthropicApiKey => "ANTHROPIC_API_KEY",
            Self::AnthropicBaseUrl => "ANTHROPIC_BASE_URL",
            Self::AnthropicSmallFastModel => "ANTHROPIC_SMALL_FAST_MODEL",
            Self::CodexHome => "CODEX_HOME",
        }
    }
}

/// A variable's value: a checked path, a fixed word, checked text, or a value the launch
/// kind fills itself, the toolchain's or the system's shell. None is ever a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvValue {
    Path(String),
    Fixed(&'static str),
    Text(String),
    Toolchain,
    Shell,
}

/// A built launch: the words to run and the variables to set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    pub argv: Vec<String>,
    pub vars: Vec<(EnvName, EnvValue)>,
}

/// Which harness a launch starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Claude,
    Codex,
}

/// Builds one harness launch: checks every caller value, then the words and the variables.
/// The prompt is no input: it goes to the running harness on its stdin. A key is read by
/// the harness from its file, so no word or variable holds it. A trust folder that names a
/// folder an earlier one already named is recorded once, under its first spelling. Input:
/// the launch. Output: the build, or the refusal code of the first check it fails.
pub fn build(launch: &Launch<'_>) -> Result<Built, &'static str> {
    let kind = match launch.harness.id {
        "claude-code" => Kind::Claude,
        "codex" => Kind::Codex,
        _ => return Err(UNKNOWN),
    };
    if values(launch).iter().any(|value| value.starts_with('-')) {
        return Err(OPTION_SHAPED);
    }
    let (folders, level) = trust_of(launch);
    for (count, max) in [
        (launch.start.len(), START_WORDS_MAX),
        (folders.len(), TRUST_FOLDERS_MAX),
    ] {
        if count == 0 || count > max {
            return Err(TOO_MANY);
        }
    }
    let paths = launch.start.iter().chain([
        &launch.working_dir,
        &launch.agent_home,
        &launch.owner_home,
        &launch.data_root_244,
        &launch.data_root_25,
    ]);
    for path in paths {
        absolute(path)?;
    }
    let mut trust: Vec<&str> = Vec::new();
    for folder in folders {
        let shape = absolute(folder)?;
        let seen = trust
            .iter()
            .copied()
            .any(|kept| same_path(shape, folder, kept));
        if !seen {
            trust.push(folder.as_str());
        }
    }
    assert!(!trust.is_empty() && trust.len() <= folders.len());
    if let Some(model) = &launch.model {
        model_id(model)?;
    }
    identity(&launch.git_identity.name)?;
    identity(&launch.git_identity.email)?;
    let (key_file, base_url) = match &launch.account {
        Account::Subscription => (None, None),
        Account::Keyed { key_file, base_url } => (Some(key_file), base_url.as_ref()),
        Account::Endpoint { base_url, key_file } => (key_file.as_ref(), Some(base_url)),
    };
    if let Some(key_file) = key_file {
        key_path(launch, key_file)?;
    }
    if let Some(base_url) = base_url {
        url(base_url)?;
    }
    home(launch)?;
    let argv = match kind {
        Kind::Claude => claude_words(launch, key_file),
        Kind::Codex => codex_words(launch, &trust, level, key_file, base_url),
    };
    let vars = variables(launch, kind, key_file, base_url);
    assert!(argv.len() > launch.start.len());
    Ok(Built { argv, vars })
}

/// The folders a launch names to Codex and the level it gives each. Input: the launch.
/// Output: the folders and the level.
fn trust_of<'a>(launch: &'a Launch<'_>) -> (&'a [String], &'static str) {
    match &launch.trust {
        Trust::Working => (slice::from_ref(&launch.working_dir), "trusted"),
        Trust::Untrusted(folders) => (folders, "untrusted"),
    }
}

/// Every caller text of a launch. Input: the launch. Output: the values.
fn values<'a>(launch: &'a Launch<'_>) -> Vec<&'a str> {
    let mut all: Vec<&str> = launch
        .start
        .iter()
        .chain(trust_of(launch).0)
        .map(String::as_str)
        .collect();
    all.extend([
        launch.working_dir.as_str(),
        launch.agent_home.as_str(),
        launch.owner_home.as_str(),
        launch.data_root_244.as_str(),
        launch.data_root_25.as_str(),
        launch.git_identity.name.as_str(),
        launch.git_identity.email.as_str(),
    ]);
    all.extend(launch.model.as_deref());
    match &launch.account {
        Account::Subscription => {}
        Account::Keyed { key_file, base_url } => {
            all.push(key_file);
            all.extend(base_url.as_deref());
        }
        Account::Endpoint { base_url, key_file } => {
            all.push(base_url);
            all.extend(key_file.as_deref());
        }
    }
    all
}

/// Checks a path: absolute within the bound with no `..`, by the harness spec's check, and
/// no `.` component or control byte. The components are read under the path's own shape, so
/// a `\` is a separator on a Windows path and part of a name on a Unix one. Input: the path.
/// Output: its shape, or [`PATH_INVALID`].
fn absolute(path: &str) -> Result<Shape, &'static str> {
    let shape = checked(path).map_err(|_| PATH_INVALID)?;
    let plain =
        !path.chars().any(char::is_control) && !components(shape, path).any(|part| part == ".");
    plain.then_some(shape).ok_or(PATH_INVALID)
}

/// Whether a path is a folder or lies in it, by the spec's per-shape name rule. Inputs:
/// the path and the folder. Output: the answer.
fn within(path: &str, folder: &str) -> bool {
    checked(path).is_ok_and(|shape| under(shape, path, folder))
}

/// The owner's harness folders and the 2.4.4 data root: the places no agent home or key
/// file may be in. Input: the launch. Output: the folders.
fn forbidden(launch: &Launch<'_>) -> Vec<String> {
    let mut folders: Vec<String> = OWNER_FOLDERS
        .iter()
        .map(|folder| format!("{}/{folder}", launch.owner_home))
        .collect();
    folders.push(launch.data_root_244.clone());
    folders
}

/// Checks the agent home: inside the 2.5 data root and not that root itself, not the
/// owner's home, not in or above any of the owner's harness folders or the 2.4.4 data
/// root. Input: the launch. Output: Ok, or [`HOME_FORBIDDEN`].
fn home(launch: &Launch<'_>) -> Result<(), &'static str> {
    let home = launch.agent_home.as_str();
    let root = launch.data_root_25.as_str();
    let same = |one: &str, other: &str| within(one, other) && within(other, one);
    let allowed = within(home, root) && !same(home, root);
    let owner = same(home, &launch.owner_home);
    let clash = forbidden(launch)
        .iter()
        .any(|folder| within(home, folder) || within(folder, home));
    if !allowed || owner || clash {
        return Err(HOME_FORBIDDEN);
    }
    Ok(())
}

/// Checks a key file path: absolute with no `.` or `..` component, no control byte, quote
/// or backslash, so it reads unchanged inside a single-quoted shell word, a JSON string and
/// a TOML string, and outside the owner's harness folders and the 2.4.4 data root. Inputs:
/// the launch and the path. Output: Ok, or [`KEY_FILE_INVALID`].
fn key_path(launch: &Launch<'_>, key: &str) -> Result<(), &'static str> {
    absolute(key).map_err(|_| KEY_FILE_INVALID)?;
    if key.contains(['\'', '"', '\\']) {
        return Err(KEY_FILE_INVALID);
    }
    if forbidden(launch).iter().any(|folder| within(key, folder)) {
        return Err(KEY_FILE_INVALID);
    }
    Ok(())
}

/// Checks a model id: 1 to [`MODEL_BYTES_MAX`] bytes, starting with a letter or digit, of
/// letters, digits and `-_.:/@+`. Input: the id. Output: Ok, or [`MODEL_INVALID`].
fn model_id(model: &str) -> Result<(), &'static str> {
    let plain = !model.is_empty()
        && model.len() <= MODEL_BYTES_MAX
        && model.as_bytes()[0].is_ascii_alphanumeric()
        && model
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:/@+".contains(&byte));
    plain.then_some(()).ok_or(MODEL_INVALID)
}

/// Checks a git identity value: not blank, at most [`IDENTITY_BYTES_MAX`] bytes, with no
/// control byte, `<` or `>`. Input: the value. Output: Ok, or [`IDENTITY_INVALID`].
fn identity(value: &str) -> Result<(), &'static str> {
    let plain = !value.trim().is_empty()
        && value.len() <= IDENTITY_BYTES_MAX
        && !value
            .chars()
            .any(|c| c.is_control() || c == '<' || c == '>');
    plain.then_some(()).ok_or(IDENTITY_INVALID)
}

/// Checks a base URL: at most [`URL_BYTES_MAX`] bytes of visible ASCII with no quote,
/// backslash, `@`, `?` or `#`; `https://` to a named or bracketed host, or `http://` only
/// to 127.0.0.1, `[::1]` or localhost; an optional port of 1 to 5 digits. Input: the URL.
/// Output: Ok, or [`URL_INVALID`].
fn url(text: &str) -> Result<(), &'static str> {
    let visible = text.len() <= URL_BYTES_MAX
        && text
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"\"'\\@?#".contains(&byte));
    if !visible {
        return Err(URL_INVALID);
    }
    let (secure, rest) = match (text.strip_prefix("https://"), text.strip_prefix("http://")) {
        (Some(rest), _) => (true, rest),
        (None, Some(rest)) => (false, rest),
        (None, None) => return Err(URL_INVALID),
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let (host, port) = match authority.strip_prefix('[') {
        Some(inner) => {
            let (address, after) = inner.split_once(']').ok_or(URL_INVALID)?;
            (&authority[..address.len() + 2], after)
        }
        None => match authority.split_once(':') {
            Some((host, _)) => (host, &authority[host.len()..]),
            None => (authority, ""),
        },
    };
    let port_plain = port.is_empty()
        || port.strip_prefix(':').is_some_and(|digits| {
            (1..=5).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
        });
    let named = match host.strip_prefix('[') {
        Some(inner) => {
            inner.len() > 1
                && inner
                    .bytes()
                    .take(inner.len() - 1)
                    .all(|byte| byte.is_ascii_hexdigit() || b":.".contains(&byte))
        }
        None => {
            !host.is_empty()
                && host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte))
        }
    };
    let loopback = matches!(host, "127.0.0.1" | "[::1]") || host.eq_ignore_ascii_case("localhost");
    (port_plain && named && (secure || loopback))
        .then_some(())
        .ok_or(URL_INVALID)
}

/// Claude Code's words: the start words, the common words with the key file's helper in
/// the settings when there is one, no MCP server, the model, the tools switch, the denied
/// sub-agent tools with tools on, and `--bare` for an account that is not a subscription.
/// Inputs: the checked launch and its key file. Output: the words.
fn claude_words(launch: &Launch<'_>, key_file: Option<&String>) -> Vec<String> {
    let settings = match key_file {
        Some(key) => format!(
            "{{\"apiKeyHelper\":\"/bin/cat '{key}'\",{}",
            &CLAUDE_SETTINGS[1..]
        ),
        None => CLAUDE_SETTINGS.to_owned(),
    };
    let mut words = launch.start.clone();
    words.extend(CLAUDE_COMMON.iter().map(|word| {
        if *word == CLAUDE_SETTINGS {
            settings.clone()
        } else {
            (*word).to_owned()
        }
    }));
    words.extend(CLAUDE_NO_MCP.map(str::to_owned));
    if let Some(model) = &launch.model {
        words.extend(["--model".to_owned(), model.clone()]);
    }
    if launch.tools {
        words.extend(CLAUDE_TOOLS_ON.map(str::to_owned));
        words.push("--disallowedTools".to_owned());
        words.extend(CLAUDE_BUILT_IN_AGENTS.map(str::to_owned));
    } else {
        words.extend(CLAUDE_TOOLS_OFF.map(str::to_owned));
    }
    if !matches!(launch.account, Account::Subscription) {
        words.push("--bare".to_owned());
    }
    words
}

/// Codex's words: the start words, each setting after `-c`, then the app server on stdio.
/// The settings: file credentials, the account's provider with its key file read by
/// `/bin/cat`, the model, the tools switch and one entry per trust folder, in the order
/// given. Inputs: the checked launch, its distinct trust folders, their level, its key file
/// and its URL. Output: the words.
fn codex_words(
    launch: &Launch<'_>,
    trust: &[&str],
    level: &str,
    key_file: Option<&String>,
    base_url: Option<&String>,
) -> Vec<String> {
    let mut settings = vec!["cli_auth_credentials_store=\"file\"".to_owned()];
    if matches!(launch.account, Account::Subscription) {
        settings.push("model_provider=\"openai\"".to_owned());
    } else {
        let address = base_url.map_or(CODEX_DEFAULT_BASE_URL, String::as_str);
        let auth = key_file.map_or(String::new(), |key| {
            format!(",auth={{command=\"/bin/cat\",args=[\"{key}\"]}}")
        });
        settings.push(format!(
            "model_providers.crazyagent={{name=\"CrazyAgent\",base_url=\"{address}\",wire_api=\"responses\"{auth}}}"
        ));
        settings.push("model_provider=\"crazyagent\"".to_owned());
    }
    if let Some(model) = &launch.model {
        settings.push(format!("model=\"{model}\""));
    }
    let tools: &[&str] = if launch.tools {
        &CODEX_TOOLS_ON
    } else {
        &CODEX_TOOLS_OFF
    };
    settings.extend(tools.iter().map(|setting| (*setting).to_owned()));
    let folders: Vec<String> = trust
        .iter()
        .copied()
        .map(|folder| format!("\"{}\"={{trust_level=\"{level}\"}}", escaped(folder)))
        .collect();
    settings.push(format!("projects={{{}}}", folders.join(",")));
    let mut words = launch.start.clone();
    for setting in settings {
        words.extend(["-c".to_owned(), setting]);
    }
    words.extend(["app-server", "--listen", "stdio://"].map(str::to_owned));
    words
}

/// A checked path as the inside of a JSON string: `"` and `\` escaped. A checked path has
/// no control byte. Input: the path. Output: the text.
fn escaped(path: &str) -> String {
    assert!(!path.chars().any(char::is_control));
    let mut text = String::with_capacity(path.len());
    for character in path.chars() {
        if matches!(character, '"' | '\\') {
            text.push('\\');
        }
        text.push(character);
    }
    text
}

/// The variables of a launch: home, temp, path and locale; the toolchain with tools on; the
/// git identity; then the harness's own. Inputs: the checked launch, its harness, key file
/// and URL. Output: the variables, in order.
fn variables(
    launch: &Launch<'_>,
    kind: Kind,
    key_file: Option<&String>,
    base_url: Option<&String>,
) -> Vec<(EnvName, EnvValue)> {
    let home = || EnvValue::Path(launch.agent_home.clone());
    let path = if launch.tools {
        EnvValue::Toolchain
    } else {
        EnvValue::Fixed("/usr/bin:/bin")
    };
    let mut vars = vec![
        (EnvName::Home, home()),
        (EnvName::Tmpdir, home()),
        (EnvName::Path, path),
        (EnvName::Lang, EnvValue::Fixed("C")),
        (EnvName::LcAll, EnvValue::Fixed("C")),
    ];
    if launch.tools {
        vars.extend([
            (EnvName::CargoHome, EnvValue::Toolchain),
            (EnvName::RustupHome, EnvValue::Toolchain),
            (EnvName::RustupAutoInstall, EnvValue::Fixed("0")),
            (EnvName::UvPythonDownloads, EnvValue::Fixed("never")),
            (EnvName::CorepackEnableNetwork, EnvValue::Fixed("0")),
            (EnvName::HomebrewNoAutoUpdate, EnvValue::Fixed("1")),
            (EnvName::Sdkroot, EnvValue::Toolchain),
        ]);
    }
    let name = || EnvValue::Text(launch.git_identity.name.clone());
    let email = || EnvValue::Text(launch.git_identity.email.clone());
    vars.extend([
        (EnvName::GitAuthorName, name()),
        (EnvName::GitAuthorEmail, email()),
        (EnvName::GitCommitterName, name()),
        (EnvName::GitCommitterEmail, email()),
    ]);
    match kind {
        Kind::Codex => vars.push((EnvName::CodexHome, home())),
        Kind::Claude => {
            vars.extend([
                (EnvName::ClaudeConfigDir, home()),
                (EnvName::ClaudeSecurestorageConfigDir, home()),
                (EnvName::ClaudeCodeTmpdir, home()),
                (EnvName::Term, EnvValue::Fixed("dumb")),
                (EnvName::DisableTelemetry, EnvValue::Fixed("1")),
                (
                    EnvName::ClaudeCodeDisableNonessentialTraffic,
                    EnvValue::Fixed("1"),
                ),
                (EnvName::ClaudeCodeDisableAutoMemory, EnvValue::Fixed("1")),
            ]);
            if launch.tools {
                vars.extend([
                    (EnvName::Shell, EnvValue::Shell),
                    (
                        EnvName::ClaudeCodeDisableBackgroundTasks,
                        EnvValue::Fixed("1"),
                    ),
                    (EnvName::McpTimeout, EnvValue::Fixed("60000")),
                ]);
            }
            if !matches!(launch.account, Account::Subscription) {
                if key_file.is_none() {
                    vars.push((EnvName::AnthropicApiKey, EnvValue::Fixed(LOCAL_PLACEHOLDER)));
                }
                if let Some(base_url) = base_url {
                    vars.push((EnvName::AnthropicBaseUrl, EnvValue::Text(base_url.clone())));
                }
                if let Some(model) = &launch.model {
                    vars.push((
                        EnvName::AnthropicSmallFastModel,
                        EnvValue::Text(model.clone()),
                    ));
                }
            }
        }
    }
    let order: Vec<usize> = vars
        .iter()
        .filter_map(|(name, _)| EnvName::ALL.iter().position(|each| each == name))
        .collect();
    assert_eq!(order.len(), vars.len());
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    vars
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod bounds_tests {
    use super::{
        IDENTITY_BYTES_MAX, IDENTITY_INVALID, MODEL_BYTES_MAX, MODEL_INVALID, escaped, identity,
        model_id,
    };

    #[test]
    fn a_model_id_starts_plain_and_keeps_to_its_marks() {
        assert_eq!(model_id("a-_.:/@+9"), Ok(()));
        assert_eq!(model_id(&"a".repeat(MODEL_BYTES_MAX)), Ok(()));
        let over = "a".repeat(MODEL_BYTES_MAX + 1);
        for id in ["", "-a", ".a", "a b", "é", "aé", "a\n", over.as_str()] {
            assert_eq!(model_id(id), Err(MODEL_INVALID), "{id:?}");
        }
    }

    #[test]
    fn an_identity_is_not_blank_and_has_no_control_or_angle() {
        assert_eq!(identity(" Ada é "), Ok(()));
        assert_eq!(identity(&"a".repeat(IDENTITY_BYTES_MAX)), Ok(()));
        let over = "a".repeat(IDENTITY_BYTES_MAX + 1);
        for value in ["", " ", "a<b", "a>b", "a\tb", "a\u{85}", over.as_str()] {
            assert_eq!(identity(value), Err(IDENTITY_INVALID), "{value:?}");
        }
    }

    #[test]
    fn a_path_is_escaped_for_a_json_string() {
        assert_eq!(escaped(r#"a\"b é"#), r#"a\\\"b é"#);
    }
}
