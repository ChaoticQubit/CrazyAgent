/** Makes elements of one document, their words set as text. Input: the document. Output: a
 * function of the tag, the class names and the text. */
export function builder(document) {
  return (tag, cls = "", text = null) => {
    const node = document.createElement(tag);
    if (cls !== "") node.className = cls;
    if (text !== null) node.textContent = text;
    return node;
  };
}
