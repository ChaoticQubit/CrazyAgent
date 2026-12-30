import * as vscode from "vscode";
import type { ChangedFile, ChangeSet } from "./sets.js";
import { sideAt } from "./sides.js";

const OLD = "This diff is old. Newer changes are waiting.";

/** The files of a set as the owner read them, by path, and the head they are all of. */
interface Seen {
  head: string | null;
  files: Map<string, string>;
}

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
 * Remembers at which head the owner opened each set's files. A set stays newer than that
 * until every file that changed since was opened too.
 */
export function readState() {
  const held = new Map<string, Seen>();
  return {
    /** Takes a file of a set as opened; the first one of a set takes the set as it is listed. */
    opened(set: ChangeSet, file: ChangedFile): void {
      const seen = held.get(set.id);
      if (seen === undefined) held.set(set.id, { head: set.head, files: marked(set) });
      else if (seen.head !== set.head) {
        seen.files.set(file.path, mark(file));
        settle(seen, set);
      }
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
    },
    forget(id: string): void {
      held.delete(id);
    },
  };
}

/**
 * Says in every diff the owner opened that it is old, for as long as its set is listed at
 * another head. Inputs: none. Output: the side taken note of, the follower of the list and
 * what to dispose.
 */
export function oldDiffs() {
  let control: vscode.CommentController | undefined;
  const sides = new Map<string, { uri: vscode.Uri; thread?: vscode.CommentThread }>();
  return {
    add(uri: vscode.Uri): void {
      if (!sides.has(uri.toString())) sides.set(uri.toString(), { uri });
    },
    follow(sets: ChangeSet[]): void {
      for (const side of sides.values()) {
        const of = sideAt(side.uri);
        const old = sets.some((set) => set.id === of?.id && set.head !== of.head);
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
    dispose: (): void => control?.dispose(),
  };
}
