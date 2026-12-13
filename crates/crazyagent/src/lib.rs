#![forbid(unsafe_code)]

/// Joins two sentence pieces around the words for the computer CrazyAgent runs on, "this Mac"
/// on macOS, so the sentence stays one literal. Inputs: the literal text before and after the
/// words. Output: the joined literal.
#[cfg(target_os = "macos")]
macro_rules! on_this_computer {
    ($before:literal, $after:literal) => {
        concat!($before, "this Mac", $after)
    };
}

/// Joins two sentence pieces around the words for the computer CrazyAgent runs on, "this
/// computer" on Windows and Linux, so the sentence stays one literal. Inputs: the literal text
/// before and after the words. Output: the joined literal.
#[cfg(not(target_os = "macos"))]
macro_rules! on_this_computer {
    ($before:literal, $after:literal) => {
        concat!($before, "this computer", $after)
    };
}

pub mod accounts;
pub mod activity;
pub mod adapters;
pub mod agent_git;
pub mod agent_home;
pub mod agents;
pub mod app_plugins;
pub mod assets;
pub mod cleanup_settings;
pub mod client_controller;
pub mod config;
pub mod context_mode;
pub mod conversation;
pub mod coord;
pub mod coordination;
pub mod credentials;
pub mod demo;
pub mod engine;
#[cfg(unix)]
pub mod file_lock;
pub mod github;
pub mod harnesses;
/// The engine side of the IDE tab: per-project loopback IDE servers, their tokens, ports
/// and environment.
pub mod ide;
pub mod instruction_check;
/// Edit with AI for the owner's instructions: the prompt, the proposal read out of a
/// model reply, the pool rule and the one confined model run.
pub mod instruction_cleanup;
pub mod instruction_files;
#[cfg(unix)]
pub mod isolation;
pub mod landing;
pub mod landing_log;
pub mod landing_turns;
pub mod launch_context;
pub mod learning;
pub mod ledger;
pub mod log_compaction;
pub mod master_frame_limit;
pub mod master_session;
pub mod master_sessions;
pub mod master_step_limit;
pub mod master_time_limit;
pub mod memory;
mod model_access_plugin;
pub mod model_gateway;
/// `net.request` egress through the system curl and today's GitHub exchange, with the
/// static host and capture tables of the bundled plugins.
pub mod net_egress;
pub mod onboarding;
pub mod owner_profile;
pub mod owner_texts;
pub mod paths;
pub mod planning;
pub mod platform;
mod plugin_sessions;
pub mod plugins;
pub mod pools;
pub mod project_files;
pub mod project_overview;
pub mod project_setup;
pub mod projects_home;
pub mod protocol;
pub mod provider_reach;
pub mod provider_retry;
pub mod questions;
pub mod quit_settings;
pub mod rcli_host;
pub mod recovery;
pub mod research;
pub mod restore;
pub mod roadmap_status;
pub mod routing;
pub mod sandbox;
pub mod sandbox_settings;
pub mod scheduling;
/// The `message_rows.*` provider: the agent messages store, run on the caller's
/// connection or transaction.
mod sdk_comms;
/// The engine side of the context plugin: the rows that hold the context plugin's text
/// moves to the instruction join and change block they replaced.
mod sdk_context;
/// The dispatcher: plugin events handed to subscribing plugins after commit, in seq
/// order, and the prune tick off the emit path.
mod sdk_deliver;
/// The `editor.spawn` provider: a plugin names one project the engine knows, and gets back
/// only the pid of the editor server the engine's spawner started for it.
mod sdk_editor;
/// The engine's emit sink: a plugin's checked events counted against its budget and
/// appended under the plugins aggregate in the caller's transaction.
mod sdk_emit;
/// The `fs.watch_home` provider: the saved projects home's folders read through the
/// projects plugin from the engine's one home watch.
mod sdk_fs;
/// The `model_rows.*` reads: registered accounts, the account choice and one account's
/// usage, read from stored state in the caller's transaction for the model access plugin.
mod sdk_model;
/// The capability SDK slice: the owner's quit save runs through the generated SDK, the bus
/// gateway's grant check and the bundled agent-quit plugin.
pub mod sdk_processes;
/// The `project_rows.page` read: the engine's projects page, bounded, checked and parsed in
/// the caller's transaction, kept as engine items and as SDK rows.
mod sdk_projects;
/// The `sandbox.*` provider: the owner's sandbox settings read and saved through the same
/// owner read and settings log save the Settings screens use.
pub mod sdk_sandbox;
mod sdk_slice;
/// The `storage.*` and `events.read` provider: a plugin's own namespace and its own served
/// event kinds, in the owner request that lends its appender.
pub mod sdk_storage;
/// The workflow graph files: the TOML reader that checks and encodes a graph for the
/// workflow plugin, and the bundled `team` and `fix` graphs.
pub mod sdk_workflow;
pub mod service;
pub mod sessions_log;
pub mod settings_log;
pub mod setup;
pub mod skills;
/// The engine's ordered event log in engine.db (v2.5 L1): one `seq` per event, the
/// transaction's revision, a closed aggregate, and snapshot runs in chunks.
pub mod state_log;
pub mod storage;
pub mod team;
pub mod terminal;
pub mod tools;
pub mod tui;
/// `crazyagent update`: release channel, signed download, verification and executable swap.
pub mod update;
pub mod usage;
pub mod verification;
/// A client's side of the engine watch (v2.5 S3b, S3d): where it resumes, which topics go
/// out at once and how often a reload for changes of unknown subject may follow.
pub mod watch_feed;
pub mod worker_dispatch;
pub mod worktrees;

#[cfg(test)]
mod workflow_core_tests;

#[cfg(test)]
mod workflow_serve_tests;

#[cfg(all(test, unix))]
#[path = "../tests/poll_support/mod.rs"]
mod poll_support;

#[cfg(all(test, target_os = "macos"))]
#[path = "../tests/keychain_support/mod.rs"]
mod keychain_support;

#[cfg(all(test, target_os = "macos"))]
#[path = "../../kernel/common/src/perf_kit.rs"]
mod perf_kit;

#[cfg(all(test, target_os = "macos"))]
mod perf_tests;

#[cfg(all(test, unix))]
mod budget_processes_tests;

#[cfg(all(test, unix))]
mod temp_support;
