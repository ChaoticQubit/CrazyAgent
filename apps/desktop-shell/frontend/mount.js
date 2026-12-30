import { SVG_NS, SVG_TAGS } from "./icons.js";
import { pair, same, still } from "./match.js";
import { collect, resolve, settle, typedIn } from "./view-inputs.js";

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
  rove: { events: ["keydown"], needs: null },
  popup: { events: ["click", "keydown", "focusout"], needs: null },
  overlay: { events: ["keydown", "mousedown", "click"], needs: "act" },
});
const LINK_ATTRS = new Set(["href", "src", "srcset", "action", "formaction", "data"]);
const CONTROL_TAGS = new Set(["button", "input", "select", "textarea", "a", "summary"]);
const TYPING_TAGS = new Set(["INPUT", "TEXTAREA"]);
const CONTROL_ROLES = new Set(["switch", "tab", "radio", "button", "link", "checkbox"]);
const STEPS = Object.freeze({ ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 });
const ENDS = Object.freeze({ Home: 0, End: -1 });

/** The place an arrow, Home or End moves to among some choices, going round at both ends. Inputs:
 * how many there are, the place now and the key. */
const stepped = (count, at, key) => (Object.hasOwn(ENDS, key) ? ENDS[key] + count : at + STEPS[key] + count) % count;

const off = (attrs) => attrs.disabled !== undefined || attrs["aria-disabled"] === "true";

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

/** The words a control shows. A form is known by its submit button. Input: its view node. */
function words(node) {
  if (node.text !== null) return node.text;
  return (node.on === "submit" ? node.kids.slice(-1) : node.kids).map(words).join("\n");
}

function setClass(element, node) {
  if (node.ns === null || node.ns === undefined) element.className = node.cls;
  else element.setAttribute("class", node.cls);
}

function syncMap(old, next, set, unset) {
  for (const name of Object.keys(old)) if (!Object.hasOwn(next, name)) unset(name);
  for (const name of Object.keys(next)) if (old[name] !== next[name]) set(name, next[name]);
}

const menusOf = new WeakMap();

function within(element, target) {
  for (let at = target; at !== null && at !== undefined; at = at.parentNode) if (at === element) return true;
  return false;
}

/** Keeps what the owner is reading while a page is redrawn: how far each part of it is scrolled
 * and the text they selected, which an element loses when it is moved. Inputs: the document and
 * the page's container. Output: a function that notes both and answers one that brings back
 * what was lost. */
function reading(document, container) {
  const scrolled = new Set();
  container.addEventListener("scroll", (event) => scrolled.add(event.target), true);

  const fits = (node, offset) => node.isConnected && offset <= (node.length ?? node.childNodes.length);

  return () => {
    const places = [];
    for (const element of scrolled) {
      const { scrollTop, scrollLeft } = element;
      if (element.isConnected && (scrollTop !== 0 || scrollLeft !== 0)) places.push({ element, scrollTop, scrollLeft });
      else scrolled.delete(element);
    }
    const chosen = document.getSelection?.() ?? null;
    const { anchorNode, anchorOffset, focusNode, focusOffset } = chosen ?? {};
    const text = chosen !== null && !chosen.isCollapsed && within(container, anchorNode) && within(container, focusNode);
    return () => {
      for (const { element, scrollTop, scrollLeft } of places) {
        if (scrollTop !== 0 && element.scrollTop === 0) element.scrollTop = scrollTop;
        if (scrollLeft !== 0 && element.scrollLeft === 0) element.scrollLeft = scrollLeft;
      }
      if (!text || TYPING_TAGS.has(document.activeElement?.tagName)) return;
      if (chosen.anchorNode === anchorNode && chosen.focusNode === focusNode) return;
      if (fits(anchorNode, anchorOffset) && fits(focusNode, focusOffset)) {
        chosen.setBaseAndExtent(anchorNode, anchorOffset, focusNode, focusOffset);
      }
    };
  };
}

/** The mounts of one document with an open menu, each told of every press so it can close
 * what the press is outside of. Input: the document. Output: the set of their closers, each
 * answering whether a menu stays open. */
function openMenus(document) {
  const found = menusOf.get(document);
  if (found !== undefined) return found;
  const menus = new Set();
  menusOf.set(document, menus);
  document.addEventListener?.("pointerdown", (event) => {
    if (event.isTrusted !== true) return;
    for (const shut of menus) if (!shut(event.target)) menus.delete(shut);
  }, true);
  return menus;
}

/** Makes the tree under one container follow each view tree, keeping unchanged and keyed elements,
 * with text by textContent, style by setProperty, and only trusted events running handlers. Typed
 * values and focus outlast redraws; a field asking for focus gets it when new; a pick with a change
 * action runs it once and the next draw shows the plugin value. Inputs: document, container, host. */
export function createMount(document, container, host) {
  let root = null;
  let tree = null;
  const held = new Map();
  const recs = new WeakMap();
  const menus = openMenus(document);
  const note = reading(document, container);
  const returns = [];
  let before = new Map();
  let kept = [];
  let resumed = false;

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
    delete entry.near;
    entry.typed = !["fold", "menu", "tabs"].includes(entry.kind);
    draw();
  }

  /** Runs a control's action, and lets the host ask later whether the page still offers it.
   * Input: the control's node. */
  function act(node, element = null) {
    const still = () => offers(dialogs(root).at(-1) ?? root, node);
    host.act(node.arg.id, collect(held, node.arg.inputs), false, still, element);
  }

  /** Whether the page the owner can reach holds the same control: its handler, action and
   * words, with inputs the last redraw left as they were. Inputs: the record to look under and
   * the control's node as it was pressed. Output: a boolean. */
  function offers(rec, node) {
    const { on, arg, attrs } = rec.node;
    if (off(attrs) || attrs.hidden !== undefined) return false;
    if (on === node.on && arg.id === node.arg.id && words(rec.node) === words(node)
      && JSON.stringify(arg.inputs) === JSON.stringify(node.arg.inputs)) {
      return arg.inputs.every((id) => !before.has(id) || before.get(id) === held.get(id)?.value);
    }
    return rec.kids.some((kid) => offers(kid, node));
  }

  /** A pick of the owner's: holds the value and runs the change action, if the value is new.
   * The host is told it is a pick, so it can hold one it cannot send yet. A pick the frame
   * refuses goes back. Inputs: the input id, the value, the action. */
  function choose(id, value, change) {
    const was = held.get(id)?.value;
    invariant(was !== undefined, `${id} is a held input`);
    if (was === value) return;
    setHeld(id, value);
    if (change === undefined || host.act(change.id, collect(held, change.inputs), true) !== false) return;
    if (held.has(id)) setHeld(id, was);
  }

  function shutOutside(target) {
    let open = false;
    for (const [id, entry] of held) {
      if (!id.startsWith(" menu ") || entry.value !== "true") continue;
      const element = find(root, `popup:${id}:`);
      if (element !== null && within(element, target)) open = true;
      else setHeld(id, "false");
    }
    return open;
  }

  const items = (rec) => rec.kids[1].kids.map((kid) => kid.element);

  /** Opens or closes a fold or a menu. An opened menu takes the focus to its first item. */
  function openTo(rec, open) {
    if (open && rec.node.input.kind === "menu") menus.add(shutOutside);
    setHeld(rec.node.arg.id, String(open));
    if (open && rec.node.input.kind === "menu") items(rec)[0]?.focus();
  }

  /** The presses and keys of a fold or a menu: its title turns it, a menu closes on an item,
   * on Esc and when the focus goes elsewhere, and arrows move between a menu's items. */
  function popup(rec, type, event) {
    const open = held.get(rec.node.arg.id).value === "true";
    const menu = rec.node.input.kind === "menu";
    const [summary] = rec.kids;
    if (type === "click") {
      if (within(summary.element, event.target)) {
        openTo(rec, !open);
      } else if (menu && open && items(rec).some((item) => within(item, event.target))) {
        openTo(rec, false);
        summary.element.focus();
      }
      return;
    }
    if (!menu || !open) return;
    if (type === "focusout") {
      const next = event.relatedTarget;
      if (next && !within(rec.element, next) && !within(next, rec.element)) openTo(rec, false);
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      openTo(rec, false);
      summary.element.focus();
      return;
    }
    if (!Object.hasOwn(STEPS, event.key) && !Object.hasOwn(ENDS, event.key)) return;
    const list = items(rec);
    const at = list.indexOf(document.activeElement);
    const next = Object.hasOwn(ENDS, event.key) ? ENDS[event.key] + list.length : at + STEPS[event.key] + list.length;
    event.preventDefault();
    list[next % list.length]?.focus();
  }

  /** Whether the frame's own overlay holds this page, which then keeps the keys and focus. */
  function framed() {
    for (let at = container; at !== null && at !== undefined; at = at.parentNode) {
      if (at.className?.split(" ").includes("overlay-panel")) return true;
    }
    return false;
  }

  /** The controls of a dialog that Tab goes round, a closed menu or fold holding only its title. */
  function stops(rec, found = []) {
    const { tag, attrs, on, arg } = rec.node;
    const reached = CONTROL_TAGS.has(tag) ? attrs.tabindex !== "-1" : attrs.tabindex === "0";
    if (reached && attrs.disabled === undefined) found.push(rec.element);
    const shut = on === "popup" && held.get(arg.id).value !== "true";
    for (const kid of shut ? rec.kids.slice(0, 1) : rec.kids) stops(kid, found);
    return found;
  }

  function closer(rec, id) {
    const { on, arg, attrs } = rec.node;
    if (on === "act" && arg.id === id && !off(attrs)) return rec.node;
    for (const kid of rec.kids) {
      const found = closer(kid, id);
      if (found !== null) return found;
    }
    return null;
  }

  /** A dialog's own events. Its keys stop here, Tab goes round its controls, and Esc or a
   * press that began and ended on the backdrop runs what its close button runs, if it names
   * one. */
  function modal(rec, type, event) {
    if (framed()) return;
    if (type === "mousedown") {
      rec.pressed = event.target === rec.element;
      if (rec.pressed) event.preventDefault();
      return;
    }
    if (type === "keydown") {
      event.stopPropagation();
      if (event.isComposing) return;
      if (event.key === "Tab") {
        event.preventDefault();
        const list = stops(rec);
        const at = list.indexOf(document.activeElement);
        const from = at < 0 && event.shiftKey ? 0 : at;
        list[(from + (event.shiftKey ? -1 : 1) + list.length) % list.length]?.focus();
        return;
      }
      if (event.key !== "Escape") return;
      event.preventDefault();
    } else if (!rec.pressed || event.target !== rec.element) return;
    const close = closer(rec, rec.node.arg.close);
    if (close !== null) act(close);
  }

  function dialogs(rec, found = []) {
    if (rec.node.on === "overlay") found.push(rec);
    for (const kid of rec.kids) dialogs(kid, found);
    return found;
  }

  /** Moves the focus only when a dialog opens or closes, or when a redraw dropped it out of
   * the open one. An opened dialog takes it and a closed one gives it back to the control
   * that had it. Input: the focused control before the draw. */
  function keepModal(was) {
    if (framed()) return;
    const open = dialogs(root);
    const opened = open.length > returns.length;
    let back = null;
    while (returns.length < open.length) returns.push({ name: was?.name ?? null, element: document.activeElement });
    while (returns.length > open.length) back = returns.pop();
    const top = open.at(-1);
    const inner = top === undefined || opened || back !== null ? null : swapped(top, was);
    const at = document.activeElement;
    const lost = !at || at === document.body || !at.isConnected
      || (within(container, at) && top !== undefined && !within(top.element, at));
    if (back !== null && (lost || at === container)) {
      const again = back.name === null ? null : find(root, back.name);
      (again ?? (back.element?.isConnected ? back.element : null))?.focus();
    }
    if (top !== undefined && (opened || !within(top.element, document.activeElement))) {
      if (opened || lost || back !== null) top.kids[0].element.focus();
    }
    if (top !== undefined) returns.at(-1).kind = top.kids[0].node.cls;
    if (inner !== null) find(top, inner)?.focus();
  }

  /** A drawer and the confirm that takes its place share one entry: the confirm remembers
   * the drawer's control, and the returning drawer is given its name. Inputs: the top
   * dialog and the focused control before the draw. Output: the name to focus, or null. */
  function swapped(top, was) {
    const entry = returns.at(-1);
    const kind = top.kids[0].node.cls;
    if (entry.kind === undefined || entry.kind === kind) return null;
    const under = entry.under;
    entry.under = { kind: entry.kind, name: was?.name ?? null };
    return under?.kind === kind ? under.name : null;
  }

  function step(rec, event) {
    const { id, values, change } = rec.node.arg;
    const next = stepped(values.length, values.indexOf(held.get(id).value), event.key);
    event.preventDefault();
    choose(id, values[next], change);
    const shown = values.indexOf(held.get(id)?.value);
    rec.kids[shown]?.element.focus();
  }

  /** Moves the focus and the Tab stop between the choices of a radio group, picking none. */
  function rove(rec, event) {
    const { id, values } = rec.node.arg;
    const at = rec.kids.findIndex((kid) => kid.element === document.activeElement);
    const next = stepped(values.length, Math.max(at, 0), event.key);
    event.preventDefault();
    held.get(id).near = values[next];
    draw();
    rec.kids[next].element.focus();
  }

  function dispatch(rec, type, event) {
    const titled = type === "click" && rec.node.on === "popup" && within(rec.kids[0].element, event.target);
    if (type === "submit" || titled) event.preventDefault();
    if (event.isTrusted !== true) return;
    const { on, arg } = rec.node;
    const pressed = event.key === "Enter" || event.key === " ";
    if ((on === "act" || on === "row") && (off(rec.node.attrs) || fromControl(rec, event))) return;
    if (type === "keydown" && on === "row") {
      if (!pressed || event.metaKey || event.ctrlKey || event.altKey) return;
      event.preventDefault();
      if (event.repeat) return;
    }
    if (on === "popup") return popup(rec, type, event);
    if (on === "overlay") return modal(rec, type, event);
    if (type === "keydown" && (on === "arrows" || on === "rove")) {
      const handled = Object.hasOwn(STEPS, event.key) || Object.hasOwn(ENDS, event.key);
      if (handled && !event.metaKey && !event.ctrlKey && !event.altKey) (on === "rove" ? rove : step)(rec, event);
      return;
    }
    switch (on) {
      case "retry": host.retry(); break;
      case "act": case "row": case "submit": act(rec.node, rec.element); break;
      case "type": setHeld(arg.id, rec.element.value); break;
      case "menu":
        if (arg.values.includes(rec.element.value)) choose(arg.id, rec.element.value, arg.change);
        else rec.element.value = held.get(arg.id).value;
        break;
      case "pick": choose(arg.id, arg.value, arg.change); break;
      case "flip": choose(arg.id, held.get(arg.id).value === "true" ? "false" : "true", arg.change); break;
      default: choose(arg.id, String(arg.index), arg.change);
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
    if (node.text === null && (rec.kids.length > 0 || node.kids.length > 0)) rec.kids = reconcile(rec, node);
    setValue(element, node.value);
    rec.node = node;
    return rec;
  }

  /** Brings an element's children to the new nodes. A child whose content did not change keeps
   * its element, and as many as can stay in place are not moved. Inputs: the element's record
   * and its new node. Output: the children's records. */
  function reconcile(rec, node) {
    const element = rec.element;
    const { from, head, tail } = pair(rec.kids.map((kid) => kid.node), node.kids);
    const gone = new Set(rec.kids);
    const kids = node.kids.map((next, at) => {
      if (from[at] < 0) return build(next);
      const old = rec.kids[from[at]];
      gone.delete(old);
      if (at < head || at >= node.kids.length - tail) {
        old.node = next;
        return old;
      }
      const patched = patch(old, next);
      if (patched !== old) element.replaceChild(patched.element, old.element);
      return patched;
    });
    for (const old of gone) element.removeChild(old.element);
    const stays = still(from);
    let ref = null;
    for (let at = kids.length - 1; at >= 0; at -= 1) {
      const kid = kids[at].element;
      if (!stays[at] && (kid.parentNode !== element || kid.nextSibling !== ref)) element.insertBefore(kid, ref);
      ref = kid;
    }
    invariant(element.childNodes.length === kids.length, "the element holds exactly its children");
    return kids;
  }

  /** What names a control across redraws: its DOM id, else its handler, action or input id and
   * the choice or tab it picks, else null. Input: the element's record. */
  function identity(rec) {
    const { attrs, on, arg } = rec.node;
    if (attrs.id !== undefined) return attrs.id;
    return on !== null && typeof arg?.id === "string" ? `${on}:${arg.id}:${arg.value ?? arg.index ?? ""}` : null;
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
    if (document.activeElement !== next) next.focus({ preventScroll: true });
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
      keepModal(was);
      return;
    }
    const restore = note();
    const patched = patch(root, node);
    if (patched !== root) container.replaceChild(patched.element, root.element);
    root = patched;
    invariant(container.childNodes.length === 1, "the container holds the page");
    refocus(was);
    keepModal(was);
    restore();
  }

  /** The first drawn field that asks for focus and was not in the page before, or null. */
  function asking(rec) {
    const { on, arg } = rec.node;
    if (on === "type" && arg.focus === true && !before.has(arg.id)) return rec.element;
    for (const kid of rec.kids) {
      const found = asking(kid);
      if (found !== null) return found;
    }
    return null;
  }

  return {
    /** Notes that the page's plugin is being started again, so its next draw gives back what
     * the owner filled in. An input still holding what an act sent is emptied. Input: the
     * sent input ids and values. */
    restarted(sent) {
      resumed = true;
      for (const [id, value] of sent) {
        const entry = held.get(id);
        if (entry !== undefined && entry.value === value) Object.assign(entry, { value: entry.first, typed: false });
      }
      if (sent.length > 0 && root !== null) draw();
    },
    update(next) {
      tree = next;
      const typed = focused()?.rec.node;
      before = new Map([...held].map(([id, entry]) => [id, entry.value]));
      if (resumed) kept = typedIn(held, kept);
      resumed = false;
      settle(tree, held, typed?.on === "type" ? typed.arg.id : undefined, kept);
      draw();
      if (!TYPING_TAGS.has(document.activeElement?.tagName)) asking(root)?.focus();
    },
  };
}
