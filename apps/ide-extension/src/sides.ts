import * as vscode from "vscode";
import { shownPath } from "./panel.js";
import type { Call } from "./session.js";
import type { ChangedFile, ChangeSet } from "./sets.js";
import { refusal } from "./words.js";

/** The two sides of a change, each a scheme of read-only documents. */
export const BEFORE = "crazyagent-before";
export const AFTER = "crazyagent-after";
const SIDES = [[BEFORE, "before"], [AFTER, "after"]] as const;
/** More pages than the longest text the host gives can fill. */
const PAGES_MAX = 512;
const UNREACHABLE = "CrazyAgent is not reachable.";

/** What a side's document is of. */
export interface Side {
  id: string;
  head: string;
  path: string;
}

/**
 * The document of one side of a changed file. Its path is only for showing; the query names
 * the file. Inputs: the side, the set at its head and the file. Output: the address.
 */
export function sideOf(scheme: typeof BEFORE | typeof AFTER, set: ChangeSet, file: ChangedFile): vscode.Uri {
  const path = scheme === BEFORE ? (file.old_path ?? file.path) : file.path;
  const query = JSON.stringify([set.id, set.head, file.path]);
  return vscode.Uri.from({ scheme, path: `/${shownPath(path)}`, query });
}

/** Reads back what [`sideOf`] put into an address, none for any other. */
export function sideAt(uri: vscode.Uri): Side | undefined {
  if (uri.scheme !== BEFORE && uri.scheme !== AFTER) return undefined;
  try {
    const parts: unknown = JSON.parse(uri.query);
    if (!Array.isArray(parts) || parts.length !== 3 || !parts.every((part) => typeof part === "string")) return undefined;
    const [id, head, path] = parts as string[];
    return { id, head, path };
  } catch {
    return undefined;
  }
}

async function textOf(call: Call, side: string, of: Side): Promise<string> {
  let text = "";
  let page: number | null = 0;
  while (page !== null) {
    const reply = await call("ide.change_text", { ...of, side, page }).catch(() => undefined);
    if (reply === undefined) throw new Error(UNREACHABLE);
    if (reply.kind !== "ok") throw new Error(refusal(reply.code));
    const data = reply.data as { text: string; next: number | null };
    text += data.text;
    page = data.next;
    if (page !== null && page >= PAGES_MAX) throw new Error(refusal("ide_change_unread"));
  }
  return text;
}

/**
 * Serves the sides of changed files as documents nobody can write, with the text the host
 * keeps for the head they name. Inputs: the way to the host, and what is told of a document
 * when it is asked for and once its whole text is given. Output: what to dispose.
 */
export function sideDocuments(
  call: Call,
  asked: (uri: vscode.Uri) => void,
  served: (uri: vscode.Uri) => void,
): vscode.Disposable[] {
  return SIDES.map(([scheme, side]) =>
    vscode.workspace.registerTextDocumentContentProvider(scheme, {
      provideTextDocumentContent: (uri) => {
        const of = sideAt(uri);
        if (of === undefined) throw new Error(refusal("ide_change_unknown"));
        asked(uri);
        return textOf(call, side, of).then((text) => {
          served(uri);
          return text;
        });
      },
    }));
}
