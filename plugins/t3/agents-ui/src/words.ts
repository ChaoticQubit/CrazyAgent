import type { Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { button, el, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";

const WORDS: { readonly [code: string]: string } = {
  project_files_no_git: "Files can be found once the project has a first commit.",
  project_files_unavailable: "Files can't be listed in this project.",
  project_files_query_invalid: "Type a shorter search on one line.",
  hidden_path_missing: "A hidden folder of this project is gone. Fix the list in the project's settings.",
  hidden_path_not_absolute: "A hidden folder of this project can't be used. Fix the list in the project's settings.",
  hidden_path_name_unchecked: "A hidden folder with non-English letters or symbols can't be checked against Git on this system yet. Fix the list in the project's settings.",
  hidden_path_not_folder: "A hidden folder of this project is no longer a folder. Fix the list in the project's settings.",
  hidden_path_unchecked: "CrazyAgent couldn't check this project's hidden folders against Git, so the agent didn't start. Try again.",
  hidden_paths_too_many: "This project hides more than 8 folders. Fix the list in the project's settings.",
  hidden_path_not_plain: "A hidden folder of this project can't be used. Fix the list in the project's settings.",
  hidden_path_outside_project: "A hidden folder is outside this project. Fix the list in the project's settings.",
  hidden_path_profile_refused: "The sandbox couldn't load the rules for this project's hidden folders, so the agent didn't start. Hide fewer folders, or shorter paths, in the project's settings.",
  hidden_path_tracked: "A hidden folder holds files git tracks. Fix the list in the project's settings.",
  project_files_unreadable: "The project's files couldn't be read. Try again.",
  agents_project_not_a_repo: "This project isn't a git repository yet, so agents have nothing to work on.",
  agents_project_no_commit: "This project has no commit yet, so agents have nothing to work on.",
  agent_access_lowered: "This agent has its own branch, and the project is now Sandboxed. Raise the access level or start a new agent.",
  agent_access_unavailable: "The saved access level can't run on this computer. Pick another under Agent access in the project's Settings.",
  agent_policy_invalid: "The project's saved access can't be read. Save it again under Agent access in the project's Settings.",
  agents_graph_write_failed: "Your choice couldn't be saved. Check that the disk has room, then try again.",
  agents_landing_branch_invalid: "Choose a branch your project has, not an agent's own.",
  agents_landing_branch_gone: "The branch set under Land on is no longer there. Choose another in the project's Settings.",
  agents_merge_needs_shared_history: "A merge commit would bring in commits that branch doesn't have. Choose Squash in the project's Settings.",
  agents_target_checked_out_elsewhere: "That branch is checked out in another folder, so it wasn't moved.",
  agents_own_branch_failed: "The agent's own branch couldn't be set up.",
  agents_stop_unconfirmed:
    "The app stopped this but can't tell whether everything it started has ended, so a program it started may still be running. Restart this computer to end it for sure.",
  agents_start_unconfirmed:
    "This didn't start, and the app can't tell whether everything it started on the way has ended, so a program it started may still be running. Restart this computer to end it for sure, then try again.",
  agents_graph_copy_stays:
    "The agent's copy of the code graph couldn't be removed and may list a folder that's now hidden, so the agent didn't start. Delete the graphify-out folder in the agent's copy, then start the agent again.",
  agents_copy_end_unknown:
    "The app can't tell whether everything that could change this agent's copy has ended, even after a restart of this computer, so the agent didn't start at Full access. Start a new agent.",
  agents_copy_nested_repository:
    "This agent's copy has another Git repository inside it, whose settings could run programs at Full access, so the agent didn't start. Remove that repository from the copy, or start a new agent.",
  agents_copy_runs_programs:
    "This agent's copy is in the middle of a rebase or cherry-pick that could run programs at Full access, so the agent didn't start. Finish it at the project's earlier access level, or start a new agent.",
  agents_copy_still_written:
    "The app can't tell whether everything this agent started before has ended, so the agent didn't start at Full access. Restart this computer, or start a new agent.",
  agents_copy_terminal_open:
    "A terminal of this project, in the app or in the project's editor, runs below Full access, so the agent didn't start at Full access. Close the project's terminals and the editor's, then try again.",
  agents_copy_terminal_unended:
    "The app can't tell whether everything a closed terminal of this project started has ended, so the agent didn't start at Full access. Restart this computer, then try again.",
  agents_start_took_long: "Checking this agent's copy took too long, so the agent didn't start and the copy is as it was. Close other programs that are using the disk, then start it again. If this keeps happening, set the project back to its earlier access level, or start a new agent.",
  agents_copy_unsafe:
    "This agent's copy has Git files the app can't make safe for Full access, so the agent didn't start. Set the project back to its earlier access level, or start a new agent.",
  agents_proxy_unavailable: "The agent's network couldn't be set up, so it didn't start.",
  agents_places_closed:
    "Agents can't start: the administrator step wasn't done on this computer, or part of it is missing. Run the CrazyAgent installer again and choose Yes when it asks. The rest of CrazyAgent works without it.",
  agents_network_unavailable: "Agents can't run with a network choice on this computer yet.",
  agents_project_no_pool: "This project has no account pool, so agents and their terminals can't start. Make a pool with your account, then pick it in the project's Settings.",
  agents_no_account: "No account in this project's pool is signed in for this harness. Check the pool's accounts.",
  agents_account_choice_refused: "The project's pool couldn't be read, so the agent didn't start. Try again.",
  agents_sign_in_missing: "The account is signed out. Sign it in again under Settings, Accounts.",
  agents_sign_in_expired: "The account's sign-in has expired. Sign it in again under Settings, Accounts.",
  agents_account_key_missing: "This account has no saved key. Add it again on Models.",
  agents_account_key_refused: "The saved key can't be sent to this account's address. Add the account again.",
  agents_key_relay_unavailable: "A saved key can't be used on this computer right now, so the agent didn't start.",
  agents_account_key_unserved: "Agents can't run on this account with this tool.",
  agents_endpoint_refused: "The model's address isn't one an agent may reach.",
  agents_repository_changed: "The files changed since you were asked. Check the list and confirm again.",
  agents_repository_exists: "This project already has a repository with a commit.",
  agents_repository_failed: "The repository couldn't be made.",
  agents_repository_name_unsupported: "A file name in this folder has a line break or isn't text. Rename it and try again.",
  agents_repository_too_many_files: "This folder holds too many files for a first commit. Add them to .gitignore and try again.",
  agents_harness_unserved: "This build can't run that harness yet.",
  agents_running_full: "Too many agents are running. Stop one and try again.",
  exec_runs_full: "Too many programs are running or kept at once, so nothing started. Accept or discard an agent that ended, or stop one, then try again.",
  agents_project_trashing: "This project's folder is on its way to the Trash, so nothing was started or changed. Try again in a minute.",
  agents_terminal_unserved: "This build can't start an agent in a terminal yet.",
  agents_task_invalid: "Write what the agent should do, in 8 KB or less.",
  agents_message_invalid: "Write a message of 8 KB or less.",
  agents_commit_message_invalid: "Write a commit message of 8 KB or less.",
  agents_cleanup_days_invalid: "Enter a whole number of days from 1 to 365.",
  agents_program_unreadable: "The harness program couldn't be read. Check it in Settings, Harnesses.",
  sandbox_full_unavailable_windows: "Full access isn't available on Windows in this version.",
  exec_launch_taken: "CrazyAgent couldn't start a program it needs for this, so it stopped. Files it had moved were put back, or the project's Activity says where they are. Check what the page shows and try again. If this stays, check that the disk has room, then restart CrazyAgent.",
  exec_program_missing: "Install Claude Code or Codex to start agents.",
  exec_program_replaceable:
    "Someone else who uses this computer could replace the program that was found, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  exec_program_second_name:
    "The program that was found has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. If you installed it with pnpm, install it again with npm or its own installer. If it is Git, uninstall it, then right-click Git's installer and choose \"Run as administrator\". Then try again.",
  agents_sandbox_refused: "The agent didn't start: the sandbox that limits what agents can reach couldn't be set up. Try again. If this stays, restart this computer, then install CrazyAgent again.",
  exec_wrap_refused: "The agent didn't start: the sandbox that limits what agents can reach couldn't be set up. Try again. If this stays, restart this computer, then install CrazyAgent again.",
  agents_supervisor_off: "Agents didn't start: a check that protects your Git history is turned off. Open Settings, Sandbox, set Linux call supervisor to On, then start the agent again.",
  agents_as_root: "Agents didn't start: CrazyAgent was opened as the administrator (root), where it can't protect your Git history. Close it, then open it from your own account, without sudo.",
  agents_need_landlock: "Agents didn't start: Landlock, the part of Linux that limits what agents can reach, is missing or turned off. It needs Linux 6.2 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer.",
  agents_need_landlock_ports: "Agents didn't start: Landlock, the part of Linux that limits what agents can reach on the network, is missing or turned off. It needs Linux 6.7 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer.",
  agents_supervisor_unavailable: "Agents didn't start: this Linux won't run the part of CrazyAgent that protects your Git history. Install your system's updates and CrazyAgent's newest version, restart this computer, then try again.",
  agents_run_group_unavailable: "Agents didn't start: CrazyAgent couldn't make sure it can stop everything they start. Close it and open it from your desktop's app menu, not from a remote session. If this stays, install the bubblewrap package from your system's software store, then try again.",
  agents_sandbox_helper_missing: "Agents didn't start: a part of CrazyAgent's sandbox is missing, so install CrazyAgent again.",
  linux_sandbox_not_full: "Agents didn't start: this Linux can't hold everything CrazyAgent limits, and your settings say to start none without that. Install your system's updates and the bubblewrap package, or turn off Refuse agents without the full Linux sandbox in Settings, Sandbox.",
  linux_limited_network_off: "Agents didn't start: your settings say to start none with a limited network on Linux. Open Settings, Sandbox and set Linux limited-network sockets to TCP only, then try again.",
  linux_resolver_needs_udp: "The agent didn't start: this agent's program can't look up internet addresses in the one way your settings allow. Install it again with its maker's own installer, or open Settings, Sandbox and set Linux limited-network sockets to TCP ports only, which also lets agents reach other computers.",
  linux_harness_unchecked: "The agent didn't start: CrazyAgent couldn't check the file that starts this agent's program. Install the program again with its maker's own installer, or open Settings, Sandbox and set Linux limited-network sockets to TCP ports only, which also lets agents reach other computers.",
  linux_hidden_needs_namespaces: "Agents didn't start: this project hides folders, which needs the bubblewrap package, and that isn't installed or isn't allowed to run here. Install it from your system's software store and restart this computer, or take the folders off \"Folders agents can't open\" in the project's settings, under Sandbox.",
  linux_hidden_mounted_again: "Agents didn't start: a hidden folder of this project can also be reached at another place on this computer, such as a connected drive. Disconnect that place, or take the folder off \"Folders agents can't open\" in the project's settings, under Sandbox.",
  linux_hidden_mounts_not_private: "Agents didn't start: this Linux can't keep this project's hidden folders out of their sight. Restart this computer and try again. If this stays, take the folders off \"Folders agents can't open\" in the project's settings, under Sandbox.",
  agents_git_supervisor_off: "The Linux call supervisor is off, so CrazyAgent can't keep this project's Git hooks and settings safe while it works there. Nothing was changed. Turn it on in Settings, Sandbox, then try again.",
  agents_git_as_root: "CrazyAgent runs as root, where its Linux call supervisor doesn't start, so it can't change this project's Git safely. Nothing was changed. Start CrazyAgent as your own user, then try again.",
  agents_git_needs_landlock: "This project's Git can't be changed safely: Landlock, the part of Linux needed for that, is missing or turned off. Nothing was changed. It needs Linux 6.7 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer.",
  agents_git_supervisor_unavailable: "This Linux won't run the part of CrazyAgent that protects this project's Git. Nothing was changed. Install your system's updates and CrazyAgent's newest version, restart this computer, then try again.",
  shared_folders_missing: "A folder chosen for agents is no longer in the project folder under that name, so nothing started. Choose the shared folders again.",
  shared_folders_link: "A folder chosen for agents is now a link, so nothing started. Make it a real folder or choose the shared folders again.",
  shared_folders_unlisted: "Git couldn't list the project's local folders, so nothing started. Check the repository, or share all folders read-only.",
  shared_folders_too_many: "This project has too many local files and folders to keep apart, so nothing started. Share all folders read-only, or tidy the project folder.",
  shared_folders_refused: "The sandbox couldn't apply the shared folders choice, so nothing started.",
  shared_folders_need_macos: "Only all folders, read-only, can start on this system. Change the shared folders choice.",
  agents_project_missing: "The project folder is missing.",
  agents_project_unknown: "This project is no longer listed.",
  agents_head_detached: "Your project is not on a branch. Check one out and try again.",
  agents_project_skills_unread: "This project's Codex skill folders can't be read to their end, so CrazyAgent can't keep its skills out. Nothing was started. Check .agents/skills and .codex/skills in the project, then start again.",
  agents_bundle_hook_unplaced: "An approved hook can't run as you approved it, because the app's copy is missing or changed. Nothing was started. Remove that plugin's hooks under Skills and hooks and add them again.",
  agents_hooks_home_unusable: "Your home folder's path has a space or a special character, so hooks can't run from it. Nothing was started. Turn your hooks off under Skills and hooks, then start again.",
  agents_hooks_folder_unsafe: "The folder the app puts hooks in can't be made, or isn't yours alone. Nothing was started. Turn your hooks off under Skills and hooks to start without them.",
  agents_bundle_too_large: "This project gives agents more MCP servers, skills or hooks than one agent can take. Turn some off, then start again.",
  agents_unknown: "That agent is no longer listed.",
  agents_not_running: "That agent is not running.",
  agents_already_closed: "Those changes were already accepted or discarded.",
  agents_still_open: "Accept or discard this agent's changes first.",
  agents_too_many_copies: "This project has more working copies than CrazyAgent can work with, so nothing was started or changed. Remove finished agents' copies you no longer need, and Git worktrees of your own that you no longer use, then try again.",
  agents_leftover_unknown: "That copy is no longer there.",
  agents_merged_other_work: "This agent merged another branch into its work, so nothing was changed. The project's Activity names the merge. If you want that branch's work, merge it into yours first, then accept. If not, ask the agent to make its changes again without it.",
  agents_accept_leaves_files: "Nothing was accepted: in place of a folder in the agent's copy, Git would give your project only a link, and its files and commits would stay behind. The project's Activity names the folder. Ask the agent to move the files to a folder without a .git in it, or to empty the folder if you want only the link, then accept.",
  agents_merges_too_many: "This agent's work has too many commits to check what it merged, so nothing was changed. Ask a new agent to make the changes in fewer commits.",
  agents_merges_unreadable: "The agent's commits couldn't be read to check what it merged, so nothing was changed. Try again. If it stays, copy the files you need out of the agent's copy and start a new agent.",
  agents_nothing_to_accept: "This agent changed nothing.",
  agents_still_running: "Stop the agent first.",
  agents_nothing_to_commit: "You have no uncommitted files.",
  agents_nothing_to_restore: "There is nothing to restore.",
  agents_nothing_to_undo: "There is nothing to undo.",
  agents_accept_conflict: "These changes conflict with your branch. Update from your branch first.",
  agents_update_conflict: "Your branch and the agent's changes conflict. The agent's copy is unchanged.",
  agents_update_unfinished: "Your branch's changes are in the agent's copy, but the agent's own Git branch couldn't be moved. Nothing was lost. Check that nothing still works in that copy, then update again.",
  agents_target_not_checked_out: "Check out the branch these changes go to, then try again.",
  agents_landing_unreadable: "CrazyAgent can't read where you chose to put accepted work, so nothing was changed. Move the file named landing out of the agent-records folder in CrazyAgent's data folder, then choose again.",
  agents_project_left_changed: "The change was stopped, but some of your files could not be put back. The project's Activity says which folder they are in.",
  agents_ignored_files_not_kept: "Nothing was discarded: some files in the agent's copy can't be kept. The Changes page lists them.",
  agents_copy_remove_failed: "The agent's copy could not be deleted. Check that you may change every file in the project's .crazyagent/worktrees folder, then try again.",
  agents_too_many_open_files: "CrazyAgent has too many files open right now, so the agent's copy was not deleted. Try again in a moment. If this stays, restart CrazyAgent.",
  agents_copy_holds_disk: "A disk is mounted inside the agent's copy, so it was not deleted. Eject the disk, then try again.",
  agents_files_set_aside: "The change was stopped and your branch is as it was. Files you saved meanwhile were moved to a folder. The project's Activity says which.",
  agents_your_files_changed: "A file in your project changed at that moment, so the change was stopped and your branch is as it was. Try again.",
  agents_landing_write_failed: "The files couldn't be written, so your project is as it was. Check that the disk has room and that the project's folders can be changed, then try again.",
  agents_landing_unsettled: "An earlier change to this project is neither finished nor undone yet. Check that the project's folders can be changed, then try again.",
  agents_project_folder_unsafe: "The project's folder or its .git folder is missing or was replaced by a link, so nothing was changed.",
  agents_index_locked: "Another git command is using this project. Wait until it ends, then try again.",
  agents_index_lock_taken: "Git's lock on this project was taken away while your files were changing, so the change was stopped and your branch is as it was. Try again.",
  agents_disk_cannot_lock: "This project is on a disk that has no safe way to lock Git's files, so nothing was changed. Move the project to the disk of this computer, then try again.",
  agents_index_left_old: "Your branch was moved, but Git's list of the project's files could not be updated, so git status shows the move backwards. Before you commit, run git reset -- followed by the files the agent changed, in the project's folder. A bare git reset would also unstage your own staged files.",
  agents_new_files_changed: "Something changed the new files before they were put in your project, so the change was stopped and your branch is as it was. Try again.",
  agents_index_write_failed: "Git's list of the project's files couldn't be written. Check that the disk has room, then try again.",
  agents_starting: "This agent is still starting. Stop it, or wait until it runs.",
  agents_start_stopped: "You stopped this agent before it ran.",
  agents_start_lost: "The start ended without an answer. Start the agent again.",
  agents_record_unreadable:
    "The app couldn't read its record of this agent, so it didn't start. Try again.",
  agents_record_write_failed: "The app couldn't save its record. Check that the disk has room, then try again.",
  diff_too_large: "This change names more files than can be read, so it can't be shown or accepted.",
  agents_your_files_in_the_way: "Your files are in the way. Commit them, or move the ones Git ignores out of the folder, then try again.",
  agents_branch_held: "Git couldn't move your branch, so your project is as it was. Another git command may be using it, or the disk may be full. Try again in a moment.",
  agents_branch_moved: "Your branch moved since then, so nothing changed.",
  agents_copy_unreadable: "The agent's copy can't be read right now, so nothing was changed. Check that the project's folder can be opened, then try again.",
  agents_changes_lost: "These changes can no longer be read.",
  agents_changes_reading: "The changes are still being read. Try again in a moment.",
  agents_changes_shown_whole: "These changes can be shown in full. Read them, then accept them.",
  agents_change_took_long: "This took too long, so it was stopped and nothing was accepted, undone, discarded or restored. If the agent was running, it has been stopped. Files it had moved were put back, or the project's Activity says where they are. Close other programs that are using the disk, then try again.",
  agents_changes_moved: "The agent's files changed since you read them. Read the new diff, then accept.",
  agents_changes_moved_after_stop:
    "The agent's files changed since you read them. The agent was stopped and nothing else was changed. Read the new diff, then decide.",
  agents_changes_unchecked:
    "The agent is still writing, or its files take too long to check, so nothing was changed. Stop the agent first, then try again.",
  agents_copy_unread:
    "Git can't read every file in the agent's copy, so nothing was changed. The Changes page names the files and can discard the copy.",
  agents_copy_locked:
    "A Git command is using the agent's copy, so nothing was changed. Try again in a moment. If this stays, stop the agent. If it still stays, restart the computer. The files in the copy are kept.",
  agents_changes_too_large: "These changes are too large to show in full, so they can't be accepted here.",
  agents_after_invalid: "That part of the diff is no longer there.",
  cap_input_too_large: "That text is too long. Use 8 KB or less.",
  capability_needs_owner: "Nothing was done. This needs your confirmation.",
};

/** What a refusal means for the owner. Input: the refusal. Output: a sentence; a code with no
 * sentence is named. */
/** The line under an agent whose start goes on. */
export const STARTING_WORDS = "The agent is starting. This page changes by itself when it runs.";

/** Why an agent did not start. Input: the refusal's code. Output: the sentence. */
export const refusedWords = (code: string): string => words({ kind: "failed", code });

export function words(refusal: Refusal): string {
  if (refusal.kind === "plugin_off") return "Agents are turned off in Settings.";
  if (refusal.kind !== "rejected" && refusal.kind !== "failed") return "This screen isn't allowed to do that.";
  return WORDS[refusal.code] ?? `That didn't work (${refusal.code.replace(/[^a-z0-9_]/gu, "").slice(0, 64)}).`;
}

/** The load error every agents screen draws for a failed read. Inputs: what was read and the
 * refusal. Output: the error with its retry button. */
export function failed(what: string, refusal: Refusal): Tree {
  return stack(el({ kind: "load_error", text: `Couldn't load ${what}.` }), text(words(refusal), "muted"),
    button("Try again", `retry:${what.replaceAll(" ", "-")}`));
}

/** Why files that match are not in a list. Input: how many, at least one. Output: the line. */
export const leftOutWords = (count: number): string => count === 1
  ? "1 file is left out: its name has a quote mark, a line break or a character that does not show, or is too long."
  : `${count} files are left out: their names have a quote mark, a line break or a character that does not show, or are too long.`;
