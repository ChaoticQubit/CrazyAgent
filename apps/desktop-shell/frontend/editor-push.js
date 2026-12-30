const LATE = "Nothing was sent: the push did not wait any longer. Push again.";
const WORDS = "The project's editor asks to send these commits with your own git sign-in. Nothing else is sent.";
const many = (count) => (count === 1 ? "1 commit" : `${count} commits`);

/** What the owner's sheet says of one push. Input: what would be sent, as the host tells it.
 * Output: the ask of the sheet. */
function sheet({ address, branch, commit, subject, commits, new: made, lost }) {
  const rows = [
    ["To", address],
    ["Branch", made ? `${branch} (new on the remote)` : branch],
    ["Commit", `${commit.slice(0, 12)} ${subject}`],
    ["Sends", many(commits)],
  ];
  if (lost > 0) rows.push(["Removes", `${many(lost)} from the remote branch`]);
  return { kind: "push", action: lost > 0 ? "Replace the remote branch?" : "Push?", words: WORDS, rows, detail: "" };
}

/** Asks the owner about the pushes of the project editors, each once, and takes the sheet away
 * when its push no longer waits. Inputs: the shell's `invoke`, the frame's `asks` with `open` and
 * `drop`, and `tell`, which says words on a project's editor tab. Output: a function that takes a
 * project and the push the host says is waiting, if any. */
export function createEditorPush({ invoke, asks, tell }) {
  const open = new Map();
  return async (project, push = null) => {
    const held = open.get(project);
    if (held !== undefined && held !== push?.id) {
      open.delete(project);
      asks.drop(held);
    }
    if (push === null || held === push.id) return;
    const { id, sending } = push;
    open.set(project, id);
    const { approve } = await asks.open(sheet(sending), id, null, { screen: "IDE" });
    if (open.get(project) !== id) return;
    const answer = { push: { id, approve: approve === true } };
    const gone = await invoke("editor_ask", { project, action: answer }).then(() => false, () => true);
    if (gone && approve === true) tell(project, LATE);
  };
}
