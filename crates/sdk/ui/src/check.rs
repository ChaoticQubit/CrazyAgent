use std::collections::BTreeSet;

use crate::{
    ARROW_CHARS_MAX, Action, CHART_SERIES_MAX, ChartBar, CheckedPage, CheckedReply, Choice, Column,
    Component, DEPTH_MAX, DIFF_BYTES_MAX, DIFF_LINES_MAX, DiffLine, GRID_COLUMNS_MAX, ICON_NAMES,
    ID_BYTES_MAX, ITEMS_MAX, KEEP_BYTES_MAX, KeyHint, KvRow, MARKDOWN_BYTES_MAX, NODES_MAX, Needs,
    Node, Page, PageId, REPLY_BYTES_MAX, RenderInput, RenderReply, SPLIT_RATIO_MAX,
    SPLIT_RATIO_MIN, TABLE_COLUMNS_MAX, TEXT_BYTES_MAX, TableRow, UiRefusal, WIDTH_CELLS_MAX,
};

/// Checks what a host is about to hand a plugin's `render`, with the same text rules as a
/// reply, so nothing the plugin echoes back can be refused only later. Input: the input.
/// Output: nothing, `ui_too_many_items` past [`ITEMS_MAX`] keys, `ui_bad_arrow` for an
/// arrow of 0 or more than [`ARROW_CHARS_MAX`] characters, or a text refusal (no node).
pub fn check_input(input: &RenderInput) -> Result<(), UiRefusal> {
    if input.keys.len() > ITEMS_MAX {
        return Err(refuse("ui_too_many_items", None));
    }
    let keys = input
        .keys
        .iter()
        .flat_map(|hint| [&hint.keys, &hint.meaning]);
    let arrows = &input.arrows;
    let glyphs = [&arrows.left, &arrows.right, &arrows.up, &arrows.down];
    for arrow in glyphs {
        let chars = arrow.chars().count();
        if chars == 0 || chars > ARROW_CHARS_MAX {
            return Err(refuse("ui_bad_arrow", None));
        }
    }
    for text in keys.chain(glyphs) {
        check_text(text, 0).map_err(|refusal| refuse(refusal.code, None))?;
    }
    check_keep(input.keep.as_deref())?;
    assert!(input.keys.len() <= ITEMS_MAX);
    assert!(PageId::parse(input.page.as_str()).is_ok());
    assert!(glyphs.iter().all(|arrow| !arrow.is_empty()));
    Ok(())
}

/// Builds a refusal. Inputs: the code and the node it was found at, if any. Output: the
/// refusal.
pub(crate) fn refuse(code: &'static str, node: Option<u16>) -> UiRefusal {
    assert!(code.starts_with("ui_"));
    assert!(node.is_none_or(|at| usize::from(at) < NODES_MAX));
    UiRefusal { code, node }
}

/// Decodes a plugin's encoded reply and checks it. Input: the reply's JSON bytes. Output: the
/// reply, or `ui_reply_too_large`, `ui_malformed` (bad JSON, an unknown or missing field, an
/// unknown component, a value out of its type), a page refusal from [`check`], or a kinds
/// refusal (`ui_too_many_items`, `ui_bad_kind`), a text refusal of `keep` past
/// [`KEEP_BYTES_MAX`], or `ui_bad_go` for a `go` that is not a `go:` id.
pub fn decode_reply(bytes: &[u8]) -> Result<CheckedReply, UiRefusal> {
    if bytes.len() > REPLY_BYTES_MAX {
        return Err(refuse("ui_reply_too_large", None));
    }
    let reply: RenderReply =
        serde_json::from_slice(bytes).map_err(|_| refuse("ui_malformed", None))?;
    let page = check(reply.page)?;
    check_kinds(&reply.kinds)?;
    check_keep(reply.keep.as_deref())?;
    check_go(reply.go.as_deref())?;
    assert!(page.page().nodes.len() <= NODES_MAX);
    assert!(reply.kinds.len() <= ITEMS_MAX);
    Ok(CheckedReply {
        page,
        kinds: reply.kinds,
        keep: reply.keep,
        go: reply.go,
    })
}

/// Checks the text a page keeps. Input: the text, if any. Output: nothing, or a text refusal
/// against [`KEEP_BYTES_MAX`], at no node.
fn check_keep(keep: Option<&str>) -> Result<(), UiRefusal> {
    keep.map_or(Ok(()), |text| {
        check_text_within(text, 0, KEEP_BYTES_MAX).map_err(|refusal| refuse(refusal.code, None))
    })
}

/// Checks where a page asks to go. Input: the action id, if any. Output: nothing, or
/// `ui_bad_go` unless it is an id that starts with `go:` and names something after it.
fn check_go(go: Option<&str>) -> Result<(), UiRefusal> {
    let bad = go.is_some_and(|id| !is_id(id) || id.len() <= 3 || !id.starts_with("go:"));
    if bad {
        return Err(refuse("ui_bad_go", None));
    }
    Ok(())
}

/// Checks a page once, in O(nodes): its size and root, each node's own fields, that the child
/// indexes form one tree under the root no deeper than [`DEPTH_MAX`], that list rows sit in
/// lists, that input and action ids are unique and every action input names an input, and
/// that each form holds no form and submits exactly its own inputs. Input: the page. Output:
/// the checked page, or the first refusal found in that order.
pub fn check(page: Page) -> Result<CheckedPage, UiRefusal> {
    check_page(&page)?;
    Ok(CheckedPage::passed(page))
}

/// The checks of [`check`] on a borrowed page. Input: the page. Output: nothing, or the first
/// refusal.
fn check_page(page: &Page) -> Result<(), UiRefusal> {
    let count = page.nodes.len();
    if count == 0 {
        return Err(refuse("ui_page_empty", None));
    }
    if count > NODES_MAX {
        return Err(refuse("ui_too_many_nodes", None));
    }
    if usize::from(page.root) >= count {
        return Err(refuse("ui_root_out_of_range", None));
    }
    for (index, node) in page.nodes.iter().enumerate() {
        let at = u16::try_from(index).expect("a page holds at most NODES_MAX nodes");
        check_component(&node.component, at)?;
        check_width(node.width, at)?;
        check_children(page, node, at)?;
    }
    check_tree(page)?;
    check_ids(page)?;
    check_forms(page)?;
    assert!(page.nodes.len() == count);
    Ok(())
}

/// Checks the fields of one component. Inputs: the component and its node index. Output:
/// nothing, or `ui_reserved_component`, a text, id or item refusal, `ui_no_choices`,
/// `ui_selected_out_of_range`, `ui_bad_ratio` for a split or a meter, a table refusal, or for a grid of no columns
/// or more than [`GRID_COLUMNS_MAX`] `ui_no_columns` or `ui_too_many_items`.
fn check_component(component: &Component, at: u16) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    match component {
        Component::OwnerConfirmation {} => Err(refuse("ui_reserved_component", Some(at))),
        Component::Stack { .. } | Component::List { .. } => Ok(()),
        Component::Menu { label: text } | Component::Fold { title: text, .. } => {
            check_text(text, at)
        }
        Component::Heading { text }
        | Component::Text { text, .. }
        | Component::StatusChip { text, .. }
        | Component::Notice { text, .. }
        | Component::Empty { text }
        | Component::Loading { text }
        | Component::LoadError { text } => check_text(text, at),
        Component::Dialog { title, close } | Component::Drawer { title, close } => {
            check_text(title, at)?;
            close.as_ref().map_or(Ok(()), |id| check_id(id, at))
        }
        Component::DesktopOnly { title, handle, .. } => {
            check_text(title, at)?;
            handle.as_deref().map_or(Ok(()), |run| check_id(run, at))
        }
        Component::Markdown { text } => check_text_within(text, at, MARKDOWN_BYTES_MAX),
        Component::Diff { path, lines } => check_diff(path, lines, at),
        Component::Icon { name } => check_id(name, at),
        Component::Button {
            label,
            action,
            key,
            icon,
            needs,
            ..
        } => {
            check_text(label, at)?;
            key.as_deref().map_or(Ok(()), |key| check_text(key, at))?;
            check_icon(icon.as_deref(), at)?;
            needs
                .as_ref()
                .map_or(Ok(()), |needs| check_needs(needs, at))?;
            check_action(action, at)
        }
        Component::ListRow { action, icon, .. } => {
            check_icon(icon.as_deref(), at)?;
            check_change(action.as_ref(), at)
        }
        Component::Card { action } => check_change(action.as_ref(), at),
        Component::KeyList {
            title,
            rows,
            key_width,
        } => check_key_list(title, rows, *key_width, at),
        Component::Field {
            id, label, value, ..
        } => {
            check_id(id, at)?;
            check_text(label, at)?;
            check_text(value, at)
        }
        Component::Switch {
            id, label, change, ..
        } => {
            check_id(id, at)?;
            check_text(label, at)?;
            check_change(change.as_ref(), at)
        }
        Component::Select {
            id,
            label,
            choices,
            selected,
            change,
        }
        | Component::Segmented {
            id,
            label,
            choices,
            selected,
            change,
        } => {
            check_id(id, at)?;
            check_text(label, at)?;
            check_choices(choices, *selected, at)?;
            check_change(change.as_ref(), at)
        }
        Component::RadioGroup {
            id,
            label,
            choices,
            selected,
        } => {
            check_id(id, at)?;
            check_text(label, at)?;
            check_choices(choices, selected.unwrap_or(0), at)
        }
        Component::Tabs {
            id,
            labels,
            selected,
            change,
        } => {
            check_id(id, at)?;
            check_items(labels.len(), *selected, at)?;
            labels.iter().try_for_each(|label| check_text(label, at))?;
            check_change(change.as_ref(), at)
        }
        Component::Split { ratio, .. } => {
            if (SPLIT_RATIO_MIN..=SPLIT_RATIO_MAX).contains(ratio) {
                Ok(())
            } else {
                Err(refuse("ui_bad_ratio", Some(at)))
            }
        }
        Component::Table { columns, rows } => check_table(columns, rows, at),
        Component::Kv { rows } => check_kv(rows, at),
        Component::Chart {
            title,
            series,
            bars,
        } => check_chart(title, series, bars, at),
        Component::Meter { percent: 101.., .. } => Err(refuse("ui_bad_ratio", Some(at))),
        Component::Meter { label, text, .. } => {
            check_text(label, at)?;
            check_text(text, at)
        }
        Component::Form { id, label, submit } => {
            check_id(id, at)?;
            check_text(label, at)?;
            check_action(submit, at)
        }
        Component::Grid { columns: 0 } => Err(refuse("ui_no_columns", Some(at))),
        Component::Grid { columns } if *columns > GRID_COLUMNS_MAX => {
            Err(refuse("ui_too_many_items", Some(at)))
        }
        Component::Grid { .. } => Ok(()),
        Component::Message {
            author, text, time, ..
        } => {
            check_text(author, at)?;
            check_text(text, at)?;
            time.as_deref().map_or(Ok(()), |time| check_text(time, at))
        }
    }
}

/// Checks an action a component may carry. Inputs: the action, if any, and its node index.
/// Output: as [`check_action`].
fn check_change(action: Option<&Action>, at: u16) -> Result<(), UiRefusal> {
    action.map_or(Ok(()), |action| check_action(action, at))
}

/// Checks what a button waits for. Inputs: the needs and the node index. Output: nothing, or
/// `ui_no_choices` when they name no input, `ui_too_many_items`, or an id or text refusal.
fn check_needs(needs: &Needs, at: u16) -> Result<(), UiRefusal> {
    check_items(needs.any.len(), 0, at)?;
    needs.any.iter().try_for_each(|input| check_id(input, at))?;
    check_text(&needs.why, at)
}

/// Checks an icon name. Inputs: the name, if any, and its node index. Output: nothing, or
/// `ui_bad_icon` for a name outside [`ICON_NAMES`].
fn check_icon(icon: Option<&str>, at: u16) -> Result<(), UiRefusal> {
    if icon.is_some_and(|name| ICON_NAMES.binary_search(&name).is_err()) {
        return Err(refuse("ui_bad_icon", Some(at)));
    }
    Ok(())
}

/// Checks a table. Inputs: its columns, rows and node index. Output: nothing, or
/// `ui_no_columns`, `ui_too_many_items` past [`TABLE_COLUMNS_MAX`] columns or [`ITEMS_MAX`]
/// rows, `ui_bad_width` for a column hint of 0, `ui_table_cells` for a row whose cell count is
/// not the column count, or a text, id or item refusal of a label, cell or row action.
fn check_table(columns: &[Column], rows: &[TableRow], at: u16) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    if columns.is_empty() {
        return Err(refuse("ui_no_columns", Some(at)));
    }
    if columns.len() > TABLE_COLUMNS_MAX || rows.len() > ITEMS_MAX {
        return Err(refuse("ui_too_many_items", Some(at)));
    }
    for column in columns {
        if column.width == Some(0) {
            return Err(refuse("ui_bad_width", Some(at)));
        }
        check_text(&column.label, at)?;
    }
    for row in rows {
        if row.cells.len() != columns.len() {
            return Err(refuse("ui_table_cells", Some(at)));
        }
        row.cells.iter().try_for_each(|cell| check_text(cell, at))?;
        row.action
            .as_ref()
            .map_or(Ok(()), |action| check_action(action, at))?;
    }
    assert!((1..=TABLE_COLUMNS_MAX).contains(&columns.len()));
    assert!(rows.iter().all(|row| row.cells.len() == columns.len()));
    Ok(())
}

/// Checks a diff: the path and each line text by the text rule and with no line feed, so
/// each line stays one row, then at most [`DIFF_LINES_MAX`] lines, then at most
/// [`DIFF_BYTES_MAX`] bytes over all line texts. Inputs: the path, the lines and the node
/// index. Output: nothing, or a text refusal, `ui_text_control` for a line feed,
/// `ui_too_many_items` or `ui_text_too_long`.
fn check_diff(path: &str, lines: &[DiffLine], at: u16) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    for text in std::iter::once(path).chain(lines.iter().map(|line| line.text.as_str())) {
        check_text(text, at)?;
        if text.contains('\n') {
            return Err(refuse("ui_text_control", Some(at)));
        }
    }
    if lines.len() > DIFF_LINES_MAX {
        return Err(refuse("ui_too_many_items", Some(at)));
    }
    let bytes: usize = lines.iter().map(|line| line.text.len()).sum();
    if bytes > DIFF_BYTES_MAX {
        return Err(refuse("ui_text_too_long", Some(at)));
    }
    assert!(lines.len() <= DIFF_LINES_MAX && bytes <= DIFF_BYTES_MAX);
    Ok(())
}

/// Checks a chart. Inputs: its title, series, bars and node index. Output: nothing, or a text
/// refusal, `ui_no_columns` for no series, `ui_too_many_items` past [`CHART_SERIES_MAX`] series
/// or [`ITEMS_MAX`] bars, or `ui_table_cells` for a bar without one value and text per series.
fn check_chart(
    title: &str,
    series: &[String],
    bars: &[ChartBar],
    at: u16,
) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    check_text(title, at)?;
    if series.is_empty() {
        return Err(refuse("ui_no_columns", Some(at)));
    }
    if series.len() > CHART_SERIES_MAX || bars.len() > ITEMS_MAX {
        return Err(refuse("ui_too_many_items", Some(at)));
    }
    series.iter().try_for_each(|name| check_text(name, at))?;
    for bar in bars {
        if bar.values.len() != series.len() || bar.texts.len() != series.len() {
            return Err(refuse("ui_table_cells", Some(at)));
        }
        check_text(&bar.label, at)?;
        bar.texts
            .iter()
            .try_for_each(|value| check_text(value, at))?;
    }
    Ok(())
}

/// Checks a key-value list. Inputs: its rows and node index. Output: nothing, or
/// `ui_too_many_items` past [`ITEMS_MAX`] rows, or a text refusal of a key or value.
fn check_kv(rows: &[KvRow], at: u16) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    if rows.len() > ITEMS_MAX {
        return Err(refuse("ui_too_many_items", Some(at)));
    }
    for row in rows {
        check_text(&row.key, at)?;
        check_text(&row.value, at)?;
    }
    Ok(())
}

/// Checks a key list. Inputs: its title, rows, key column width and node index. Output:
/// nothing, or a text, item or `ui_bad_width` refusal.
fn check_key_list(
    title: &str,
    rows: &[KeyHint],
    key_width: Option<u8>,
    at: u16,
) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    check_text(title, at)?;
    if key_width == Some(0) {
        return Err(refuse("ui_bad_width", Some(at)));
    }
    if rows.len() > ITEMS_MAX {
        return Err(refuse("ui_too_many_items", Some(at)));
    }
    for row in rows {
        check_text(&row.keys, at)?;
        check_text(&row.meaning, at)?;
    }
    Ok(())
}

/// Checks the options of a select, segmented control or radio group. Inputs: the choices, the selected
/// index and the node index. Output: nothing, or an item, id or text refusal.
fn check_choices(choices: &[Choice], selected: u16, at: u16) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    check_items(choices.len(), selected, at)?;
    for choice in choices {
        check_id(&choice.value, at)?;
        check_text(&choice.label, at)?;
    }
    Ok(())
}

/// Checks a list of options and its selected index. Inputs: the option count, the selected
/// index and the node index. Output: nothing, or `ui_no_choices`, `ui_too_many_items` or
/// `ui_selected_out_of_range`.
fn check_items(count: usize, selected: u16, at: u16) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    if count == 0 {
        return Err(refuse("ui_no_choices", Some(at)));
    }
    if count > ITEMS_MAX {
        return Err(refuse("ui_too_many_items", Some(at)));
    }
    if usize::from(selected) >= count {
        return Err(refuse("ui_selected_out_of_range", Some(at)));
    }
    Ok(())
}

/// Checks an action. Inputs: the action and its node index. Output: nothing, or an id or item
/// refusal.
fn check_action(action: &Action, at: u16) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    check_id(&action.id, at)?;
    if action.inputs.len() > ITEMS_MAX {
        return Err(refuse("ui_too_many_items", Some(at)));
    }
    action
        .inputs
        .iter()
        .try_for_each(|input| check_id(input, at))
}

/// Checks a node's TUI-only width hint. Inputs: the width, if any, and the node index.
/// Output: nothing, or `ui_bad_width` for 0 or more than [`WIDTH_CELLS_MAX`] cells.
fn check_width(width: Option<u16>, at: u16) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    if width.is_some_and(|cells| cells == 0 || cells > WIDTH_CELLS_MAX) {
        return Err(refuse("ui_bad_width", Some(at)));
    }
    assert!(width.is_none_or(|cells| (1..=WIDTH_CELLS_MAX).contains(&cells)));
    Ok(())
}

/// Checks one text value, which the TUI writes into terminal cells, against
/// [`TEXT_BYTES_MAX`]. Inputs: the text and its node index. Output: as [`check_text_within`].
fn check_text(text: &str, at: u16) -> Result<(), UiRefusal> {
    check_text_within(text, at, TEXT_BYTES_MAX)
}

/// Checks one text value against a byte bound. Inputs: the text, its node index and the
/// bound. Output: nothing, `ui_text_too_long` past the bound, `ui_text_control` for any
/// control character other than a line feed, or `ui_text_bidi` for a direction control.
fn check_text_within(text: &str, at: u16, bytes_max: usize) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    assert!([KEEP_BYTES_MAX, TEXT_BYTES_MAX, MARKDOWN_BYTES_MAX].contains(&bytes_max));
    if text.len() > bytes_max {
        return Err(refuse("ui_text_too_long", Some(at)));
    }
    if text.chars().any(is_refused_control) {
        return Err(refuse("ui_text_control", Some(at)));
    }
    if text.chars().any(is_bidi_control) {
        return Err(refuse("ui_text_bidi", Some(at)));
    }
    Ok(())
}

/// Whether a character changes text direction, so it could reorder what the owner reads: the
/// Arabic letter mark, the left-to-right and right-to-left marks, embeddings, overrides and
/// isolates. Input: the character. Output: the answer.
pub fn is_bidi_control(char: char) -> bool {
    matches!(char,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Whether a character is a control a terminal could act on: C0 other than a line feed, DEL
/// or C1. Input: the character. Output: the answer.
pub fn is_refused_control(char: char) -> bool {
    let c0 = char < ' ' && char != '\n';
    c0 || ('\u{7f}'..='\u{9f}').contains(&char)
}

/// Whether a value is a well-formed id: 1 to [`ID_BYTES_MAX`] bytes of ASCII letters, digits,
/// `_`, `.`, `:` or `-`. Input: the value. Output: the answer.
pub(crate) fn is_id(value: &str) -> bool {
    let shaped = !value.is_empty() && value.len() <= ID_BYTES_MAX;
    shaped
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'-'))
}

/// Checks one id. Inputs: the id and its node index. Output: nothing, or `ui_bad_id`.
fn check_id(id: &str, at: u16) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    if !is_id(id) {
        return Err(refuse("ui_bad_id", Some(at)));
    }
    Ok(())
}

/// Checks one node's children against the page: a leaf has none, each index is in range, a
/// list holds only rows, a row sits only in a list, a menu holds at most [`ITEMS_MAX`] buttons and none with needs, tabs have one child per label, and a
/// split has exactly two. Inputs: the page, the node and its index. Output: nothing, or the
/// refusal.
fn check_children(page: &Page, node: &Node, at: u16) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < page.nodes.len());
    if !node.component.is_container() && !node.children.is_empty() {
        return Err(refuse("ui_leaf_has_children", Some(at)));
    }
    if let Component::Tabs { labels, .. } = &node.component
        && labels.len() != node.children.len()
    {
        return Err(refuse("ui_tabs_mismatch", Some(at)));
    }
    if matches!(node.component, Component::Split { .. }) && node.children.len() != 2 {
        return Err(refuse("ui_split_children", Some(at)));
    }
    let is_list = matches!(node.component, Component::List { .. });
    let is_menu = matches!(node.component, Component::Menu { .. });
    if is_menu && node.children.len() > ITEMS_MAX {
        return Err(refuse("ui_too_many_items", Some(at)));
    }
    for &child in &node.children {
        let Some(below) = page.nodes.get(usize::from(child)) else {
            return Err(refuse("ui_child_out_of_range", Some(at)));
        };
        if is_menu && !matches!(below.component, Component::Button { needs: None, .. }) {
            return Err(refuse("ui_menu_child_not_button", Some(child)));
        }
        let is_row = matches!(below.component, Component::ListRow { .. });
        if is_list && !is_row {
            return Err(refuse("ui_list_child_not_row", Some(child)));
        }
        if is_row && !is_list {
            return Err(refuse("ui_row_outside_list", Some(child)));
        }
    }
    Ok(())
}

/// Checks that the child indexes form one tree under the root: no node is the root's child or
/// has two parents, the root is not a list row, every node is reached from the root, and no
/// node lies deeper than [`DEPTH_MAX`]. Input: a page whose child indexes are in range.
/// Output: nothing, or `ui_cycle`, `ui_shared_child`, `ui_row_outside_list`, `ui_too_deep` or
/// `ui_orphan_node`.
pub(crate) fn check_tree(page: &Page) -> Result<(), UiRefusal> {
    let count = page.nodes.len();
    let root = usize::from(page.root);
    assert!(root < count);
    let mut parented = vec![false; count];
    for node in &page.nodes {
        for &child in &node.children {
            let below = usize::from(child);
            if below == root {
                return Err(refuse("ui_cycle", Some(child)));
            }
            if parented[below] {
                return Err(refuse("ui_shared_child", Some(child)));
            }
            parented[below] = true;
        }
    }
    if matches!(page.nodes[root].component, Component::ListRow { .. }) {
        return Err(refuse("ui_row_outside_list", Some(page.root)));
    }
    let mut reached = vec![false; count];
    let mut stack: Vec<(u16, usize)> = Vec::with_capacity(count);
    stack.push((page.root, 1));
    while let Some((at, depth)) = stack.pop() {
        assert!(!reached[usize::from(at)]);
        if depth > DEPTH_MAX {
            return Err(refuse("ui_too_deep", Some(at)));
        }
        reached[usize::from(at)] = true;
        for &child in page.nodes[usize::from(at)].children.iter().rev() {
            stack.push((child, depth + 1));
        }
    }
    if let Some(orphan) = reached.iter().position(|&seen| !seen) {
        let orphan = u16::try_from(orphan).expect("a page holds at most NODES_MAX nodes");
        return Err(refuse("ui_orphan_node", Some(orphan)));
    }
    Ok(())
}

/// Checks the ids of a page: input ids (field, select, segmented, radio group, switch, tabs)
/// and form ids are unique together, action ids are unique, and every action input and every
/// input a button needs names an input of the page (a form id is not one). Input: the page. Output: nothing, or `ui_duplicate_id`,
/// `ui_duplicate_action` or `ui_unknown_input`.
fn check_ids(page: &Page) -> Result<(), UiRefusal> {
    let mut inputs: BTreeSet<&str> = BTreeSet::new();
    let mut taken: BTreeSet<&str> = BTreeSet::new();
    let mut actions: BTreeSet<&str> = BTreeSet::new();
    for (index, node) in page.nodes.iter().enumerate() {
        let at = u16::try_from(index).expect("a page holds at most NODES_MAX nodes");
        let input = input_id(&node.component);
        let form = match &node.component {
            Component::Form { id, .. } => Some(id.as_str()),
            _ => None,
        };
        if let Some(id) = input.or(form)
            && !taken.insert(id)
        {
            return Err(refuse("ui_duplicate_id", Some(at)));
        }
        inputs.extend(input);
        for action in actions_of(&node.component) {
            if !actions.insert(&action.id) {
                return Err(refuse("ui_duplicate_action", Some(at)));
            }
        }
    }
    for (index, node) in page.nodes.iter().enumerate() {
        let at = u16::try_from(index).expect("a page holds at most NODES_MAX nodes");
        let needed = match &node.component {
            Component::Button {
                needs: Some(needs), ..
            } => &needs.any[..],
            _ => &[],
        };
        let mut wanted = actions_of(&node.component)
            .flat_map(|action| &action.inputs)
            .chain(needed);
        if wanted.any(|input| !inputs.contains(input.as_str())) {
            return Err(refuse("ui_unknown_input", Some(at)));
        }
    }
    assert!(inputs.len() <= taken.len() && taken.len() <= page.nodes.len());
    assert!(actions.len() <= page.nodes.len() * (ITEMS_MAX + 1));
    Ok(())
}

/// Checks each form of a page: no form lies under it, and its submit names exactly the
/// field, select, segmented, radio group and switch ids under it, in drawing order (a tabs id is
/// navigation, not form data). Each node is walked by at most one form, since a nested form
/// is refused when it is reached. Input: a page that passed [`check_tree`]. Output: nothing,
/// or `ui_form_in_form` at the nested form, or `ui_form_inputs` at the form.
fn check_forms(page: &Page) -> Result<(), UiRefusal> {
    let mut walked = 0_usize;
    for (index, node) in page.nodes.iter().enumerate() {
        let Component::Form { submit, .. } = &node.component else {
            continue;
        };
        let at = u16::try_from(index).expect("a page holds at most NODES_MAX nodes");
        let mut held: Vec<&str> = Vec::new();
        let mut stack: Vec<u16> = node.children.iter().rev().copied().collect();
        while let Some(below) = stack.pop() {
            walked += 1;
            assert!(walked <= page.nodes.len());
            let child = &page.nodes[usize::from(below)];
            if matches!(child.component, Component::Form { .. }) {
                return Err(refuse("ui_form_in_form", Some(below)));
            }
            if !matches!(child.component, Component::Tabs { .. }) {
                held.extend(input_id(&child.component));
            }
            stack.extend(child.children.iter().rev());
        }
        let named = submit.inputs.iter().map(String::as_str);
        if held.is_empty() || !named.eq(held.iter().copied()) {
            return Err(refuse("ui_form_inputs", Some(at)));
        }
    }
    Ok(())
}

/// The input id of a component that holds a value. Input: the component. Output: its id, or
/// None for a component that holds no value.
fn input_id(component: &Component) -> Option<&str> {
    match component {
        Component::Field { id, .. }
        | Component::Select { id, .. }
        | Component::Segmented { id, .. }
        | Component::RadioGroup { id, .. }
        | Component::Switch { id, .. }
        | Component::Tabs { id, .. } => Some(id),
        _ => None,
    }
}

/// The actions a component runs: a button's, a row's or card's, a form's submit, an input's
/// change, or each table row's. Input: the component. Output: the actions, in row order for a table.
fn actions_of(component: &Component) -> impl Iterator<Item = &Action> {
    let single = match component {
        Component::Button { action, .. } | Component::Form { submit: action, .. } => Some(action),
        Component::ListRow { action, .. } | Component::Card { action } => action.as_ref(),
        Component::Select { change, .. }
        | Component::Segmented { change, .. }
        | Component::Switch { change, .. }
        | Component::Tabs { change, .. } => change.as_ref(),
        _ => None,
    };
    let rows = match component {
        Component::Table { rows, .. } => &rows[..],
        _ => &[],
    };
    single
        .into_iter()
        .chain(rows.iter().filter_map(|row| row.action.as_ref()))
}

/// Checks the event kinds a reply depends on. Input: the kinds. Output: nothing, or
/// `ui_too_many_items` or `ui_bad_kind`.
fn check_kinds(kinds: &[String]) -> Result<(), UiRefusal> {
    if kinds.len() > ITEMS_MAX {
        return Err(refuse("ui_too_many_items", None));
    }
    if kinds.iter().any(|kind| !is_id(kind)) {
        return Err(refuse("ui_bad_kind", None));
    }
    assert!(kinds.len() <= ITEMS_MAX);
    assert!(kinds.iter().all(|kind| kind.len() <= ID_BYTES_MAX));
    Ok(())
}
