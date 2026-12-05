import { createContext, useContext, useId, useRef, useState, type ReactElement } from "react";
import type {
  Action, CheckedPage, Column, Component, DiffKind, DiffLine, KvRow, Node, TableRow, Tone,
} from "../../../../crates/sdk/ts/src/ui.ts";
import { Button } from "../ui/button";
import {
  EmptyState, LoadError, Notice, NotReady, StatusBadge, type Tone as BadgeTone,
} from "../ui/feedback";
import { Select, TextArea, TextField } from "../ui/field";
import { Icon, ICON_NAMES, type IconName } from "../ui/icon";
import { Dialog, Drawer } from "../ui/overlay";
import { Segmented, Switch } from "../ui/toggle";
import { MarkdownView } from "./markdown";
import "./page.css";

/** The widest gap class the stylesheet has; a larger gap draws at this one. */
const GAP_CLASS_MAX = 6;

/** What a drawn page asks of its host: run an action with its inputs' values, close the
 * page's dialog or drawer, render again after a load error, or open an https link the owner
 * clicked in the system browser. */
export interface PageHost {
  act(id: string, inputs: Readonly<Record<string, string>>): void;
  close(): void;
  retry(): void;
  open(href: string): void;
}

/** One drawn node kept between renders: the node it drew, its children's elements and its own
 * element, reused whole when the node and every child element are unchanged. */
interface Drawn {
  readonly node: Node;
  readonly kids: readonly ReactElement[];
  readonly element: ReactElement;
}

/** The host, the live input values and the page's DOM id prefix (so a plugin id never meets
 * the app's own ids), shared by every drawn node through one stable object. */
interface Live {
  readonly host: { current: PageHost };
  readonly values: Map<string, string>;
  readonly prefix: string;
}

const LiveContext = createContext<Live | null>(null);

/** Throws when a renderer belief is broken. Inputs: the belief and what it says. */
function assert(condition: boolean, message: string): asserts condition {
  if (!condition) throw new Error(`render invariant: ${message}`);
}

/** Draws a checked page with the desktop's own components. An update redraws only the nodes
 * whose component or any descendant changed: an unchanged subtree keeps its element, which
 * React skips. Inputs: the checked page and the host. Output: the page. */
export function PageView({ page, host }: { page: CheckedPage; host: PageHost }) {
  const hostRef = useRef(host);
  hostRef.current = host;
  const prefix = useId();
  const [live] = useState<Live>(() => ({ host: hostRef, values: new Map(), prefix }));
  const kept = useRef<readonly (Drawn | undefined)[]>([]);
  const drawn = drawPage(page, kept.current);
  kept.current = drawn;
  const root = drawn[page.root];
  assert(root !== undefined, "the root is drawn");
  return <LiveContext.Provider value={live}>{root.element}</LiveContext.Provider>;
}

/** Draws every node reachable from the root, children before parents, reusing a kept node's
 * element when its node is equal and its children's elements are the kept ones. Inputs: the
 * page and the nodes kept from the last draw. Output: the drawn nodes by index. */
export function drawPage(
  page: CheckedPage,
  kept: readonly (Drawn | undefined)[],
): (Drawn | undefined)[] {
  assert(page.root < page.nodes.length, "the root is in the page");
  const out: (Drawn | undefined)[] = new Array(page.nodes.length);
  const order = postOrder(page);
  for (const at of order) {
    const node = page.nodes[at]!;
    const kids = (node.children ?? []).map((child) => out[child]!.element);
    const old = kept[at];
    const same = old !== undefined && old.kids.length === kids.length
      && old.kids.every((kid, index) => kid === kids[index]) && sameNode(old.node, node);
    const element = <NodeView key={nodeKey(node, at)} node={node} kids={kids} />;
    out[at] = same ? old : { node, kids, element };
  }
  assert(out[page.root] !== undefined, "the root is drawn");
  return out;
}

/** The nodes under the root, each after all its children. Input: a checked page, whose
 * children form one tree. Output: the indexes. */
function postOrder(page: CheckedPage): number[] {
  const out: number[] = [];
  const stack: [number, boolean][] = [[page.root, false]];
  while (stack.length > 0) {
    const [at, expanded] = stack.pop()!;
    if (expanded) { out.push(at); continue; }
    stack.push([at, true]);
    for (const child of [...(page.nodes[at]!.children ?? [])].reverse()) stack.push([child, false]);
  }
  assert(out.length <= page.nodes.length, "a tree visits each node once");
  assert(out[out.length - 1] === page.root, "the root comes last");
  return out;
}

/** Whether two nodes draw the same. Inputs: the nodes. Output: the answer. */
function sameNode(left: Node, right: Node): boolean {
  return left === right || JSON.stringify(left) === JSON.stringify(right);
}

/** A React key: the node index, plus the node's stable id when it has one. Inputs: the node
 * and its index. Output: the key. */
function nodeKey(node: Node, at: number): string {
  const component = node.component as { readonly id?: string; readonly action?: Action | null };
  const id = component.id ?? component.action?.id;
  return id === undefined ? `${at}` : `${at}:${id}`;
}

/** The live values and host for a drawn node. Output: the shared object. */
function useLive(): Live {
  const live = useContext(LiveContext);
  assert(live !== null, "a node is drawn inside a PageView");
  return live;
}

/** One node drawn with its already drawn children. Inputs: the node and the children. */
function NodeView({ node, kids }: { node: Node; kids: readonly ReactElement[] }) {
  const component = node.component;
  switch (component.kind) {
    case "stack": {
      const gap = Math.min(component.gap, GAP_CLASS_MAX);
      return <div className={`ui-stack ui-${component.direction} ui-gap-${gap}`}>{kids}</div>;
    }
    case "list":
      return <ul className="ui-list">{kids.map((kid) => <li key={kid.key}>{kid}</li>)}</ul>;
    case "list_row": case "card": {
      const action = component.action ?? null;
      return <Pressable kind={component.kind} action={action}>{kids}</Pressable>;
    }
    case "dialog": return <DialogNode title={component.title}>{kids}</DialogNode>;
    case "drawer": return <DrawerNode title={component.title}>{kids}</DrawerNode>;
    case "tabs": {
      const { id, labels, selected } = component;
      return <TabsNode id={id} labels={labels} selected={selected}>{kids}</TabsNode>;
    }
    case "split": {
      assert(kids.length === 2, "a split holds two children");
      return <div className={`ui-split ui-${component.direction}`}>
        <div className="ui-split-side" style={{ flexBasis: `${component.ratio}%` }}>{kids[0]}</div>
        <div className="ui-split-side ui-split-rest">{kids[1]}</div>
      </div>;
    }
    case "grid": {
      const columns = `repeat(${component.columns}, minmax(0, 1fr))`;
      const style = { display: "grid", gridTemplateColumns: columns };
      return <div className="ui-stack ui-gap-3" style={style}>{kids}</div>;
    }
    case "form":
      return <FormNode label={component.label} submit={component.submit}>{kids}</FormNode>;
    default: return <LeafNode component={component} />;
  }
}

/** A list row or card, pressable when it has an action. Inputs: which, its action, children. */
function Pressable({ kind, action, children }: {
  kind: "list_row" | "card"; action: Action | null; children: readonly ReactElement[];
}) {
  const live = useLive();
  const className = kind === "card" ? "ui-card" : "ui-list-row";
  if (action === null) return <div className={className}>{children}</div>;
  return <button type="button" className={`${className} ui-pressable`}
    onClick={() => act(live, action)}>{children}</button>;
}

/** The page's dialog, open while drawn. Inputs: its title and children. */
function DialogNode({ title, children }: { title: string; children: readonly ReactElement[] }) {
  const live = useLive();
  return <Dialog open title={title} onClose={() => live.host.current.close()}>{children}</Dialog>;
}

/** The page's drawer, open while drawn. Inputs: its title and children. */
function DrawerNode({ title, children }: { title: string; children: readonly ReactElement[] }) {
  const live = useLive();
  return <Drawer open title={title} onClose={() => live.host.current.close()}>{children}</Drawer>;
}

/** Tabs: a tab strip and every tab's child, all but the selected one hidden, so inputs in
 * other tabs keep their values; the choice is an input value. A redraw with another
 * `selected` keeps the panels and the owner's tab, so no typed value is lost. Inputs: the
 * input id, the labels, the first selected index and one child per label. */
function TabsNode({ id, labels, selected, children }: {
  id: string; labels: readonly string[]; selected: number; children: readonly ReactElement[];
}) {
  assert(children.length === labels.length, "one child per tab");
  const live = useLive();
  const [current, setCurrent] = useState(selected);
  live.values.set(id, String(current));
  return <div className="ui-tabs">
    <div className="tabs" role="tablist">
      {labels.map((label, index) => <button key={index} type="button" role="tab" className="tab"
        aria-selected={index === current} tabIndex={index === current ? 0 : -1}
        onClick={() => setCurrent(index)}>{label}</button>)}
    </div>
    {children.map((child, index) => <div key={index} role="tabpanel" hidden={index !== current}>
      {child}
    </div>)}
  </div>;
}

/** A form: its inputs, then a submit button that runs the submit action with every input's
 * value; the values reach the plugin only through that action. Inputs: the button label, the
 * submit action and the children. */
function FormNode({ label, submit, children }: {
  label: string; submit: Action; children: readonly ReactElement[];
}) {
  const live = useLive();
  return <form className="ui-form" onSubmit={(event) => { event.preventDefault(); act(live, submit); }}>
    {children}
    <div className="ui-form-actions"><Button type="submit" variant="primary">{label}</Button></div>
  </form>;
}

/** A table: a header row of the column labels, then one row per row; a row with an action is
 * pressable by click, Enter or Space. Inputs: the columns and the rows. */
function TableNode({ columns, rows }: {
  columns: readonly Column[]; rows: readonly TableRow[];
}) {
  const live = useLive();
  return <table className="ui-table">
    <thead><tr>{columns.map((column, index) => <th key={index}>{column.label}</th>)}</tr></thead>
    <tbody>{rows.map((row, index) => {
      const cells = row.cells.map((cell, at) => <td key={at}>{cell}</td>);
      const action = row.action ?? null;
      if (action === null) return <tr key={index}>{cells}</tr>;
      return <tr key={index} className="ui-pressable" tabIndex={0} onClick={() => act(live, action)}
        onKeyDown={(event) => {
          if (event.key !== "Enter" && event.key !== " ") return;
          event.preventDefault();
          act(live, action);
        }}>{cells}</tr>;
    })}</tbody>
  </table>;
}

/** The mark drawn before a diff line of each kind, so the kind never rests on colour alone. */
const DIFF_MARKS: Readonly<Record<DiffKind, string>> = { hunk: "", context: " ", add: "+", remove: "-", no_newline: "\\" };

/** A diff: its path, then one row per line with its mark, added and removed lines as ins and
 * del with a hidden label, and a clipped line ending in an ellipsis. Every text is drawn as
 * text, and nothing in it is a link. Inputs: the path and the lines. */
function DiffNode({ path, lines }: { path: string; lines: readonly DiffLine[] }) {
  return <div className="ui-diff" role="group" aria-label={`Diff of ${path}`} tabIndex={0}>
    <div className="ui-diff-path">{path}</div>
    {lines.map((line, index) => {
      const shown = `${DIFF_MARKS[line.kind]}${line.text}${line.clipped ? "\u2026" : ""}`;
      switch (line.kind) {
        case "add": return <ins key={index} className="ui-diff-row added"><span className="visually-hidden">Added: </span>{shown}</ins>;
        case "remove": return <del key={index} className="ui-diff-row removed"><span className="visually-hidden">Removed: </span>{shown}</del>;
        case "hunk": return <span key={index} className="ui-diff-row hunk">{shown}</span>;
        case "context": case "no_newline": return <span key={index} className="ui-diff-row">{shown}</span>;
      }
    })}
  </div>;
}

/** A key-value list: each key muted, each value in its tone. Input: the rows. */
function KvNode({ rows }: { rows: readonly KvRow[] }) {
  return <dl className="ui-kv">
    {rows.map((row, index) => <div key={index} className="ui-kv-row">
      <dt className="ui-tone-muted">{row.key}</dt><dd className={textClass(row.tone)}>{row.value}</dd>
    </div>)}
  </dl>;
}

/** A message in a card: its author in its tone, its time muted beside it, then its text.
 * Input: the message component. */
function MessageNode({ message }: { message: Extract<Component, { kind: "message" }> }) {
  const { author, tone, text } = message;
  const time = message.time ?? null;
  return <article className="ui-card">
    <header className="ui-stack ui-row ui-gap-2">
      <strong className={textClass(tone)}>{author}</strong>
      {time === null ? null : <span className="ui-text ui-tone-muted">{time}</span>}
    </header>
    <p className="ui-text">{text}</p>
  </article>;
}

/** Runs an action with the current values of the inputs it names. Inputs: the live object
 * and the action. */
function act(live: Live, action: Action): void {
  const inputs: Record<string, string> = {};
  for (const input of action.inputs ?? []) inputs[input] = live.values.get(input) ?? "";
  assert(Object.keys(inputs).length <= (action.inputs ?? []).length, "only named inputs go");
  live.host.current.act(action.id, inputs);
}

/** The badge tone for a page tone. Input: the tone. Output: the badge tone. */
function badgeTone(tone: Tone): BadgeTone {
  if (tone === "success") return "ok";
  if (tone === "warning") return "warn";
  if (tone === "danger") return "danger";
  return tone === "accent" ? "info" : "neutral";
}

/** The class of a text in a tone: muted text is dimmed, other tones use the app's tone
 * colours. Input: the tone. Output: the class list. */
function textClass(tone: Tone): string {
  if (tone === "muted") return "ui-text ui-tone-muted";
  const badge = badgeTone(tone);
  return badge === "neutral" ? "ui-text" : `ui-text tone-${badge}`;
}

/** The notice tone for a page tone. Input: the tone. Output: the notice tone. */
function noticeTone(tone: Tone): "warn" | "info" | "ok" | "danger" {
  const badge = badgeTone(tone);
  return badge === "neutral" ? "info" : badge;
}

/** A component without children. Input: the component. */
function LeafNode({ component }: { component: Component }) {
  const live = useLive();
  switch (component.kind) {
    case "heading": return <h3 className="ui-heading">{component.text}</h3>;
    case "text": return <p className={textClass(component.tone)}>{component.text}</p>;
    case "status_chip":
      return <StatusBadge word={component.text} tone={badgeTone(component.tone)} />;
    case "notice": return <Notice tone={noticeTone(component.tone)}>{component.text}</Notice>;
    case "empty": return <EmptyState compact title={component.text} />;
    case "loading": return <p className="ui-text ui-tone-muted" role="status">{component.text}</p>;
    case "load_error":
      return <LoadError message={component.text} onRetry={() => live.host.current.retry()} />;
    case "key_list": return <KeyListNode title={component.title} rows={component.rows} />;
    case "table": return <TableNode columns={component.columns} rows={component.rows} />;
    case "kv": return <KvNode rows={component.rows} />;
    case "message": return <MessageNode message={component} />;
    case "diff": return <DiffNode path={component.path} lines={component.lines} />;
    case "markdown":
      return <MarkdownView source={component.text} plugin onOpenLink={(href) => live.host.current.open(href)} />;
    case "icon": {
      const name = component.name as IconName;
      return ICON_NAMES.includes(name) ? <Icon name={name} /> : null;
    }
    case "desktop_only": return <NotReady compact what={component.title} />;
    case "button": {
      const { action, label } = component;
      return <Button onClick={() => act(live, action)}>{label}</Button>;
    }
    default: return <InputNode key={firstValue(component)} component={component} />;
  }
}

/** A key list in the shortcuts dialog's markup: an optional title, then each key and what it
 * does. Inputs: the title and the rows. */
function KeyListNode({ title, rows }: {
  title: string; rows: readonly { keys: string; meaning: string }[];
}) {
  const list = <dl className="shortcuts">
    {rows.map(({ keys, meaning }, index) => <div key={index} className="shortcut">
      <dt><kbd>{keys}</kbd></dt><dd>{meaning}</dd>
    </div>)}
  </dl>;
  if (title === "") return list;
  return <section className="ui-keys"><h3 className="ui-heading">{title}</h3>{list}</section>;
}

/** An input component, holding its value and sharing it with the actions that name it.
 * Input: the component. */
function InputNode({ component }: { component: Component }) {
  const live = useLive();
  const first = firstValue(component);
  const [value, setValue] = useState(first);
  assert(component.kind !== "owner_confirmation", "ui checks refuse the owner confirmation");
  switch (component.kind) {
    case "field": {
      live.values.set(component.id, value);
      const Input = component.multiline ? TextArea : TextField;
      return <Input id={`${live.prefix}-${component.id}`} label={component.label} value={value}
        onValue={setValue} />;
    }
    case "switch":
      live.values.set(component.id, value);
      return <Switch id={`${live.prefix}-${component.id}`} label={component.label}
        checked={value === "true"}
        onChecked={(on) => setValue(String(on))} />;
    case "select": case "segmented": {
      const shown = offeredValue(component, value);
      live.values.set(component.id, shown);
      const options = component.choices.map((choice) => ({ ...choice }));
      const { id, label } = component;
      if (component.kind === "segmented") {
        return <Segmented label={label} value={shown} options={options} onValue={setValue} />;
      }
      const domId = `${live.prefix}-${id}`;
      return <Select id={domId} label={label} value={shown} options={options} onValue={setValue} />;
    }
    default: throw new Error(`render invariant: ${component.kind} is not an input`);
  }
}

/** The value a select or segmented input shows and sends: the owner's pick while the current
 * choices still offer it, else the selected choice, so no action names a value a redraw took
 * away. Inputs: the component and the held value. Output: a value of one current choice. */
export function offeredValue(
  component: Extract<Component, { kind: "select" | "segmented" }>,
  value: string,
): string {
  assert(component.choices.length > 0, "a choice input offers a choice");
  const offered = component.choices.some((choice) => choice.value === value);
  const shown = offered ? value : firstValue(component);
  assert(component.choices.some((choice) => choice.value === shown), "a current choice");
  return shown;
}

/** The value an input starts with. Input: the component. Output: the value as text. */
function firstValue(component: Component): string {
  if (component.kind === "field") return component.value;
  if (component.kind === "switch") return String(component.on);
  if (component.kind === "select" || component.kind === "segmented") {
    return component.choices[component.selected]!.value;
  }
  return "";
}
