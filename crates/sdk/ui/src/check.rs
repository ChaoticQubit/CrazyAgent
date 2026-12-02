use std::collections::BTreeSet;

use crate::{
    ARROW_CHARS_MAX, Action, CheckedPage, CheckedReply, Choice, Component, DEPTH_MAX, ID_BYTES_MAX,
    ITEMS_MAX, KeyHint, NODES_MAX, Node, Page, REPLY_BYTES_MAX, RenderInput, RenderReply,
    TEXT_BYTES_MAX, UiRefusal, WIDTH_CELLS_MAX,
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
    assert!(input.keys.len() <= ITEMS_MAX);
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
/// refusal (`ui_too_many_items`, `ui_bad_kind`).
pub fn decode_reply(bytes: &[u8]) -> Result<CheckedReply, UiRefusal> {
    if bytes.len() > REPLY_BYTES_MAX {
        return Err(refuse("ui_reply_too_large", None));
    }
    let reply: RenderReply =
        serde_json::from_slice(bytes).map_err(|_| refuse("ui_malformed", None))?;
    let page = check(reply.page)?;
    check_kinds(&reply.kinds)?;
    assert!(page.page().nodes.len() <= NODES_MAX);
    assert!(reply.kinds.len() <= ITEMS_MAX);
    Ok(CheckedReply {
        page,
        kinds: reply.kinds,
    })
}

/// Checks a page once, in O(nodes): its size and root, each node's own fields, that the child
/// indexes form one tree under the root no deeper than [`DEPTH_MAX`], that list rows sit in
/// lists, and that input and action ids are unique and every action input names an input.
/// Input: the page. Output: the checked page, or the first refusal found in that order.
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
    assert!(page.nodes.len() == count);
    Ok(())
}

/// Checks the fields of one component. Inputs: the component and its node index. Output:
/// nothing, or `ui_reserved_component`, a text, id or item refusal, `ui_no_choices` or
/// `ui_selected_out_of_range`.
fn check_component(component: &Component, at: u16) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    match component {
        Component::OwnerConfirmation {} => Err(refuse("ui_reserved_component", Some(at))),
        Component::Stack { .. } | Component::List { .. } => Ok(()),
        Component::Heading { text }
        | Component::Text { text, .. }
        | Component::StatusChip { text, .. }
        | Component::Notice { text, .. }
        | Component::Empty { text }
        | Component::Loading { text }
        | Component::LoadError { text }
        | Component::Dialog { title: text }
        | Component::Drawer { title: text }
        | Component::DesktopOnly { title: text, .. } => check_text(text, at),
        Component::Icon { name } => check_id(name, at),
        Component::Button { label, action, key } => {
            check_text(label, at)?;
            key.as_deref().map_or(Ok(()), |key| check_text(key, at))?;
            check_action(action, at)
        }
        Component::ListRow { action } | Component::Card { action } => action
            .as_ref()
            .map_or(Ok(()), |action| check_action(action, at)),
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
        Component::Switch { id, label, .. } => {
            check_id(id, at)?;
            check_text(label, at)
        }
        Component::Select {
            id,
            label,
            choices,
            selected,
        }
        | Component::Segmented {
            id,
            label,
            choices,
            selected,
        } => {
            check_id(id, at)?;
            check_text(label, at)?;
            check_choices(choices, *selected, at)
        }
        Component::Tabs {
            id,
            labels,
            selected,
        } => {
            check_id(id, at)?;
            check_items(labels.len(), *selected, at)?;
            labels.iter().try_for_each(|label| check_text(label, at))
        }
    }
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

/// Checks the options of a select or segmented control. Inputs: the choices, the selected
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

/// Checks one text value, which the TUI writes into terminal cells. Inputs: the text and its
/// node index. Output: nothing, `ui_text_too_long` past [`TEXT_BYTES_MAX`] bytes,
/// `ui_text_control` for any control character other than a line feed, or `ui_text_bidi`
/// for a direction control.
fn check_text(text: &str, at: u16) -> Result<(), UiRefusal> {
    assert!(usize::from(at) < NODES_MAX);
    if text.len() > TEXT_BYTES_MAX {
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
fn is_id(value: &str) -> bool {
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
/// list holds only rows, a row sits only in a list, and tabs have one child per label.
/// Inputs: the page, the node and its index. Output: nothing, or the refusal.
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
    let is_list = matches!(node.component, Component::List { .. });
    for &child in &node.children {
        let Some(below) = page.nodes.get(usize::from(child)) else {
            return Err(refuse("ui_child_out_of_range", Some(at)));
        };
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

/// Checks the ids of a page: input ids (field, select, segmented, switch, tabs) are unique,
/// action ids are unique, and every action input names an input of the page. Input: the page.
/// Output: nothing, or `ui_duplicate_id`, `ui_duplicate_action` or `ui_unknown_input`.
fn check_ids(page: &Page) -> Result<(), UiRefusal> {
    let mut inputs: BTreeSet<&str> = BTreeSet::new();
    let mut actions: BTreeSet<&str> = BTreeSet::new();
    for (index, node) in page.nodes.iter().enumerate() {
        let at = u16::try_from(index).expect("a page holds at most NODES_MAX nodes");
        if let Some(id) = input_id(&node.component)
            && !inputs.insert(id)
        {
            return Err(refuse("ui_duplicate_id", Some(at)));
        }
        if let Some(action) = action_of(&node.component)
            && !actions.insert(&action.id)
        {
            return Err(refuse("ui_duplicate_action", Some(at)));
        }
    }
    for (index, node) in page.nodes.iter().enumerate() {
        let at = u16::try_from(index).expect("a page holds at most NODES_MAX nodes");
        let wanted = action_of(&node.component).map_or(&[][..], |action| &action.inputs[..]);
        if wanted.iter().any(|input| !inputs.contains(input.as_str())) {
            return Err(refuse("ui_unknown_input", Some(at)));
        }
    }
    assert!(inputs.len() <= page.nodes.len());
    assert!(actions.len() <= page.nodes.len());
    Ok(())
}

/// The input id of a component that holds a value. Input: the component. Output: its id, or
/// None for a component that holds no value.
fn input_id(component: &Component) -> Option<&str> {
    match component {
        Component::Field { id, .. }
        | Component::Select { id, .. }
        | Component::Segmented { id, .. }
        | Component::Switch { id, .. }
        | Component::Tabs { id, .. } => Some(id),
        _ => None,
    }
}

/// The action of a component that runs one. Input: the component. Output: the action, or None.
fn action_of(component: &Component) -> Option<&Action> {
    match component {
        Component::Button { action, .. } => Some(action),
        Component::ListRow { action } | Component::Card { action } => action.as_ref(),
        _ => None,
    }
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
