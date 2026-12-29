const NOT_TEXT = Object.freeze(["button", "checkbox", "color", "file", "hidden", "image", "radio", "range", "reset", "submit"]);

function editable(target) {
  if (target?.tagName === "TEXTAREA") return true;
  if (target?.tagName === "INPUT") return !NOT_TEXT.includes(target.type);
  return target?.isContentEditable === true;
}

/** Keeps the web view's own right-click menu out of the app, except in editable text, where the
 * system's Cut, Copy and Paste menu stays. Input: the document to guard. Output: none. */
export function blockWebMenu(doc) {
  doc.addEventListener("contextmenu", (event) => {
    if (!editable(event.target)) event.preventDefault();
  });
}
