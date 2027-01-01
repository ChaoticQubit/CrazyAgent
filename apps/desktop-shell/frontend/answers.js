import { folderFailure } from "./ask.js";

export const FROZEN = "This page will not update by itself.";
export const UNCERTAIN = "We couldn't confirm that change. The page shows what the app has now.";
export const UNSENT = "That press wasn't sent: the page took too long. Press again if you still want it.";

/** The longest after a press that its act may still open the folder dialog. */
export const PRESS_MS = 5_000;

/** Gets the owner's answers to what a plugin's call asks. Inputs: the ask sheet, the session,
 * the placement table, at, which gives the open address, now, changed, which runs when the
 * folder dialog opens or closes, and claim, which gives the press that just started an act, once.
 * Output: answered, picking and drop. */
export function createAnswers({ ask, session, places, at, now, changed, claim }) {
  let dialog = null;

  /** Shows the sheet for one ask, named for the screen that asked. Inputs: the plugin, the
   * ask and what the frame adds to it. Output: the owner's choice. */
  function owner(plugin, request, added = {}) {
    const screen = places.find((place) => place.plugin === plugin.name
      && place.page === plugin.page && place.label)?.label;
    const choose = () => session.choose(request.ticket);
    return ask.open(request, plugin, choose, { screen, ...added });
  }

  /** Opens the system's folder dialog for a press the owner just made, once per press, and
   * with no press answers no. The pick is the approval, except for an ask that wants a
   * second look, whose sheet then shows the picked folder. A pick whose plugin or page went
   * while the dialog was open approves nothing. Inputs: the plugin and the ask. Output: the
   * owner's choice. */
  async function folder(plugin, request) {
    const press = claim(plugin);
    const just = press !== null && press.handle === plugin.handle && press.route === at()
      && now() - press.at <= PRESS_MS;
    if (!just || dialog !== null || ask.active()) return { approve: false };
    const opened = { plugin, dropped: false };
    dialog = opened;
    changed();
    const picked = await session.choose(request.ticket);
    dialog = null;
    changed();
    if (opened.dropped || press.route !== at()) return { approve: false };
    if (picked.failed !== undefined) return owner(plugin, request, { failed: folderFailure(picked.failed) });
    if (picked.path === undefined) return { approve: false };
    if (request.review !== false) return owner(plugin, request, { picked: picked.path });
    return { approve: true };
  }

  /** The answer the plugin gets, after the owner answered every ask its call raised. An ask
   * of a call that ended or has no prompt left is declined unshown. Inputs: the plugin, the
   * shell's first answer and hold, which stops the call's clock while one prompt is open.
   * Output: the last answer. */
  async function answered(plugin, first, hold) {
    let answer = await first;
    while (answer.ask !== undefined) {
      const { ticket } = answer.ask;
      const resume = hold();
      let choice = { approve: false };
      if (resume !== null) {
        choice = answer.ask.kind === "folder"
          ? await folder(plugin, answer.ask)
          : await owner(plugin, answer.ask);
        resume();
      }
      answer = await session.settle(ticket, choice.approve, choice.key);
    }
    return answer;
  }

  /** Declines what a plugin still asks the owner: its sheets, and the folder of an open dialog
   * once it is picked. Input: the plugin. */
  function drop(plugin) {
    if (dialog?.plugin === plugin) dialog.dropped = true;
    ask.drop(plugin);
  }

  return Object.freeze({ answered, picking: () => dialog !== null, drop });
}
