import { button, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { add, approve, dropFolder, importFolder, notes, place, previewFolder, remove, saveSettings, settings } from "../../../../crates/sdk/ts/src/generated/memory.ts";
import type { Note, NotePage } from "../../../../crates/sdk/ts/src/generated/memory.ts";
import { list as projects } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { Host, Refusal, Result } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { bytes } from "../../context-ui/src/text.ts";
import { underSections } from "../../project-ui/src/sections.ts";
import { choice, formTree, offered } from "./forms.ts";
import { foundCard, PICK_SENTENCES, uncopied } from "./import.ts";
import type { Form } from "./forms.ts";
import { groups, shown } from "./notes.ts";
import { chosen, settingsCard } from "./settings.ts";

const KINDS = ["memory.MemoryChanged"];
const NAME_PAGE = 32;
const NAME_PAGES = 16;
const SEARCH_BYTES_MAX = 100;
const SENTENCES: Readonly<Record<string, string>> = {
  memory_note_blank: "Write the note first.",
  memory_note_too_long: "A note can be up to 2,000 bytes. Shorten it or split it.",
  memory_note_hidden: "Take out hidden characters. Agents get a note exactly as written.",
  memory_duplicate: "You already have this note there.",
  memory_full: "There is no room for more: 200 notes in one place, 2,000 in all. Delete some first.",
  memory_note_missing: "This note was deleted.",
  memory_note_changed: "This note changed since you saw it. Read it again.",
  plugin_off: "Memory is turned off under App plugins.",
  ...PICK_SENTENCES,
};

let here: string | null = null;
let names: ReadonlyMap<string, string> = new Map();
let drawn: readonly Note[] = [];
let form: Form | null = null;
const left: string[] = [];
let deleting: string | null = null;
let search = "";
let after: string | null = null;
let next: string | null = null;
let problem = "";

const UNREAD = "Couldn't read your projects. Try again.";
/** Names a project could share with a heading of the notes. */
const HEADINGS = new Set(["Waiting for you", "Every project", "This project"]);

/** The names of the projects as headings and lists show them, or null when they can't be
 * read. */
async function projectNames(host: Host): Promise<ReadonlyMap<string, string> | null> {
  const found = new Map<string, string>();
  let from: string | null = null;
  for (let page = 0; page < NAME_PAGES; page += 1) {
    const read = await projects(host, from, NAME_PAGE);
    if (!read.ok) return null;
    for (const each of read.value.items) found.set(each.id, HEADINGS.has(each.name) ? `Project: ${each.name}` : each.name);
    const last = read.value.items.at(-1);
    if (!read.value.more || last === undefined) break;
    from = last.id;
  }
  return found;
}

function deletion(id: string): Tree {
  return el(
    { kind: "dialog", title: "Delete this note?", close: "delete-no" },
    text("Agents stop getting it from their next start."),
    row(button("Cancel", "delete-no"), button("Delete", `remove:${id}`, [], { look: "danger" })),
  );
}

const searching = (): Tree => stack(
  el(
    { kind: "form", id: "find", label: "Search", submit: { id: "search", inputs: ["q"] } },
    el({ kind: "field", id: "q", multiline: false, label: "Search notes", value: search }),
  ),
  ...(search === "" ? [] : [row(button("Show all", "all", [], { look: "quiet" }))]),
);

function listed(page: NotePage): Tree[] {
  if (page.notes.length > 0) return groups(page.notes, here, names);
  if (search !== "") return [el({ kind: "empty", text: "No note matches." })];
  return form === null ? [el({ kind: "empty", text: "A note is something you want your agents to know." })] : [];
}

function overflow(count: number): Tree[] {
  if (count === 0) return [];
  const which = count === 1 ? "1 note doesn't" : `${count} notes don't`;
  return [el({ kind: "notice", text: `${which} fit. An agent gets at most 24 notes and 12 KB, project notes first.`, tone: "warning" })];
}

/** Takes the page to another project, leaving behind what was open or searched for. The next
 * press throws a picked copy away, since drawing may write nothing. */
function turnTo(project: string | null): void {
  if (project === here) return;
  if (form?.kind === "found") left.push(form.folder);
  here = project;
  form = null;
  deleting = null;
  search = "";
  after = null;
  problem = "";
}

/** Draws the owner's notes, all of them in Settings and one project's and every project's on
 * that project's settings. Inputs: the bound host and the page asked for. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  turnTo(input.target.kind === "project" ? input.target.id : null);
  const paged = (tree: Tree): RenderReply => reply(underSections(input, "settings-memory", tree), KINDS);
  const read = await notes(host, here, search === "" ? null : search, after);
  const top = [heading("Memory"), text("New agents start with as many saved notes as fit, and can search the rest.", "muted")];
  if (!read.ok) {
    return paged(stack(...top, el({ kind: "load_error", text: "Couldn't load your notes." }), row(button("Try again", "retry"))));
  }
  const known = await projectNames(host);
  names = known ?? new Map();
  drawn = read.value.notes;
  if (known === null && (form?.kind === "move" || form?.kind === "from")) form = null;
  next = read.value.next;
  const wrong = problem !== "" ? problem : known === null ? UNREAD : "";
  const said = wrong === "" ? [] : [el({ kind: "notice", text: wrong, tone: "danger" })];
  if (form?.kind === "found") return paged(stack(...top, foundCard(form.found, form.unread, said)));
  const opening = form === null
    ? [...said, row(
      button("Add a note", "add", [], { icon: "plus" }),
      ...(here === null && names.size === 0 ? [] : [button("Import a folder", "import", [], { look: "quiet" })]),
    )]
    : [formTree(form, offered(here, names), said)];
  const turning = [
    ...(after === null ? [] : [button("Back to the first", "first", [], { look: "quiet" })]),
    ...(next === null ? [] : [button("Show older", "older")]),
  ];
  const kept = here === null ? await settings(host) : null;
  return paged(stack(
    ...top,
    ...opening,
    ...(drawn.length > 0 || search !== "" ? [searching()] : []),
    ...overflow(read.value.left_out),
    ...listed(read.value),
    ...(turning.length === 0 ? [] : [row(...turning)]),
    ...(kept?.ok === true ? [settingsCard(kept.value)] : []),
    ...(deleting === null ? [] : [deletion(deleting)]),
  ));
}

function report(done: Result<null>): boolean {
  if (!done.ok) problem = sentence(done.refusal);
  return done.ok;
}

function sentence(refusal: Refusal): string {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return SENTENCES[code] ?? "That did not work. Try again.";
}

/** The place a list sent back, as the projects stand now. Inputs: the bound host and the
 * choice. Output: the project, null for every project, undefined for one that is gone. */
async function placed(host: Host, sent: string): Promise<string | null | undefined> {
  const known = await projectNames(host);
  if (known === null) {
    problem = UNREAD;
    return undefined;
  }
  names = known;
  const found = offered(here, names).find(([, project]) => choice(project) === sent);
  if (found === undefined || (found[1] !== null && !names.has(found[1]))) {
    problem = "That project is gone. Pick another place.";
    return undefined;
  }
  return found[1];
}

/** Has the owner pick a folder and shows what it would add to a project. Inputs: the bound
 * host and the project. Output: none. */
async function picking(host: Host, project: string): Promise<void> {
  const answer = await host.call("owner.keep_folder", { for: "notes" });
  if (!("ok" in answer)) {
    const refusal = answer.refused;
    if (!("code" in refusal) || refusal.code !== "owner_declined") problem = sentence(refusal);
    return;
  }
  const { folder, left_out: named, left_out_count: count } = (answer.ok ?? {}) as Readonly<Record<string, unknown>>;
  if (typeof folder !== "string") {
    problem = "That did not work. Try again.";
    return;
  }
  const seen = await previewFolder(host, project, folder);
  if (!seen.ok) {
    problem = sentence(seen.refusal);
    await dropFolder(host, folder);
  } else form = { kind: "found", project, folder, found: seen.value, unread: uncopied(named, count) };
}

async function importing(host: Host, id: string, inputs: Readonly<Record<string, string>>): Promise<void> {
  if (id === "import") {
    if (here === null) form = { kind: "from" };
    else await picking(host, here);
  }
  if (id === "import-pick" && form?.kind === "from") {
    const project = await placed(host, inputs["place"] ?? "");
    if (typeof project === "string") await picking(host, project);
  }
  if (id === "import-go" && form?.kind === "found" && report(await importFolder(host, form.project, form.folder))) form = null;
}

async function saving(host: Host, open: Form, inputs: Readonly<Record<string, string>>): Promise<void> {
  if (open.kind !== "add" && open.kind !== "edit") return;
  const words = inputs["note"] ?? "";
  if (open.kind === "edit") {
    form = { ...open, typed: words };
    if (report(await approve(host, open.id, open.stored, words))) form = null;
    return;
  }
  const picked = inputs["place"] ?? "";
  form = { ...open, typed: words, picked };
  const project = await placed(host, picked);
  if (project !== undefined && report(await add(host, project, words))) form = null;
}

function searchFor(words: string): void {
  if (bytes(words) > SEARCH_BYTES_MAX) {
    problem = "Search with fewer words.";
    return;
  }
  search = words;
  after = null;
}

/** Carries out one action of the page. Inputs: the bound host, the action id and the form's
 * inputs. Output: none. */
export async function act(host: Host, press: { readonly id: string; readonly inputs?: Readonly<Record<string, string>> }): Promise<void> {
  const inputs = press.inputs ?? {};
  const [verb, id = "", where = ""] = press.id.split(":");
  problem = "";
  for (const folder of left.splice(0)) await dropFolder(host, folder);
  if (verb === "add") form = { kind: "add", typed: "", picked: "" };
  if (verb === "cancel") {
    if (form?.kind === "found") await dropFolder(host, form.folder);
    form = null;
  }
  if (verb.startsWith("import")) await importing(host, verb, inputs);
  if (verb === "move") form = { kind: "move", id };
  if (verb === "edit") {
    const note = drawn.find((each) => each.id === id);
    if (note !== undefined) form = { kind: "edit", id, stored: note.text, typed: shown(note.text) };
  }
  if (verb === "save" && form !== null) await saving(host, form, inputs);
  if (verb === "approve") {
    const note = drawn.find((each) => each.id === id);
    if (note !== undefined) report(await approve(host, id, note.text, null));
  }
  if (verb === "place") report(await place(host, id, where === "here" ? here : null));
  if (verb === "moved" && form?.kind === "move") {
    const project = await placed(host, inputs["place"] ?? "");
    if (project !== undefined && report(await place(host, form.id, project))) form = null;
  }
  if (verb === "keep") report(await saveSettings(host, chosen(inputs)));
  if (verb === "delete") deleting = id;
  if (verb === "delete-no") deleting = null;
  if (verb === "remove") {
    deleting = null;
    report(await remove(host, id));
  }
  if (verb === "search") searchFor((inputs["q"] ?? "").trim());
  if (verb === "all") {
    search = "";
    after = null;
  }
  if (verb === "older") after = next;
  if (verb === "first") after = null;
}
