import { SVG_NS, SVG_TAGS } from "./icons.js";
import { collect, resolve, settle } from "./view-inputs.js";

const HANDLERS = Object.freeze({
  retry: { events: ["click"], needs: "retry" },
  act: { events: ["click"], needs: "act" },
  row: { events: ["click", "keydown"], needs: "act" },
  submit: { events: ["submit"], needs: "act" },
  type: { events: ["input"], needs: null },
  menu: { events: ["change"], needs: null },
  pick: { events: ["click"], needs: null },
  flip: { events: ["click"], needs: null },
  tab: { events: ["click"], needs: null },
  arrows: { events: ["keydown"], needs: null },
});
const LINK_ATTRS = new Set(["href", "src", "srcset", "action", "formaction", "data"]);
const CONTROL_TAGS = new Set(["button", "input", "select", "textarea", "a"]);
const CONTROL_ROLES = new Set(["switch", "tab", "radio", "button", "link", "checkbox"]);
const STEPS = Object.freeze({ ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 });
const ENDS = Object.freeze({ Home: 0, End: -1 });

/** Throws when a mount belief is broken. Inputs: the belief and what it says. */
function invariant(condition, message) {
  if (!condition) throw new Error(`mount invariant: ${message}`);
}

function checkNode(node) {
  invariant(node.text === null || node.kids.length === 0, "a node holds text or children");
  invariant(node.on === null || Object.hasOwn(HANDLERS, node.on), `${node.on} is a known handler`);
  for (const name of Object.keys(node.attrs)) {
    invariant(
      name !== "style" && !name.startsWith("on") && !LINK_ATTRS.has(name) && !name.includes(":"),
      `${name} is not a view attribute`,
    );
  }
  if (node.ns !== null && node.ns !== undefined) {
    invariant(node.ns === SVG_NS, `${node.ns} is not a drawn namespace`);
    invariant(SVG_TAGS.includes(node.tag), `${node.tag} is not a drawn SVG tag`);
    invariant(node.on === null, "an SVG node has no handler");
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
    && (left.ns ?? null) === (right.ns ?? null)
    && left.text === right.text && left.on === right.on
    && (left.value ?? null) === (right.value ?? null)
    && JSON.stringify(left.arg ?? null) === JSON.stringify(right.arg ?? null)
    && sameMap(left.attrs, right.attrs) && sameMap(left.style, right.style)
    && left.kids.length === right.kids.length
    && left.kids.every((kid, at) => same(kid, right.kids[at]))
  );
}

function setClass(element, node) {
  if (node.ns === null || node.ns === undefined) element.className = node.cls;
  else element.setAttribute("class", node.cls);
}

function syncMap(old, next, set, unset) {
  for (const name of Object.keys(old)) if (!Object.hasOwn(next, name)) unset(name);
  for (const name of Object.keys(next)) if (old[name] !== next[name]) set(name, next[name]);
}

/** Makes the tree under one container follow each view tree, keeping the element of an
 * unchanged subtree and of keyed children. Text goes by textContent and style by setProperty.
 * Input values live here and outlast a redraw while the plugin's first value is unchanged, and
 * a field the owner is typing in outlasts any redraw, as does the focus.
 * Only a trusted event runs a handler the view names. Inputs: the document, container, host. */
export function createMount(document, container, host) {
  let root = null;
  let tree = null;
  const held = new Map();
  const recs = new WeakMap();

  function control(node) {
    return node.on !== null || CONTROL_TAGS.has(node.tag) || CONTROL_ROLES.has(node.attrs.role);
  }

  /** Whether the event came from a control inside this element, not from the element itself
   * or its plain content. Inputs: the element's record and the event. Output: a boolean. */
  function fromControl(rec, event) {
    for (let at = event.target ?? rec.element; at !== null && at !== rec.element; at = at.parentNode) {
      const inner = recs.get(at);
      if (inner !== undefined && control(inner.node)) return true;
    }
    return false;
  }

  function setHeld(id, value) {
    const entry = held.get(id);
    invariant(entry !== undefined, `${id} is a held input`);
    entry.value = value;
    draw();
  }

  function act(arg) {
    host.act(arg.id, collect(held, arg.inputs));
  }

  function step(rec, event) {
    const { id, values } = rec.node.arg;
    const at = values.indexOf(held.get(id).value);
    const next = Object.hasOwn(ENDS, event.key)
      ? (ENDS[event.key] + values.length) % values.length
      : (at + STEPS[event.key] + values.length) % values.length;
    event.preventDefault();
    setHeld(id, values[next]);
    rec.kids[next].element.focus();
  }

  function dispatch(rec, type, event) {
    if (type === "submit") event.preventDefault();
    if (event.isTrusted !== true) return;
    const { on, arg } = rec.node;
    const pressed = event.key === "Enter" || event.key === " ";
    if ((on === "act" || on === "row") && fromControl(rec, event)) return;
    if (type === "keydown" && on === "row") {
      if (!pressed || event.metaKey || event.ctrlKey || event.altKey) return;
      event.preventDefault();
      if (event.repeat) return;
    }
    if (type === "keydown" && on === "arrows") {
      const handled = Object.hasOwn(STEPS, event.key) || Object.hasOwn(ENDS, event.key);
      if (handled && !event.metaKey && !event.ctrlKey && !event.altKey) step(rec, event);
      return;
    }
    switch (on) {
      case "retry": host.retry(); break;
      case "act": case "row": case "submit": act(arg); break;
      case "type": setHeld(arg.id, rec.element.value); break;
      case "menu":
        if (arg.values.includes(rec.element.value)) setHeld(arg.id, rec.element.value);
        else rec.element.value = held.get(arg.id).value;
        break;
      case "pick": setHeld(arg.id, arg.value); break;
      case "flip": setHeld(arg.id, held.get(arg.id).value === "true" ? "false" : "true"); break;
      default: setHeld(arg.id, String(arg.index));
    }
  }

  function setValue(element, value) {
    if (value !== null && value !== undefined && element.value !== value) element.value = value;
  }

  function build(node) {
    checkNode(node);
    const element = node.ns === null || node.ns === undefined
      ? document.createElement(node.tag)
      : document.createElementNS(node.ns, node.tag);
    if (node.cls !== "") setClass(element, node);
    for (const [name, value] of Object.entries(node.attrs)) element.setAttribute(name, value);
    for (const [name, value] of Object.entries(node.style)) element.style.setProperty(name, value);
    const rec = { node, element, kids: [] };
    recs.set(element, rec);
    if (node.on !== null) {
      const handler = HANDLERS[node.on];
      invariant(handler.needs === null || typeof host[handler.needs] === "function", `the host has ${handler.needs}`);
      for (const type of handler.events) element.addEventListener(type, (event) => dispatch(rec, type, event));
    }
    if (node.text !== null) element.textContent = node.text;
    rec.kids = node.kids.map(build);
    for (const kid of rec.kids) element.append(kid.element);
    setValue(element, node.value);
    return rec;
  }

  function patch(rec, node) {
    if (same(rec.node, node)) return rec;
    checkNode(node);
    const old = rec.node;
    const rebuild = old.tag !== node.tag || old.on !== node.on || (old.ns ?? null) !== (node.ns ?? null)
      || (old.text === null) !== (node.text === null);
    if (rebuild) return build(node);
    const { element } = rec;
    if (old.cls !== node.cls) setClass(element, node);
    syncMap(old.attrs, node.attrs,
      (name, value) => element.setAttribute(name, value), (name) => element.removeAttribute(name));
    syncMap(old.style, node.style,
      (name, value) => element.style.setProperty(name, value), (name) => element.style.removeProperty(name));
    if (node.text !== null && old.text !== node.text) element.textContent = node.text;
    if (node.text === null) rec.kids = reconcile(rec, node);
    setValue(element, node.value);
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

  /** What names a control across redraws: its DOM id, else its handler and action id, else
   * null. Input: the element's record. */
  function identity(rec) {
    const { attrs, on, arg } = rec.node;
    return attrs.id ?? (on !== null && typeof arg?.id === "string" ? `${on}:${arg.id}` : null);
  }

  /** The focused control of this page, or null. Output: its record and its identity. */
  function focused() {
    const element = document.activeElement;
    for (let at = element; at !== null && at !== undefined; at = at.parentNode) {
      if (at !== container) continue;
      const rec = recs.get(element);
      return rec === undefined ? null : { rec, name: identity(rec) };
    }
    return null;
  }

  function find(rec, name) {
    if (identity(rec) === name) return rec.element;
    for (const kid of rec.kids) {
      const found = find(kid, name);
      if (found !== null) return found;
    }
    return null;
  }

  /** Gives the focus and the caret back to the control a redraw moved or built again. */
  function refocus(was) {
    if (was === null || was.name === null) return;
    const next = find(root, was.name);
    if (next === null) return;
    const { selectionStart, selectionEnd } = was.rec.element;
    if (document.activeElement !== next) next.focus();
    if (next !== was.rec.element && typeof selectionStart === "number") {
      next.setSelectionRange(selectionStart, selectionEnd);
    }
  }

  function draw() {
    const was = focused();
    const node = resolve(tree, held);
    if (root === null) {
      root = build(node);
      container.append(root.element);
      return;
    }
    const patched = patch(root, node);
    if (patched !== root) container.replaceChild(patched.element, root.element);
    root = patched;
    invariant(container.childNodes.length === 1, "the container holds the page");
    refocus(was);
  }

  return {
    update(next) {
      tree = next;
      const typed = focused()?.rec.node;
      settle(tree, held, typed?.on === "type" ? typed.arg.id : undefined);
      draw();
    },
  };
}
