import type { Host, Result } from "../../../../crates/sdk/ts/src/core.ts";
import {
  accept, commitOwnerFiles, discard, list, restore, undo, update,
} from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { button, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { failed, words } from "../../agents-ui/src/words.ts";
import { detail } from "./detail.ts";
import { unseen } from "./diff.ts";
import type { Shown } from "./diff.ts";
import type { Paging } from "./detail.ts";
import { sets } from "./list.ts";

const page = {
  project: "",
  picked: "",
  note: "",
  problem: "",
  blocked: "",
  turn: 0,
  older: 0,
  shown: unseen("") as Shown,
  paging: { after: 0, earlier: [] } as Paging,
};

function pick(id: string): void {
  page.picked = id;
  page.paging = { after: 0, earlier: [] };
  page.shown = unseen(id);
}

/** The form that commits the owner's uncommitted files and accepts after it. */
function commitForm(id: string): Tree[] {
  const field = `commit.${page.turn}`;
  return [
    text("Your uncommitted files are in the way of these changes. This commits every uncommitted file in your project folder that Git does not ignore, then accepts. Move a file Git ignores out of the folder yourself.", "muted"),
    el(
      { kind: "form", id: "commit", label: "Commit my files, then accept", submit: { id: `commit:${id}`, inputs: [field] } },
      el({ kind: "field", id: field, label: "Commit message for your files", value: "", multiline: false }),
    ),
  ];
}

async function changesPage(host: Host, project: string): Promise<Tree> {
  const all = await list(host, project, page.older);
  if (!all.ok) return failed("changes", all.refusal);
  const agents = all.value.items;
  const shown = agents.find((agent) => agent.id === page.picked) ?? agents[0];
  if (shown !== undefined && shown.id !== page.picked) pick(shown.id);
  const older = [
    ...(page.older > 0 ? [button("Newer agents", "newer")] : []),
    ...(all.value.more ? [button("Older agents", "older")] : []),
  ];
  return stack(
    heading("Changes"),
    row(button("Refresh", "refresh")),
    ...(page.problem === "" ? [] : [el({ kind: "notice", text: page.problem, tone: "danger" })]),
    ...(page.note === "" ? [] : [el({ kind: "notice", text: page.note, tone: "success" })]),
    ...(shown === undefined
      ? [
        el({ kind: "empty", text: "No changes yet" }),
        text("When an agent edits files, its changes wait here for you to review and accept.", "muted"),
      ]
      : [
        sets(agents, shown.id),
        ...(older.length > 0 ? [row(...older)] : []),
        await detail(host, shown, page.paging, page.shown, page.blocked === shown.id ? commitForm(shown.id) : []),
      ]),
  );
}

/** Draws a project's changes: one set per agent, the picked one with its files and actions.
 * Inputs: the bound host and the render input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.target.kind !== "project") return reply(el({ kind: "load_error", text: "No project is open." }));
  if (input.target.id !== page.project) {
    page.project = input.target.id;
    page.note = "";
    page.problem = "";
    page.blocked = "";
    page.older = 0;
    pick("");
  }
  return reply(await changesPage(host, page.project));
}

/** Records how a write ended and shows its sentence. Inputs: the result and the note a pass
 * shows. Output: whether it passed. */
function settled(result: Result<unknown>, note: string): boolean {
  page.problem = result.ok ? "" : words(result.refusal);
  page.note = result.ok ? note : "";
  return result.ok;
}

async function acceptChanges(host: Host, id: string): Promise<void> {
  if (page.shown.id !== id || page.shown.tree === "") {
    page.problem = "Read the changes, then accept them.";
    return;
  }
  const accepted = await accept(host, id, page.shown.tree);
  const code = !accepted.ok && "code" in accepted.refusal ? accepted.refusal.code : "";
  if (code === "agents_changes_moved") page.shown = unseen(id);
  page.blocked = code === "agents_your_files_in_the_way" ? id : "";
  if (settled(accepted, "") && accepted.ok) {
    page.note = `Accepted as commit ${accepted.value.commit.replace(/[^0-9a-f]/gu, "").slice(0, 8)}.`;
  }
}

/** Runs one press: pick a set, turn its file pages, accept, undo, discard, restore, update
 * from the branch, or commit the owner's files and accept. The shell confirms a discard and a
 * commit before they run. Inputs: the bound host and the action. Output: none. */
export async function act(
  host: Host, action: { readonly id: string; readonly inputs?: { readonly [id: string]: string } },
): Promise<void> {
  const [verb = "", ...parts] = action.id.split(":");
  const id = parts.join(":");
  if (verb === "pick") {
    pick(id);
    page.note = "";
    page.problem = "";
  } else if (verb === "part") {
    page.shown.after = Number(id);
    page.shown.moved = false;
  } else if (verb === "older" || verb === "newer") {
    page.older = Math.max(0, page.older + (verb === "older" ? 64 : -64));
  } else if (verb === "next") {
    page.paging = { after: Number(id), earlier: [...page.paging.earlier, page.paging.after] };
  } else if (verb === "previous") {
    page.paging = { after: page.paging.earlier.at(-1) ?? 0, earlier: page.paging.earlier.slice(0, -1) };
  } else if (verb === "refresh") page.problem = "";
  else if (verb === "accept") await acceptChanges(host, id);
  else if (verb === "discard") settled(await discard(host, id), "Discarded. You can restore these changes.");
  else if (verb === "restore") settled(await restore(host, id), "Restored. The changes are ready to review again.");
  else if (verb === "undo") settled(await undo(host, id), "Taken off your branch. The changes are kept.");
  else if (verb === "update") settled(await update(host, id), "Your branch is merged into the agent's copy.");
  else if (verb === "commit") {
    const message = action.inputs?.[`commit.${page.turn}`] ?? "";
    if (message.trim() === "") {
      page.problem = "Write a commit message for your files.";
      return;
    }
    if (settled(await commitOwnerFiles(host, page.project, message), "")) {
      page.turn += 1;
      await acceptChanges(host, id);
    }
  }
}
