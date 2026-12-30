import * as vscode from "vscode";
import type { Call } from "./session.js";
import type { ChangedFile, ChangeSet, ChangeSets, Listing } from "./sets.js";
import { AFTER, sideAt } from "./sides.js";
import { refusal } from "./words.js";

const ID = "crazyagent.comments";
const TEXT_BYTES_MAX = 2048;
const TOO_LONG = "Not sent. Write a comment of up to 2048 bytes.";
const UNSURE = "CrazyAgent could not confirm the agent got this comment. Check its terminal before you send it again.";

/** The set and the changed file a document shows as they are after the change, for a file of
 * an open set that is not deleted. Inputs: the document's address and the list. */
function placed(uri: vscode.Uri, { sets, worktrees }: Listing): { set: ChangeSet; file: ChangedFile } | undefined {
  let id: string | undefined;
  let path: string | undefined;
  let head: string | undefined;
  if (uri.scheme === AFTER) {
    ({ id, path, head } = sideAt(uri) ?? {});
  } else if (uri.scheme === "file" && worktrees !== "" && uri.path.startsWith(`${worktrees}/`)) {
    const inside = uri.path.slice(worktrees.length + 1);
    const cut = inside.indexOf("/");
    [id, path] = [inside.slice(0, cut), inside.slice(cut + 1)];
  }
  const set = sets.find((one) => one.id === id && one.open && (head === undefined || one.head === head));
  const file = set?.files?.find((one) => one.path === path);
  if (set === undefined || file === undefined || !file.named) return undefined;
  return file.kind === "text" && file.status !== "deleted" ? { set, file } : undefined;
}

/**
 * Lets the owner comment on a line of an agent's changes, in the diff's changed side or in
 * the agent's own file. A comment goes to the agent with its file and line; one that did not
 * go stays in its place to be sent again. Inputs: the way to the host and the change sets.
 * Output: what to dispose.
 */
export function changeComments(call: Call, sets: ChangeSets): vscode.Disposable[] {
  const control = vscode.comments.createCommentController(ID, "Comment for the agent");
  control.options = { prompt: "Comment for the agent", placeHolder: "The agent reads it with the file and the line" };
  control.commentingRangeProvider = {
    provideCommentingRanges: (document) =>
      placed(document.uri, sets.listing()) ? [new vscode.Range(0, 0, Math.max(document.lineCount - 1, 0), 0)] : [],
  };
  const threads = new Map<vscode.CommentThread, string>();
  const sending = new WeakSet<vscode.CommentThread>();

  const show = (thread: vscode.CommentThread, text: string, sent: boolean): void => {
    const body = new vscode.MarkdownString();
    body.appendText(text);
    const label = sent ? "Sent" : "Not sent";
    thread.comments = [{ body, mode: vscode.CommentMode.Preview, author: { name: "You" }, label }];
    thread.canReply = !sent;
  };

  const send = async ({ thread, text }: vscode.CommentReply): Promise<void> => {
    if (sending.has(thread)) return;
    const { showInformationMessage, showWarningMessage } = vscode.window;
    const at = placed(thread.uri, sets.listing());
    const line = (thread.range?.start.line ?? 0) + 1;
    if (text.trim() === "" || Buffer.byteLength(text) > TEXT_BYTES_MAX || at === undefined) {
      if (text.trim() !== "") show(thread, text, false);
      await showWarningMessage(at === undefined ? `Not sent. ${refusal("ide_changes_moved")}` : TOO_LONG);
      return;
    }
    threads.set(thread, at.set.id);
    sending.add(thread);
    const reply = await call("ide.change_comment", { id: at.set.id, path: at.file.path, line, text }).catch(() => undefined);
    sending.delete(thread);
    show(thread, text, reply?.kind === "ok");
    if (reply?.kind === "ok") await showInformationMessage(`Sent to ${at.set.name} with its file and line.`);
    else if (reply === undefined || reply.code === "agents_message_unconfirmed") await showWarningMessage(UNSURE);
    else await showWarningMessage(`Not sent. ${refusal(reply.code)}`);
  };

  const follow = (): void => {
    const { sets: all, trouble } = sets.listing();
    if (trouble !== undefined) return;
    const open = new Set(all.filter((set) => set.open).map((set) => set.id));
    for (const [thread, id] of threads) {
      if (open.has(id)) continue;
      thread.dispose();
      threads.delete(thread);
    }
  };

  return [control, sets.onDidChange(follow), vscode.commands.registerCommand("crazyagent.comments.send", send)];
}
