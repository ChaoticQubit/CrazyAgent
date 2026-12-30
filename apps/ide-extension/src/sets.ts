import * as vscode from "vscode";
import { plain } from "./panel.js";
import type { Call } from "./session.js";
import { refusal } from "./words.js";

const POLL_MS = 5_000;
/** More pages than the files of one set can fill. */
const PAGES_MAX = 64;
const UNREACHABLE = "The changes come back when CrazyAgent is running again.";

/** One changed file of a set. */
export interface ChangedFile {
  path: string;
  /** Whether the host gives its text; a path that is no text has no name to ask by. */
  named: boolean;
  old_path: string | null;
  status: "added" | "deleted" | "renamed" | "modified";
  kind: "text" | "binary" | "link" | "submodule";
  marks: string[];
  /** What git names the file's content after the change by, none for a deleted one. */
  content: string | null;
  /** Whether that is what it held before, so that only its name or mode changed. */
  same: boolean;
}

/** The changes of one agent as the host last read them. */
interface Row {
  id: string;
  name: string;
  open: boolean;
  running: boolean;
  message: string;
  target: string;
  /** What names exactly these files, none while the host could not read them. */
  head: string | null;
  total: number;
  problem: "too_large" | "unread" | null;
}

/** A row with its files, which are missing until they were read at its head. */
export interface ChangeSet extends Row {
  files?: ChangedFile[];
}

/** The project's change sets, or the sentence that says why there are none to show. */
export interface Listing {
  sets: ChangeSet[];
  /** The folder that holds the agents' copies, each under its agent's id. */
  worktrees: string;
  more: boolean;
  /** Whether a set that is not listed is gone. */
  whole: boolean;
  /** Whether the host still reads what the list may lack. */
  reading: boolean;
  trouble?: string;
}

/** What the parts of the editor that show change sets share. */
export interface ChangeSets {
  listing(): Listing;
  onDidChange: vscode.Event<void>;
  /** Reads the list again; `anew` has the host look at every agent's files now. */
  refresh(anew?: boolean): Promise<void>;
  dispose(): void;
}

/** Every file of a set at the head the list named, none when the set moved on meanwhile. */
async function filesOf(call: Call, { id, head }: Row): Promise<ChangedFile[] | undefined> {
  const files: ChangedFile[] = [];
  let after: number | null = 0;
  for (let page = 0; after !== null; page += 1) {
    const reply = page < PAGES_MAX ? await call("ide.change_files", { id, head, after }) : undefined;
    if (reply?.kind !== "ok") return undefined;
    const data = reply.data as { files: ChangedFile[]; next: number | null };
    files.push(...data.files);
    after = data.next;
  }
  return files;
}

/**
 * Reads the project's change sets every five seconds, for all that shows them. The files of a
 * set are read again only when its head is another one, and listeners hear only of a list that
 * differs. Input: the way to the host. Output: the list, its event and the read.
 */
export function changeSets(call: Call): ChangeSets {
  const changed = new vscode.EventEmitter<void>();
  let listing: Listing = { sets: [], worktrees: "", more: false, whole: false, reading: true };
  let shown = "";
  let work: Promise<void> | undefined;
  let again = false;
  let look = false;

  const take = (next: Listing): void => {
    const text = JSON.stringify(next);
    if (text === shown) return;
    shown = text;
    listing = next;
    changed.fire();
  };

  const read = async (anew: boolean): Promise<void> => {
    const reply = await call("ide.changes", { anew });
    if (reply.kind !== "ok") {
      if (reply.code !== "ide_changes_too_many") take({ ...listing, sets: [], more: false, reading: false, trouble: refusal(reply.code) });
      return;
    }
    const { sets, worktrees, more, reading } = reply.data as Omit<Listing, "sets" | "whole"> & { sets: Row[] };
    const known = new Map(listing.sets.map((set) => [`${set.id} ${set.head}`, set.files]));
    const next: ChangeSet[] = [];
    for (const row of sets) {
      const readable = row.head !== null && row.problem === null;
      const files = readable ? (known.get(`${row.id} ${row.head}`) ?? (await filesOf(call, row))) : undefined;
      next.push({ ...row, name: plain(row.name) || row.id, target: plain(row.target), files });
    }
    take({ sets: next, worktrees, more, whole: !more && !reading, reading: reading && next.length === 0 });
  };

  const refresh = (anew = false): Promise<void> => {
    again = true;
    look ||= anew;
    work ??= (async () => {
      try {
        while (again) {
          const now = look;
          again = look = false;
          await read(now).catch(() => take({ ...listing, sets: [], more: false, reading: false, trouble: UNREACHABLE }));
        }
      } finally {
        work = undefined;
      }
    })();
    return work;
  };

  const timer = setInterval(() => void refresh(), POLL_MS);
  void refresh();
  return {
    listing: () => listing,
    onDidChange: changed.event,
    refresh,
    dispose: () => {
      clearInterval(timer);
      changed.dispose();
    },
  };
}
