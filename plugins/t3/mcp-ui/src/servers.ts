import { actionable, button, clean, el, heading, icon, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Server } from "../../../../crates/sdk/ts/src/generated/mcp.ts";

/** A value cleaned in pieces, so a card never cuts what the owner approves. */
const whole = (value: string): string => (value.match(/.{1,200}/gsu) ?? []).map((part) => clean(part)).join("");

function facts(server: Server, here: string | null, name: string | undefined): Tree {
  const runs = server.runs ?? [];
  const what: readonly (readonly [string, string])[] = server.url !== null ? [["Address", server.url]]
    : runs.map((word, at) => [at === 0 ? "Command" : "Argument", word] as const);
  const place = server.project === null ? "Every project" : here === null ? name ?? "One project" : "This project";
  return el({
    kind: "kv",
    rows: [...what, ["For", place] as const].map(([key, value]) => ({ key, value: whole(value), tone: "normal" as const })),
  });
}

const LOOPBACK = /^https?:\/\/(localhost|127(\.\d+){3}|\[::1\])([:/?#]|$)/iu;

/** The names of the keys too short for the server to be given to agents. */
const shortKeys = (server: Server): readonly string[] =>
  server.url === null ? [] : server.keys.filter((key) => key.short).map((key) => clean(key.name));

function status(server: Server, here: string | null): Tree {
  if (shortKeys(server).length > 0) return el({ kind: "status_chip", text: "Key too short", tone: "warning" });
  const off = !server.on || (here !== null && !server.on_here);
  const [word, tone] = server.state === "needs_approval" ? ["Needs approval", "warning"] as const
    : off ? ["Turned off", "muted"] as const : ["Approved", "success"] as const;
  return el({ kind: "status_chip", text: word, tone });
}

function toggle(server: Server, here: string | null): readonly Tree[] {
  const own = here !== null && server.project === here;
  if (here !== null && !own && !server.on) return [text("Turned off for every project in Settings.", "muted")];
  const on = here === null ? server.on : server.on_here && (!own || server.on);
  const label = here !== null ? "On in this project" : server.project === null ? "On for every project" : "On";
  return [el({
    kind: "switch", id: `on.${server.id}`, label, on,
    change: { id: `toggle:${server.id}`, inputs: [`on.${server.id}`] },
  })];
}

/** One row per key of a server: whether its value is saved, and what the owner can do with it;
 * for an address, who sees its keys and what happens when the server refuses one. */
function keys(server: Server, owned: boolean): readonly Tree[] {
  if (server.keys.length === 0) return [];
  const what = server.url === null ? "command" : "address";
  const cleared = server.keys.filter((key) => key.cleared).map((key) => clean(key.name));
  const short = shortKeys(server);
  const chip = (key: Server["keys"][number]) => short.includes(clean(key.name)) ? ["Too short", "warning"] as const
    : key.saved ? ["Key saved", "success"] as const : ["Not saved", "warning"] as const;
  return [
    ...(short.length === 0 ? [] : [el({ kind: "notice", text: `Agents don't get this server: ${short.join(", ")} is shorter than 16 characters, so it could be guessed. Replace it with a longer key.`, tone: "danger" })]),
    ...(cleared.length === 0 ? [] : [el({ kind: "notice", text: `Type ${cleared.join(", ")} again. The ${what} changed, and a saved key is only given to the ${what} it was typed for.`, tone: "accent" })]),
    ...server.keys.map((key) => row(
      text(clean(key.name), "normal"),
      el({ kind: "status_chip", text: chip(key)[0], tone: chip(key)[1] }),
      ...(owned ? [button(key.saved ? "Replace key" : "Save key", `save-key:${server.id}:${key.name}`, [], { look: "quiet" })] : []),
      ...(owned && key.saved ? [button("Forget", `forget-key:${server.id}:${key.name}`, [], { look: "quiet" })] : []),
    )),
    ...(server.keys.every((key) => key.saved)
      ? [] : [text("Agents don't get this server until every key is saved.", "muted")]),
    ...(server.url === null ? [] : [text("Agents never see these keys. CrazyAgent adds them to each request to this address and to no other. If the server refuses a key, agents start without its tools or their calls to it fail. Replace the key, then start the agent again. On Windows no agent gets a server with key headers yet.", "muted")]),
  ];
}

/** What the last check found. */
function checked(server: Server, switched: boolean): readonly Tree[] {
  const check = server.check;
  if (check === null) return [];
  if (check.running) return [text("Checking: starting the server.", "muted")];
  if (check.problem !== null) return [el({ kind: "notice", text: `Check failed: ${whole(check.problem)}.`, tone: "danger" })];
  const more = check.cut
    ? [el({ kind: "notice", text: `It has more tools than the first ${check.tools.length}, which are the ones listed here. The others can't be switched off.`, tone: "accent" })] : [];
  if (switched) return more;
  if (check.tools.length === 0 && !check.cut) return [text("It started and has no tools.", "muted")];
  return [text(`Tools (${check.tools.length}): ${whole(check.tools.join(", "))}`, "muted"), ...more];
}

/** One server's card: what it runs or where it is, whether agents get it, and what the owner
 * can do with it. A server for every project is changed and removed in Settings only.
 * Inputs: the server, the project looked at, none in Settings, and the name of the server's
 * project when known. Output: the card. */
export function card(server: Server, here: string | null, name?: string, tools: readonly Tree[] = []): Tree {
  if (!actionable(server.id)) return text("A server with an unreadable name is stored.", "warning");
  const waiting = server.state === "needs_approval";
  const owned = here === null || server.project === here;
  const approve = waiting
    ? [button("Approve", `approve:${server.version}:${server.id}`, [], { look: "primary" })] : [];
  const check = owned && !waiting && server.url === null && server.check?.running !== true
    ? [button("Check", `check:${server.id}`, [], { look: "quiet" })] : [];
  const manage = owned ? [
    button("Change", `edit:${server.id}`, [], { look: "quiet" }),
    button("Remove", `remove:${server.id}`, [], { look: "quiet" }),
  ] : [];
  return el(
    { kind: "card" },
    stack(
      row(icon(server.url === null ? "plug" : "link"), heading(clean(server.id)), status(server, here)),
      facts(server, here, name),
      ...keys(server, owned),
      ...checked(server, tools.length > 0),
      ...tools,
      ...(LOOPBACK.test(server.url ?? "")
        ? [text(`On this computer: agents reach it with Full access, or when the project's network is Open, on Linux only at port 1024 or higher, and on macOS also at port 443 under Port 443 only.${server.keys.length === 0 ? " On Windows, only with Full access." : ""}`, "muted")] : []),
      ...(waiting ? [text("Agents don't get it until you approve exactly this.", "muted")] : []),
      row(...approve, ...check, ...toggle(server, here), ...manage),
    ),
  );
}
