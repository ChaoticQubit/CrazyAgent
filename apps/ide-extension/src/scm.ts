import * as vscode from "vscode";
import { plain, shownPath } from "./panel.js";
import { oldDiffs, readState, servedSides } from "./read.js";
import type { Call } from "./session.js";
import type { ChangedFile, ChangeSet, ChangeSets } from "./sets.js";
import { AFTER, BEFORE, sideDocuments, sideOf } from "./sides.js";
import { refusal } from "./words.js";

const MESSAGE_BYTES_MAX = 4096;
const INVALID =
  "Write a commit message of up to 4096 bytes that has no hidden characters and does not start with a dash.";
const PAGE = "Open Changes";
const DISCARD = "Discard";
const OPEN_THEM = "Open Them";
const NAMED_MAX = 5;
const OPENED_MAX = 20;
const UNSURE = "CrazyAgent has not answered. The list shows what became of it once CrazyAgent does.";
const GONE = "These changes are no longer listed as they were shown. Look at the list again.";
const CURRENT = "This opens the agent's current file. Accept takes the version CrazyAgent read.";

/** The refusals after which the owner has a choice only the Changes page offers. */
const PAGE_CODES: ReadonlySet<string> = new Set([
  "agents_accept_conflict",
  "agents_changes_too_large",
  "agents_files_set_aside",
  "agents_ignored_files_not_kept",
  "agents_project_left_changed",
  "agents_your_files_in_the_way",
  "ide_change_unread",
]);

const STATUS = {
  added: ["Added", "diff-added"],
  deleted: ["Deleted", "diff-removed"],
  modified: ["Modified", "diff-modified"],
  renamed: ["Renamed", "diff-renamed"],
} as const;

const KINDS = { text: "", binary: "Binary", link: "Symlink", submodule: "Submodule commit" } as const;

const MARKS: Readonly<Record<string, string>> = {
  program: "Can run as a program",
  mode: "File mode changed",
  attributes: ".gitattributes",
  modules: ".gitmodules",
  settings: "IDE settings",
  encoding: "Not UTF-8, so changed bytes can look the same",
  endings: "Line endings changed, which looks the same",
  bom: "Byte order mark changed, which looks the same",
};

/** What the Accept prompt says of a set's files, each with the files it holds for. */
const TOLD: readonly (readonly [string, (file: ChangedFile) => boolean])[] = [
  ["Can run as a program", (file) => file.marks.includes("program")],
  ["No longer runs as a program", (file) => file.marks.includes("mode") && !file.marks.includes("program")],
  ["Symlink", (file) => file.kind === "link"],
  ["Submodule", (file) => file.kind === "submodule"],
  ["Changes .gitattributes", (file) => file.marks.includes("attributes")],
  ["Changes .gitmodules", (file) => file.marks.includes("modules")],
  ["IDE settings", (file) => file.marks.includes("settings")],
  ["Line endings changed", (file) => file.marks.includes("endings")],
  ["Byte order mark changed", (file) => file.marks.includes("bom")],
  ["Not UTF-8", (file) => file.marks.includes("encoding")],
];
const TOLD_MAX = 3;

/** What the files of a set are beyond their lines, in words. */
function told(files: ChangedFile[]): string {
  return TOLD.map(([words, holds]) => {
    const held = files.filter(holds);
    const rest = held.length > TOLD_MAX ? ` and ${held.length - TOLD_MAX} more` : "";
    const names = held.slice(0, TOLD_MAX).map((file) => plain(shownPath(file.path))).join(", ");
    return held.length === 0 ? "" : ` ${words}: ${names}${rest}.`;
  }).join("");
}

/** Why a changed file has no diff to open, none for one that has. */
function withoutText(set: ChangeSet, file: ChangedFile): string | undefined {
  if (!file.named) return "The name of this file is not UTF-8, so it cannot be opened here.";
  if (file.kind === "submodule") {
    if (file.status === "added") return "This is a submodule that the change adds, so there is no text to show.";
    if (file.status === "deleted") return "This is a submodule that the change removes, so there is no text to show.";
    return "This is a submodule. The change points it at another commit, so there is no text to show.";
  }
  if (file.same && file.old_path === null && file.marks.includes("mode")) {
    const now = file.marks.includes("program") ? "can now" : "can no longer";
    return `Only the file mode changed: ${plain(shownPath(file.path))} ${now} run as a program.`;
  }
  const gone = file.kind === "binary" && (file.status === "deleted" || !set.open);
  return gone ? "This is a binary file, so there is no text to show." : undefined;
}

/** The marks of a file whose two sides can look equal though they are not. */
const UNSEEN: readonly string[] = ["encoding", "endings", "bom"];

/** What the owner can do with a set in Source Control: the group's state in the menus. */
function stateOf(set: ChangeSet): "open" | "large" | "unread" | "aside" {
  if (!set.open) return "aside";
  if (set.problem === "too_large") return "large";
  return set.files === undefined ? "unread" : "open";
}

function labelOf(set: ChangeSet): string {
  if (set.problem === "too_large") return `${set.name} (too large to show here)`;
  if (set.problem === "unread") return `${set.name} (CrazyAgent couldn't read these changes)`;
  if (set.files === undefined) return `${set.name} (reading the files)`;
  if (!set.open) return `${set.name} (discarded, can be restored)`;
  return set.running ? `${set.name} (still working)` : set.name;
}

function tooltip(file: ChangedFile): string {
  const status = file.old_path === null ? STATUS[file.status][0] : `Renamed from ${shownPath(file.old_path)}`;
  const kind = KINDS[file.kind];
  const current = file.kind === "binary" && file.status !== "deleted" ? CURRENT : "";
  return [status, kind, ...file.marks.map((mark) => MARKS[mark] ?? ""), current].filter(Boolean).join("\n");
}

/** Whether a typed commit message can be sent; the host judges it again. */
function problem(text: string): string | undefined {
  const fits = text.trim() !== "" && Buffer.byteLength(text) <= MESSAGE_BYTES_MAX;
  return fits && !text.startsWith("-") && !/[^\P{Cc}\n\t]/u.test(text) ? undefined : INVALID;
}

/**
 * Lists the agents' change sets in Source Control, one group for each, with the diff of every
 * file and Accept, Discard and Restore. A choice that only the Changes page offers is a button
 * that opens it, and a file counts as read once its documents are served. Inputs: the way to
 * the host, the change sets and the workspace's state. Output: what to dispose.
 */
export function sourceControl(call: Call, sets: ChangeSets, state: vscode.Memento): vscode.Disposable[] {
  const control = vscode.scm.createSourceControl("crazyagent", "CrazyAgent changes");
  control.inputBox.visible = false;
  let groups: vscode.SourceControlResourceGroup[] = [];
  let shown = new Map<string, ChangeSet>();
  const busy = new Set<string>();
  const read = readState(state);
  const old = oldDiffs();
  const served = servedSides();
  const ours = new Set<string>();

  const row = (set: ChangeSet, file: ChangedFile): vscode.SourceControlResourceState => ({
    resourceUri: vscode.Uri.file(`${sets.listing().worktrees}/${set.id}/${shownPath(file.path)}`),
    command: { command: "crazyagent.changes.file", title: "Open", arguments: [set.id, set.head, file.path] },
    decorations: {
      strikeThrough: file.status === "deleted",
      tooltip: tooltip(file),
      iconPath: new vscode.ThemeIcon(STATUS[file.status][1]),
    },
  });

  const follow = (): void => {
    const { sets: all, whole, trouble } = sets.listing();
    old.follow(all, whole && trouble === undefined);
  };

  const draw = (): void => {
    const { sets: all, more, whole, trouble } = sets.listing();
    follow();
    if (whole && trouble === undefined) read.only(new Set(all.map((set) => set.id)));
    for (const set of all) if (!set.open) read.forget(set.id);
    const label = (set: ChangeSet): string => {
      if (stateOf(set) !== "open" || !read.newer(set)) return labelOf(set);
      return `${set.name} (${set.running ? "still working, " : ""}newer changes are waiting)`;
    };
    const lines = all.map((set) => ({ id: `set:${set.id}`, label: label(set), set }));
    const notes = [
      ...(trouble === undefined ? [] : [{ id: "trouble", label: trouble, set: undefined }]),
      ...(more ? [{ id: "more", label: "More changes are on the Changes page", set: undefined }] : []),
    ];
    const wanted = [...lines, ...notes];
    if (wanted.map(({ id }) => id).join(" ") !== groups.map(({ id }) => id).join(" ")) {
      for (const group of groups) group.dispose();
      groups = wanted.map(({ id, label }) => control.createResourceGroup(id, label));
    }
    shown = new Map(lines.map(({ id, set }) => [id, set]));
    for (const [at, { label, set }] of wanted.entries()) {
      groups[at].label = label;
      groups[at].contextValue = set && stateOf(set);
      groups[at].resourceStates = set?.files?.map((file) => row(set, file)) ?? [];
    }
    control.count = all.reduce((count, set) => count + (set.open ? set.total : 0), 0);
  };

  /** Opens the Changes page. Output: whether it was opened. */
  const openPage = async (): Promise<boolean> => {
    const reply = await call("ide.open_changes", {}).catch(() => undefined);
    if (reply?.kind === "ok") return true;
    const line = reply === undefined ? UNSURE : refusal(reply.code);
    await vscode.window.showWarningMessage(line);
    return false;
  };

  const refused = async (code: string): Promise<void> => {
    const { showWarningMessage } = vscode.window;
    if (!PAGE_CODES.has(code)) await showWarningMessage(refusal(code));
    else if ((await showWarningMessage(refusal(code), PAGE)) === PAGE) await openPage();
  };

  /** Runs one decision about a set at a time, reads the list again and says what came of it. */
  const decide = async (set: ChangeSet, name: string, args: object, done: (data: unknown) => string): Promise<void> => {
    if (busy.has(set.id)) return;
    busy.add(set.id);
    let reply;
    try {
      reply = await call(name, { id: set.id, ...args }).catch(() => undefined);
    } finally {
      busy.delete(set.id);
    }
    void sets.refresh(true);
    if (reply === undefined) await vscode.window.showWarningMessage(UNSURE);
    else if (reply.kind !== "ok") await refused(reply.code);
    else await vscode.window.showInformationMessage(done(reply.data));
  };

  const latest = (set: ChangeSet): ChangeSet => sets.listing().sets.find((one) => one.id === set.id) ?? set;

  /** Whether the set changed since its files were opened; it then says what changed. */
  const changed = async (set: ChangeSet, outcome: string): Promise<boolean> => {
    if (!read.newer(set)) return false;
    const { files, gone } = read.unread(set);
    const name = (path: string): string => plain(shownPath(path));
    const names = [...files.map((file) => name(file.path)), ...gone.map((path) => `${name(path)} (no longer changed)`)];
    const rest = names.length > NAMED_MAX ? ` and ${names.length - NAMED_MAX} more` : "";
    const list = names.length === 0 ? "" : ` Changed since you read them: ${names.slice(0, NAMED_MAX).join(", ")}${rest}.`;
    const button = set.files === undefined || files.length > OPENED_MAX ? PAGE : OPEN_THEM;
    const line = `Newer changes of ${set.name} are waiting. ${outcome}${list}`;
    const chosen = await vscode.window.showWarningMessage(line, button);
    if (chosen === PAGE) {
      if (await openPage()) read.forget(set.id);
    } else if (chosen === OPEN_THEM) {
      read.told(set, gone.slice(0, Math.max(0, NAMED_MAX - files.length)));
      for (const file of files) await openFile(set.id, set.head, file.path, { preview: false });
    }
    draw();
    return true;
  };

  const accept = async (set: ChangeSet): Promise<void> => {
    if (await changed(set, "Nothing was accepted.")) return;
    const stops = set.running ? " The agent stops." : "";
    const message = await vscode.window.showInputBox({
      title: `Accept ${set.name}`,
      prompt: `Commit message. CrazyAgent puts these changes on ${set.target}.${stops}${told(set.files ?? [])}`,
      value: set.message,
      ignoreFocusOut: true,
      validateInput: problem,
    });
    if (message === undefined || problem(message) || (await changed(latest(set), "Nothing was accepted."))) return;
    await decide(set, "ide.accept", { head: set.head, message }, (data) => {
      const { commit, branch } = data as { commit: string; branch: string };
      read.forget(set.id);
      return `Accepted as ${commit.replace(/[^0-9a-f]/gu, "").slice(0, 7)} on ${plain(branch)}.`;
    });
  };

  const discard = async (set: ChangeSet): Promise<void> => {
    if (await changed(set, "Nothing was discarded.")) return;
    const detail = `You can restore them.${set.running ? " The agent stops." : ""}`;
    const asked = `Discard the changes of ${set.name}?`;
    if ((await vscode.window.showWarningMessage(asked, { modal: true, detail }, DISCARD)) !== DISCARD) return;
    if (await changed(latest(set), "Nothing was discarded.")) return;
    await decide(set, "ide.discard", { head: set.head }, () => {
      read.forget(set.id);
      return "Discarded. You can restore these changes.";
    });
  };

  const restore = (set: ChangeSet): Promise<void> =>
    decide(set, "ide.restore", {}, () => {
      read.forget(set.id);
      return "Restored. The changes are ready to review again.";
    });

  /** Opens a file of a set. Inputs: the set, its head and the file as listed, then how to show
   * it: the editor's options, or what Source Control adds to a press, whether the focus stays. */
  const openFile = async (id: string, head: string | null, path: string, ...asked: (object | boolean)[]): Promise<void> => {
    const how = asked.map((one) => (typeof one === "boolean" ? { preserveFocus: one } : one));
    const set = sets.listing().sets.find((one) => one.id === id && one.head === head);
    const file = set?.files?.find((one) => one.path === path);
    const { executeCommand } = vscode.commands;
    if (set === undefined || file === undefined) {
      await vscode.window.showInformationMessage(GONE);
      return;
    }
    const take = (): void => {
      read.opened(set, file);
      draw();
    };
    const openSides = async (run: string, sides: vscode.Uri[], ...rest: unknown[]): Promise<void> => {
      for (const side of sides) ours.add(side.toString());
      old.add(sides[sides.length - 1]);
      served.when(sides, take);
      await executeCommand(run, ...sides, ...rest, ...how);
    };
    const why = withoutText(set, file);
    if (why !== undefined || file.kind === "binary") take();
    if (why !== undefined) {
      void vscode.window.showInformationMessage(why);
    } else if (file.kind === "binary") {
      await executeCommand("vscode.open", vscode.Uri.file(`${sets.listing().worktrees}/${id}/${path}`), ...how);
    } else if (file.status === "deleted" || file.status === "added") {
      await openSides("vscode.open", [sideOf(file.status === "added" ? AFTER : BEFORE, set, file)]);
    } else {
      const unseen = file.marks.filter((mark) => UNSEEN.includes(mark)).map((mark) => ` - ${MARKS[mark]}`);
      const title = `${shownPath(path)} (${set.name})${unseen.join("")}`;
      await openSides("vscode.diff", [sideOf(BEFORE, set, file), sideOf(AFTER, set, file)], title);
    }
  };

  const onSet = (name: string, states: string[], act: (set: ChangeSet) => Promise<void>): vscode.Disposable =>
    vscode.commands.registerCommand(name, async (group?: { id: string }) => {
      const set = group && shown.get(group.id);
      if (set && states.includes(stateOf(set))) await act(set);
    });

  draw();
  const restored = (uri: vscode.Uri): void => {
    if (ours.has(uri.toString())) return;
    old.add(uri);
    follow();
  };
  const documents = sideDocuments(call, restored, served.took);
  return [
    control,
    old,
    ...documents,
    sets.onDidChange(draw),
    onSet("crazyagent.changes.accept", ["open"], accept),
    onSet("crazyagent.changes.discard", ["open", "large"], discard),
    onSet("crazyagent.changes.restore", ["aside"], restore),
    vscode.commands.registerCommand("crazyagent.changes.refresh", () => sets.refresh(true)),
    vscode.commands.registerCommand("crazyagent.changes.page", openPage),
    vscode.commands.registerCommand("crazyagent.changes.file", openFile),
  ];
}
