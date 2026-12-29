import { copyForAction } from "./go.js";

const COPY_SHOWN = /^copy-line:[0-9]{1,4}$/u;
const UNSEEN = /(?!\t)[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u;
const PAGE = "project-ui";
const SAID_MS = 2000;

/** Serves a press that copies. The project page's "copy-line:<n>" puts the text drawn just
 * before the pressed button on the owner's clipboard, unless it holds a character that does
 * not show; any other action goes to the code copy of "copy:<code>". Inputs: the plugin that
 * drew the button, the action id, the button, the document and the element that shows a
 * failure. Output: whether the press is done with and the plugin need not hear of it. */
export function copyPressed(plugin, id, button, doc, note) {
  if (plugin !== PAGE || !COPY_SHOWN.test(id)) {
    copyForAction(id, doc, note);
    return false;
  }
  const failed = () => { note.textContent = "Couldn't copy. Select the text instead."; };
  const shown = button?.previousElementSibling?.textContent ?? "";
  const written = shown === "" || UNSEEN.test(shown)
    ? undefined
    : doc.defaultView?.navigator?.clipboard?.writeText(shown);
  if (written === undefined) {
    failed();
    return true;
  }
  written.then(() => {
    note.textContent = "";
    button.textContent = "Copied";
    doc.defaultView.setTimeout?.(() => {
      if (button.textContent === "Copied") button.textContent = "Copy";
    }, SAID_MS);
  }, failed);
  return true;
}
