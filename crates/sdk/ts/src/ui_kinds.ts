/** One key and what it does, as a key list shows it. */
export type KeyHint = { readonly keys: string; readonly meaning: string };
/** How much weight a button is drawn with; one without it is a plain button. */
export type Look = "primary" | "quiet" | "danger";
/** What an owner key or click asks `act` to do: a page-unique id and the input ids it takes. */
export type Action = { readonly id: string; readonly inputs?: readonly string[] };
/** What a button waits for: it stays off, with `why` beside it, until one of the `any` inputs
 * holds something: a field more than blanks, a switch on, a radio group a pick. */
export type Needs = { readonly any: readonly string[]; readonly why: string };
/** One option of a select, segmented control or radio group: the value sent and the label shown. */
export type Choice = { readonly value: string; readonly label: string };
/** The colour role of a text, chip or notice, mapped by each client to its own theme. */
export type Tone = "normal" | "muted" | "accent" | "success" | "warning" | "danger";
/** One table column: its header label and an optional TUI-only width hint in cells. */
export type Column = { readonly label: string; readonly width?: number | null };
/** One table row: a cell per column in column order, and the action a press runs, if any. */
export type TableRow = { readonly cells: readonly string[]; readonly action?: Action | null };
/** One key-value pair: the key, the value and the value's colour role. */
export type KvRow = { readonly key: string; readonly value: string; readonly tone: Tone };
/** The kind of one diff line: a hunk header, an unchanged, added or removed line, or the
 * note that the file ends without a newline. */
export type DiffKind = "hunk" | "context" | "add" | "remove" | "no_newline";
/** One diff line: its kind, its text after the kind's mark, and whether the text was cut. */
export type DiffLine = { readonly kind: DiffKind; readonly text: string; readonly clipped: boolean };

/** One bar of a chart: its axis label, one height per series, stacked, and each height's
 * words as the owner reads it. */
export type ChartBar = {
  readonly label: string; readonly values: readonly number[]; readonly texts: readonly string[];
};

/** The components a page is built from, mirroring the Rust `ui::Component`. Containers are
 * stack, list, list_row, card, dialog, drawer, tabs, split, grid, form, menu and fold. A menu
 * holds at most ITEMS_MAX buttons; a fold hides its children under a title until opened. `owner_confirmation`
 * is reserved for the clients and refused in any page. A split holds exactly two children; a
 * grid sets its children in rows of 1 to GRID_COLUMNS_MAX cells; a form submits every input
 * under it, in drawing order. A message is one author, tone, plain text and optional time. A
 * meter is one share of a whole: `percent` from 0 to 100 as a bar, and the words that say it. A
 * radio group takes one of its choices and may start with none picked. */
export type Component =
  | { readonly kind: "stack"; readonly direction: "row" | "column"; readonly gap: number }
  | { readonly kind: "heading"; readonly text: string }
  | { readonly kind: "text"; readonly text: string; readonly tone: Tone }
  | { readonly kind: "button"; readonly label: string; readonly action: Action;
      readonly key?: string | null; readonly look?: Look | null; readonly icon?: string | null;
      readonly needs?: Needs | null }
  | { readonly kind: "list"; readonly selectable: boolean }
  | { readonly kind: "list_row"; readonly action?: Action | null; readonly icon?: string | null;
      readonly current?: boolean | null }
  | { readonly kind: "card"; readonly action?: Action | null }
  | { readonly kind: "key_list"; readonly title: string; readonly rows: readonly KeyHint[];
      readonly key_width?: number | null }
  | { readonly kind: "field"; readonly id: string; readonly label: string;
      readonly value: string; readonly multiline: boolean; readonly focus?: boolean | null }
  | { readonly kind: "select" | "segmented"; readonly id: string; readonly label: string;
      readonly choices: readonly Choice[]; readonly selected: number;
      readonly change?: Action | null }
  | { readonly kind: "radio_group"; readonly id: string; readonly label: string;
      readonly choices: readonly Choice[]; readonly selected?: number | null }
  | { readonly kind: "switch"; readonly id: string; readonly label: string;
      readonly on: boolean; readonly change?: Action | null }
  | { readonly kind: "dialog" | "drawer"; readonly title: string; readonly close?: string | null }
  | { readonly kind: "tabs"; readonly id: string; readonly labels: readonly string[];
      readonly selected: number; readonly change?: Action | null }
  | { readonly kind: "status_chip" | "notice"; readonly text: string; readonly tone: Tone }
  | { readonly kind: "empty" | "loading" | "load_error"; readonly text: string }
  | { readonly kind: "icon"; readonly name: string }
  | { readonly kind: "desktop_only"; readonly feature: "chart" | "terminal" | "graph" | "editor";
      readonly title: string; readonly handle?: string }
  | { readonly kind: "split"; readonly direction: "row" | "column"; readonly ratio: number;
      readonly fill?: boolean | null }
  | { readonly kind: "table"; readonly columns: readonly Column[];
      readonly rows: readonly TableRow[] }
  | { readonly kind: "kv"; readonly rows: readonly KvRow[] }
  | { readonly kind: "form"; readonly id: string; readonly label: string;
      readonly submit: Action }
  | { readonly kind: "markdown"; readonly text: string }
  | { readonly kind: "diff"; readonly path: string; readonly lines: readonly DiffLine[] }
  | { readonly kind: "grid"; readonly columns: number }
  | { readonly kind: "message"; readonly author: string; readonly tone: Tone;
      readonly text: string; readonly time?: string | null }
  | { readonly kind: "chart"; readonly title: string; readonly series: readonly string[];
      readonly bars: readonly ChartBar[] }
  | { readonly kind: "meter"; readonly label: string; readonly percent: number;
      readonly text: string; readonly tone: Tone }
  | { readonly kind: "menu"; readonly label: string }
  | { readonly kind: "fold"; readonly title: string; readonly open: boolean }
  | { readonly kind: "owner_confirmation" };
