use std::path::Path;

use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use kernel_sandbox::toolchains::{ToolHomes, Toolchain};
use sdk::Refusal;
use sdk::generated::project_policy::{LevelRow, PolicyChoices, ToolchainRow};

use super::caches::stored;
use super::{POLICY_INVALID, rejected};

/// Why a system gives agents no tool cache of the app's.
const NO_TOOL_CACHE: &str =
    "Only macOS gives agents a tool cache here. On this computer their tools use their own.";

/// Why a system keeps nothing of an agent home's caches.
const NO_HOME_CACHES: &str =
    "Only macOS keeps these caches here. On this computer an agent starts with empty ones.";

/// The saved access level, network and toolchains of a project as a launch reads them,
/// with what this computer cannot run. Inputs: the saved policy, none when never saved,
/// the project's folder and the owner's tool homes. Output: the choices, or the refusal
/// of a saved policy that does not read.
pub(super) fn choices(
    saved: Option<&str>,
    root: &Path,
    homes: &ToolHomes,
) -> Result<PolicyChoices, Refusal> {
    let policy = match saved {
        None => AgentPolicy::default(),
        Some(text) => stored(text).map_err(|_| rejected(POLICY_INVALID))?,
    };
    let allowed = policy.allowed(root);
    let levels = AgentAccess::ALL
        .into_iter()
        .map(|level| LevelRow {
            id: level.id().to_owned(),
            unavailable: level.unavailable().unwrap_or_default().to_owned(),
        })
        .collect();
    let toolchains = Toolchain::ALL
        .into_iter()
        .map(|toolchain| ToolchainRow {
            id: match toolchain {
                Toolchain::Rust => "rust",
                Toolchain::Node => "node",
                Toolchain::Python => "python",
            }
            .to_owned(),
            label: toolchain.label().to_owned(),
            used: toolchain.used_by(root),
            installed: toolchain.installed(homes),
            allowed: allowed.contains(&toolchain),
        })
        .collect();
    Ok(PolicyChoices {
        access: policy.access.id().to_owned(),
        network: policy.network.id().to_owned(),
        levels,
        toolchains,
        tool_cache: policy.tool_cache.id().to_owned(),
        tool_cache_unavailable: match cfg!(target_os = "macos") {
            true => String::new(),
            false => NO_TOOL_CACHE.to_owned(),
        },
        home_caches: policy.home_caches.id().to_owned(),
        home_caches_unavailable: match cfg!(target_os = "macos") {
            true => String::new(),
            false => NO_HOME_CACHES.to_owned(),
        },
    })
}
