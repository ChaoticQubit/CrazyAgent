import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { saveSettings, settings as readSandbox } from "../../../../crates/sdk/ts/src/generated/sandbox.ts";
import type { LinuxSockets, LinuxStrict, LinuxSupervisor, StoredSandboxSettings } from "../../../../crates/sdk/ts/src/generated/sandbox.ts";
import { button, el, list, listRow, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { failed, noted, top, unread } from "./common.ts";
import type { Note } from "./common.ts";

type Options<Value extends string> = readonly (readonly [Value, string, string])[];

const SOCKETS: Options<LinuxSockets> = [
  ["tcp_only", "TCP only, names looked up over TCP (recommended)",
    "Only TCP to the model's ports; names are looked up over TCP. A harness whose resolver ignores RES_OPTIONS, such as a musl build, cannot look names up, so it does not start. Wrappers are judged by their first file, a script by its interpreter, so one that starts a musl program still starts, then cannot look names up."],
  ["refuse", "Do not start limited-network agents",
    "No agent limited to its model starts on Linux, so the master is unavailable there."],
  ["tcp_ports", "TCP ports only",
    "Only the model's TCP ports are limited. Hosts and UDP are not limited: UDP, ping and other sockets reach any host."],
];
const SUPERVISOR: Options<LinuxSupervisor> = [
  ["on", "On (recommended)",
    "CrazyAgent checks some calls agents make and makes them for them, so ports on this computer, git repositories and signals stay within what you allow. Run as root, it starts none."],
  ["off", "Off",
    "Agents start as before: a port they may reach on this computer is open to them on every host, and they can make a git repository or, on older Linux, signal your programs."],
];
const STRICT: Options<LinuxStrict> = [
  ["off", "Off",
    "Agents start with what this Linux holds, and the lines under Agent access say what it cannot hold for them."],
  ["on", "On",
    "An agent on Linux starts only with a process space of its own, the call supervisor running and its network limits held. Otherwise the master, a plugin check or a context-mode check does not start, and says why."],
];

let shown: StoredSandboxSettings | null = null;
let note: Note = null;

function choice<Value extends string>(id: string, label: string, help: string, options: Options<Value>, now: Value): Tree {
  return listRow(null,
    el({ kind: "segmented", id, label, choices: options.map(([value, title]) => ({ value, label: title })),
      selected: Math.max(0, options.findIndex(([value]) => value === now)) }),
    text(help, "muted"),
    el({ kind: "kv", rows: options.map(([, key, value]) => ({ key, value, tone: "normal" as const })) }),
  );
}

const picked = <Value extends string>(options: Options<Value>, value: string | undefined): Value | undefined =>
  options.find(([known]) => known === value)?.[0];

/** The Sandbox page; it keeps the read it drew so a save names that version. Input: the bound
 * host. Output: the page. */
export async function draw(host: Host): Promise<Tree> {
  const title = top("Sandbox", "What agents can reach while they work.");
  const read = await readSandbox(host);
  shown = read.ok ? read.value : null;
  if (!read.ok) return stack(title, unread("Couldn't load the sandbox settings."));
  const now = read.value.settings;
  return stack(
    title,
    list(choice("linux_sockets", "Linux limited-network sockets",
      "How an agent limited to its model reaches the network when CrazyAgent runs on Linux. Landlock limits TCP by port only.", SOCKETS, now.linux_sockets),
    choice("linux_supervisor", "Linux call supervisor",
      "Whether CrazyAgent checks the calls Landlock can't limit by itself when agents make them, when CrazyAgent runs on Linux.", SUPERVISOR, now.linux_supervisor),
    choice("linux_strict", "Refuse agents without the full Linux sandbox",
      "Whether CrazyAgent starts an agent on Linux when this computer cannot hold everything its sandbox can, when CrazyAgent runs on Linux.", STRICT, now.linux_strict)),
    ...noted(note),
    button("Save changes", "sandbox:save", ["linux_sockets", "linux_supervisor", "linux_strict"], { look: "primary" }),
  );
}

/** Saves the picked sandbox choices against the version the page shows; a value outside its
 * options, or a save before a read, does nothing. Inputs: the bound host and the values.
 * Output: none. */
export async function save(host: Host, inputs: Readonly<Record<string, string>>): Promise<void> {
  const linux_sockets = picked(SOCKETS, inputs.linux_sockets);
  const linux_supervisor = picked(SUPERVISOR, inputs.linux_supervisor);
  const linux_strict = picked(STRICT, inputs.linux_strict);
  if (shown === null || linux_sockets === undefined || linux_supervisor === undefined || linux_strict === undefined) return;
  const now = shown.settings;
  if (now.linux_sockets === linux_sockets && now.linux_supervisor === linux_supervisor && now.linux_strict === linux_strict) return;
  const saved = await saveSettings(host, { linux_sockets, linux_supervisor, linux_strict }, shown.version);
  note = saved.ok
    ? { tone: "success", text: "Sandbox setting saved." }
    : failed("Couldn't save the sandbox settings.", saved.refusal,
      { stale_revision: "The sandbox settings changed elsewhere. Check them and save again." });
}

/** Drops what the last act said. */
export function forget(): void {
  note = null;
}
