const HIDDEN_UNREAD = "The sandbox couldn't load the rules for this project's hidden folders, so nothing started. Hide fewer folders, or shorter paths, in the project's settings.";

const PROJECT_TRASHING = "This project's folder is on its way to the Trash, so nothing started. Try again in a minute.";

const START_UNCONFIRMED = "This didn't start, and the app can't tell whether everything it started on the way has ended, so a program it started may still be running. Restart this computer to end it for sure, then try again.";

const HIDDEN = Object.freeze({
  hidden_path_profile_refused: HIDDEN_UNREAD,
  hidden_path_missing: "A hidden folder of this project is gone, so nothing started. Fix the list in the project's settings.",
  hidden_path_name_unchecked: "A hidden folder with non-English letters or symbols can't be checked against Git on this system yet, so nothing started. Fix the list in the project's settings.",
  hidden_path_not_absolute: "A hidden folder of this project can't be used, so nothing started. Fix the list in the project's settings.",
  hidden_path_not_folder: "A hidden folder of this project is no longer a folder, so nothing started. Fix the list in the project's settings.",
  hidden_path_not_plain: "A hidden folder of this project can't be used, so nothing started. Fix the list in the project's settings.",
  hidden_path_outside_project: "A hidden folder is outside this project, so nothing started. Fix the list in the project's settings.",
  hidden_path_tracked: "A hidden folder holds files git tracks, so nothing started. Fix the list in the project's settings.",
  hidden_path_unchecked: "CrazyAgent couldn't check this project's hidden folders against Git, so nothing started. Try again.",
  hidden_paths_too_many: "This project hides more than 8 folders, so nothing started. Fix the list in the project's settings.",
});

/** What this Linux or its settings lack to hold an agent. */
const UNHELD = Object.freeze({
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
});

/** The same lacks, as a project's shell that did not open says them. */
const UNHELD_SHELL = Object.freeze({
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
});

/** What is said where no terminal can be drawn. The view opens before its program, so these start
 * nothing. */
const UNDRAWN = Object.freeze({
  native_terminal_surface_unavailable:
    "This computer can't draw a terminal yet, usually because its graphics driver is missing or too old, so nothing was started. Install your system's updates and the driver for its graphics card, restart the computer, then try again. The rest of CrazyAgent works without it.",
  native_terminal_window_hidden: "CrazyAgent's window was out of sight, so the terminal couldn't be drawn and nothing was started. Try again.",
});

/** What the terminal says for each refusal and end code of an opening and of a run. */
export const REFUSED = Object.freeze({
  ...HIDDEN,
  ...UNDRAWN,
  native_terminal_gpu: "This computer's graphics driver stopped, so the terminal can't be shown. Nothing that runs in a terminal was ended. Try again to show it.",
  agents_sandbox_refused: "The agent didn't start: the sandbox that limits what agents can reach couldn't be set up. Try again. If this stays, restart this computer, then install CrazyAgent again.",
  exec_wrap_refused: "The agent didn't start: the sandbox that limits what agents can reach couldn't be set up. Try again. If this stays, restart this computer, then install CrazyAgent again.",
  ...UNHELD,
  agents_already_running: "This agent is running. Stop it to open a terminal.",
  agents_already_closed: "This agent is closed, so it has no terminal.",
  agents_project_no_pool: "This project has no account pool. Make one under Settings, Pools, then pick it in the project's Settings.",
  agents_no_account: "No account in this project's pool is signed in for this harness. Check the pool's accounts.",
  agents_sign_in_missing: "The account is signed out. Sign it in again under Settings, Accounts.",
  agents_sign_in_expired: "The account's sign-in has expired. Sign it in again under Settings, Accounts.",
  agents_project_no_commit: "This project has no commit yet. Make the first commit, then try again.",
  agents_project_missing: "The project's folder is missing. Put it back, then try again.",
  agents_running_full: "Too many agents are running. Stop one and try again.",
  exec_runs_full: "Too many programs are running or kept at once, so nothing started. Accept or discard an agent that ended, or stop one, then try again.",
  agents_project_trashing: PROJECT_TRASHING,
  agents_not_running: "This agent isn't running.",
  agents_copy_missing: "This agent's copy of the project is gone, so its terminal cannot open. Start a new agent.",
  agents_copy_end_unknown:
    "The app can't tell whether everything that could change this agent's copy has ended, even after a restart of this computer, so the agent didn't start at Full access. Start a new agent.",
  agents_copy_nested_repository:
    "This agent's copy has another Git repository inside it, whose settings could run programs at Full access, so the agent didn't start. Remove that repository from the copy, or start a new agent.",
  agents_copy_runs_programs:
    "This agent's copy is in the middle of a rebase or cherry-pick that could run programs at Full access, so the agent didn't start. Finish it at the project's earlier access level, or start a new agent.",
  agents_copy_still_written:
    "The app can't tell whether everything this agent started before has ended, so the agent didn't start at Full access. Restart this computer, or start a new agent.",
  agents_start_unconfirmed: START_UNCONFIRMED,
  agents_stop_unconfirmed:
    "The app stopped this but can't tell whether everything it started has ended, so a program it started may still be running. Restart this computer to end it for sure.",
  agents_graph_copy_stays:
    "The agent's copy of the code graph couldn't be removed and may list a folder that's now hidden, so the agent didn't start. Delete the graphify-out folder in the agent's copy, then start the agent again.",
  agents_copy_terminal_open:
    "A terminal of this project, in the app or in the project's editor, runs below Full access, so the agent didn't start at Full access. Close the project's terminals and the editor's, then try again.",
  agents_copy_terminal_unended:
    "The app can't tell whether everything a closed terminal of this project started has ended, so the agent didn't start at Full access. Restart this computer, then try again.",
  agents_start_took_long: "Checking this agent's copy took too long, so the agent didn't start and the copy is as it was. Close other programs that are using the disk, then start it again. If this keeps happening, set the project back to its earlier access level, or start a new agent.",
  agents_copy_unsafe:
    "This agent's copy has Git files the app can't make safe for Full access, so the agent didn't start. Set the project back to its earlier access level, or start a new agent.",
  exec_launch_taken: "CrazyAgent couldn't start a program it needs for this, so it stopped. Files it had moved were put back, or the project's Activity says where they are. Check what the page shows and try again. If this stays, check that the disk has room, then restart CrazyAgent.",
  exec_program_missing: "Install Claude Code or Codex to start agents.",
  exec_program_replaceable:
    "Someone else who uses this computer could replace the program that was found, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  exec_program_second_name:
    "The program that was found has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. If you installed it with pnpm, install it again with npm or its own installer. If it is Git, uninstall it, then right-click Git's installer and choose \"Run as administrator\". Then try again.",
  terminal_limit: "Too many terminals are open. Close one first.",
  terminal_unserved: "Terminals are not available on this system yet.",
  native_terminal_views_full: "Too many terminal views are open. Close one first.",
  terminal_connection_lost: "The connection to the app's service was lost.",
  agent_access_unavailable: "The saved access level can't run on this computer. Pick another under Agent access in the project's Settings.",
  terminal_shell_refused: "A terminal could not be opened for this project, so nothing started. Try again.",
  terminal_unknown: "This terminal has ended. Start the agent again, or open a new shell.",
  terminal_ended: "The program ended. Close the terminal when you have read it.",
});

const NO_SANDBOX_OPENED = "The terminal didn't open. The sandbox that limits what a terminal can reach couldn't be set up. Try again. If this stays, restart this computer, then install CrazyAgent again.";
const NO_NETWORK_OPENED = "The project's network limit could not be set up, so no terminal was opened.";

/** What the terminal says where a project's shell was refused: its own words for a code it has, else
 * those of [`REFUSED`]. */
export const SHELL_REFUSED = Object.freeze({
  ...REFUSED,
  ...UNHELD_SHELL,
  terminal_unknown: "This terminal has ended. It ends when the project's access settings change or CrazyAgent's service starts again. Press New shell to open another.",
  agents_sandbox_refused: NO_SANDBOX_OPENED,
  exec_wrap_refused: NO_SANDBOX_OPENED,
  terminal_shells_full: "Too many terminals are open. Close one first.",
  exec_runs_full: "The terminal didn't open. Too many terminals are running. Close one first.",
  agents_stop_unconfirmed:
    "This terminal has ended. The app can't tell whether everything it started has ended too, so a program it started may still be running. It stays in the list until you close it again. Restart this computer to end that program for sure.",
  agents_project_unknown: "The project's folder could not be found, so no terminal was opened.",
  agents_host_stopping: "The app's service is stopping. Try again after it restarts.",
  agents_network_unavailable: NO_NETWORK_OPENED,
  agents_proxy_unavailable: NO_NETWORK_OPENED,
  agents_endpoint_refused: NO_NETWORK_OPENED,
});

/** What is said of a terminal that stopped, and of one that did not open, for a code with no words of
 * its own. */
export const STOPPED = "The terminal stopped working. Close it and open it again. If this happens again, restart CrazyAgent.";
export const UNOPENED = "The terminal could not open. Try again. If this happens again, restart CrazyAgent.";

const CHANGED = "This command or the project's settings changed. Nothing ran. Open Install & use and press Run again.";
const NO_SHELL = "A shell could not be opened for this project, so nothing ran.";
const NO_NETWORK = "The project's network limit could not be set up, so nothing ran.";
export const RUN_REFUSED = Object.freeze({
  terminal_command_changed: CHANGED,
  terminal_command_unknown: "That command is no longer in the list. Nothing ran.",
  terminal_command_refused: "The app does not run this line. Nothing ran.",
  terminal_command_off: "Running commands is turned off for this project.",
  agent_access_unavailable: "The saved access level can't run on this computer. Pick another under Agent access in the project's Settings.",
  ...UNHELD_SHELL,
  terminal_unserved: NO_SHELL,
  terminal_shell_refused: NO_SHELL,
  ...HIDDEN,
  ...UNDRAWN,
  terminal_shells_full: "Too many terminals are open. Close one first.",
  agents_project_trashing: PROJECT_TRASHING,
  terminal_limit: "Too many terminals are open. Close one first.",
  agents_project_unknown: "The project's folder could not be found, so nothing ran.",
  agents_project_missing: "The project's folder is missing. Put it back, then try again.",
  agents_places_closed: "The administrator step wasn't done on this computer, or part of it is missing, so nothing ran. Run the CrazyAgent installer again and choose Yes when it asks. The rest of CrazyAgent works without it.",
  agents_network_unavailable: NO_NETWORK,
  agents_proxy_unavailable: NO_NETWORK,
  agents_endpoint_refused: NO_NETWORK,
  agents_host_stopping: "The app's service is stopping. Try again after it restarts.",
  agents_start_unconfirmed: START_UNCONFIRMED,
});

/** What is said for a message that did not go. */
export const UNSENT = Object.freeze({
  native_terminal_keys_off: "The program ended, so nothing was sent.",
  native_terminal_view_covered: "The terminal is partly hidden, so nothing was sent. Scroll it into view and close what is over it.",
  terminal_message_invalid: "That message is too long. Send it in parts.",
  agents_terminal_asking: "The agent is asking you to choose, so nothing was sent. Answer it in the terminal.",
  agents_terminal_unjudged: "The agent's input box is not in sight, so nothing was sent. Answer or close what is open in the terminal, then send it again.",
  agents_terminal_not_ready: "The program isn't ready for a message yet, so nothing was sent.",
  agents_terminal_draft: "The agent's input box already holds text, so nothing was sent. Send or clear that text in the terminal first.",
  agents_terminal_unread: "Something was typed in the terminal a moment ago, so nothing was sent. Try again in a moment.",
  agents_message_held: "The message was pasted, but Enter was not pressed, because the agent may be asking something. Look at the terminal: if the message is in the input box, press Enter there.",
  agents_message_invalid: "That message has nothing to type, so nothing was sent.",
  agents_message_unconfirmed: "The text may be in the agent's terminal without having been sent. Check it before you send it again.",
  agents_not_running: "The program ended, so nothing was sent.",
  terminal_unknown: "The program ended, so nothing was sent.",
});

/** What the box says while a terminal is on its way, and where that is not known. */
export const LATE = "Still opening the terminal. It appears here by itself.";
export const WAITING = "Waiting for the app's service. The terminal opens by itself.";
export const UNSURE_START = "The app's service did not answer, so this terminal may have started without showing here. It was not tried again, so that nothing starts twice.";
export const TOO_LATE = "The terminal did not open in time, so nothing ran.";
export const NOT_READ = "The command could not be read, so nothing ran. Try again.";
export const UNSURE = "The command may not have run. Check the project's Terminals tab before trying again.";

export const AGENT_ENDED = "The program ended.";

/** The button that tries an opening once more. */
export const RETRY = Object.freeze({ label: "Try again" });
const ACCOUNTS = Object.freeze({ label: "Open Accounts", go: "#/settings/accounts" });
const HARNESSES = Object.freeze({ label: "Open Harnesses", go: "#/settings/harnesses" });
const FIXES = Object.freeze({
  agents_project_no_pool: Object.freeze({ label: "Open Pools", go: "#/settings/pools" }),
  agents_no_account: ACCOUNTS,
  agents_sign_in_missing: ACCOUNTS,
  agents_sign_in_expired: ACCOUNTS,
  exec_program_missing: HARNESSES,
  exec_program_replaceable: HARNESSES,
  exec_program_second_name: HARNESSES,
});

/** What is said for a run that did not happen. Inputs: the code and what to say for a code
 * with no words of its own. */
export const unrun = (code, otherwise) => (Object.hasOwn(RUN_REFUSED, code) ? RUN_REFUSED[code] : otherwise);

/** The words for a code. Inputs: the code, whether it is of a project's shell and what to say for a
 * code with no words of its own. */
function worded(code, shell, otherwise) {
  const words = shell ? SHELL_REFUSED : REFUSED;
  return Object.hasOwn(words, code) ? words[code] : otherwise;
}

/** The line said for a refusal or end code. Inputs: the code and whether it ended a project's
 * shell. */
export const sentence = (code, shell = false) => worded(code, shell, STOPPED);

/** The sentence and the button for an opening the shell or the host refused. Inputs: the
 * code, whether it was a project's shell and the agent asked for, when one was. Output: `message` and
 * `fix`. */
export function refusal(code, shell, agent) {
  const message = worded(code, shell, UNOPENED);
  if (code === "agents_not_running" && agent !== undefined) return { message, fix: { label: "Start again", start: agent } };
  return { message, fix: Object.hasOwn(FIXES, code) ? FIXES[code] : RETRY };
}

/** The refusals whose words send the owner to the terminal. */
const ANSWERED_THERE = new Set(["agents_terminal_asking", "agents_terminal_unjudged", "agents_terminal_draft", "agents_message_held"]);
const TYPE_THERE = " To type there, choose Both under Settings, Terminal, Typing.";
const NOT_SENT = "The message wasn't sent. Try again.";

/** What is said for a message that did not go. Inputs: the code and whether the terminal is typed
 * into. */
export function unsent(code, keys) {
  const words = Object.hasOwn(UNSENT, code) ? UNSENT[code] : NOT_SENT;
  return !keys && ANSWERED_THERE.has(code) ? words + TYPE_THERE : words;
}
