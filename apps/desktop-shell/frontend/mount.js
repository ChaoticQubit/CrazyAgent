const HANDLERS = Object.freeze(["retry"]);

/** Throws when a mount belief is broken. Inputs: the belief and what it says. */
function invariant(condition, message) {
  if (!condition) throw new Error(`mount invariant: ${message}`);
}

function checkNode(node) {
  invariant(node.text === null || node.kids.length === 0, "a node holds text or children");
  invariant(node.on === null || HANDLERS.includes(node.on), `${node.on} is a known handler`);
  for (const name of Object.keys(node.attrs)) {
    invariant(name !== "style" && !name.startsWith("on"), `${name} is not a view attribute`);
  }
  invariant(new Set(node.kids.map((kid) => kid.key)).size === node.kids.length, "sibling keys differ");
}

function sameMap(left, right) {
  const names = Object.keys(left);
  return names.length === Object.keys(right).length
    && names.every((name) => Object.hasOwn(right, name) && left[name] === right[name]);
}

function same(left, right) {
  return left === right || (
    left.tag === right.tag && left.key === right.key && left.cls === right.cls
    && left.text === right.text && left.on === right.on
    && sameMap(left.attrs, right.attrs) && sameMap(left.style, right.style)
    && left.kids.length === right.kids.length
    && left.kids.every((kid, at) => same(kid, right.kids[at]))
  );
}

function syncMap(old, next, set, unset) {
  for (const name of Object.keys(old)) if (!Object.hasOwn(next, name)) unset(name);
  for (const name of Object.keys(next)) if (old[name] !== next[name]) set(name, next[name]);
}

/** Makes the tree under one container follow each view tree it is given. A subtree equal
 * to the last one keeps its element, and keyed children keep theirs through a reorder. Text
 * is set with textContent only, and style goes through setProperty. Inputs: the document,
 * the container and the host's handlers. Output: an object with update. */
export function createMount(document, container, host) {
  let root = null;

  function build(node) {
    checkNode(node);
    const element = document.createElement(node.tag);
    if (node.cls !== "") element.className = node.cls;
    for (const [name, value] of Object.entries(node.attrs)) element.setAttribute(name, value);
    for (const [name, value] of Object.entries(node.style)) element.style.setProperty(name, value);
    if (node.on !== null) {
      const handler = node.on;
      invariant(typeof host[handler] === "function", `the host has ${handler}`);
      element.addEventListener("click", () => host[handler]());
    }
    if (node.text !== null) element.textContent = node.text;
    const kids = node.kids.map(build);
    for (const kid of kids) element.append(kid.element);
    return { node, element, kids };
  }

  function patch(rec, node) {
    if (same(rec.node, node)) return rec;
    checkNode(node);
    const old = rec.node;
    const rebuild = old.tag !== node.tag || old.on !== node.on
      || (old.text === null) !== (node.text === null);
    if (rebuild) return build(node);
    const { element } = rec;
    if (old.cls !== node.cls) element.className = node.cls;
    syncMap(old.attrs, node.attrs,
      (name, value) => element.setAttribute(name, value), (name) => element.removeAttribute(name));
    syncMap(old.style, node.style,
      (name, value) => element.style.setProperty(name, value), (name) => element.style.removeProperty(name));
    if (node.text !== null && old.text !== node.text) element.textContent = node.text;
    if (node.text === null) rec.kids = reconcile(rec, node);
    rec.node = node;
    return rec;
  }

  function reconcile(rec, node) {
    const element = rec.element;
    const olds = new Map(rec.kids.map((kid) => [kid.node.key, kid]));
    const kids = node.kids.map((next) => {
      const old = olds.get(next.key);
      olds.delete(next.key);
      if (old === undefined) return build(next);
      const patched = patch(old, next);
      if (patched !== old) element.replaceChild(patched.element, old.element);
      return patched;
    });
    for (const gone of olds.values()) element.removeChild(gone.element);
    let ref = null;
    for (let at = kids.length - 1; at >= 0; at -= 1) {
      const kid = kids[at].element;
      if (kid.parentNode !== element || kid.nextSibling !== ref) element.insertBefore(kid, ref);
      ref = kid;
    }
    invariant(element.childNodes.length === kids.length, "the element holds exactly its children");
    return kids;
  }

  return {
    update(node) {
      if (root === null) {
        root = build(node);
        container.append(root.element);
        return;
      }
      const patched = patch(root, node);
      if (patched !== root) container.replaceChild(patched.element, root.element);
      root = patched;
      invariant(container.childNodes.length === 1, "the container holds the page");
    },
  };
}
