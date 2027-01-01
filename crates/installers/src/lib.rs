#![forbid(unsafe_code)]

use kernel_processes::install::{InstallRecipe, TARGETS, Verb, validate};
use std::path::{Path, PathBuf};

/// An installer id outside the ones this table pins.
pub const UNKNOWN: &str = "installer_unknown";
/// A target triple outside the kernel's list.
pub const TARGET_UNKNOWN: &str = "installer_target_unknown";
/// A known installer with no pinned method on that target.
pub const UNAVAILABLE: &str = "installer_unavailable";
/// A relative program or root path, or one that cannot be read.
pub const PATH_INVALID: &str = "installer_path_invalid";
/// A program outside the 2.5 install root, read with every link followed.
pub const OUTSIDE_ROOT: &str = "installer_outside_root";

/// The uv release every target downloads.
pub const UV_VERSION: &str = "0.13.5";
/// The Node release every target downloads.
pub const NODE_VERSION: &str = "26.13.1";
/// The PowerShell release the Windows targets download.
pub const POWERSHELL_VERSION: &str = "7.6.11";
/// The npm flag both CLI installs carry, so npm runs no package install script of the CLI
/// it fetches or of anything that CLI depends on.
pub const IGNORE_SCRIPTS: &str = "--ignore-scripts";

/// The npm version of the Claude Code CLI; empty asks npm for its latest release.
pub const CLAUDE_CODE_VERSION: &str = "";
/// The npm version of the Codex CLI; empty asks npm for its latest release.
pub const CODEX_VERSION: &str = "";

/// The Python uv builds each Python tool's environment with.
pub const TOOL_PYTHON: &str = "3.12";

/// One Python tool the setup installs with the pinned uv: the id the app and its program
/// go by, the package, its version, the Python and the hash-locked requirements that name
/// every wheel the environment may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolPin {
    pub id: &'static str,
    pub package: &'static str,
    pub version: &'static str,
    pub python: &'static str,
    pub lock: &'static str,
}

const GRAPHIFY: ToolPin = ToolPin {
    id: "graphify",
    package: "graphifyy",
    version: "0.9.9",
    python: TOOL_PYTHON,
    lock: include_str!("../locks/graphifyy-0.9.9.txt"),
};

const HEADROOM: ToolPin = ToolPin {
    id: "headroom",
    package: "headroom-ai",
    version: "0.41.0",
    python: TOOL_PYTHON,
    lock: include_str!("../locks/headroom-ai-0.41.0.txt"),
};

/// Every pinned Python tool.
pub const TOOL_PINS: [ToolPin; 2] = [GRAPHIFY, HEADROOM];

/// The pin of a Python package. Input: the package name. Output: the pin, or none.
pub fn tool_pin(package: &str) -> Option<&'static ToolPin> {
    TOOL_PINS.iter().find(|pin| pin.package == package)
}

/// One npm package the setup installs into a folder of its own: the id the app goes by, the
/// package, its version, the program file inside it, and the SHA-512 of the published tarball
/// and of that program, each in npm's `sha512-` form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NpmPin {
    pub id: &'static str,
    pub package: &'static str,
    pub version: &'static str,
    pub program: &'static str,
    pub integrity: &'static str,
    pub program_integrity: &'static str,
}

/// The pinned context-mode.
pub const CONTEXT_MODE: NpmPin = NpmPin {
    id: "context-mode",
    package: "context-mode",
    version: "1.0.169",
    program: "cli.bundle.mjs",
    integrity: "sha512-94JIaFuLjF9SO2BsGTrbGtyT44K95+9OC8BdbaL/UT76xOkanJLfUR5CzmNw+GELXZQqH4nBrKg9wjBnSFkVnQ==",
    program_integrity: "sha512-JtyjW26+UfYxCH3Dvw55p7ZQCVoFaM/p6yt8fw4crItrGS6OTnJOmw3vP5r1OEup9SR5cbJtJI262EHdMm5HUA==",
};

/// The published SHA-256 of each uv release archive, by target.
pub const UV_SHA256: [(&str, &str); 6] = [
    (
        "aarch64-apple-darwin",
        "743f85035a1996ecb350659e01cd9faea9709829be09b1b4b03c73eaf3c9cd73",
    ),
    (
        "x86_64-apple-darwin",
        "b0f52b0e3945b4107d89024ea38e625683011fbfc05a0d98f9fa2d6dcee28c66",
    ),
    (
        "aarch64-unknown-linux-gnu",
        "4bb69cf95ed13f23713bb7bc09f241896ea0c75b7c557e615a20604b82f9c403",
    ),
    (
        "x86_64-unknown-linux-gnu",
        "f68d291c75783122dad58ab77def0e13f3233f358731db5d6d7e8715603b928f",
    ),
    (
        "aarch64-pc-windows-msvc",
        "09f47edf90726084a70f9426f6e3ca4f46e9bf7cbf23b1716ec64d60b055fae3",
    ),
    (
        "x86_64-pc-windows-msvc",
        "a38b8d1902b7cfbc76b423ba1bb456f623f42064cdc72628b6075b89afd1019a",
    ),
];

/// The published SHA-256 of each Node archive, by target.
pub const NODE_SHA256: [(&str, &str); 6] = [
    (
        "aarch64-apple-darwin",
        "aec2514ea1ceb2ba52455e9ec65986f6749a06dd759e5db2a72e6889668c9735",
    ),
    (
        "x86_64-apple-darwin",
        "82bb96078a24ca50b9c9a38f2379e6be6d87171fcd400fc14c8934b3bce96e2f",
    ),
    (
        "aarch64-unknown-linux-gnu",
        "80a330b35415382878df18d41afbd106ea89bfb3be0087d6608e289a14c5cc7d",
    ),
    (
        "x86_64-unknown-linux-gnu",
        "518674de2b621728a5e4486f5fb3b7d2900bb3cc4aa97969edaa463db99f9778",
    ),
    (
        "aarch64-pc-windows-msvc",
        "181ebe431b90787113a9e4fc80d38ce86d37888a353a0386de44d2872e48cb97",
    ),
    (
        "x86_64-pc-windows-msvc",
        "e2edda75bfb089654705cf65a13b58933bfd5f57148e8ebda916f58a2474f1f7",
    ),
];

/// The published SHA-256 of each PowerShell archive, by target.
pub const POWERSHELL_SHA256: [(&str, &str); 2] = [
    (
        "aarch64-pc-windows-msvc",
        "ae726960c8259f5423cae95a2043c45550320077f4f24df5d75affc5f4d1e268",
    ),
    (
        "x86_64-pc-windows-msvc",
        "6be9b24d7675e053209e4c7a388f01524d95c8eb083523b45ee40523d91a463a",
    ),
];

/// One program the 2.5 setup installs into its own folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installer {
    ClaudeCode,
    Codex,
    Uv,
    Node,
    Graphify,
    Headroom,
    ContextMode,
    PowerShell,
}

/// Every installer, in id order.
pub const INSTALLERS: [Installer; 8] = [
    Installer::ClaudeCode,
    Installer::Codex,
    Installer::Uv,
    Installer::Node,
    Installer::Graphify,
    Installer::Headroom,
    Installer::ContextMode,
    Installer::PowerShell,
];

/// The installer an id names. Input: the id. Output: the installer, or [`UNKNOWN`].
pub fn installer(id: &str) -> Result<Installer, &'static str> {
    match id {
        "claude-code" => Ok(Installer::ClaudeCode),
        "codex" => Ok(Installer::Codex),
        "uv" => Ok(Installer::Uv),
        "node" => Ok(Installer::Node),
        "graphify" => Ok(Installer::Graphify),
        "headroom" => Ok(Installer::Headroom),
        "context-mode" => Ok(Installer::ContextMode),
        "powershell" => Ok(Installer::PowerShell),
        _ => Err(UNKNOWN),
    }
}

/// The pinned recipe of one installer and verb on one target: uv, Node and, on Windows,
/// PowerShell download their pinned archive for either verb. On macOS and Linux a Python tool
/// installs its [`ToolPin`], and the two CLIs and context-mode run npm with their pinned
/// version and [`IGNORE_SCRIPTS`]; on Windows these are not offered. Inputs: the installer,
/// the verb and the target triple. Output: a recipe the kernel validates, or
/// [`TARGET_UNKNOWN`] or [`UNAVAILABLE`].
pub fn recipe(
    installer: Installer,
    verb: Verb,
    target: &str,
) -> Result<InstallRecipe, &'static str> {
    if !TARGETS.contains(&target) {
        return Err(TARGET_UNKNOWN);
    }
    let windows = POWERSHELL_SHA256.iter().any(|(known, _)| *known == target);
    let pinned = |table: &[(&str, &'static str)]| {
        table
            .iter()
            .find(|(known, _)| *known == target)
            .map(|(_, sha256)| (*sha256).to_owned())
            .ok_or(UNAVAILABLE)
    };
    let npm = |package: &str, version: &str| {
        (!windows)
            .then(|| InstallRecipe::NpmGlobal {
                package: package.to_owned(),
                version: version.to_owned(),
                verb,
                flags: vec![IGNORE_SCRIPTS.to_owned()],
            })
            .ok_or(UNAVAILABLE)
    };
    let tool = |pin: &ToolPin| {
        (!windows)
            .then(|| InstallRecipe::UvTool {
                package: pin.package.to_owned(),
                version: pin.version.to_owned(),
                python: pin.python.to_owned(),
                lock: pin.lock.to_owned(),
            })
            .ok_or(UNAVAILABLE)
    };
    let recipe = match installer {
        Installer::Uv => InstallRecipe::UvRelease {
            version: UV_VERSION.to_owned(),
            target: target.to_owned(),
            sha256: pinned(&UV_SHA256)?,
        },
        Installer::Node => InstallRecipe::NodeArchive {
            version: NODE_VERSION.to_owned(),
            target: target.to_owned(),
            sha256: pinned(&NODE_SHA256)?,
        },
        Installer::PowerShell => InstallRecipe::PowershellArchive {
            version: POWERSHELL_VERSION.to_owned(),
            target: target.to_owned(),
            sha256: pinned(&POWERSHELL_SHA256)?,
        },
        Installer::ClaudeCode => npm("@anthropic-ai/claude-code", CLAUDE_CODE_VERSION)?,
        Installer::Codex => npm("@openai/codex", CODEX_VERSION)?,
        Installer::Graphify => tool(&GRAPHIFY)?,
        Installer::Headroom => tool(&HEADROOM)?,
        Installer::ContextMode => npm(CONTEXT_MODE.package, CONTEXT_MODE.version)?,
    };
    assert_eq!(validate(&recipe), Ok(()));
    Ok(recipe)
}

/// Whether a found program may be updated: it must sit inside the 2.5 install root once
/// every link and `..` in both paths is followed. Inputs: the program and the root, both
/// absolute. Output: the program's real path, or [`PATH_INVALID`] or [`OUTSIDE_ROOT`].
pub fn updatable(found: &Path, root: &Path) -> Result<PathBuf, &'static str> {
    if !found.is_absolute() || !root.is_absolute() {
        return Err(PATH_INVALID);
    }
    let found = std::fs::canonicalize(found).map_err(|_| PATH_INVALID)?;
    let root = std::fs::canonicalize(root).map_err(|_| PATH_INVALID)?;
    assert!(found.is_absolute() && root.is_absolute());
    if !found.starts_with(&root) {
        return Err(OUTSIDE_ROOT);
    }
    Ok(found)
}

#[cfg(test)]
mod tests;
