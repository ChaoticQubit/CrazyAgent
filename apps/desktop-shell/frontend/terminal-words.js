const HIDDEN_UNREAD = "The sandbox couldn't load the rules for this project's hidden folders, so nothing started. Hide fewer folders, or shorter paths, in the project's settings.";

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
  agents_sandbox_refused: "The agent sandbox couldn't start, so the agent didn't.",
  agents_supervisor_off: "Agents didn't start: the Linux call supervisor, which protects your Git history, is turned off in Settings, Sandbox.",
  agents_as_root: "Agents didn't start: CrazyAgent runs as root, where it can't protect your Git history, so start it as your own user.",
  agents_need_landlock: "Agents didn't start: they need Linux 6.2 or newer with Landlock turned on.",
  agents_need_landlock_ports: "Agents didn't start: they need Linux 6.7 or newer with Landlock turned on.",
  agents_supervisor_unavailable: "Agents didn't start: this Linux can't run the part of the sandbox that protects your Git history.",
  agents_run_group_unavailable: "Agents didn't start: this Linux gives CrazyAgent no way to stop everything they start, so install bubblewrap or open CrazyAgent from your desktop session.",
  agents_sandbox_helper_missing: "Agents didn't start: a part of CrazyAgent's sandbox is missing, so install CrazyAgent again.",
  linux_sandbox_not_full: "Agents didn't start: this Linux can't hold the full sandbox, and Settings, Sandbox says to start none without it.",
  linux_limited_network_off: "Agents didn't start: Settings, Sandbox says to start none with a limited network on Linux.",
  linux_hidden_needs_namespaces: "Agents didn't start: hiding folders on Linux needs bubblewrap, which isn't installed or isn't allowed to run here.",
  linux_hidden_mounted_again: "Agents didn't start: a hidden folder of this project is also mounted somewhere else on this computer, where they could read it.",
  linux_hidden_mounts_not_private: "Agents didn't start: this Linux can't keep this project's hidden folders out of their sight.",
  agents_already_running: "This agent is running. Stop it to open a terminal.",
  agents_already_closed: "This agent is closed, so it has no terminal.",
  agents_project_no_pool: "This project has no account pool. Make one under Settings, Pools, then pick it in the project's Settings.",
  agents_no_account: "No account in this project's pool is signed in for this harness. Check the pool's accounts.",
  agents_sign_in_missing: "The account is signed out. Sign it in again under Settings, Accounts.",
  agents_sign_in_expired: "The account's sign-in has expired. Sign it in again under Settings, Accounts.",
  agents_project_no_commit: "This project has no commit yet. Make the first commit, then try again.",
  agents_project_missing: "The project's folder is missing. Put it back, then try again.",
  agents_running_full: "Too many agents are running. Stop one and try again.",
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
  terminal_shell_unserved: "Project terminals run only on macOS in this version. To work here, start an agent from the Agents tab.",
  terminal_shell_refused: "A terminal could not be opened for this project, so nothing started. Try again.",
  terminal_ended: "The program ended. Close the terminal when you have read it.",
});

const CHANGED = "This command or the project's settings changed. Nothing ran. Open Install & use and press Run again.";
const NO_SHELL = "A shell could not be opened for this project, so nothing ran.";
const NO_NETWORK = "The project's network limit could not be set up, so nothing ran.";
export const RUN_REFUSED = Object.freeze({
  terminal_command_changed: CHANGED,
  terminal_command_unknown: "That command is no longer in the list. Nothing ran.",
  terminal_command_refused: "The app does not run this line. Nothing ran.",
  terminal_command_off: "Running commands is turned off for this project.",
  terminal_shell_unserved: "Project shells run only on macOS in this version, so nothing ran.",
  terminal_unserved: NO_SHELL,
  terminal_shell_refused: NO_SHELL,
  ...HIDDEN,
  ...UNDRAWN,
  terminal_shells_full: "Too many terminals are open. Close one first.",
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
