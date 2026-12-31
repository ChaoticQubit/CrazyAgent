#![forbid(unsafe_code)]

mod check;
mod plain;
mod route;

pub use check::{check, check_input, decode_reply, is_bidi_control, is_refused_control};
pub use plain::{
    diff_line, hidden_char, hidden_text, marked, plain_text, visible_text, without_hidden,
};

pub use sdk::MARKS_MAX;

pub use route::{PAGE_MAIN, PageId, Target, TargetId};

use serde::{Deserialize, Serialize};

/// The most nodes one page may hold.
pub const NODES_MAX: usize = 2_048;
/// The most levels from the root to the deepest node, the root counting as one.
pub const DEPTH_MAX: usize = 16;
/// The most bytes one text value of a node may hold, as UTF-8.
pub const TEXT_BYTES_MAX: usize = 8_192;
/// The most items one list inside a node, or the reply's kinds, may hold.
pub const ITEMS_MAX: usize = 64;
/// The most characters one of a client's arrow glyphs may hold.
pub const ARROW_CHARS_MAX: usize = 4;
/// The most bytes one field id, action id or event kind may hold.
pub const ID_BYTES_MAX: usize = 192;
/// The most bytes of an action name that leads an action id, before its `:` and target.
pub const ACTION_NAME_BYTES_MAX: usize = 63;
/// The most bytes one route id may hold.
pub const PAGE_ID_BYTES_MAX: usize = 63;
/// The most bytes of an engine identity an action id may carry as its target.
pub const IDENTITY_BYTES_MAX: usize = 128;
/// The most bytes one encoded reply may hold before it is decoded.
pub const REPLY_BYTES_MAX: usize = 4_194_304;
/// The widest a node may ask to be, in terminal cells.
pub const WIDTH_CELLS_MAX: u16 = 1_024;
/// The most columns one table may hold.
pub const TABLE_COLUMNS_MAX: usize = 8;
/// The smallest share, in percent, a split gives its first child.
pub const SPLIT_RATIO_MIN: u8 = 10;
/// The largest share, in percent, a split gives its first child.
pub const SPLIT_RATIO_MAX: u8 = 90;
/// The most columns one grid may set its children in.
pub const GRID_COLUMNS_MAX: u8 = 4;
/// The most series one chart may stack.
pub const CHART_SERIES_MAX: usize = 3;
/// The most UTF-8 bytes one Markdown document may hold.
pub const MARKDOWN_BYTES_MAX: usize = 1_048_576;
/// The most lines one diff may hold.
pub const DIFF_LINES_MAX: usize = 512;
/// The most UTF-8 bytes all the line texts of one diff may hold together.
pub const DIFF_BYTES_MAX: usize = 98_304;
/// The most bytes of text a page may ask its client to keep for it, as UTF-8.
pub const KEEP_BYTES_MAX: usize = 1_024;
/// The icons a button or a list row may name, sorted: the 2.4.4 set.
pub const ICON_NAMES: &[&str] = &[
    "arrow-left",
    "arrow-right",
    "blocks",
    "book-open",
    "bot",
    "boxes",
    "brain",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "circle-alert",
    "circle-check",
    "circle-dashed",
    "circle-pause",
    "circle-stop",
    "circle-x",
    "clock",
    "copy",
    "cpu",
    "ellipsis",
    "external-link",
    "file",
    "file-code",
    "file-image",
    "file-spreadsheet",
    "file-text",
    "folder",
    "folder-input",
    "folder-open",
    "folder-plus",
    "funnel",
    "git-branch",
    "globe",
    "hard-drive",
    "hourglass",
    "house",
    "inbox",
    "info",
    "key-round",
    "layers",
    "layout-template",
    "lightbulb",
    "link",
    "list-checks",
    "loader-circle",
    "lock",
    "log-in",
    "log-out",
    "message-square",
    "minus",
    "monitor",
    "moon",
    "palette",
    "pencil",
    "plug",
    "plus",
    "power-off",
    "puzzle",
    "refresh-cw",
    "search",
    "send",
    "server",
    "settings",
    "shield-check",
    "sparkles",
    "square",
    "square-terminal",
    "sun",
    "swords",
    "terminal",
    "trash",
    "trending-up",
    "triangle-alert",
    "upload",
    "user-round",
    "users",
    "wifi-off",
    "wrench",
    "x",
    "zap",
];

const _: () = assert!(NODES_MAX <= u16::MAX as usize);
const _: () = assert!(DEPTH_MAX <= NODES_MAX);
const _: () = assert!(ITEMS_MAX <= u16::MAX as usize);
const _: () = assert!(TABLE_COLUMNS_MAX <= ITEMS_MAX);
const _: () =
    assert!(SPLIT_RATIO_MIN > 0 && SPLIT_RATIO_MIN < SPLIT_RATIO_MAX && SPLIT_RATIO_MAX < 100);
const _: () = assert!(GRID_COLUMNS_MAX > 1 && GRID_COLUMNS_MAX as usize <= TABLE_COLUMNS_MAX);
const _: () = assert!(PAGE_ID_BYTES_MAX <= ID_BYTES_MAX);
const _: () = assert!(ACTION_NAME_BYTES_MAX + 1 + IDENTITY_BYTES_MAX <= ID_BYTES_MAX);
const _: () = assert!(REPLY_BYTES_MAX >= NODES_MAX * 64);
const _: () = assert!(TEXT_BYTES_MAX < MARKDOWN_BYTES_MAX);
const _: () = assert!(KEEP_BYTES_MAX < TEXT_BYTES_MAX);
const _: () = assert!(MARKDOWN_BYTES_MAX < REPLY_BYTES_MAX / 2);
const _: () = assert!(TEXT_BYTES_MAX < DIFF_BYTES_MAX && DIFF_BYTES_MAX < MARKDOWN_BYTES_MAX);

/// Which client asks a plugin for a page; a plugin may return different trees to each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Client {
    Desktop,
    Tui,
}

/// One key and what it does, as a key list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyHint {
    pub keys: String,
    pub meaning: String,
}

/// The arrow glyphs a client draws, so a plugin writes arrows the way its client shows them
/// (the TUI's ASCII set, for one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arrows {
    pub left: String,
    pub right: String,
    pub up: String,
    pub down: String,
}

/// The key a client names its shortcuts with: Cmd on the macOS desktop, Ctrl elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Modifier {
    Cmd,
    Ctrl,
}

/// What a client hands a plugin's `render`: which client it is, the keys of its own screen,
/// its arrow glyphs and its shortcut key, the page to draw and what it is drawn for. The host
/// passes it through [`check_input`] first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderInput {
    pub client: Client,
    pub keys: Vec<KeyHint>,
    pub arrows: Arrows,
    pub modifier: Modifier,
    pub page: PageId,
    pub target: Target,
    /// What this page last asked to have kept, for this plugin, page and target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<String>,
}

/// What a plugin's `render` returns: the page, and the event kinds whose arrival draws it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderReply {
    pub page: Page,
    pub kinds: Vec<String>,
    /// Text the client hands back as [`RenderInput::keep`]; never a secret or typed text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<String>,
    /// A `go:` action the client obeys once, right after the owner's own press on this page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub go: Option<String>,
}

/// A page that passed [`check`]. Only [`check`] and [`decode_reply`] build one: the field is
/// private and it has no `Deserialize`, so a client's drawing code that takes it can never
/// see an unchecked page.
///
/// ```compile_fail
/// let _ = ui::CheckedPage(ui::Page { nodes: Vec::new(), root: 0 });
/// ```
///
/// ```compile_fail
/// let _: ui::CheckedPage = serde_json::from_str("{}").unwrap();
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedPage(Page);

impl CheckedPage {
    /// Wraps a page that [`check`] passed. Input: the page. Output: the checked page.
    pub(crate) fn passed(page: Page) -> Self {
        assert!(!page.nodes.is_empty());
        assert!(usize::from(page.root) < page.nodes.len());
        Self(page)
    }

    /// The checked page. Output: the page, read only.
    #[must_use]
    pub fn page(&self) -> &Page {
        &self.0
    }
}

/// A reply that passed [`decode_reply`]: the checked page and its checked event kinds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedReply {
    pub page: CheckedPage,
    pub kinds: Vec<String>,
    pub keep: Option<String>,
    pub go: Option<String>,
}

/// A page: a flat table of nodes, children named by index so a tree crosses any boundary as
/// plain data, and the index of the root node. Clients draw only a page that passes [`check`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub nodes: Vec<Node>,
    pub root: u16,
}

/// One node: its component, the indexes of its children in drawing order, and an optional
/// TUI-only width hint in terminal cells (a box or column width; the desktop ignores it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub component: Component,
    #[serde(default)]
    pub children: Vec<u16>,
    pub width: Option<u16>,
}

/// What an owner key or click asks the plugin's `act` to do: an id unique in the page, and the
/// ids of the input components whose values go with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub id: String,
    #[serde(default)]
    pub inputs: Vec<String>,
}

/// What a button waits for: it stays off, with `why` beside it, until one of the `any` inputs
/// holds something. A field holds something once it has more than blanks, a switch once it is
/// on and a radio group once one choice is picked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Needs {
    pub any: Vec<String>,
    pub why: String,
}

/// One option of a select, a segmented control or a radio group: the value sent and the label
/// shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

/// One column of a table: its header label, and an optional TUI-only width hint in cells
/// (None shares the room left among the unhinted columns).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub label: String,
    pub width: Option<u8>,
}

/// One row of a table: one cell per column, in column order, and the action pressing the row
/// runs, if any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableRow {
    pub cells: Vec<String>,
    pub action: Option<Action>,
}

/// One pair of a key-value list: the key, the value and the value's colour role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KvRow {
    pub key: String,
    pub value: String,
    pub tone: Tone,
}

/// One bar of a chart: its axis label, one height per series, stacked, and each height's
/// words as the owner reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartBar {
    pub label: String,
    pub values: Vec<u32>,
    pub texts: Vec<String>,
}

/// The kind of one diff line: a hunk header, an unchanged line, an added or removed line, or
/// the note that the file ends without a newline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffKind {
    Hunk,
    Context,
    Add,
    Remove,
    NoNewline,
}

/// One diff line: its kind, its text after the kind's mark, and whether the text was cut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
    pub clipped: bool,
}

/// The axis a stack or split lays its children along.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Row,
    Column,
}

/// The colour role of a text, chip or notice, mapped by each client to its own theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Normal,
    Muted,
    Accent,
    Success,
    Warning,
    Danger,
}

/// How much weight a button is drawn with; one without it is a plain button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    Primary,
    Quiet,
    Danger,
}

/// A view only the desktop can draw; the TUI shows its fallback line instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    Chart,
    Terminal,
    Graph,
}

/// The components a page is built from. Containers are stack, list, list row, card, dialog,
/// drawer, tabs, split, grid, form, menu and fold; every other component is a leaf. A menu
/// holds at most [`ITEMS_MAX`] buttons, none with needs, behind its label; a fold hides its children under a
/// title until opened. `OwnerConfirmation` is
/// reserved for the clients' own drawing and is refused in any page. A key list's `key_width`
/// is a TUI-only hint for its key column in cells; None means the longest key plus two. A
/// split holds exactly two children and gives the first `ratio` percent of the room. A form
/// draws its children and a submit button labelled `label`; its submit action names every
/// input under it in drawing order, so a press sends each value with the action. A
/// Markdown leaf holds up to [`MARKDOWN_BYTES_MAX`] bytes of checked text; clients draw its
/// blocks and never raw HTML or images. A Diff leaf holds a path and up to [`DIFF_LINES_MAX`]
/// lines, each one row with no line feed, whose texts hold at most [`DIFF_BYTES_MAX`] bytes.
/// A grid sets its children in rows of `columns` equal cells, 1 to
/// [`GRID_COLUMNS_MAX`]. A message leaf is one message: its author in its tone, its plain
/// text and an optional time label, each a checked text the library never reads as a clock.
/// A meter leaf is one share of a whole: its label, `percent` from 0 to 100 as a bar in its
/// tone, and the words that say the same, which the TUI shows alone. A radio group takes one
/// of its choices and may start with none picked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Component {
    Stack {
        direction: Direction,
        gap: u8,
    },
    Heading {
        text: String,
    },
    Text {
        text: String,
        tone: Tone,
    },
    Button {
        label: String,
        action: Action,
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        look: Option<Look>,
        /// One of [`ICON_NAMES`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        needs: Option<Needs>,
    },
    List {
        selectable: bool,
    },
    ListRow {
        action: Option<Action>,
        /// One of [`ICON_NAMES`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        /// Whether this is the row whose content is open beside or below the list.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current: Option<bool>,
    },
    Card {
        action: Option<Action>,
    },
    KeyList {
        title: String,
        rows: Vec<KeyHint>,
        key_width: Option<u8>,
    },
    Field {
        id: String,
        label: String,
        value: String,
        multiline: bool,
        /// Asks for the keyboard once, when the field first appears.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        focus: Option<bool>,
    },
    Select {
        id: String,
        label: String,
        choices: Vec<Choice>,
        selected: u16,
        /// Run when the owner picks another value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<Action>,
    },
    Segmented {
        id: String,
        label: String,
        choices: Vec<Choice>,
        selected: u16,
        /// Run when the owner picks another value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<Action>,
    },
    RadioGroup {
        id: String,
        label: String,
        choices: Vec<Choice>,
        /// The choice picked at first; None sends empty text until the owner picks one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<u16>,
    },
    Switch {
        id: String,
        label: String,
        on: bool,
        /// Run when the owner picks another value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<Action>,
    },
    Dialog {
        title: String,
        /// The action id of the button inside that Esc and a press outside stand for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        close: Option<String>,
    },
    Drawer {
        title: String,
        /// The action id of the button inside that Esc and a press outside stand for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        close: Option<String>,
    },
    Tabs {
        id: String,
        labels: Vec<String>,
        selected: u16,
        /// Run when the owner picks another value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<Action>,
    },
    StatusChip {
        text: String,
        tone: Tone,
    },
    Notice {
        text: String,
        tone: Tone,
    },
    Empty {
        text: String,
    },
    Loading {
        text: String,
    },
    LoadError {
        text: String,
    },
    Icon {
        name: String,
    },
    DesktopOnly {
        feature: Feature,
        title: String,
        /// The run a terminal node shows, by its id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handle: Option<String>,
    },
    Split {
        direction: Direction,
        ratio: u8,
        /// Takes the window's height, each side scrolling alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<bool>,
    },
    Table {
        columns: Vec<Column>,
        rows: Vec<TableRow>,
    },
    Kv {
        rows: Vec<KvRow>,
    },
    Form {
        id: String,
        label: String,
        submit: Action,
    },
    Markdown {
        text: String,
    },
    Diff {
        path: String,
        lines: Vec<DiffLine>,
    },
    Grid {
        columns: u8,
    },
    Message {
        author: String,
        tone: Tone,
        text: String,
        time: Option<String>,
    },
    Chart {
        title: String,
        series: Vec<String>,
        bars: Vec<ChartBar>,
    },
    Meter {
        label: String,
        percent: u8,
        text: String,
        tone: Tone,
    },
    Menu {
        label: String,
    },
    Fold {
        title: String,
        open: bool,
    },
    OwnerConfirmation {},
}

/// How the TUI draws a component: like the desktop, not at all, or as one fixed line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuiForm {
    Drawn,
    Nothing,
    Line(&'static str),
}

/// The line the TUI shows in place of a desktop-only view.
pub const DESKTOP_ONLY_LINE: &str = "Open in the desktop app";

impl Component {
    /// Whether this component may have children. Input: the component. Output: true for the
    /// containers named on [`Component`].
    pub fn is_container(&self) -> bool {
        matches!(
            self,
            Self::Stack { .. }
                | Self::List { .. }
                | Self::ListRow { .. }
                | Self::Card { .. }
                | Self::Dialog { .. }
                | Self::Drawer { .. }
                | Self::Tabs { .. }
                | Self::Split { .. }
                | Self::Grid { .. }
                | Self::Form { .. }
                | Self::Menu { .. }
                | Self::Fold { .. }
        )
    }

    /// How the TUI draws this component. Input: the component. Output: `Nothing` for an icon,
    /// the desktop-only line for a chart, terminal or graph, else `Drawn`.
    pub fn tui_form(&self) -> TuiForm {
        match self {
            Self::Icon { .. } => TuiForm::Nothing,
            Self::DesktopOnly { .. } => TuiForm::Line(DESKTOP_ONLY_LINE),
            _ => TuiForm::Drawn,
        }
    }
}

/// Why a reply was refused: a fixed code, and the node it was found at when there is one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiRefusal {
    pub code: &'static str,
    pub node: Option<u16>,
}

#[cfg(test)]
mod tests;
