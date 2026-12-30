import { button, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Draft, Server } from "../../../../crates/sdk/ts/src/generated/mcp.ts";

export type Kind = "command" | "url";

/** The open form: a new server, or one being changed, which type it shows and what the owner
 * has typed in the fields of either type. */
export type Form = { readonly server: Server | null; readonly kind: Kind; readonly typed: Readonly<Record<string, string>> };

const KINDS = [{ value: "command", label: "Command on this computer" }, { value: "url", label: "URL" }];

const field = (id: string, label: string, value: string, multiline = false): Tree =>
  el({ kind: "field", id, label, value, multiline });

/** What a form's fields say a server runs, the program and one argument per line, or the
 * address, and the names of its keys. Input: the form's inputs. Output: the draft. */
export function drafted(inputs: Readonly<Record<string, string>>): Draft {
  const lines = (id: string): string[] => (inputs[id] ?? "").split("\n").map((line) => line.replace(/\r$/u, ""))
    .filter((line) => line.trim() !== "");
  const names = (id: string): string[] => lines(id).map((name) => name.trim());
  if (inputs["kind"] === "url") return { runs: null, url: (inputs["url"] ?? "").trim(), keys: names("headers") };
  return { runs: [(inputs["command"] ?? "").trim(), ...lines("args")], url: null, keys: names("keys") };
}

/** The form of a new or a changed server. Inputs: the form and what to say under its button.
 * Output: its tree. */
export function formTree({ server, kind, typed: kept }: Form, said: readonly Tree[]): Tree {
  const runs = server?.runs ?? [];
  const ids = [...(server === null ? ["name"] : []), "kind", ...(kind === "url" ? ["url", "headers"] : ["command", "args", "keys"])];
  const keys = (server?.keys ?? []).map((key) => key.name).join("\n");
  const fields = kind === "url"
    ? [
      field("url", "URL", kept["url"] ?? server?.url ?? ""),
      text("An https address, or http://127.0.0.1 or http://[::1] for a server on this computer. localhost means 127.0.0.1.", "muted"),
      text("With Full access agents reach it whatever the project's network is. Without it, under None no agent gets it, under Port 443 only it needs port 443, and under Open any port works.", "muted"),
      text("A server on this computer, without Full access: Open works, on Linux only at port 1024 or higher, and on macOS also at port 443 under Port 443 only. On Windows, only with Full access.", "muted"),
      text("A server on a private network: with a key, write its number, as a name that leads there gets no key. Without a key, agents reach it only with Full access.", "muted"),
      field("headers", "Key headers", kept["headers"] ?? (server === null || server.url === null ? "" : keys), true),
      text("One header per line, such as Authorization or X-API-Key. You type each value after saving, at least 16 characters. CrazyAgent adds it to each request to this address, and agents never see it. A value for Authorization is sent as a bearer token, so leave out the word Bearer. On Windows no agent gets a server with key headers yet.", "muted"),
    ]
    : [
      field("command", "Command", kept["command"] ?? runs[0] ?? ""),
      text("The full path, such as /opt/homebrew/bin/npx. Sandboxed agents can then read the folder it is in. One placed straight in your home folder, in a folder with keys or behind a linked folder may not start for them.", "muted"),
      field("args", "Arguments", kept["args"] ?? runs.slice(1).join("\n"), true),
      text("One per line. Agents run it exactly as written, inside their sandbox, or with your own permissions in a project with Full access.", "muted"),
      field("keys", "Key names", kept["keys"] ?? (server === null || server.url !== null ? "" : keys), true),
      text("One per line, such as API_KEY. The server is run with each in its environment. You type each value after saving; agents that use this server can read it.", "muted"),
    ];
  const name = server !== null ? []
    : [field("name", "Name", kept["name"] ?? ""), text("Lowercase letters, digits, - or _, such as github.", "muted")];
  return el(
    { kind: "card" },
    stack(
      heading(server === null ? "Add MCP server" : `Change ${server.id}`),
      el(
        { kind: "form", id: "server", label: server === null ? "Add server" : "Save", submit: { id: "save", inputs: ids } },
        ...name,
        el({ kind: "segmented", id: "kind", label: "Type", choices: KINDS, selected: kind === "url" ? 1 : 0, change: { id: "kind", inputs: ids } }),
        ...fields,
      ),
      ...said,
      text(server === null ? "It waits for your approval before agents get it." : "A change means you approve it again.", "muted"),
      row(button("Cancel", "cancel", [], { look: "quiet" })),
    ),
  );
}
