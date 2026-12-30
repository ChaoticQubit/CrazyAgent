import * as vscode from "vscode";
import type { ChangedFile, ChangeSet } from "./sets.js";
import { AFTER, BEFORE, sideAt } from "./sides.js";

const OLD = "This diff is old. Newer changes are waiting.";
const KEPT = "crazyagent.read";
const SETS_MAX = 64;
const BYTES_MAX = 256 * 1024;

/** The files of a set as the owner read them, by path, and the head they are all of. */
interface Seen {
  head: string | null;
  files: Map<string, string>;
}

/** A set as it is kept: its id, the head read and its files by path, none of them past the size. */
type Kept = [string, string | null, [string, string][]];

/** What differs from what was read: files that can be opened, and paths that left the set. */
export interface Unread {
  files: ChangedFile[];
  gone: string[];
}

const mark = (file: ChangedFile): string =>
  JSON.stringify([file.status, file.old_path, file.kind, file.marks, file.content]);

const marked = (set: ChangeSet): Map<string, string> => new Map(set.files?.map((file) => [file.path, mark(file)]));

/** What differs between the files read and the files the set holds now. */
function differs(seen: Seen, set: ChangeSet): Unread {
  const now = marked(set);
  const files = set.files?.filter((file) => seen.files.get(file.path) !== now.get(file.path)) ?? [];
  return { files, gone: set.files === undefined ? [] : [...seen.files.keys()].filter((path) => !now.has(path)) };
}

function settle(seen: Seen, set: ChangeSet): void {
  const left = differs(seen, set);
  if (set.files !== undefined && left.files.length === 0 && left.gone.length === 0) seen.head = set.head;
}

/**
 * What is kept of the sets read, the one read last first, so that it takes a bounded room. A
 * set whose files no longer fit keeps its head, and all its files count as unread once it moves.
 */
function kept(held: Map<string, Seen>): Kept[] {
  let room = BYTES_MAX;
  return [...held].reverse().slice(0, SETS_MAX).map(([id, { head, files }]) => {
    const all = [...files];
    const size = Buffer.byteLength(JSON.stringify(all));
    if (size > room) return [id, head, []];
    room -= size;
    return [id, head, all];
  });
}

/**
 * Remembers at which head the owner opened each set's files, over a reload of the editor. A
 * set stays newer than that until every file that changed since was opened too. Input: the
 * workspace's state.
 */
export function readState(memento: vscode.Memento) {
  const held = new Map<string, Seen>(
    [...memento.get<Kept[]>(KEPT, [])].reverse().map(([id, head, files]) => [id, { head, files: new Map(files) }]),
  );
  const keep = (): void => void memento.update(KEPT, kept(held));
  return {
    /** Takes a file of a set as opened; the first one of a set takes the set as it is listed. */
    opened(set: ChangeSet, file: ChangedFile): void {
      const seen = held.get(set.id) ?? { head: set.head, files: marked(set) };
      if (seen.head !== set.head) {
        seen.files.set(file.path, mark(file));
        settle(seen, set);
      }
      held.delete(set.id);
      held.set(set.id, seen);
      keep();
    },
    newer(set: ChangeSet): boolean {
      const seen = held.get(set.id);
      return seen !== undefined && seen.head !== set.head;
    },
    unread(set: ChangeSet): Unread {
      const seen = held.get(set.id);
      return seen === undefined ? { files: [], gone: [] } : differs(seen, set);
    },
    /** Takes it that the owner was told which paths left the set. */
    told(set: ChangeSet, gone: string[]): void {
      const seen = held.get(set.id);
      if (seen === undefined) return;
      for (const path of gone) seen.files.delete(path);
      settle(seen, set);
      keep();
    },
    forget(id: string): void {
      if (held.delete(id)) keep();
    },
    /** Forgets every set but these. Input: the ids of the sets that are listed and open. */
    only(ids: ReadonlySet<string>): void {
      const gone = [...held.keys()].filter((id) => !ids.has(id));
      for (const id of gone) held.delete(id);
      if (gone.length > 0) keep();
    },
  };
}

/**
 * Runs what waits for documents once each of them was served. Output: takes note of a served
 * document, and takes what to run for documents.
 */
export function servedSides() {
  const served = new Set<string>();
  const waiting = new Map<string, { sides: string[]; run: () => void }>();
  const settleAll = (): void => {
    for (const [key, one] of waiting) {
      if (!one.sides.every((side) => served.has(side))) continue;
      waiting.delete(key);
      one.run();
    }
  };
  return {
    took(uri: vscode.Uri): void {
      served.add(uri.toString());
      settleAll();
    },
    when(uris: vscode.Uri[], run: () => void): void {
      const sides = uris.map((uri) => uri.toString());
      waiting.set(sides.join("\n"), { sides, run });
      settleAll();
    },
  };
}

/**
 * Says in every diff the owner opened that it is old, for as long as its set is listed at
 * another head. A diff whose document is closed or whose set is gone is no longer followed.
 * Inputs: none. Output: the side taken note of, the follower of the list, which is told
 * whether it is the whole list, and what to dispose.
 */
export function oldDiffs() {
  let control: vscode.CommentController | undefined;
  const sides = new Map<string, { uri: vscode.Uri; thread?: vscode.CommentThread }>();
  const drop = (key: string): void => {
    sides.get(key)?.thread?.dispose();
    sides.delete(key);
  };
  const closing = vscode.workspace.onDidCloseTextDocument((document) => drop(document.uri.toString()));
  return {
    add(uri: vscode.Uri): void {
      if (!sides.has(uri.toString())) sides.set(uri.toString(), { uri });
    },
    follow(sets: ChangeSet[], whole: boolean): void {
      for (const [key, side] of sides) {
        const of = sideAt(side.uri);
        const set = sets.find((one) => one.id === of?.id);
        if (set === undefined) {
          if (whole) drop(key);
          continue;
        }
        const paired =
          side.uri.scheme === BEFORE &&
          [...sides.values()].some(({ uri }) => uri.scheme === AFTER && uri.query === side.uri.query);
        const old = set.head !== of?.head && !paired;
        if (old && side.thread === undefined) {
          const note = { body: OLD, mode: vscode.CommentMode.Preview, author: { name: "CrazyAgent" } };
          control ??= vscode.comments.createCommentController("crazyagent.old", "CrazyAgent changes");
          side.thread = control.createCommentThread(side.uri, new vscode.Range(0, 0, 0, 0), [note]);
          side.thread.canReply = false;
          side.thread.collapsibleState = vscode.CommentThreadCollapsibleState.Expanded;
        } else if (!old && side.thread !== undefined) {
          side.thread.dispose();
          side.thread = undefined;
        }
      }
    },
    dispose: (): void => {
      closing.dispose();
      control?.dispose();
    },
  };
}
