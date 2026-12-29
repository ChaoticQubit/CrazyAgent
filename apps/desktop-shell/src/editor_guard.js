/** Keeps a control character, which a key may type by itself, out of the editor's fields. Tab,
 * line feed and carriage return are text. */
(() => {
  const TEXT_INPUTS = new Set(["", "text", "search", "url", "tel", "password"]);
  const isControl = (char) => char < " " && !"\t\n\r".includes(char);
  const clean = (text) => Array.from(text).filter((char) => !isControl(char)).join("");
  const isTextField = (node) => node instanceof HTMLTextAreaElement
    || (node instanceof HTMLInputElement && TEXT_INPUTS.has(node.type));

  const refuseControlInsert = (event) => {
    const { inputType, data, cancelable } = event;
    if (!cancelable || !inputType.startsWith("insert") || !data || clean(data) !== "") return;
    event.preventDefault();
    event.stopImmediatePropagation();
  };

  const scrubField = ({ target: field }) => {
    if (!isTextField(field)) return;
    const { value } = field;
    const kept = clean(value);
    if (kept === value) return;
    const caret = clean(value.slice(0, field.selectionStart ?? value.length)).length;
    field.value = kept;
    field.setSelectionRange?.(caret, caret);
  };

  addEventListener("beforeinput", refuseControlInsert, true);
  addEventListener("input", scrubField, true);
})();
