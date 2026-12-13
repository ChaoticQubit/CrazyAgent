import type {
  KeyHint, Node, RenderInput,
} from "../../../../crates/sdk/ts/src/ui.ts";

/** The desktop's app-wide shortcuts in the order its dialog lists them, `Cmd` standing for
 * the shortcut key the client names. */
const DESKTOP_SHORTCUTS: readonly (readonly [string, string])[] = [
  ["Cmd+K", "Go to anything"],
  ["Cmd+/", "Keyboard shortcuts"],
  ["Cmd+N", "New project"],
  ["Cmd+,", "Settings"],
  ["Cmd+[  Cmd+]", "Back, forward"],
  ["Cmd+1  Cmd+2  ...", "Project tabs, in the order shown"],
  ["Enter", "Send a message or prompt"],
  ["Shift+Enter", "New line in a message or prompt"],
  ["Esc", "Close a dialog or panel"],
  ["Arrow keys", "Move a focused box in the team graph"],
];

/** The TUI help's closing note. */
const TUI_NOTE = "Letter keys work outside fields. In tmux, use Ctrl-J for a new line.";

/** What render returns: the page and the event kinds that draw it again, none here. */
type Reply = { readonly page: { readonly root: number; readonly nodes: readonly Node[] };
  readonly kinds: readonly string[] };

/** Fails loudly on a broken belief about this plugin's own output. Inputs: the condition and
 * what it means. */
function invariant(condition: boolean, belief: string): asserts condition {
  if (!condition) throw new Error(`keys help: ${belief}`);
}

/** Turns key and meaning pairs into key list rows. Input: the pairs. Output: the rows. */
function hints(pairs: readonly (readonly [string, string])[]): KeyHint[] {
  return pairs.map(([keys, meaning]) => ({ keys, meaning }));
}

/** The desktop page: the "Keyboard shortcuts" dialog with one untitled key list, each `Cmd`
 * named as the client's shortcut key. Input: the render input. Output: the nodes. */
function desktopPage(input: RenderInput): Node[] {
  const named = DESKTOP_SHORTCUTS.map(([keys, meaning]) =>
    [keys.replace(/\bCmd\b/g, input.modifier), meaning] as const);
  invariant(named.length === DESKTOP_SHORTCUTS.length, "every shortcut is listed");
  return [
    { component: { kind: "dialog", title: "Keyboard shortcuts" }, children: [1] },
    { component: { kind: "key_list", title: "", rows: hints(named) } },
  ];
}

/** The TUI page: the 74-cell "Keys" dialog with a 36-cell column (Everywhere, Text fields), a
 * 32-cell column (Lists, This screen, the client's own keys) and the closing note, arrows in
 * the client's glyphs. Input: the render input. Output: the nodes. */
function tuiPage(input: RenderInput): Node[] {
  const { left, right, up, down } = input.arrows;
  const ctrl = (key: string): string => `${input.modifier}-${key}`;
  const everywhere = hints([
    [ctrl("K"), "Go to anything"], ["Esc", "Back or cancel"], ["Tab", "Next field or panel"],
    ["Shift-Tab", "Previous"], [`Shift-${left}${right}`, "Next tab"], ["?", "This help"],
    [ctrl("Q"), "Quit"],
  ]);
  const fields = hints([
    [`${left}${right}`, "Move the cursor"], [ctrl("A E"), "Start, end"],
    [ctrl("W"), "Delete a word"], [ctrl("U"), "Clear the field"], [ctrl("J"), "New line"],
    ["Shift-Enter", "New line, if supported"],
  ]);
  const lists = hints([
    [`${up}${down}`, "Move"], ["PgUp PgDn", "Page"], ["Home End", "First, last"],
    ["/", "Filter"], ["Space", "Select"], ["Enter", "Open"],
  ]);
  const list = (title: string, rows: KeyHint[], key_width: number): Node =>
    ({ component: { kind: "key_list", title, rows, key_width } });
  return [
    { component: { kind: "dialog", title: "Keys" }, children: [1], width: 74 },
    { component: { kind: "stack", direction: "column", gap: 1 }, children: [2, 3] },
    { component: { kind: "stack", direction: "row", gap: 0 }, children: [4, 5] },
    { component: { kind: "text", text: TUI_NOTE, tone: "muted" } },
    { component: { kind: "stack", direction: "column", gap: 1 }, children: [6, 7], width: 36 },
    { component: { kind: "stack", direction: "column", gap: 2 }, children: [8, 9], width: 32 },
    list("Everywhere", everywhere, 13),
    list("Text fields", fields, 13),
    list("Lists", lists, 10),
    list("This screen", [...input.keys], 10),
  ];
}

/** Builds the keys help for the asking client: the desktop's shortcuts dialog or the TUI's
 * two-column Keys dialog. It reads nothing from the host, so it draws with the engine down.
 * Inputs: the host, unused, and the render input. Output: the page and no event kinds. */
export async function render(_host: unknown, input: RenderInput): Promise<Reply> {
  const nodes = input.client === "desktop" ? desktopPage(input) : tuiPage(input);
  invariant(nodes.length > 0, "the page has a root");
  invariant(nodes[0]?.component.kind === "dialog", "the root is a dialog");
  return { page: { root: 0, nodes }, kinds: [] };
}
