const GONE = "This editor has lost CrazyAgent. Press Close editor above it in CrazyAgent, then open it again.";
const NO_SHELL = "CrazyAgent could not start a shell for this project.";
const NO_NETWORK = "The project's network limit could not be set up, so no terminal was opened.";
const RESTART = "CrazyAgent is stopping. Open it again.";
const SHAPE = "The message has no text, or more than fits.";

const CHANGED = "The agent's files changed since you read them, so nothing was done. Read the new changes, then try again.";
const TRY_AGAIN = "Something changed in the project at that moment, so your branch is as it was. Try again.";

const SENTENCES: Readonly<Record<string, string>> = {
  agents_terminal_asking: "The agent is waiting for a choice in its terminal. Answer that first.",
  agents_terminal_unjudged:
    "The agent's input box is not in sight. Answer or close what is open in its terminal, then send this again.",
  agents_terminal_not_ready: "The agent is still starting. Try again in a moment.",
  agents_terminal_draft: "The input box in the agent's terminal already holds text. Send or clear that text first.",
  agents_terminal_unread: "Something was typed in the agent's terminal a moment ago. Try again in a moment.",
  agents_not_running: "The agent has stopped. Start it again in CrazyAgent.",
  agents_message_invalid: SHAPE,
  agents_message_held:
    "The text was pasted into the agent's terminal, but Enter was not pressed, because the agent may be asking something. Look there: if the text is in the input box, press Enter.",
  agents_message_unconfirmed: "The text is in the agent's terminal, but it may not have been sent.",
  ide_message_invalid: SHAPE,
  ide_messages_too_many:
    "That was many messages in a short time, and each can cost a turn. Wait half a minute and send it again.",
  ide_lists_too_many: "They were asked for too often. They are read again in a few seconds.",
  ide_agent_unknown: "The agent is no longer in this project.",
  ide_agent_files_closed:
    "The project's settings keep agents' folders read only in the editor. Change that in the project's Settings, Agent access.",
  ide_ask_unknown: "CrazyAgent stopped waiting for this.",
  editor_path_invalid: "This is not a file CrazyAgent can name.",
  editor_path_outside: "A link leads out of the folder.",
  editor_path_missing: "The file is no longer there.",
  ide_terminal_unknown: "CrazyAgent ended this terminal.",
  ide_terminal_unserved: NO_SHELL,
  ide_terminals_too_many: "That was many terminals in a short time. Wait a few seconds.",
  terminal_level_above: "Raise project access to use this level: open the project's Settings, Agent access.",
  terminal_unknown: "CrazyAgent ended this terminal. That happens when the project's access is lowered.",
  terminal_shells_full: "Too many terminals of CrazyAgent are open. Close one first.",
  terminal_command_changed: "The project's settings changed meanwhile. Open the terminal again.",
  terminal_home_unwritable: NO_SHELL,
  terminal_refused: NO_SHELL,
  terminal_shell_refused: NO_SHELL,
  hidden_path_profile_refused: "The sandbox couldn't load the rules for this project's hidden folders, so nothing started. Hide fewer folders, or shorter paths, in the project's settings.",
  hidden_path_missing: "A hidden folder of this project is gone, so nothing started. Fix the list in the project's settings.",
  hidden_path_name_unchecked: "A hidden folder with non-English letters or symbols can't be checked against Git on this system yet, so nothing started. Fix the list in the project's settings.",
  hidden_path_not_absolute: "A hidden folder of this project can't be used, so nothing started. Fix the list in the project's settings.",
  hidden_path_not_folder: "A hidden folder of this project is no longer a folder, so nothing started. Fix the list in the project's settings.",
  hidden_path_not_plain: "A hidden folder of this project can't be used, so nothing started. Fix the list in the project's settings.",
  hidden_path_outside_project: "A hidden folder is outside this project, so nothing started. Fix the list in the project's settings.",
  hidden_path_tracked: "A hidden folder holds files git tracks, so nothing started. Fix the list in the project's settings.",
  hidden_path_unchecked: "CrazyAgent couldn't check this project's hidden folders against Git, so nothing started. Try again.",
  hidden_paths_too_many: "This project hides more than 8 folders, so nothing started. Fix the list in the project's settings.",
  terminal_unserved: NO_SHELL,
  agents_supervisor_off: "The terminal didn't open. A check that protects your Git history is turned off. Open Settings, Sandbox, set Linux call supervisor to On, then try again.",
  agents_as_root: "The terminal didn't open. CrazyAgent was opened as the administrator (root), where it can't protect your Git history. Close it, then open it from your own account, without sudo.",
  agents_need_landlock: "The terminal didn't open. Landlock, the part of Linux that limits what a terminal can reach, is missing or turned off. It needs Linux 6.2 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer.",
  agents_need_landlock_ports: "The terminal didn't open. Landlock, the part of Linux that limits what a terminal can reach on the network, is missing or turned off. It needs Linux 6.7 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer.",
  agents_supervisor_unavailable: "The terminal didn't open. This Linux won't run the part of CrazyAgent that protects your Git history. Install your system's updates and CrazyAgent's newest version, restart this computer, then try again.",
  agents_run_group_unavailable: "The terminal didn't open. CrazyAgent couldn't make sure it can stop everything a terminal starts. Close CrazyAgent and open it from your desktop's app menu, not from a remote session. If this stays, install the bubblewrap package from your system's software store, then try again.",
  agents_sandbox_helper_missing: "The terminal didn't open. A part of CrazyAgent's sandbox is missing, so install CrazyAgent again.",
  linux_sandbox_not_full: "The terminal didn't open. This Linux can't hold everything CrazyAgent limits, and your settings say to start nothing without that. Install your system's updates and the bubblewrap package, or turn off \"Refuse agents without the full Linux sandbox\" in Settings, Sandbox.",
  linux_limited_network_off: "The terminal didn't open. Your settings say to start nothing with a limited network on Linux. Open Settings, Sandbox and set Linux limited-network sockets to TCP only, then try again.",
  linux_resolver_needs_udp: "The terminal didn't open. Your shell can't look up internet addresses in the one way your settings allow. Open Settings, Sandbox and set Linux limited-network sockets to TCP ports only, which also lets programs here reach other computers.",
  linux_harness_unchecked: "The terminal didn't open. CrazyAgent couldn't check the file that starts your shell. Open Settings, Sandbox and set Linux limited-network sockets to TCP ports only, which also lets programs here reach other computers.",
  linux_hidden_needs_namespaces: "The terminal didn't open. This project hides folders, which needs the bubblewrap package, and that isn't installed or isn't allowed to run here. Install it from your system's software store and restart this computer, or take the folders off \"Folders agents can't open\" in the project's settings, under Sandbox.",
  linux_hidden_mounted_again: "The terminal didn't open. A hidden folder of this project can also be reached at another place on this computer, such as a connected drive. Disconnect that place, or take the folder off \"Folders agents can't open\" in the project's settings, under Sandbox.",
  linux_hidden_mounts_not_private: "The terminal didn't open. This Linux can't keep this project's hidden folders out of a terminal's sight. Restart this computer and try again. If this stays, take the folders off \"Folders agents can't open\" in the project's settings, under Sandbox.",
  terminal_input_invalid: "CrazyAgent could not read what was typed.",
  agents_project_unknown: "The project's folder could not be found.",
  agents_project_missing: "The project's folder is missing. Put it back, then try again.",
  agents_project_trashing: "This project's folder is on its way to the Trash, so nothing started. Try again in a minute.",
  exec_runs_full: "Too many programs are running or kept at once, so nothing started. Accept or discard an agent that ended, or stop one, then try again.",
  agents_network_unavailable: NO_NETWORK,
  agents_proxy_unavailable: NO_NETWORK,
  agents_endpoint_refused: NO_NETWORK,
  agents_host_stopping: RESTART,
  agents_starting: "This agent is still starting. Stop it, or wait until it runs.",
  agents_start_stopped: "You stopped this agent before it ran.",
  agents_start_lost: "The start ended without an answer. Start the agent again.",
  agents_running_full: "Too many agents are running. Stop one and try again.",
  agents_record_write_failed: "CrazyAgent could not save its record. Check that the disk has room, then try again.",
  agents_stop_unconfirmed:
    "This was stopped, but CrazyAgent could not confirm that everything it started has ended, so a program may still be running. Restart this computer to end it for sure.",
  agents_start_unconfirmed:
    "This did not start, and CrazyAgent could not confirm that everything it started has ended. Try again in a moment.",
  ide_changes_unknown: "These changes are no longer in this project's list.",
  ide_changes_moved: CHANGED,
  ide_changes_too_many: "The changes were asked for too often. Wait a few seconds and try again.",
  ide_changes_page_closed: "Open the project's Changes tab in CrazyAgent.",
  ide_change_unknown: "This file is not part of the changes any more. Look at the list again.",
  ide_change_not_text: "This change has no text to show.",
  ide_change_unread: "This file could not be read whole, most likely because it is too large to show here.",
  agents_change_took_long: "This took too long, so it was stopped and nothing was accepted, undone, discarded or restored. If the agent was running, it has been stopped. Files it had moved were put back, or the project's Activity says where they are. Close other programs that are using the disk, then try again.",
  agents_changes_moved: CHANGED,
  agents_changes_moved_after_stop:
    "The agent's files changed since you read them. The agent was stopped and nothing else was changed. Read the new changes, then try again.",
  agents_changes_unchecked:
    "The agent is still writing, or its files take too long to check, so nothing was changed. Stop the agent first, then try again.",
  agents_copy_unread:
    "Git can't read every file in the agent's copy, so nothing was changed. The Changes page names the files and can discard the copy.",
  agents_copy_locked:
    "A Git command is using the agent's copy, so nothing was changed. Try again in a moment. If this stays, stop the agent. If it still stays, restart the computer. The files in the copy are kept.",
  agents_changes_reading: "The changes are still being read. Try again in a moment.",
  agents_changes_too_large: "These changes are too large to show here in full. Look at them on the Changes page.",
  agents_changes_lost: "These changes can no longer be read.",
  agents_accept_conflict: "These changes conflict with your branch. Update them on the Changes page first.",
  agents_your_files_in_the_way: "Files of yours are in the way. The Changes page can commit them first.",
  agents_ignored_files_not_kept:
    "Nothing was discarded: some files in the agent's copy cannot be kept. The Changes page lists them.",
  agents_ignored_files_unclear: "Nothing was discarded: Git could not say which files it ignores in the agent's copy. Try again.",
  agents_already_closed: "Those changes were already accepted or discarded.",
  agents_nothing_to_accept: "This agent changed nothing.",
  agents_nothing_to_restore: "There is nothing to restore.",
  agents_commit_message_invalid: "The commit message is blank, too long, starts with a dash or has hidden characters.",
  agents_head_detached: "Your project is not on a branch. Check one out and try again.",
  agents_target_not_checked_out: "Check out the branch these changes go to, then try again.",
  agents_target_checked_out_elsewhere: "That branch is checked out in another folder, so it was not moved.",
  agents_landing_branch_gone: "The branch set under Land on is no longer there. Choose another in the project's Settings.",
  agents_merge_needs_shared_history:
    "A merge commit would bring in commits that branch does not have. Choose Squash in the project's Settings.",
  agents_branch_held:
    "Git could not move your branch, so your project is as it was. Another git command may be using it. Try again in a moment.",
  agents_index_locked: "Another git command is using this project. Wait until it ends, then try again.",
  agents_update_unfinished: "Your branch's changes are in the agent's copy, but the agent's own Git branch couldn't be moved. Nothing was lost. Check that nothing still works in that copy, then update again.",
  agents_merges_unreadable: "The agent's commits couldn't be read to check what it merged, so nothing was changed. Try again. If it stays, copy the files you need out of the agent's copy and start a new agent.",
  agents_merges_too_many: "This agent's work has too many commits to check what it merged, so nothing was changed. Ask a new agent to make the changes in fewer commits.",
  agents_merged_other_work: "This agent merged another branch into its work, so nothing was changed. The project's Activity names the merge. If you want that branch's work, merge it into yours first, then accept. If not, ask the agent to make its changes again without it.",
  agents_accept_leaves_files: "Nothing was accepted: in place of a folder in the agent's copy, Git would give your project only a link, and its files and commits would stay behind. The project's Activity names the folder. Ask the agent to move the files to a folder without a .git in it, or to empty the folder if you want only the link, then accept.",
  agents_index_left_old:
    "Your branch was moved, but Git's list of the project's files could not be updated. Before you commit, run git reset -- followed by the files the agent changed, in the project's folder. A bare git reset would also unstage your own staged files.",
  agents_index_write_failed: "Git's list of the project's files could not be written. Check that the disk has room, then try again.",
  agents_index_lock_taken: TRY_AGAIN,
  agents_new_files_changed: TRY_AGAIN,
  agents_your_files_changed: TRY_AGAIN,
  agents_files_set_aside:
    "The change was stopped and your branch is as it was. Files you saved meanwhile were moved to a folder. The project's Activity says which.",
  agents_project_left_changed:
    "The change was stopped, but some of your files could not be put back. The project's Activity says which folder they are in.",
  agents_landing_unsettled:
    "An earlier change to this project is neither finished nor undone yet. Check that the project's folders can be changed, then try again.",
  agents_landing_list_unreadable:
    "CrazyAgent could not read what an earlier change to this project left, so nothing was changed. Restart CrazyAgent, then try again.",
  agents_landing_write_failed:
    "The files could not be written, so your project is as it was. Check that the disk has room, then try again.",
  agents_disk_cannot_lock:
    "This project is on a disk that cannot lock Git's files safely, so nothing was changed. Move it to this computer's disk, then try again.",
  agents_copy_unreadable: "The agent's copy cannot be read right now, so nothing was changed. Try again.",
  agents_copy_remove_failed: "The agent's copy could not be removed. Check that the project's folder can be changed, then try again.",
  agents_too_many_open_files: "CrazyAgent has too many files open right now, so the agent's copy was not deleted. Try again in a moment. If this stays, restart CrazyAgent.",
  agents_copy_holds_disk: "A disk is mounted inside the agent's copy, so it was not removed. Eject the disk, then try again.",
  agents_project_folder_unsafe: "The project's folder or its .git folder is missing or is now a link, so nothing was changed.",
  agents_git_failed: "Git could not do this. Try again.",
  diff_too_large: "This change names more files than can be read, so it cannot be shown or accepted here.",
  diff_patch_invalid: "Git's diff of these changes could not be read, so nothing was changed. Try again.",
  diff_raw_invalid: "Git's list of these changes could not be read, so nothing was changed. Try again.",
  diff_numstat_invalid: "Git's count of these changes could not be read, so nothing was changed. Try again.",
  agent_git_needs_tools: "Git is not ready for agents yet. Finish setting it up in CrazyAgent, then try again.",
  agents_git_sandbox_refused: "Git could not be started safely for this project, so nothing was changed. Try again.",
  agents_git_supervisor_off:
    "The Linux call supervisor is off, so this project's Git hooks and settings cannot be kept safe. Nothing was changed. Turn it on in Settings, Sandbox, then try again.",
  agents_git_as_root:
    "CrazyAgent runs as root, so it cannot change this project's Git safely. Nothing was changed. Start CrazyAgent as your own user, then try again.",
  agents_sandbox_refused:
    "The agent didn't start: the sandbox that limits what agents can reach couldn't be set up. Try again. If this stays, restart this computer, then install CrazyAgent again.",
  agents_git_needs_landlock:
    "This project's Git can't be changed safely: Landlock, the part of Linux needed for that, is missing or turned off. Nothing was changed. It needs Linux 6.7 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer.",
  agents_git_supervisor_unavailable:
    "The Linux call supervisor does not start on this computer, so this project's Git cannot be changed safely. Nothing was changed. Update Linux and CrazyAgent, then try again.",
  agents_repo_runs_programs:
    "This project's Git settings name a program that Git would run, so nothing was changed. Remove that filter, merge driver or diff program from the settings, then try again.",
  agents_project_not_a_repo: "This project is not a Git repository, so nothing was changed.",
  agents_too_many_copies:
    "This project has more working copies than CrazyAgent can work with, so nothing was changed. Remove finished agents' copies and Git worktrees you no longer need, then try again.",
  agents_own_branch_failed: "The agent's own branch could not be set up.",
  agents_landing_unreadable:
    "CrazyAgent cannot read where you chose to put accepted work, so nothing was changed. Move the file named landing out of the agent-records folder in CrazyAgent's data folder, then choose again.",
  agents_changes_shown_whole: "These changes can be shown in full. Read them, then accept them.",
  agents_unknown: "That agent is no longer listed.",
  ide_agents_unavailable: "CrazyAgent could not reach its agents.",
  exec_launch_taken: "CrazyAgent could not start a program it needs for this, so it stopped. Files it had moved were put back, or the project's Activity says where they are. Check what the page shows and try again. If this stays, check that the disk has room, then restart CrazyAgent.",
  agents_start_took_long: "Checking this agent's copy took too long, so the agent did not start and the copy is as it was. Close other programs that are using the disk, then start it again. If this keeps happening, set the project back to its earlier access level, or start a new agent.",
  ide_reply_too_large: "There are more than fit in one answer.",
  ide_request_invalid: "The editor and CrazyAgent do not agree. Restart CrazyAgent.",
  host_reply_unreadable: "CrazyAgent gave an answer the editor could not read.",
  ide_session_taken: GONE,
  ide_session_required: GONE,
  ide_session_unavailable: GONE,
  ide_capability_refused: GONE,
};

/** What a refusal of the host means for the owner. Input: its code. Output: the sentence. */
export function refusal(code: string): string {
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code] : "Something went wrong in CrazyAgent. Try again.";
}
