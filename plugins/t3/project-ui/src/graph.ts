import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { graph, saveGraph } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { Graph } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { words } from "../../agents-ui/src/words.ts";
import { ago } from "../../questions-ui/src/words.ts";
import { titled } from "./common.ts";

const NEXT_COMMIT = "It's tried again after the next commit.";
const LATER = "It's tried again in a while.";

const WHY_NOT: { readonly [code: string]: string } = {
  graph_no_commit: "There is no commit to build it from yet.",
  graph_files_unreadable: `The project's committed files couldn't be read. ${NEXT_COMMIT}`,
  graph_project_too_large: `The project has more files than a graph is built from: over 50,000, or over 512 MB. ${NEXT_COMMIT}`,
  graph_took_too_long: `It took longer than 10 minutes, so it was ended. ${NEXT_COMMIT}`,
  graph_needed_too_much_memory: `It needed more than 2 GB of memory, so it was ended. ${NEXT_COMMIT}`,
  graph_build_failed: `Graphify stopped without making a graph. ${NEXT_COMMIT}`,
  graph_not_kept: `It couldn't be saved. Check that the disk has room. ${LATER}`,
  graph_sandbox_refused: `The sandbox it's built in couldn't start. ${LATER}`,
};

const HIDDEN_CHANGED = "The hidden folders changed, so the old graph isn't used. New agents start without one until it's built again.";

/** What the last use of a project's switch left to show, on that project's page only. */
let told = { project: "", note: "", saved: false };

const built = (found: Graph): string | null => found.built_ms === null ? null
  : `${ago(Number(found.built_ms), Date.now()).toLowerCase()}${found.commit === null ? "" : ` from commit ${clean(found.commit.slice(0, 7))}`}`;

function standing(found: Graph): Tree[] {
  const when = built(found);
  const until = when === null ? [] : [text(`Until then new agents get the graph built ${when}.`, "muted")];
  const changed = found.reason === "graph_hidden_changed" ? [text(HIDDEN_CHANGED, "muted")] : [];
  switch (found.state) {
    case "off": return [text("Agents work without a graph.", "muted")];
    case "unsupported": return [text("CrazyAgent builds graphs on macOS only for now.", "muted")];
    case "not_installed": return [
      text("Graphify isn't installed, so no graph is built."),
      row(button("Install it in Settings", "go:settings:harnesses")),
    ];
    case "waiting": return changed.length === 0 ? [text("No graph yet. It's built in the background soon.")] : changed;
    case "building": return [text("Building it now."), ...until, ...changed];
    case "ready": return [text(when === null ? "Built." : `Built ${when}.`)];
    default: return [
      el({ kind: "notice", text: `The graph couldn't be built. ${WHY_NOT[found.reason ?? ""] ?? NEXT_COMMIT}`, tone: "warning" }),
      ...(when === null ? [text("New agents start without a graph.", "muted")] : until),
    ];
  }
}

/** Whether the project has a code graph for its agents, from when, and why not when it has
 * none, with the switch that turns it off. Inputs: the host and the project id. Output: the
 * section's tree. */
export async function graphSection(host: Host, project: string): Promise<Tree> {
  const read = await graph(host, project);
  if (!read.ok) {
    return stack(
      heading("Code graph"),
      el({ kind: "load_error", text: `Couldn't load the code graph. ${words(read.refusal)}` }),
      button("Try again", "retry:graph"),
    );
  }
  const { note, saved } = told.project === project ? told : { note: "", saved: false };
  return stack(
    titled("Code graph", saved),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    el({ kind: "card" }, el({
      kind: "switch", id: "graph-on", label: "Build a code graph for agents", on: read.value.state !== "off",
      change: { id: "graph", inputs: ["graph-on"] },
    })),
    text("A map of the code that agents can ask instead of reading every file. It's built on this computer from committed files, without hidden folders.", "muted"),
    ...standing(read.value),
  );
}

/** Turns the project's graph on or off as the switch says. Inputs: the host, the project id,
 * the action id and the named inputs. Output: none. */
export async function graphAct(host: Host, project: string, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  told = { project, note: "", saved: false };
  if (id !== "graph") return;
  const done = await saveGraph(host, project, inputs["graph-on"] === "true");
  told = { project, note: done.ok ? "" : words(done.refusal), saved: done.ok };
}
