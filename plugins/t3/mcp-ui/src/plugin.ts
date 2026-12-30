import { button, clean, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { add, approve, change, check, forgetSecret, remove, restoreTools, saveSecret, servers, setOn, switchTool, tools } from "../../../../crates/sdk/ts/src/generated/mcp.ts";
import type { Server, Tool } from "../../../../crates/sdk/ts/src/generated/mcp.ts";
import { list as projects } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { Host, Refusal, Result } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { underSections } from "../../project-ui/src/sections.ts";
import { drafted, formTree } from "./form.ts";
import type { Form } from "./form.ts";
import { card } from "./servers.ts";
import { builtin, switches } from "./tools.ts";

const KINDS = ["mcp.McpChanged"];
const NAME_PAGE = 32;
const NAME_PAGES = 16;
const CHANGED = "This server changed. Check it again.";
const SENTENCES: Readonly<Record<string, string>> = {
  mcp_name_invalid: "Use 1 to 64 lowercase letters, digits, - or _ for the name. The app keeps a few names for itself.",
  mcp_name_taken: "An MCP server with this name already exists.",
  mcp_server_limit: "You can add up to 50 MCP servers.",
  mcp_server_missing: "This MCP server was removed.",
  mcp_server_changed: CHANGED,
  mcp_command_invalid: "Enter the full path to the command, starting with /.",
  mcp_args_invalid: "Use up to 32 arguments of at most 1024 characters each, 4096 in all.",
  mcp_url_invalid: "Use an https address, or http://127.0.0.1 or http://[::1] for a server on this computer.",
  mcp_url_unkeyed: "No key is ever sent to that address. Write it with no # part and no dot after the name, a number as four plain parts, and no link-local or cloud service number.",
  mcp_port_reserved: "Agents are never given that port on this computer, or on a private network for a server with keys. Docker, debuggers, sign-ins, local models and CrazyAgent use it. Run the server on another port.",
  mcp_text_refused: "Take out hidden characters and ${...}. Agents run it exactly as written.",
  mcp_looks_like_key: "That looks like a key, so nothing was saved. Name it under Key names or Key headers, then save its value there.",
  mcp_key_name_invalid: "A key name starts with a letter or _ and has letters, digits, _ or -, such as API_KEY.",
  mcp_key_duplicate: "Each key needs its own name.",
  mcp_key_limit: "A server can have up to 16 keys.",
  mcp_key_header: "That header belongs to the request itself. Use the one the server asks for, such as Authorization or X-API-Key.",
  mcp_tool_limit: "You can switch up to 256 tools. Restore some defaults first.",
  mcp_tool_invalid: "That tool can't be switched.",
  mcp_switches_unreadable: "The saved tool switches of this server can't be read. Restore defaults first.",
  mcp_check_running: "This server is being checked.",
  mcp_check_command_only: "Only a server started by a command can be checked.",
  mcp_key_missing: "This key was removed.",
  mcp_key_short: "A key for a server reached by URL needs at least 16 characters: a shorter one can be guessed from what the server repeats back. Nothing was saved.",
  owner_key_invalid: "A key is 1 to 1024 characters with no spaces. Nothing was saved.",
  paste_refused: "A key is 1 to 1024 characters with no spaces. Nothing was saved.",
  plugin_off: "MCP servers are turned off under App plugins.",
};

let here: string | null = null;
let form: Form | null = null;
let removing: string | null = null;
let problem = "";

function sentence(refusal: Refusal): string {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return SENTENCES[code] ?? "That did not work. Try again.";
}

function removal(id: string): Tree {
  return el(
    { kind: "dialog", title: "Remove this MCP server?", close: "remove-no" },
    text(`Agents stop getting ${clean(id)} from their next start.`),
    row(button("Cancel", "remove-no"), button("Remove", `remove-yes:${id}`, [], { look: "danger" })),
  );
}

/** The names of the projects servers are for, as far as sixteen pages of the project list
 * hold them. */
async function projectNames(host: Host, all: readonly Server[]): Promise<ReadonlyMap<string, string>> {
  const names = new Map<string, string>();
  const wanted = new Set(all.flatMap((server) => server.project ?? []));
  let after: string | null = null;
  for (let page = 0; page < NAME_PAGES && [...wanted].some((id) => !names.has(id)); page += 1) {
    const read = await projects(host, after, NAME_PAGE);
    if (!read.ok) break;
    for (const item of read.value.items) names.set(item.id, item.name);
    const last = read.value.items.at(-1);
    if (!read.value.more || last === undefined) break;
    after = last.id;
  }
  return names;
}

function listed(all: readonly Server[], names: ReadonlyMap<string, string>, known: readonly Tool[]): readonly Tree[] {
  if (all.length === 0) return form === null ? [el({ kind: "empty", text: "No MCP servers yet" })] : [];
  return all.map((server) => card(server, here, names.get(server.project ?? ""), switches(known, server.id, here !== null)));
}

/** Draws the owner's MCP servers, for every project in Settings and for one project on its
 * settings. Inputs: the bound host and the page asked for. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  here = input.target.kind === "project" ? input.target.id : null;
  const paged = (tree: Tree): RenderReply => reply(underSections(input, "settings-mcp", tree), KINDS);
  const read = await servers(host, here);
  const top = [
    heading("MCP servers"),
    text("Extra tools for agents. You approve each server before any agent gets it. Agents get a change from their next start.", "muted"),
  ];
  if (!read.ok) {
    return paged(stack(...top, el({ kind: "load_error", text: "Couldn't load your MCP servers." }), row(button("Try again", "retry"))));
  }
  const offered = await tools(host, here);
  const known = offered.ok ? offered.value : [];
  const refusal = problem === "" ? [] : [el({ kind: "notice", text: problem, tone: "danger" })];
  const opening = form === null ? [...refusal, row(button("Add MCP server", "add", [], { icon: "plus" }))] : [formTree(form, refusal)];
  return paged(stack(
    ...top,
    ...opening,
    ...listed(read.value, here === null ? await projectNames(host, read.value) : new Map(), known),
    ...builtin(known, here !== null),
    ...(removing === null ? [] : [removal(removing)]),
  ));
}

async function found(host: Host, id: string): Promise<Server | undefined> {
  const read = await servers(host, here);
  return read.ok ? read.value.find((server) => server.id === id) : undefined;
}

async function approving(host: Host, version: string, id: string): Promise<void> {
  const server = await found(host, id);
  if (server === undefined || String(server.version) !== version) {
    problem = CHANGED;
    return;
  }
  report(await approve(host, server.id, server.runs, server.url, server.keys.map((key) => key.name), server.project, server.version));
}

async function saving(host: Host, open: Form, inputs: Readonly<Record<string, string>>): Promise<void> {
  const draft = drafted(inputs);
  const done = open.server === null
    ? await add(host, (inputs["name"] ?? "").trim(), here, draft)
    : await change(host, open.server.id, draft, open.server.version);
  if (report(done)) form = null;
}

async function savingKey(host: Host, id: string, name: string): Promise<void> {
  const server = await found(host, id);
  const reaches = server?.runs?.join(" ") ?? server?.url ?? null;
  if (reaches === null) {
    problem = CHANGED;
    return;
  }
  report(await saveSecret(host, id, name, reaches));
}

function report(done: Result<null>): boolean {
  if (!done.ok && !("code" in done.refusal && done.refusal.code === "owner_declined")) problem = sentence(done.refusal);
  return done.ok;
}

/** Carries out one action of the page. Inputs: the bound host, the action id and the form's
 * inputs. Output: none. */
export async function act(host: Host, press: { readonly id: string; readonly inputs?: Readonly<Record<string, string>> }): Promise<void> {
  const inputs = press.inputs ?? {};
  const [verb, first = "", ...rest] = press.id.split(":");
  const second = rest.join(":");
  problem = "";
  if (verb === "add") form = { server: null, kind: "command", typed: {} };
  if (verb === "cancel") form = null;
  if ((verb === "kind" || verb === "save") && form !== null) form = { ...form, typed: { ...form.typed, ...inputs } };
  if (verb === "kind" && form !== null) form = { ...form, kind: inputs["kind"] === "url" ? "url" : "command" };
  if (verb === "edit") {
    const server = await found(host, first);
    form = server === undefined ? null : { server, kind: server.url === null ? "command" : "url", typed: {} };
  }
  if (verb === "save" && form !== null) await saving(host, form, inputs);
  if (verb === "approve") await approving(host, first, second);
  if (verb === "toggle") report(await setOn(host, first, here, inputs[`on.${first}`] === "true"));
  if (verb === "tool") {
    const state = inputs[`tool.${first}.${second}`] === "true" ? "on" : "off";
    report(await switchTool(host, first, here, second, state));
  }
  if (verb === "restore") report(await restoreTools(host, first, here));
  if (verb === "check") report(await check(host, first));
  if (verb === "save-key") await savingKey(host, first, second);
  if (verb === "forget-key") report(await forgetSecret(host, first, second));
  if (verb === "remove") removing = first;
  if (verb === "remove-no") removing = null;
  if (verb === "remove-yes") {
    removing = null;
    report(await remove(host, first));
  }
}
