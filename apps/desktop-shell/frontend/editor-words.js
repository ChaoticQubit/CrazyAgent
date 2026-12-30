const NO_RETRY = false;

const SENTENCES = Object.freeze({
  editor_build_download_failed: "The editor could not be downloaded. Check your connection.",
  editor_build_hash_mismatch: "The download did not match the published editor, so it was deleted unused.",
  editor_build_too_large: "The download was bigger than the editor should be, so it was stopped and deleted.",
  editor_build_archive_invalid: "The download held files that do not belong to the editor, so it was deleted unused.",
  editor_build_patch_failed: "The downloaded editor could not be prepared, so it was not installed.",
  editor_build_storage: "The editor could not be saved. Check the free space on this computer.",
  editor_build_missing: "The editor is not downloaded.",
  editor_build_invalid: "The installed editor is missing some of its files.",
  editor_build_manifest_invalid: ["This version of CrazyAgent names no usable editor. Update CrazyAgent.", NO_RETRY],
  editor_build_url_refused: ["This version of CrazyAgent names a download it will not use. Update CrazyAgent.", NO_RETRY],
  editor_build_unsupported_platform: ["The editor is not available on this kind of computer.", NO_RETRY],
  editor_platform_unqualified: ["The editor is not available on this system yet.", NO_RETRY],
  editor_action_invalid: ["The app and its engine do not agree. Restart CrazyAgent.", NO_RETRY],
  editor_not_open: "The project's editor is not open. Open it first.",
  editor_command_invalid: "The app could not tell which command you meant. Press it again.",
  editor_not_listening: "The editor is still getting ready. Try again in a moment.",
  editor_unanswered: "The editor did not say that it showed this. Look there before you try again.",
  editor_not_shown: "The editor could not show this.",
  editor_asks_full: "The editor is still busy with what it was asked before. Try again in a moment.",
  editor_path_invalid: "The editor cannot show a path like this.",
  editor_path_outside: "A link leads out of the project's folder, so the editor does not show it.",
  editor_path_missing: "There is no file or folder there any more.",
  editor_project_invalid: "CrazyAgent did not recognise this project.",
  editor_project_unreadable: "This project's saved settings could not be read.",
  editor_project_folder_invalid: "The editor cannot open this project's folder. It may be missing, or its path may hold a colon.",
  editor_state_unavailable: "CrazyAgent could not read what it keeps about the editor.",
  editor_settings_unwritable: "The editor's safety settings could not be written, so it was not started.",
  editor_workspace_unwritable: "The list of folders for the editor could not be written.",
  editor_folder_unsafe: "A folder the editor uses belongs to someone else or is a link, so it was not started.",
  editor_sandbox_invalid: "The editor could not be confined, so it was not started.",
  editor_not_contained: "The editor could not be kept under control, so it was not started.",
  editor_servers_full: "Too many editors are open. Close one of them to open this one.",
  editor_closed: "CrazyAgent is shutting its editors down.",
  editor_server_start_failed: "The editor could not start.",
  editor_server_start_timeout: "The editor took too long to start.",
  editor_server_exited: "The editor stopped while it was starting.",
  editor_stopped: "The editor was stopped before it was ready.",
  editor_extension_unavailable: "The editor's own side panel could not be put in place, so the editor was not started.",
  editor_bridge_unavailable: "The editor's link to CrazyAgent could not be set up, so it was not started.",
  editor_access_changed: "This project's agent access changed while the editor was starting.",
  editor_server_port_taken: "Another program took the editor's place on this computer.",
  editor_port_unavailable: "No free port was found for the editor.",
  editor_token_entropy: "A new sign-in key for the editor could not be made.",
  editor_stop_unconfirmed: "The old editor could not be confirmed as stopped.",
  editor_address_refused: "The editor gave an address CrazyAgent will not open.",
  editor_token_unreadable: "The editor's sign-in key could not be read.",
  editor_workspace_refused: "The editor's list of folders is not where it should be, so it was not opened.",
  editor_reply_malformed: "CrazyAgent's engine gave an answer the app could not read.",
  editor_host_unanswered: "CrazyAgent's engine did not answer.",
  host_connect_failed: "CrazyAgent's background service could not be reached.",
  host_unanswered: "CrazyAgent's background service stopped answering.",
  exchange_timed_out: "CrazyAgent's background service took too long to answer.",
  editor_view_failed: "The editor could not be shown in this window.",
  editor_view_crashed: "The editor's page stopped working more than once. Text that was not saved may be gone.",
  editor_view_missing: "The editor's view was closed.",
  editor_open_left: "The editor was set aside while it was starting.",
  editor_window_missing: "The window to show the editor in was not found.",
  editor_rect_invalid: "The editor could not be fitted into this window. Try another window size.",
  project_unknown: "This project is no longer in CrazyAgent.",
  project_folder_missing: "This project's folder was not found.",
});

const UNKNOWN = "The editor could not be opened.";

/** What the tab says for one refusal, and whether trying again can help. Input: the code.
 * Output: `line`, which never holds the code, and `retry`. */
export function failure(code) {
  const found = Object.hasOwn(SENTENCES, code) ? SENTENCES[code] : UNKNOWN;
  const [line, retry] = Array.isArray(found) ? found : [found, true];
  return { line, retry };
}
