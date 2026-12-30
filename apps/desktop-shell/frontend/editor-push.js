const LATE = {
  push: "Nothing was sent: the push did not wait any longer. Push again.",
  fetch: "Nothing was fetched: the fetch did not wait any longer. Fetch again.",
};
const ONCE = "CrazyAgent remembers a yes for this project and this address, and asks again when the address changes.";
const SENDS = "The project's editor asks to send these commits with your own git sign-in. Nothing else is sent.";
const REACHES = `The project's editor asks to fetch from this address with your own git sign-in. ${ONCE}`;
const FOLLOWS = "The remote has this commit already, so nothing is sent. The project's git settings will say that your branch follows the remote one.";
const many = (count) => (count === 1 ? "1 commit" : `${count} commits`);

/** What the owner is asked to do. Input: the push that waits, null for a fetch. Output: the
 * sheet's title, the button that says yes and the words. */
function wanted(push) {
  if (push === null) return ["Reach this remote?", "Allow", REACHES];
  const { change } = push;
  if (change === null) return ["Push?", "Push", `${SENDS} ${ONCE}`];
  if (change.lost > 0) return ["Replace the remote branch?", "Replace", SENDS];
  if (change.commits === 0 && !change.new) return ["Follow the remote branch?", "Follow", FOLLOWS];
  return ["Push?", "Push", SENDS];
}

/** What a push does, a row for each part of it. Input: the push. Output: the rows. */
function pushed({ branch, commit, subject, change }) {
  const rows = [
    ["Branch", change?.new ? `${branch} (new on the remote)` : branch, "long"],
    ["Commit", `${commit.slice(0, 12)} ${subject}`, "long"],
    ["Sends", change === null ? "This commit and those before it that the remote does not have" : many(change.commits)],
  ];
  if (change?.lost > 0) rows.push(["Removes", `${many(change.lost)} from the remote branch`]);
  return rows;
}

/** What the owner's sheet says of one command that reaches a remote. Input: what the host asks.
 * Output: the ask of the sheet, whose rows stay in view, with the long ones in a few lines. */
function sheet({ project, server, address, push }) {
  const [action, verb, words] = wanted(push);
  const rows = [["Project", project, "long"], ["Server", server], ["Address", address, "long"]];
  return { kind: "push", action, verb, words, rows: push === null ? rows : [...rows, ...pushed(push)], detail: "" };
}

/** Asks the owner about the remotes the project editors reach, each question once, and takes the
 * sheet away when its command no longer waits. Inputs: the shell's `invoke`, the frame's `asks`
 * with `open` and `drop`, and `tell`, which says words on a project's editor tab. Output: a
 * function that takes a project and the question the host says is waiting, if any. */
export function createEditorPush({ invoke, asks, tell }) {
  const open = new Map();
  return async (project, waiting = null) => {
    const held = open.get(project);
    if (held !== undefined && held !== waiting?.id) {
      open.delete(project);
      asks.drop(held);
    }
    if (waiting === null || held === waiting.id) return;
    const { id, asked } = waiting;
    open.set(project, id);
    const { approve } = await asks.open(sheet(asked), id, null, { screen: "IDE" });
    if (open.get(project) !== id) return;
    const answer = { push: { id, approve: approve === true } };
    const gone = await invoke("editor_ask", { project, action: answer }).then(() => false, () => true);
    if (gone && approve === true) tell(project, asked.push === null ? LATE.fetch : LATE.push);
  };
}
