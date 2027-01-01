#![forbid(unsafe_code)]

/// What the project access lists read from the engine that runs them.
pub mod access;
/// How the tmux host wraps a confined pane: the value the kernel tmux host is opened with,
/// built from this crate's runner, keeper, pane shim and variable gate.
#[cfg(unix)]
mod confinement;
/// The engine root a sandbox is guarded against, made only from the engine database in it.
pub mod engine_root;
/// The fresh private folders the engine makes in its own engine folder for one run, the only
/// project roots a sandbox may have there.
pub mod engine_scratch;
#[cfg(unix)]
pub use confinement::confinement;
/// The Seatbelt profile an IDE server runs under: its grants, the profile built over the
/// agent profile and installed beside the project's IDE data, and the command that runs it.
#[cfg(unix)]
pub mod editor;
/// Egress through the system curl: one request exchange with its bounds, and the per-plugin
/// host allowlist and send the kernel's `net.request` calls through.
pub mod egress;
/// The ELF reader: whether a Linux program is loaded by glibc, and so resolves names over
/// TCP when the sandbox asks it to, judged from its program headers alone.
pub mod elf;
/// Why a project sandbox is refused: the one error type every sandbox build and install
/// returns, with the plain reason a refused Windows read root reads as.
pub mod error;
/// The checks on a project's extra read-only folders: an absolute existing folder clear of
/// the owner's home, credentials, the engine's data and every harness home.
pub mod extra_paths;
/// The helper words for granted paths, many entries of one folder named together.
#[cfg(any(target_os = "linux", all(test, unix)))]
mod grant_words;
/// The plain refusal sentences, the log row and the owner's private temp folder a grant
/// of extra access reads.
pub mod grants;
/// A project's hidden folders: the bounds, the digest a launch records, the check that git
/// tracks none of them and the list of engine runs that can still open one.
pub mod hidden_paths;
/// The shelf where a macOS agent's `.cache` and npm cache wait between two runs.
#[cfg(target_os = "macos")]
pub mod home_cache;
/// What this Linux holds for an agent beyond its Landlock rules: namespaces, signal scope,
/// the call supervisor, root, AppArmor and its own network.
pub mod host;
/// The Sandboxed IDE terminal: its launch, the confined shell command and pane command
/// built from it, and the owner's login shell.
pub mod ide_shell;
/// A good probe answer kept with what it depends on, and the mark of a file it depends on.
#[cfg(any(target_os = "linux", all(test, unix)))]
mod kept_answer;
/// The plain lines and refusal codes a launch shows when a Linux or Windows sandbox cannot
/// hold something, and the check that tells the Windows loopback refusal apart.
pub mod lines;
/// The Linux sandbox helper: its request parse, Landlock and seccomp rules, bridge and egress.
#[cfg(target_os = "linux")]
pub mod linux;
/// One agent's model proxy: the loopback CONNECT tunnel to the agent's listed model hosts,
/// the variables that send a harness through it and the rule for which addresses it dials.
pub mod model_proxy;
/// A sandboxed agent's network reach: open, or only the listed loopback and any-host ports.
pub mod net;
/// What the app's own git writes in a project's git folder on Linux, and what is held there.
#[cfg(any(target_os = "linux", all(test, unix)))]
mod own_git;
/// Path checks and spellings every sandbox root is held to: one spelling per path, the
/// canonical form, the plain-path tests for Unix and Windows, the owner's home and the
/// Seatbelt filter for a path and what is below it.
pub mod paths;
/// A project's agent policy: the access level, network, toolchains, caches, agent files,
/// grants and shared folders, with the views clients show and the hooks the engine passes.
pub mod policy;
/// The ports and port counts every sandbox holds: the owner's fixed ports, the model proxy
/// and relay blocks, where picked ports start, the lowest bridge port and the most remotes.
pub mod ports;
/// The project sandbox profile: the limits, lists, notices and fixed agent variables every
/// Seatbelt, Linux and Windows boundary is built from.
pub mod profile;
/// What the launch of a project's own shell holds in the project folder it writes whole on Linux.
#[cfg(any(target_os = "linux", all(test, unix)))]
mod project_shell;
/// One Python program in an environment of its own, such as uv makes: where it is and what an
/// agent has to read to run it.
pub mod python_tool;
/// Boundary qualification: the signed report a release build carries for each sandbox
/// capability, read and checked against the artifacts it names before the engine admits a
/// boundary as qualified.
pub mod qualification;
/// The control group one Linux run is ended whole with: where this process may make one, whether
/// one still holds a process, and which commands start such a run.
#[cfg(any(target_os = "linux", all(test, unix)))]
mod run_group;
/// The owner's app-wide sandbox settings: the three Linux options and the stored value with
/// the version of the read that showed it, as the engine saves them and every client reads
/// them.
pub mod settings;
/// The project folders an agent shares: the scope, the access and the picked names and
/// shared-back secrets, with the checks a client's choice is held to.
pub mod shared_folders;
/// The per-project tool cache a confined macOS agent's uv and pnpm write: its folders, uv's
/// markers and the priming that finds them.
#[cfg(target_os = "macos")]
pub mod tool_cache;
/// The files of a folder the sandbox reads that hold no credentials, found one by one.
#[cfg(unix)]
mod tool_tree;
/// The owner's toolchains an agent reads: the tool homes, the toolchain families and the
/// read-only grants a project's choice gives.
pub mod toolchains;
/// The Windows boundary's names: the helper beside the engine and the checks it passes, the
/// plain refusals, the grants folder and the AppContainer name of one agent of one project.
pub mod windows;

/// What an agent in a copy of its own may do and may not where other repositories lie in it, as
/// scripts tried for real under the boundary of each system.
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod copy_acts;
#[cfg(test)]
mod low_ports_tests;
/// The test agents rows start under the real project profile: a private project, home,
/// peer home and engine runtime, and a shell run inside the sandbox.
#[cfg(all(target_os = "macos", any(test, feature = "test-support")))]
pub mod marked;
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[path = "../../../test_support/poll_support/mod.rs"]
mod poll_support;
/// What a project's own shell may do and may not, as scripts tried for real under the boundary of
/// each system.
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod shell_acts;
#[cfg(all(target_os = "macos", any(test, feature = "test-support")))]
pub mod test_agent;
/// The stand-in profile hooks test rows build sandboxes on, in place of a product's real
/// ones.
#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks;
#[cfg(test)]
mod tests;
