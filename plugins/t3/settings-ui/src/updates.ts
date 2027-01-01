import type { Host, Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { checkUpdate, setChannel } from "../../../../crates/sdk/ts/src/generated/app_settings.ts";
import type { FoundUpdate } from "../../../../crates/sdk/ts/src/generated/app_settings.ts";
import {
  install as installVersion, linkCli, progress as readProgress, restart as restartApp, restartEngine as restartEngineCall, settings as readUpdates,
} from "../../../../crates/sdk/ts/src/generated/update.ts";
import type { UpdateChannel, UpdateProgress } from "../../../../crates/sdk/ts/src/generated/update.ts";
import { button, clean, el, heading, list, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf, failed, noted, top, unread } from "./common.ts";
import type { Note } from "./common.ts";

const CHANNELS: readonly (readonly [UpdateChannel, string])[] = [["stable", "Stable"], ["dev", "Dev"]];
const SENTENCES: Readonly<Record<string, string>> = {
  update_check_failed: "Couldn't reach the update server. Check your connection and try again.",
  update_stable_not_published: "No stable release is published yet.",
  update_dev_not_published: "No dev release is published yet.",
  update_channel_invalid: "The saved update channel isn't valid. Choose Stable or Dev again.",
  update_io: "CrazyAgent couldn't save the update setting. Check that its data folder can be written.",
  update_no_data_root: "CrazyAgent can't find its data folder on this computer.",
  update_key_missing: "This build has no release signing key, so it can't update itself. Install it from the release page.",
  update_not_newer: "That version is no longer newer than the one you have. Check again.",
  update_version_changed: "A different version was published since the check. Check again.",
  curl_missing: "CrazyAgent needs curl and this computer doesn't have it, so install curl and try again.",
  tar_missing: "CrazyAgent needs tar and this computer doesn't have it, so install tar and try again.",
  update_download_failed: "The download didn't finish. Nothing changed. Try again.",
  update_too_large: "The download was larger than any CrazyAgent release, so it was stopped. Nothing changed.",
  update_signature_invalid: "The download didn't match CrazyAgent's release signature, so nothing was installed.",
  update_signed_version_mismatch: "The download was signed for a different version, so nothing was installed.",
  update_signature_unversioned: "The release signature names no version, so nothing was installed.",
  update_install_failed: "The update couldn't be installed. CrazyAgent is still on its current version.",
  update_restart_pending: "An update is already installed. Restart to finish it.",
  update_not_installed: "No installed update is waiting for a restart.",
  update_link_cli_failed: "Couldn't install the command line tool. Try again.",
  update_link_cli_unserved: "The command line tool can't be installed from this copy of CrazyAgent.",
  agents_stop_unconfirmed: "The engine ended its agents but couldn't confirm that everything it runs has ended, so it wasn't restarted. Try again in a moment.",
  engine_not_answering: "The engine didn't answer when it was asked to stop, so it wasn't restarted. Try again in a moment.",
  engine_key_unreadable: "CrazyAgent couldn't read the key it shares with the engine, so the engine wasn't restarted. Check that its data folder can be read.",
  engine_restarting: "The engine is already restarting. Wait for it to finish.",
  busy: "Another update step is still running. Wait for it to finish.",
};
const STALE: readonly string[] = ["update_not_newer", "update_version_changed"];
const UNANSWERED: readonly string[] = ["owner_declined", "confirm_refused"];
const UNAVAILABLE: UpdateProgress = { stage: "unavailable", version: null, downloaded: 0n, total: null, failure: null };
const MEGABYTE = 1024 * 1024;

let checked: { readonly found: FoundUpdate | null } | null = null;
let note: Note = null;
let terminal: Note = null;

async function progressOf(host: Host): Promise<UpdateProgress> {
  const read = await readProgress(host);
  return read.ok ? read.value : UNAVAILABLE;
}

/** The note for a refused confirmed call, or the one already there when the owner did not
 * confirm it. */
function refusedNote(before: Note, what: string, refusal: Refusal): Note {
  return UNANSWERED.includes(codeOf(refusal)) ? before : failed(what, refusal, SENTENCES);
}

const why = (code: string): string =>
  Object.hasOwn(SENTENCES, code) ? SENTENCES[code]! : clean(`Something went wrong with the update. (${code})`);

const megabytes = (bytes: bigint): string => `${(Number(bytes) / MEGABYTE).toFixed(1)} MB`;

function downloadLine({ downloaded, total }: UpdateProgress): string {
  if (total === null || total === 0n) return `Downloading ${megabytes(downloaded)}`;
  const percent = Math.min(100, Number((downloaded * 100n) / total));
  return `Downloading ${megabytes(downloaded)} of ${megabytes(total)} (${percent}%)`;
}

function found(installs: boolean): Tree[] {
  if (checked === null) return [button("Check now", "updates:check")];
  if (checked.found === null) return [text("CrazyAgent is up to date."), button("Check now", "updates:check")];
  const { version, current_version, notes } = checked.found;
  return [
    text(clean(`CrazyAgent ${version} is available. You have ${current_version}.`)),
    ...(notes === null ? [] : [text(clean(notes), "muted")]),
    ...(installs ? [
      text("CrazyAgent keeps running while it installs. Finish what is running before you restart, since a restart can stop it.", "muted"),
    ] : []),
    row(
      ...(installs ? [button("Download and install", "updates:install", [], { look: "primary" })] : []),
      button("Check again", "updates:check"),
    ),
  ];
}

function failedInstall({ failure }: UpdateProgress): Tree[] {
  const code = failure ?? "unknown";
  const reason = el({ kind: "notice", text: why(code), tone: "danger" });
  if (!STALE.includes(code)) return [reason, button("Try again", "updates:install")];
  if (checked?.found != null) return found(true);
  const current = checked !== null && checked.found === null ? [text("CrazyAgent is up to date.")] : [];
  return [reason, ...current, button("Try again", "updates:check")];
}

function status(progress: UpdateProgress): Tree[] {
  const named = clean(`CrazyAgent ${progress.version ?? ""}`);
  switch (progress.stage) {
    case "unavailable": return found(false);
    case "idle": return found(true);
    case "downloading": return [text(`Installing ${named}.`), text(downloadLine(progress), "muted")];
    case "installing": return [text(`Installing ${named}.`), text("Installing...", "muted")];
    case "installed": return [
      text(`${named} is installed. Restart to finish.`),
      text("Finish what is running first, since a restart can stop it.", "muted"),
      button("Restart now", "updates:restart"),
    ];
    case "failed": return failedInstall(progress);
  }
}

const busy = (progress: UpdateProgress): boolean =>
  progress.stage === "downloading" || progress.stage === "installing" || progress.stage === "installed";

/** The engine's restart, offered by a client that runs the engine and only while no update
 * is installing or waiting, with why the last one left the engine as it was. */
function engine(progress: UpdateProgress): Tree[] {
  if (progress.stage === "unavailable" || busy(progress)) return [];
  const kept = progress.stage === "idle" ? progress.failure : null;
  return [
    heading("Engine"),
    ...(kept === null ? [] : [el({ kind: "notice", tone: "danger",
      text: Object.hasOwn(SENTENCES, kept) ? SENTENCES[kept]! : clean(`The engine wasn't restarted. (${kept})`) })]),
    list(listRow("terminal",
      text("The engine runs your agents and terminals in the background."),
      button("Restart the engine", "updates:restart_engine"),
    )),
  ];
}

/** The running version over what the updater says, one lone button beside it. */
function versionCard(name: string, said: readonly Tree[]): Tree {
  const [only] = said;
  return said.length === 1 && only?.component.kind === "button"
    ? el({ kind: "card" }, row(heading(name), only))
    : el({ kind: "card" }, heading(name), ...said);
}

/** The Updates page: the version and channel, the check, the install and restart where the app
 * can update itself, and the terminal command link. Input: the bound host. Output: the page. */
export async function draw(host: Host): Promise<Tree> {
  const title = top("Updates", "Which CrazyAgent you run and how it gets new versions.");
  const read = await readUpdates(host);
  if (!read.ok) return stack(title, unread("Couldn't load the update settings."));
  const { current_version, channel } = read.value;
  const progress = await progressOf(host);
  const switcher = busy(progress)
    ? [text(`Channel: ${channel === "dev" ? "Dev" : "Stable"}`)]
    : [
      el({ kind: "segmented", id: "channel", label: "Update channel",
        choices: CHANNELS.map(([value, label]) => ({ value, label })),
        selected: channel === "dev" ? 1 : 0, change: { id: "updates:channel", inputs: ["channel"] } }),
      text("Stable gets tested releases. Dev gets every change as soon as it's merged.", "muted"),
    ];
  return stack(
    title,
    versionCard(clean(`CrazyAgent ${current_version}`), status(progress)),
    ...noted(note),
    list(listRow(null, ...switcher)),
    ...engine(progress),
    heading("Command line tool"),
    list(listRow("terminal",
      text("Use crazyagent in Terminal to open this app's terminal screens."),
      button("Install command line tool", "updates:cli"),
    )),
    ...noted(terminal),
  );
}

/** Asks for a newer version and keeps the answer for the next draw. Input: the bound host.
 * Output: none. */
export async function check(host: Host): Promise<void> {
  note = null;
  const answer = await checkUpdate(host);
  checked = answer.ok ? { found: answer.value } : null;
  if (!answer.ok) note = failed("Couldn't check for updates.", answer.refusal, SENTENCES);
}

/** Installs the version the last check found, else the one whose install failed; the owner
 * confirms it. Input: the bound host. Output: none. */
export async function install(host: Host): Promise<void> {
  const version = checked?.found?.version ?? (await progressOf(host)).version;
  if (version === null) return;
  const done = await installVersion(host, version);
  if (done.ok) checked = null;
  note = done.ok ? null : refusedNote(note, "Couldn't install the update.", done.refusal);
}

/** Restarts the app into the installed update; the owner confirms it. Input: the bound host.
 * Output: none. */
export async function restart(host: Host): Promise<void> {
  const done = await restartApp(host);
  note = done.ok ? null : refusedNote(note, "Couldn't restart.", done.refusal);
}

/** Restarts the background engine; the owner confirms it, and the window tells how it goes.
 * Input: the bound host. Output: none. */
export async function restartEngine(host: Host): Promise<void> {
  const done = await restartEngineCall(host);
  note = done.ok ? null : refusedNote(note, "Couldn't restart the engine.", done.refusal);
}

/** Links the terminal command to this app; the owner confirms it. Input: the bound host.
 * Output: none. */
export async function linkTerminal(host: Host): Promise<void> {
  const done = await linkCli(host);
  terminal = done.ok
    ? { tone: "success", text: "The command line tool is installed. Open a new Terminal window to use it." }
    : refusedNote(terminal, "Couldn't install the command line tool.", done.refusal);
}

/** Changes the channel to the picked one; the owner confirms it. The channel already followed,
 * or a value that is no channel, does nothing. Inputs: the bound host and the values. Output:
 * none. */
export async function change(host: Host, inputs: Readonly<Record<string, string>>): Promise<void> {
  const channel = CHANNELS.find(([value]) => value === inputs.channel)?.[0];
  const read = await readUpdates(host);
  if (channel === undefined || !read.ok || read.value.channel === channel) return;
  const saved = await setChannel(host, channel);
  if (saved.ok) checked = null;
  note = saved.ok
    ? { tone: "success", text: "Update channel changed." }
    : refusedNote(note, "Couldn't change the update channel.", saved.refusal);
}

/** Drops what the last act said. */
export function forget(): void {
  note = null;
  terminal = null;
}
