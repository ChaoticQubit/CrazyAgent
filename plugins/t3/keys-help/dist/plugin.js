const TUI_NOTE = "Letter keys work outside fields. In tmux, use Ctrl-J for a new line.";

function invariant(condition         , belief        )                    {
  if (!condition) throw new Error(`keys help: ${belief}`);
}

function hints(pairs                                        )            {
  return pairs.map(([keys, meaning]) => ({ keys, meaning }));
}

function desktopPage(input             )         {
  return [
    { component: { kind: "dialog", title: "Keyboard shortcuts" }, children: [1] },
    { component: { kind: "key_list", title: "", rows: [...input.keys] } },
  ];
}

function tuiPage(input             )         {
  const { left, right, up, down } = input.arrows;
  const ctrl = (key        )         => `${input.modifier}-${key}`;
  const everywhere = hints([
    [ctrl("K"), "Go to anything"], ["Esc", "Close or cancel"], ["Tab", "Next field or panel"],
    ["Shift-Tab", "Previous"], [`Shift-${left}${right}`, "Next tab"], ["?", "This help"],
    [ctrl("Q"), "Quit"],
  ]);
  const fields = hints([
    [`${left}${right}`, "Move the cursor"], [ctrl("A E"), "Start, end"],
    [ctrl("W"), "Delete a word"], [ctrl("U"), "Clear the field"], [ctrl("J"), "New line"],
    ["Shift-Enter", "New line, if supported"],
  ]);
  const lists = hints([
    [`${up}${down}`, "Move"], ["PgUp PgDn", "Page"], ["Space", "Select"], ["Enter", "Open"],
  ]);
  const list = (title        , rows           , key_width        )       =>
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

async function render(_host         , input             )                 {
  const nodes = input.client === "desktop" ? desktopPage(input) : tuiPage(input);
  invariant(nodes.length > 0, "the page has a root");
  invariant(nodes[0]?.component.kind === "dialog", "the root is a dialog");
  return { page: { root: 0, nodes }, kinds: [] };
}

export { render };
