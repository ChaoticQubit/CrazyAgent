import { actionable, button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tool } from "../../../../crates/sdk/ts/src/generated/mcp.ts";

/** The server of the app's own tools. */
const BUILTIN = "crazyagent-team";

function toggle(tool: Tool, project: boolean): Tree {
  if (!actionable(tool.name)) return text(`${clean(tool.name)}: this name can't be switched.`, "muted");
  const own = project && tool.here !== null;
  return el({
    kind: "switch",
    id: `tool.${tool.server}.${tool.name}`,
    label: own ? `${clean(tool.name)} (set for this project)` : clean(tool.name),
    on: project ? tool.here ?? tool.on : tool.on,
    change: { id: `tool:${tool.server}:${tool.name}`, inputs: [`tool.${tool.server}.${tool.name}`] },
  });
}

/** One server's switches and the way back to the defaults of the scope looked at. Inputs:
 * every tool the screen offers, the server and whether one project is looked at. Output: the
 * rows, none for a server with no known tool. */
export function switches(tools: readonly Tool[], server: string, project: boolean): readonly Tree[] {
  const own = tools.filter((tool) => tool.server === server);
  if (own.length === 0) return [];
  const restore = row(button("Restore defaults", `restore:${server}`, [], { look: "quiet" }));
  if (own.some((tool) => tool.name === "")) {
    return [el({ kind: "notice", text: "Couldn't read which tools are switched off, so agents can't start. Restore defaults turns every tool of this server on again.", tone: "danger" }), restore];
  }
  const set = own.some((tool) => (project ? tool.here !== null : !tool.on));
  return [
    ...own.map((tool) => toggle(tool, project)),
    ...(set ? [restore] : []),
  ];
}

/** The card of the app's own tools. Inputs: as [`switches`], without the server. Output: the
 * card, none when the tools could not be read. */
export function builtin(tools: readonly Tool[], project: boolean): readonly Tree[] {
  const rows = switches(tools, BUILTIN, project);
  if (rows.length === 0) return [];
  return [el({ kind: "card" }, stack(
    heading("Built-in tools"),
    text("ask lets an agent ask you a question. Off, it gets no way to ask and no rule about asking.", "muted"),
    ...rows,
  ))];
}
