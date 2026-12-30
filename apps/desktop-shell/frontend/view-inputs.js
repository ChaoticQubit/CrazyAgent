/** Throws when a view belief is broken. Inputs: the belief and what it says. */
export function invariant(condition, message) {
  if (!condition) throw new Error(`view invariant: ${message}`);
}

/** One view node: plain data the mount turns into an element. Inputs: the tag, the key
 * among its siblings, the class list and the optional attrs, style, text, on, kids, arg (the
 * data its handler reads), input (the live value it holds), needs (the inputs of which one must
 * hold something before its button is on), value (a property to set), ns
 * (the namespace its element is made in, null for HTML) and loose (null when its key is an
 * identity, else the kind of node that may follow it under another key). */
export function h(tag, key, cls, parts = {}) {
  const node = {
    tag,
    key,
    cls,
    attrs: parts.attrs ?? {},
    style: parts.style ?? {},
    text: parts.text ?? null,
    on: parts.on ?? null,
    kids: parts.kids ?? [],
    arg: parts.arg ?? null,
    input: parts.input ?? null,
    needs: parts.needs ?? null,
    value: parts.value ?? null,
    ns: parts.ns ?? null,
    loose: parts.loose ?? null,
  };
  invariant(node.text === null || node.kids.length === 0, "a node holds text or children");
  return node;
}

const CHOICE_KINDS = new Set(["select", "segmented", "radio_group"]);

/** The value an input starts with, as text: empty for a radio group with none picked. Input: the component. Output: the value. */
export function firstValue(component) {
  if (component.kind === "field") return component.value;
  if (component.kind === "switch") return String(component.on);
  if (component.kind === "tabs") return String(component.selected);
  if (component.kind === "radio_group" && (component.selected ?? null) === null) return "";
  invariant(CHOICE_KINDS.has(component.kind), "an input holds a value");
  return component.choices[component.selected].value;
}

/** The value a choice input shows and sends: the owner's pick while the current choices still
 * offer it, else the selected choice. Inputs: the component and the held value. Output: the
 * value of one current choice, or empty text when a radio group has none picked. */
export function offeredValue(component, value) {
  invariant(component.choices.length > 0, "a choice input offers a choice");
  const offered = component.choices.some((choice) => choice.value === value);
  return offered ? value : firstValue(component);
}

const actionArg = (action) => ({ id: action.id, inputs: [...(action.inputs ?? [])] });

/** The attributes of a pressable control: one that only navigates says where, so the frame
 * can mark it when its place is open. Input: the action. */
const pressAttrs = (action) => (action.id.startsWith("go:")
  ? { type: "button", "data-go": action.id }
  : { type: "button" });

const LOOKS = Object.freeze({ primary: "btn primary", quiet: "btn quiet", danger: "btn danger" });

/** The handler data of an input, with the action a pick of the owner's runs when the page
 * names one. Inputs: the data and the component. */
const saving = (arg, component) => (component.change ? { ...arg, change: actionArg(component.change) } : arg);

/** A button that runs an action, weighed by its look. Inputs: its key and the component. */
export function button(key, component) {
  return h("button", key, Object.hasOwn(LOOKS, component.look ?? "") ? LOOKS[component.look] : "btn", {
    attrs: { type: "button" },
    text: component.label,
    on: "act",
    arg: actionArg(component.action),
  });
}

/** A button that waits for its inputs, with the reason it is off beside it; one with no needs is
 * left as it is. Inputs: the drawn button, the component and the DOM id scope. */
export function waiting(drawn, component, scope) {
  if (!component.needs) return drawn;
  const id = domId(scope, "why", component.action.id);
  const off = { ...drawn, key: "button", attrs: { ...drawn.attrs, "aria-disabled": "true", "aria-describedby": id } };
  const why = h("span", "why", "ui-why", { attrs: { id }, text: component.needs.why });
  return h("span", drawn.key, "ui-needs", { needs: component.needs.any, kids: [off, why] });
}

/** A list row or card, a pressable button when it has an action. The open row of a list says so.
 * Inputs: the kind, key, component and children. */
export function pressable(kind, key, component, kids) {
  const cls = kind === "card" ? "ui-card" : "ui-list-row";
  const open = component.current === true ? { "aria-current": "true" } : {};
  if (component.action === null || component.action === undefined) return h("div", key, cls, { attrs: open, kids });
  return h("button", key, `${cls} ui-pressable`, {
    attrs: { ...pressAttrs(component.action), ...open },
    on: "act",
    arg: actionArg(component.action),
    kids,
  });
}

/** The class and parts of a table row: pressable by click and key when it has an action.
 * Input: the action or null. Output: the class and the node parts. */
export function rowParts(action) {
  if (action === null || action === undefined) return { cls: "", parts: {} };
  return { cls: "ui-pressable", parts: { attrs: { tabindex: "0" }, on: "row", arg: actionArg(action) } };
}

/** The DOM id of one part of an input: scope, a kind word with no dash, then the input id.
 * The first dash after the scope ends the kind word, so no two parts of any ids share an id.
 * Inputs: scope, kind word and input id. */
function domId(scope, kind, id) {
  return `${scope}-${kind}-${id}`;
}

function labelled(key, scope, component, control) {
  const label = h("label", "label", "", { attrs: { for: control.attrs.id }, text: component.label });
  return h("div", key, "field", { kids: [label, control] });
}

/** A field: a labelled input or textarea. Inputs: key, component and the DOM id scope. */
export function field(key, component, scope) {
  const multiline = component.multiline;
  const id = domId(scope, "field", component.id);
  const control = h(multiline ? "textarea" : "input", "control", multiline ? "textarea" : "input", {
    attrs: multiline ? { id, rows: "3", spellcheck: "false" } : { id, type: "text", spellcheck: "false" },
    on: "type",
    arg: component.focus === true ? { id: component.id, focus: true } : { id: component.id },
    input: { id: component.id, kind: "field", first: component.value },
    value: component.value,
  });
  return labelled(key, scope, component, control);
}

/** A select: a labelled native select. Inputs: key, component and the DOM id scope. */
export function select(key, component, scope) {
  const first = firstValue(component);
  const values = component.choices.map((choice) => choice.value);
  const control = h("select", "control", "select", {
    attrs: { id: domId(scope, "select", component.id) },
    on: "menu",
    arg: saving({ id: component.id, values }, component),
    input: choiceInput(component, first),
    value: first,
    kids: component.choices.map((choice, at) => h("option", `o${at}`, "", {
      attrs: { value: choice.value },
      text: choice.label,
    })),
  });
  return labelled(key, scope, component, control);
}

function choiceInput(component, first) {
  const { id, kind, choices, selected } = component;
  return { id, kind, first, choices, selected, saves: Boolean(component.change) };
}

/** The choices with the picked one checked and one Tab stop: the choice the focus was moved to,
 * else the picked one, else the first. Inputs: the group, the picked value and that choice. */
function markChoices(node, value, near) {
  const { values } = node.arg;
  const stop = [near, value].find((each) => values.includes(each)) ?? values[0];
  return {
    ...node,
    kids: node.kids.map((radio) => ({
      ...radio,
      attrs: {
        ...radio.attrs, "aria-checked": String(radio.arg.value === value), tabindex: radio.arg.value === stop ? "0" : "-1",
      },
    })),
  };
}

/** A choice of one: its name above a radio group of buttons. A name the page printed just
 * before is not drawn again, and the group then carries it unseen. Inputs: key, component, the
 * DOM id scope, the last heading or text drawn, the class and the handler of its keys. */
function choiceOfOne(key, component, scope, said, cls, on) {
  const first = firstValue(component);
  const values = component.choices.map((choice) => choice.value);
  const nameId = domId(scope, "segmentedname", component.id);
  const shown = said !== component.label;
  const group = h("div", "control", cls, {
    attrs: { role: "radiogroup", ...(shown ? { "aria-labelledby": nameId } : { "aria-label": component.label }) },
    on,
    arg: saving({ id: component.id, values }, component),
    input: choiceInput(component, first),
    kids: component.choices.map((choice, at) => h("button", `b${at}`, "", {
      attrs: { type: "button", role: "radio" },
      text: choice.label,
      on: "pick",
      arg: saving({ id: component.id, value: choice.value }, component),
    })),
  });
  const name = shown ? [h("span", "name", "label", { attrs: { id: nameId }, text: component.label })] : [];
  return h("div", key, `${cls}-field`, { kids: [...name, markChoices(group, first)] });
}

/** A segmented control, whose arrows pick. Inputs: key, component, the DOM id scope and the
 * last heading or text drawn. */
export const segmented = (key, component, scope, said) => choiceOfOne(key, component, scope, said, "segmented", "arrows");

/** A radio group, one choice on each line, that may start with none picked. Its arrows move the
 * focus and pick nothing. Inputs: as segmented. */
export const radioGroup = (key, component, scope, said) => choiceOfOne(key, component, scope, said, "radio-group", "rove");

/** A switch: a button with the on or off word and its label. Inputs: key, component, scope. */
export function toggle(key, component, scope) {
  const id = domId(scope, "switch", component.id);
  const labelId = domId(scope, "switchlabel", component.id);
  const control = h("button", "control", "switch", {
    attrs: {
      id, type: "button", role: "switch", "aria-checked": String(component.on), "aria-labelledby": labelId,
    },
    on: "flip",
    arg: saving({ id: component.id }, component),
    input: { id: component.id, kind: "switch", first: firstValue(component), saves: Boolean(component.change) },
  });
  const label = h("span", "label", "", { attrs: { id: labelId }, text: component.label });
  return h("span", key, "switch-label", { kids: [control, label] });
}

function markTabs(node, current) {
  const [strip, ...panels] = node.kids;
  const marked = strip.kids.map((tab, at) => ({
    ...tab,
    attrs: { ...tab.attrs, "aria-selected": String(at === current), tabindex: at === current ? "0" : "-1" },
  }));
  const shown = panels.map((panel, at) => {
    const { hidden, ...rest } = panel.attrs;
    return { ...panel, attrs: at === current ? rest : { ...rest, hidden: "" } };
  });
  return { ...node, kids: [{ ...strip, kids: marked }, ...shown] };
}

/** Tabs: a tab strip and one panel per child, all but the current one hidden. Inputs: key,
 * component and the drawn children. */
export function tabs(key, component, kids) {
  invariant(kids.length === component.labels.length, "one child per tab");
  const strip = h("div", "strip", "tabs", {
    attrs: { role: "tablist" },
    on: "arrows",
    arg: saving({ id: component.id, values: component.labels.map((_, index) => String(index)) }, component),
    kids: component.labels.map((label, index) => h("button", `t${index}`, "tab", {
      attrs: { type: "button", role: "tab" },
      text: label,
      on: "tab",
      arg: saving({ id: component.id, index }, component),
    })),
  });
  const panels = kids.map((kid, at) => h("div", `p${at}`, "", { attrs: { role: "tabpanel" }, kids: [kid] }));
  const node = h("div", key, "ui-tabs", {
    kids: [strip, ...panels],
    input: {
      id: component.id, kind: "tabs", first: firstValue(component), count: kids.length, saves: Boolean(component.change),
    },
  });
  return markTabs(node, component.selected);
}

/** A form: its children, then a submit button. It submits through its own handler. Inputs:
 * key, component and children. */
export function form(key, component, kids) {
  const submit = h("button", "submit", "btn primary", { attrs: { type: "submit" }, text: component.label });
  return h("form", key, "ui-form", {
    on: "submit",
    arg: actionArg(component.submit),
    kids: [...kids, h("div", "actions", "ui-form-actions", { kids: [submit] })],
  });
}

function inputsOf(node, found) {
  if (node.input) found.push(node.input);
  for (const kid of node.kids) inputsOf(kid, found);
  return found;
}

function settled(input, old, typing) {
  if (input.kind === "tabs") {
    const at = old === undefined || input.saves === true ? Number(input.first) : Number(old.value);
    return at < input.count ? String(at) : input.first;
  }
  const drafted = input.kind === "field" && input.id === typing && old?.value !== old?.first;
  const same = old !== undefined && old.first === input.first && input.saves !== true;
  const kept = same || drafted ? old.value : input.first;
  return CHOICE_KINDS.has(input.kind) ? offeredValue(input, kept) : kept;
}

/** The held entries of folds and menus that only changed their name, by the new name: when as
 * many of one title came as went, they pair in order. Inputs: the tree's inputs and the held
 * values. Output: a map from new name to old entry. */
function renamed(inputs, held) {
  const ids = new Set(inputs.map((input) => input.id));
  const went = [...held].filter(([id, entry]) => entry.title !== undefined && !ids.has(id)).map(([, entry]) => entry);
  const came = inputs.filter((input) => input.title !== undefined && !held.has(input.id));
  const found = new Map();
  for (const title of new Set(went.map((entry) => entry.title))) {
    const olds = went.filter((entry) => entry.title === title);
    const news = came.filter((input) => input.title === title);
    if (olds.length === news.length) news.forEach((input, at) => found.set(input.id, olds[at]));
  }
  return found;
}

const COUNTER = /\.turn\d+$/u;
const TYPED_KINDS = new Set(["field", "switch", ...CHOICE_KINDS]);
export const KEPT_TYPED_MAX = 64;

/** Which actions read each input, and which inputs save on a pick. Inputs: the node and the
 * two collections to fill. */
function usesOf(node, takers, saving) {
  const { arg } = node;
  if (arg?.change) saving.add(arg.id);
  for (const id of arg?.inputs ?? []) takers.set(id, [...(takers.get(id) ?? []), arg.id]);
  for (const kid of node.kids) usesOf(kid, takers, saving);
}

/** Whether an input is one the owner filled in before: the same kind and the same id, read by
 * one of the same actions. A page marks a field's turn counter by ending its id in `.turn<n>`,
 * and only that ending of a field may differ: any other number names a thing, as an account. Inputs: the kept entry, the input and
 * the actions that read it. Output: a boolean. */
function samePlace(kept, input, takers) {
  const place = (id) => (input.kind === "field" ? id.replace(COUNTER, "") : id);
  if (kept.kind !== input.kind || place(kept.id) !== place(input.id)) return false;
  if (kept.takers.length === 0) return takers.length === 0 && kept.id === input.id;
  return takers.some((action) => kept.takers.includes(action));
}

/** What the owner had filled in and the page has not taken, to give back after its plugin is
 * started again. Inputs: the held values and what was already kept. Output: the newest
 * KEPT_TYPED_MAX entries. */
export function typedIn(held, kept) {
  const found = [...held].filter(([, entry]) => entry.typed).map(([id, entry]) => ({ ...entry, id }));
  const fresh = kept.filter((old) => found.every((entry) => !samePlace(old, entry, entry.takers)));
  return [...fresh, ...found].slice(-KEPT_TYPED_MAX);
}

/** Brings the held values up to date with a new view tree: a new input starts at its first
 * value, a held value stays while its first value is unchanged, a pick the choices no longer
 * offer falls back to the selected choice, and an input the tree no longer holds is dropped.
 * The field being typed in keeps a changed value whatever its first value becomes. A kept
 * entry goes back into the input of its place when that starts from what it started from, or
 * from nothing while the page only echoed the owner, and leaves kept either way. Inputs:
 * the tree, the map of input id to {first, value}, the focused input's id, if any, and kept. */
export function settle(tree, held, typing, kept = []) {
  const next = new Map();
  const inputs = inputsOf(tree, []);
  const olds = renamed(inputs, held);
  const takers = new Map();
  const saving = new Set();
  usesOf(tree, takers, saving);
  for (const input of inputs) {
    invariant(!next.has(input.id), "input ids are unique");
    const old = held.get(input.id) ?? olds.get(input.id);
    const readers = takers.get(input.id) ?? [];
    const own = kept.findIndex((entry) => entry.id === input.id && samePlace(entry, input, readers));
    const at = own < 0 ? kept.findIndex((entry) => samePlace(entry, input, readers)) : own;
    const [was] = at < 0 ? [] : kept.splice(at, 1);
    const back = was !== undefined && (was.first === input.first || (input.first === "" && was.first === was.value));
    let value = settled(input, old, typing);
    if (back) value = CHOICE_KINDS.has(input.kind) ? offeredValue(input, was.value) : was.value;
    const typed = !saving.has(input.id) && TYPED_KINDS.has(input.kind) && (back || (old?.typed === true && old.value === value));
    const near = old?.near === undefined ? {} : { near: old.near };
    next.set(input.id, { first: input.first, value, title: input.title, kind: input.kind, takers: readers, typed, ...near });
  }
  held.clear();
  for (const [id, entry] of next) held.set(id, entry);
}

/** A fold or a menu as the owner left it. An open menu names its list a menu, so a native
 * view under it hides. Inputs: the node and whether it is open. */
function opened(node, open) {
  const { open: _, ...attrs } = node.attrs;
  const drawn = { ...node, attrs: open ? { ...attrs, open: "" } : attrs };
  if (node.input.kind === "fold") return drawn;
  const [summary, list] = node.kids;
  const marked = { ...list, attrs: open ? { role: "menu", "aria-label": summary.attrs["aria-label"] } : {} };
  return { ...drawn, kids: [{ ...summary, attrs: { ...summary.attrs, "aria-expanded": String(open) } }, marked] };
}

function liveNode(node, held) {
  const input = node.input;
  const entry = held.get(input.id);
  invariant(entry !== undefined, `${input.id} has a held value`);
  switch (input.kind) {
    case "field": case "select": return { ...node, value: entry.value };
    case "switch": return { ...node, attrs: { ...node.attrs, "aria-checked": entry.value } };
    case "segmented": case "radio_group": return markChoices(node, entry.value, entry.near);
    case "fold": case "menu": return opened(node, entry.value === "true");
    default: return markTabs(node, Number(entry.value));
  }
}

const given = (entry) => (entry?.kind === "switch" ? entry.value === "true" : (entry?.value ?? "").trim() !== "");

/** A waiting button as the held values leave it: on and alone once one of its inputs holds
 * something, else off beside its reason. */
function awaited(node, held) {
  if (!node.needs.some((id) => given(held.get(id)))) return node;
  const { "aria-disabled": _off, "aria-describedby": _why, ...attrs } = node.kids[0].attrs;
  return { ...node, kids: [{ ...node.kids[0], attrs }] };
}

/** The view tree with every input's held value in it. A node with no input below it stays
 * the same object. Inputs: the tree and the held values. Output: the tree to draw. */
export function resolve(node, held) {
  const kids = node.kids.map((kid) => resolve(kid, held));
  const moved = kids.some((kid, at) => kid !== node.kids[at]);
  const next = moved ? { ...node, kids } : node;
  if (node.needs) return awaited(next, held);
  return node.input ? liveNode(next, held) : next;
}

/** The values an action sends: one text per input id it names, empty for an id not held.
 * Inputs: the held values and the ids. Output: an object with own keys. */
export function collect(held, ids) {
  return Object.fromEntries(ids.map((id) => [id, held.get(id)?.value ?? ""]));
}
