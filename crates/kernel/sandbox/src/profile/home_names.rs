use super::ProfileHooks;

/// The folders of an agent home a launch writes, or a harness reads instructions, commands or
/// keychains from, each kept whole from the agent. Input: the profile hooks. Output: the paths,
/// relative to the home.
pub(super) fn launch_folders(hooks: &ProfileHooks) -> [&'static str; 8] {
    [
        hooks.launch_state,
        hooks.relay_plugin_folder,
        "agents",
        "commands",
        "output-styles",
        "rules",
        ".agents",
        "Library/Keychains",
    ]
}

/// The files of an agent home a launch writes, or a harness reads instructions or settings from.
/// Input: the profile hooks. Output: the paths, relative to the home.
pub(super) fn launch_files(hooks: &ProfileHooks) -> [&'static str; 7] {
    [
        hooks.claude_instruction_file,
        hooks.codex_instruction_file,
        "AGENTS.override.md",
        "config.toml",
        "settings.json",
        "Library/Preferences/com.apple.security.plist",
        hooks.launch_lock,
    ]
}

/// The folder of an agent home codex reads skills from, whose
/// [`codex_system_skills`](ProfileHooks::codex_system_skills) alone the agent may write.
pub(crate) const SKILLS: &str = "skills";

/// The names [`agent_config_denies`](super::seatbelt::agent_config_denies) keeps a confined agent
/// from writing in its own home, each with all it holds: cargo's config and subcommands, git's
/// global config in both places it reads one, and npm's and yarn's user config.
pub(super) const AGENT_CONFIG: [&str; 8] = [
    ".cargo/config",
    ".cargo/config.toml",
    ".cargo/bin",
    ".config/git",
    ".gitconfig",
    ".npmrc",
    ".yarnrc",
    ".yarnrc.yml",
];

/// The folders of an agent home an [`AGENT_CONFIG`] name lies in. Each is made by
/// [`ProjectSandbox::install`](super::ProjectSandbox::install) in a home the engine made and kept
/// by every launch, and an agent may neither make, move nor remove one, so no folder built
/// elsewhere is moved in with config past the names.
pub(super) const CONFIG_PARENTS: [&str; 2] = [".cargo", ".config"];

#[cfg(any(target_os = "linux", all(test, unix)))]
mod holds;
#[cfg(all(test, unix))]
mod tests;
