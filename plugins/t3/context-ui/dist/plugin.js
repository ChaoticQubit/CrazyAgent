const __m0 = (() => {
const UNDRAWABLE = /[\p{Cc}\p{Cf}]/gu;
const ACTION_PART = /^[A-Za-z0-9_.-]{1,128}$/u;
const TEXT_MAX = 256;

function el(component           , ...kids                 )       {
  return { component, kids };
}

const stack = (...kids                 )       => el({ kind: "stack", direction: "column", gap: 3 }, ...kids);
const row = (...kids                 )       => el({ kind: "stack", direction: "row", gap: 2 }, ...kids);
const list = (...rows                 )       => el({ kind: "list", selectable: false }, ...rows);
const listRow = (icon               , ...kids                 )       => el({ kind: "list_row", action: null, icon }, ...kids);
const icon = (name        )       => el({ kind: "icon", name });
const heading = (text        )       => el({ kind: "heading", text });
const text = (value        , tone       = "normal")       => el({ kind: "text", text: value, tone });
const button = (
  label        , id        , inputs                    = [],
  drawn                                                                           = {},
)       => el({ kind: "button", label, action: { id, inputs }, ...drawn });

function clean(value        )         {
  const drawn = value.replace(UNDRAWABLE, " ");
  return [...drawn].length > TEXT_MAX ? `${[...drawn].slice(0, TEXT_MAX - 1).join("")}…` : drawn;
}

function actionable(value        )          {
  return ACTION_PART.test(value);
}

function reply(root      , kinds                    = [], asks       = {})              {
  const nodes         = [];
  const place = (tree      )         => {
    const at = nodes.length;
    nodes.push({ component: tree.component });
    const children = tree.kids.map(place);
    if (children.length > 0) nodes[at] = { component: tree.component, children };
    return at;
  };
  return { page: { root: place(root), nodes }, kinds, ...asks };
}
return { el, stack, row, list, listRow, icon, heading, text, button, clean, actionable, reply };
})();

const __m1 = (() => {
const TEXT_BYTES_MAX = 8_192;
const BYTES_MAX = 4_194_304;
const LIST_ITEMS_MAX = 64;

const U64_LIMIT = 1n << 64n;
const DECIMAL = /^(0|[1-9][0-9]{0,19})$/;
const ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

async function call   (
  host      ,
  capability            ,
  input                                  ,
  decode                    ,
)                     {
  let reply           ;
  try {
    reply = await host.call(capability.name, input);
  } catch {
    return { ok: false, refusal: { kind: "failed", code: "sdk_transport_failed" } };
  }
  if ("refused" in reply) {
    return { ok: false, refusal: reply.refused };
  }
  return { ok: true, value: decode(reply.ok) };
}

function subscribe   (
  host      ,
  kinds                   ,
  decode                                        ,
  after               ,
  handler                                                                      ,
)              {
  if (kinds.length === 0 || kinds.length > LIST_ITEMS_MAX) {
    throw new RangeError("sdk_subscribe_kinds");
  }
  const start = after === null ? null : encodeU64(after);
  const wanted = new Set(kinds);
  const undecodable = () =>
    handler({ ok: false, refusal: { kind: "failed", code: "sdk_event_undecodable" } });
  let last = after;
  let open = true;
  const onRecord = (record             )       => {
    if (!open) {
      return;
    }
    let seq        ;
    try {
      seq = decodeU64(record.seq);
    } catch {
      undecodable();
      return;
    }
    if (last !== null && seq <= last) {
      return;
    }
    last = seq;
    if (!wanted.has(record.kind)) {
      return;
    }
    let event          ;
    try {
      event = decode(record.kind, record.body);
    } catch {
      undecodable();
      return;
    }
    if (event !== null) {
      handler({ ok: true, value: { seq, event } });
    }
  };
  let stop             ;
  try {
    stop = host.subscribe(kinds, start, onRecord);
  } catch {
    open = false;
    handler({ ok: false, refusal: { kind: "failed", code: "sdk_transport_failed" } });
    return () => {};
  }
  return () => {
    if (open) {
      open = false;
      stop();
    }
  };
}

function encodeU64(value        )         {
  if (value < 0n || value >= U64_LIMIT) {
    throw new RangeError("sdk_u64_out_of_range");
  }
  return value.toString(10);
}

function decodeU64(value      )         {
  if (typeof value !== "string" || !DECIMAL.test(value)) {
    throw new TypeError("sdk_wire_u64");
  }
  const parsed = BigInt(value);
  if (parsed >= U64_LIMIT) {
    throw new TypeError("sdk_wire_u64");
  }
  return parsed;
}

function encodeBytes(value            )         {
  let text = "";
  for (let index = 0; index < value.length; index += 3) {
    const a = value[index] ;
    const b = value[index + 1];
    const c = value[index + 2];
    text += ALPHABET[a >> 2] ;
    text += ALPHABET[((a & 3) << 4) | ((b ?? 0) >> 4)] ;
    text += b === undefined ? "=" : ALPHABET[((b & 15) << 2) | ((c ?? 0) >> 6)] ;
    text += c === undefined ? "=" : ALPHABET[c & 63] ;
  }
  return text;
}

const room = (size        )             =>
  typeof Uint8Array === "undefined" ? new Array(size).fill(0)                          : new Uint8Array(size);

function decodeBytes(value      )             {
  if (typeof value !== "string" || value.length % 4 !== 0) {
    throw new TypeError("sdk_wire_bytes");
  }
  const pad = value.endsWith("==") ? 2 : value.endsWith("=") ? 1 : 0;
  const out = room((value.length / 4) * 3 - pad);
  let at = 0;
  for (let index = 0; index < value.length; index += 4) {
    const quad = [0, 1, 2, 3].map((offset) => {
      const char = value[index + offset] ;
      return char === "=" && index + offset >= value.length - pad ? 0 : ALPHABET.indexOf(char);
    });
    if (quad.some((sextet) => sextet < 0)) {
      throw new TypeError("sdk_wire_bytes");
    }
    const triple = (quad[0]  << 18) | (quad[1]  << 12) | (quad[2]  << 6) | quad[3] ;
    for (const shift of [16, 8, 0]) {
      if (at < out.length) {
        out[at++] = (triple >> shift) & 255;
      }
    }
  }
  if (encodeBytes(out) !== value) {
    throw new TypeError("sdk_wire_bytes");
  }
  return out;
}
return { TEXT_BYTES_MAX, BYTES_MAX, LIST_ITEMS_MAX, call, subscribe, encodeU64, decodeU64, encodeBytes, decodeBytes };
})();

const __m2 = (() => {
const { call, decodeU64, encodeU64 } = __m1;
function encodeProcessText(value             )       {
  return {
    chunks: value.chunks,
    version: encodeU64(value.version),
  };
}

function decodeProcessText(value      )              {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_process_text");
  }
  const record = value                                    ;
  return {
    chunks: record.chunks                     ,
    version: decodeU64(record.version),
  };
}

const BUNDLE             = {
  name: "context.bundle",
  tier: "t1",
  needs: "context.read",
};

function bundle(
  host      ,
  project        ,
  agent        ,
  budget        ,
)                          {
  return call(
    host,
    BUNDLE,
    {
      project,
      agent: encodeU64(agent),
      budget,
    },
    (value) => value          ,
  );
}

const SAVE_SETTINGS             = {
  name: "context.save_settings",
  tier: "t3",
  needs: "context.settings_write",
};

function saveSettings(host      , project        , order       )                        {
  return call(host, SAVE_SETTINGS, { project, order }, () => null);
}

const REGISTER_SOURCE             = {
  name: "context.register_source",
  tier: "t2",
  needs: "context.provide",
};

function registerSource(host      , spec            )                        {
  return call(host, REGISTER_SOURCE, { spec }, () => null);
}

const SEARCH             = {
  name: "context.search",
  tier: "t1",
  needs: "context.read",
};

function search(
  host      ,
  project        ,
  query        ,
  sources                   ,
  budget        ,
)                                   {
  return call(
    host,
    SEARCH,
    {
      project,
      query,
      sources,
      budget,
    },
    (value) => value                   ,
  );
}

const PROCESS_TEXT             = {
  name: "context.process_text",
  tier: "t1",
  needs: "context.read",
};

function processText(
  host      ,
  project               ,
  agent               ,
)                               {
  return call(
    host,
    PROCESS_TEXT,
    {
      project,
      agent: agent === null ? null : encodeU64(agent),
    },
    decodeProcessText,
  );
}

const SAVE_PROCESS_TEXT             = {
  name: "context.save_process_text",
  tier: "t3",
  needs: "context.edit",
};

function saveProcessText(
  host      ,
  project               ,
  agent               ,
  chunks                   ,
  version        ,
)                          {
  return call(
    host,
    SAVE_PROCESS_TEXT,
    {
      project,
      agent: agent === null ? null : encodeU64(agent),
      chunks,
      version: encodeU64(version),
    },
    decodeU64,
  );
}

const DEFAULT_PROCESS             = {
  name: "context.default_process",
  tier: "t1",
  needs: "context.read",
};

function defaultProcess(host      )                                     {
  return call(host, DEFAULT_PROCESS, {}, (value) => value                     );
}

const ITEMS             = {
  name: "context.items",
  tier: "t1",
  needs: "context.read",
};

function items(
  host      ,
  project        ,
  after               ,
)                            {
  return call(host, ITEMS, { project, after }, (value) => value            );
}

const ADD_ITEM             = {
  name: "context.add_item",
  tier: "t3",
  needs: "context.edit",
};

function addItem(
  host      ,
  project        ,
  id        ,
  text        ,
)                        {
  return call(host, ADD_ITEM, { project, id, text }, () => null);
}

const DELETE_ITEM             = {
  name: "context.delete_item",
  tier: "t3",
  needs: "context.edit",
};

function deleteItem(
  host      ,
  project        ,
  from        ,
  id        ,
)                           {
  return call(host, DELETE_ITEM, { project, from, id }, (value) => value           );
}

const ITEM             = {
  name: "context.item",
  tier: "t1",
  needs: "context.read",
};

function item(
  host      ,
  project        ,
  from        ,
  id        ,
)                            {
  return call(host, ITEM, { project, from, id }, (value) => value            );
}
return { encodeProcessText, decodeProcessText, BUNDLE, bundle, SAVE_SETTINGS, saveSettings, REGISTER_SOURCE, registerSource, SEARCH, search, PROCESS_TEXT, processText, SAVE_PROCESS_TEXT, saveProcessText, DEFAULT_PROCESS, defaultProcess, ITEMS, items, ADD_ITEM, addItem, DELETE_ITEM, deleteItem, ITEM, item };
})();

const __m3 = (() => {
const PART_BYTES_MAX = 8_192;

const TEXT_BYTES_MAX = 65_536;

function refused(point        )          {
  return (point < 0x20 && point !== 0x0a) || (point >= 0x7f && point <= 0x9f) || point === 0x061c
    || point === 0x200e || point === 0x200f || (point >= 0x202a && point <= 0x202e)
    || (point >= 0x2066 && point <= 0x2069);
}

function shown(value        )         {
  let out = "";
  for (const char of value.replace(/\r\n/gu, "\n").replace(/\t/gu, "    ")) {
    out += refused(char.codePointAt(0) ?? 0) ? " " : char;
  }
  return out;
}

function width(point        )         {
  if (point < 0x80) return 1;
  if (point < 0x800) return 2;
  return point < 0x10000 ? 3 : 4;
}

function bytes(value        )         {
  let count = 0;
  for (const char of value) count += width(char.codePointAt(0) ?? 0);
  return count;
}

function size(count        )         {
  return count < 1_024 ? `${count} bytes` : `${Math.round(count / 1_024)} KB`;
}

function parts(value        )           {
  const found           = [];
  let open = "";
  let size = 0;
  for (const line of value.split(/(?<=\n)/u)) {
    const length = bytes(line);
    if (size + length > PART_BYTES_MAX && open !== "") {
      found.push(open);
      open = "";
      size = 0;
    }
    if (length <= PART_BYTES_MAX) {
      open += line;
      size += length;
      continue;
    }
    for (const char of line) {
      const step = bytes(char);
      if (size + step > PART_BYTES_MAX) {
        found.push(open);
        open = "";
        size = 0;
      }
      open += char;
      size += step;
    }
  }
  if (open !== "") found.push(open);
  return found;
}

const WORDS                                   = {
  process_text_too_large: "This is too long. Instructions can be up to 64 KB.",
  process_text_invalid: "This text holds a character that cannot be saved.",
  context_item_id: "Use a name of at most 57 bytes with no slash.",
  context_item_missing: "It is no longer there.",
  context_items_full: "This project has as many context items as it can hold.",
  project_unknown: "This project is not in your projects folder.",
  project_folder_missing: "This project's folder is gone.",
  process_import_outside: "It links to a file outside the project.",
  process_import_unsafe: "It is not a plain file of yours.",
  process_import_unreadable: "It could not be read.",
};

function failure(tried        , refusal         )         {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return `${tried} ${words(code)}`;
}

function words(code        )         {
  return WORDS[code] ?? `The app answered ${code}.`;
}
return { PART_BYTES_MAX, TEXT_BYTES_MAX, shown, bytes, size, parts, failure, words };
})();

const __m4 = (() => {
const { addItem, bundle, deleteItem, item: readItem, items } = __m2;
const { button, clean, el, heading, row, stack, text } = __m0;
const { bytes, failure, parts, PART_BYTES_MAX, shown, size, TEXT_BYTES_MAX } = __m3;
const OWN = "context-ui";
const PAGES_MAX = 4;

const fresh = (project        )       => ({
  project, after: null, rows: [], picked: null, asked: null, failed: "", note: "", name: "", body: "", turn: 0,
});

let held = fresh("");

async function given(host      , project        )                {
  const read = await bundle(host, project, 0n, TEXT_BYTES_MAX);
  if (!read.ok) return el({ kind: "notice", text: failure("What agents get could not be read.", read.refusal), tone: "danger" });
  const value = read.value.items.join("");
  if (value.trim() === "") return text("Agents get no instructions from you now.", "muted");
  return stack(...parts(shown(value)).map((part) => text(part)));
}

async function shownItem(host      , project        , item      )                {
  const head = row(heading(clean(item.id)), button("Delete", "delete"));
  const read = await readItem(host, project, item.from, item.id);
  if (!read.ok) return el({ kind: "card" }, head, el({ kind: "notice", text: failure("Couldn't open this item.", read.refusal), tone: "danger" }));
  const value = shown(read.value.chunks.join(""));
  const body = value.trim() === "" ? [text("This item is empty.", "muted")] : parts(value).map((part) => text(part));
  if (read.value.cut) body.unshift(el({ kind: "notice", text: "This item is long. Only its first 16 KB are shown.", tone: "warning" }));
  return el({ kind: "card" }, head, ...body);
}

async function listed(host      , project        , add      )                {
  const fold = (open         ) => el({ kind: "fold", title: "Add item", open }, add);
  const page = await items(host, project, held.after);
  if (!page.ok) {
    held.rows = [];
    return stack(el({ kind: "load_error", text: failure("Couldn't load the context items.", page.refusal) }), button("Try again", "retry"), fold(false));
  }
  held.rows = page.value.items.map((item) => ({ from: item.from, id: item.id }));
  const open = held.rows.find((item) => item.from === held.picked?.from && item.id === held.picked.id) ?? held.rows[0] ?? null;
  held.picked = open;
  if (open === null && held.after === null) {
    return stack(el({ kind: "empty", text: "Nothing here yet" }), text("Agents can search the items listed here.", "muted"), fold(true));
  }
  const rows = page.value.items.map((item, at) => el(
    { kind: "list_row", action: { id: `pick:${at}` }, current: item.from === open?.from && item.id === open.id },
    text(clean(item.id)),
    text(`${item.from === OWN ? "Added by you" : `Added by the plugin ${clean(item.from)}`}, ${size(item.bytes)}`, "muted"),
  ));
  const pager         = [];
  if (held.after !== null) pager.push(button("First items", "first"));
  if (page.value.more) pager.push(button("More items", "more"));
  const left = stack(el({ kind: "list", selectable: true }, ...rows), row(...pager), fold(false));
  const right = open === null ? stack() : await shownItem(host, project, open);
  return el({ kind: "split", direction: "row", ratio: 33 }, left, right);
}

async function context(host      , project        )                {
  if (held.project !== project) held = fresh(project);
  const tree         = [heading("Context")];
  if (held.failed !== "") tree.push(el({ kind: "notice", text: held.failed, tone: "danger" }));
  if (held.note !== "") tree.push(el({ kind: "notice", text: held.note, tone: "success" }));
  const ids = [`name.turn${held.turn}`, `body.turn${held.turn}`];
  const add = el(
    { kind: "form", id: "add", label: "Add item", submit: { id: "add", inputs: ids } },
    el({ kind: "field", id: ids[0], label: "Name", value: clean(held.name), multiline: false }),
    el({ kind: "field", id: ids[1], label: "Text agents can search", value: parts(shown(held.body))[0] ?? "", multiline: true }),
  );
  tree.push(
    await listed(host, project, add),
    heading("What agents get"),
    await given(host, project),
    row(button("Edit instructions", `go:project:process:${project}`)),
  );
  if (held.asked !== null) {
    tree.push(el(
      { kind: "dialog", title: `Delete ${clean(held.asked.id)}?`, close: "keep" },
      text("Agents stop using it."),
      row(button("Cancel", "keep"), button("Delete", "confirm")),
    ));
  }
  return stack(...tree);
}

async function taken(host      , id        )                   {
  let after                = null;
  for (let page = 0; page < PAGES_MAX; page += 1) {
    const read = await items(host, held.project, after);
    if (!read.ok) return false;
    if (read.value.items.some((item) => item.from === OWN && item.id === id)) return true;
    const last = read.value.items.at(-1);
    if (!read.value.more || last === undefined) return false;
    after = `${last.from}/${last.id}`;
  }
  return false;
}

async function add(host      , inputs                                  )                {
  const name = (inputs[`name.turn${held.turn}`] ?? "").trim();
  const body = inputs[`body.turn${held.turn}`] ?? "";
  held.name = name;
  held.body = body;
  if (name === "" || body.trim() === "") {
    held.failed = "Give the item a name and some text.";
  } else if (bytes(body) > PART_BYTES_MAX) {
    held.failed = "This item is too long. An item can be up to 8 KB.";
  } else if (await taken(host, name)) {
    held.failed = "You already added an item with this name.";
  } else {
    const added = await addItem(host, held.project, name, body);
    if (!added.ok) held.failed = failure("Couldn't add the item.", added.refusal);
    else {
      held.note = "Item added.";
      held.picked = { from: OWN, id: name };
      held.name = "";
      held.body = "";
      held.turn += 1;
    }
  }
}

async function act(host      , id        , inputs                                  )                {
  held.note = "";
  held.failed = "";
  if (id === "add") await add(host, inputs);
  else if (id.startsWith("pick:")) held.picked = held.rows[Number(id.slice("pick:".length))] ?? held.picked;
  else if (id === "delete") held.asked = held.picked;
  else if (id === "keep") held.asked = null;
  else if (id === "confirm" && held.asked !== null) {
    const gone = await deleteItem(host, held.project, held.asked.from, held.asked.id);
    if (gone.ok) held.note = `${clean(held.asked.id)} deleted.`;
    else held.failed = failure("Couldn't delete the item.", gone.refusal);
    held.asked = null;
    held.after = null;
  } else if (id === "first") held.after = null;
  else if (id === "more") {
    const last = held.rows.at(-1);
    if (last !== undefined) held.after = `${last.from}/${last.id}`;
  }
}
return { context, act };
})();

const __m5 = (() => {
const { defaultProcess, processText, saveProcessText } = __m2;
const { button, el, row, stack, text } = __m0;
const { bytes, failure, parts, shown, size, TEXT_BYTES_MAX } = __m3;
const fresh = (project               )         => ({
  project, draft: null, drawn: "", version: 0n, turn: 0, stale: false, note: "", failed: "", preview: null,
});

let held = fresh(null);

function field(turn        , at        )         {
  return `text-${at}.turn${turn}`;
}

function typed(inputs                                  )         {
  const found           = [];
  while (inputs[field(held.turn, found.length)] !== undefined) found.push(inputs[field(held.turn, found.length)]);
  return found.length === 0 ? held.draft ?? held.drawn : found.join("");
}

function replace(draft               )       {
  held.draft = draft;
  held.turn += 1;
}

function read(value        )         {
  return parts(shown(value)).map((part) => text(part));
}

async function editor(host      , project               , extra                                     = () => [])                {
  if (held.project !== project) held = fresh(project);
  const saved = await processText(host, project, null);
  if (!saved.ok) {
    return stack(el({ kind: "load_error", text: failure("Couldn't load the instructions.", saved.refusal) }), button("Try again", "retry"));
  }
  const landed = saved.value.chunks.join("");
  const value = shown(held.draft ?? landed);
  held.drawn = value;
  if (held.draft === null || held.stale) held.version = saved.value.version;
  const drawn = value === "" ? [""] : parts(value);
  const ids = drawn.map((_, at) => field(held.turn, at));
  const tree         = [];
  if (held.failed !== "") tree.push(el({ kind: "notice", text: held.failed, tone: "danger" }));
  if (held.note !== "") tree.push(el({ kind: "notice", text: held.note, tone: "success" }));
  if (held.stale) {
    tree.push(el(
      { kind: "card" },
      el({ kind: "notice", text: "These instructions changed since you opened them. Saved now:", tone: "warning" }),
      ...read(landed),
      row(button("Reload", "reload"), button("Keep mine", "save", ids)),
    ));
  }
  if (shown(landed) !== landed) {
    tree.push(text("This text holds tabs or control characters. Saving replaces them with spaces.", "warning"));
  }
  const fields = drawn.map((part, at) => el({
    kind: "field", id: ids[at], multiline: true, value: part,
    label: drawn.length === 1 ? "Instructions for agents" : `Instructions for agents, part ${at + 1} of ${drawn.length}`,
  }));
  tree.push(held.stale ? stack(...fields) : el({ kind: "form", id: "instructions", label: "Save", submit: { id: "save", inputs: ids } }, ...fields));
  if (held.draft !== null) tree.push(text("Not saved yet.", "warning"));
  if (value !== "") tree.push(text(`${size(bytes(value))} of ${size(TEXT_BYTES_MAX)} used`, "muted"));
  const app = project === null
    ? button("Use the CrazyAgent default process", "default", ids)
    : button("Use app default", "clear");
  tree.push(row(app, ...extra(ids), ...(held.stale ? [] : [button("Discard edits", "discard", [], { look: "quiet" })])));
  if (held.preview !== null) {
    tree.push(el(
      { kind: "dialog", title: held.preview.title, close: "cancel" },
      text(held.preview.about, "muted"),
      ...(held.preview.formatted ? [el({ kind: "markdown", text: shown(held.preview.text) })] : read(held.preview.text)),
      row(button("Cancel", "cancel"), button(held.preview.append ? "Add to the editor" : "Put in the editor", "use", ids)),
    ));
  }
  return stack(...tree);
}

async function save(host      , inputs                                  )                {
  const value = typed(inputs);
  if (held.draft === null && value === held.drawn) return;
  const saved = await saveProcessText(host, held.project, null, parts(value), held.version);
  if (saved.ok) {
    held.stale = false;
    held.note = "Instructions saved.";
    replace(null);
    return;
  }
  const code = "code" in saved.refusal ? saved.refusal.code : "";
  held.stale = code === "stale_revision";
  held.failed = held.stale ? "" : failure("Couldn't save.", saved.refusal);
  replace(value);
}

function offer(inputs                                  , preview                , failed        )       {
  held.draft = typed(inputs);
  held.preview = preview;
  held.failed = failed;
}

function take(inputs                                  , preview         )       {
  const before = preview.append ? typed(inputs).replace(/\n+$/u, "") : "";
  replace(before === "" ? preview.text : `${before}\n\n${preview.text}`);
  held.preview = null;
}

async function edit(host      , id        , inputs                                  )                {
  held.note = "";
  held.failed = "";
  if (id === "save") await save(host, inputs);
  else if (id === "reload" || id === "discard") {
    held.stale = false;
    replace(null);
  } else if (id === "clear") replace("");
  else if (id === "default") {
    const found = await defaultProcess(host);
    if (!found.ok) offer(inputs, null, failure("Couldn't read the default process.", found.refusal));
    else {
      offer(inputs, {
        title: "CrazyAgent default process",
        about: "It replaces the editor's text; nothing is saved until you click Save.",
        text: found.value.join(""),
        append: false,
        formatted: true,
      }, "");
    }
  } else if (id === "use" && held.preview !== null) take(inputs, held.preview);
  else if (id === "cancel") held.preview = null;
}
return { editor, offer, edit };
})();

const __m6 = (() => {
const { call, decodeBytes, decodeU64, encodeBytes, encodeU64 } = __m1;
function encodeStoredPolicy(value              )       {
  return {
    policy: value.policy,
    read_paths: value.read_paths,
    hidden_paths: value.hidden_paths,
    version: encodeU64(value.version),
  };
}

function decodeStoredPolicy(value      )               {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_stored_policy");
  }
  const record = value                                    ;
  return {
    policy: record.policy                 ,
    read_paths: record.read_paths                     ,
    hidden_paths: record.hidden_paths                     ,
    version: decodeU64(record.version),
  };
}

function encodeReadme(value        )       {
  return {
    name: value.name,
    text: encodeBytes(value.text),
    cut: value.cut,
  };
}

function decodeReadme(value      )         {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_readme");
  }
  const record = value                                    ;
  return {
    name: record.name          ,
    text: decodeBytes(record.text),
    cut: record.cut           ,
  };
}

const CHOICES             = {
  name: "project_policy.choices",
  tier: "kernel",
  needs: "project_policy.read",
};

function choices(host      , project        )                                 {
  return call(host, CHOICES, { project }, (value) => value                 );
}

const GET             = {
  name: "project_policy.get",
  tier: "kernel",
  needs: "project_policy.read",
};

function get(host      , project        )                                {
  return call(host, GET, { project }, decodeStoredPolicy);
}

const SAVE             = {
  name: "project_policy.save",
  tier: "kernel",
  needs: "project_policy.write",
};

function save(
  host      ,
  project        ,
  policy               ,
  read_paths                   ,
  hidden_paths                   ,
  version        ,
)                          {
  return call(
    host,
    SAVE,
    {
      project,
      policy,
      read_paths,
      hidden_paths,
      version: encodeU64(version),
    },
    decodeU64,
  );
}

const SAVE_FULL_ACCESS             = {
  name: "project_policy.save_full_access",
  tier: "kernel",
  needs: "project_policy.write",
};

function saveFullAccess(
  host      ,
  access_warning        ,
  project        ,
  policy        ,
  read_paths                   ,
  hidden_paths                   ,
  version        ,
)                          {
  return call(
    host,
    SAVE_FULL_ACCESS,
    {
      access_warning,
      project,
      policy,
      read_paths,
      hidden_paths,
      version: encodeU64(version),
    },
    decodeU64,
  );
}

const INSTRUCTION_FILE             = {
  name: "project_policy.instruction_file",
  tier: "kernel",
  needs: "project_policy.read",
};

function instructionFile(
  host      ,
  project        ,
  name        ,
)                                   {
  return call(host, INSTRUCTION_FILE, { project, name }, (value) => value                   );
}

const SHELL             = {
  name: "project_policy.shell",
  tier: "kernel",
  needs: "project_policy.read",
};

function shell(host      , project        )                                 {
  return call(host, SHELL, { project }, (value) => value                 );
}

const PLACED_OUTSIDE             = {
  name: "project_policy.placed_outside",
  tier: "kernel",
  needs: "project_policy.read",
};

function placedOutside(host      , project        )                           {
  return call(host, PLACED_OUTSIDE, { project }, (value) => value           );
}

const MOVE_STATE             = {
  name: "project_policy.move_state",
  tier: "kernel",
  needs: "project_policy.read",
};

function moveState(host      , project        )                                 {
  return call(host, MOVE_STATE, { project }, (value) => value                 );
}

const README             = {
  name: "project_policy.readme",
  tier: "kernel",
  needs: "project_policy.read",
};

function readme(host      , project        )                                 {
  return call(host, README, { project }, (value) => value === null ? null : decodeReadme(value));
}

const FILES             = {
  name: "project_policy.files",
  tier: "kernel",
  needs: "project_policy.read",
};

function files(host      , project        , query        )                            {
  return call(host, FILES, { project, query }, (value) => value            );
}
return { encodeStoredPolicy, decodeStoredPolicy, encodeReadme, decodeReadme, CHOICES, choices, GET, get, SAVE, save, SAVE_FULL_ACCESS, saveFullAccess, INSTRUCTION_FILE, instructionFile, SHELL, shell, PLACED_OUTSIDE, placedOutside, MOVE_STATE, moveState, README, readme, FILES, files };
})();

const __m7 = (() => {
const { instructionFile } = __m6;
const { offer } = __m5;
const { failure, words } = __m3;
const FILES = ["CLAUDE.md", ".claude/CLAUDE.md", "AGENTS.md", "CLAUDE.local.md"];

async function importFiles(host      , project        , inputs                                  )                {
  const found           = [];
  const left           = [];
  for (const name of FILES) {
    const read = await instructionFile(host, project, name);
    if (!read.ok) return offer(inputs, null, failure("Couldn't read your project's files.", read.refusal));
    if (!read.value.found) continue;
    const refused = read.value.refused;
    const body = read.value.chunks.join("").trim();
    if (refused !== null) left.push(`${name}: ${words(refused)}`);
    else if (body !== "") found.push(`### Imported from ${name}\n\n${body}`);
  }
  if (found.length === 0) {
    return offer(inputs, null, left.length === 0 ? "No instruction files found in this project." : left.join(" "));
  }
  offer(inputs, {
    title: "Instructions from your project's files",
    about: "They go after the editor's text. The files stay where they are and nothing is saved until you click Save.",
    text: found.join("\n\n"),
    append: true,
  }, left.join(" "));
}
return { importFiles };
})();

const { button, el, heading, reply, stack, text } = __m0;
const { act: contextAct, context } = __m4;
const { edit, editor } = __m5;
const { importFiles } = __m7;

let page = "";
let project = "";

async function drawn(host      , input             )                {
  if (input.page === "settings") {
    return stack(
      heading("Process"),
      text("Instructions every master and sub-agent gets, in every project. A project's own instructions come after these.", "muted"),
      await editor(host, null),
    );
  }
  if (input.target.kind !== "project") return el({ kind: "empty", text: "Open a project to see this." });
  if (input.page === "context") return context(host, input.target.id);
  project = input.target.id;
  const seeds = (ids                   ) => [button("Import from your project's files", "from-files", ids)];
  return stack(heading("Instructions"), await editor(host, project, seeds));
}

async function render(host      , input             )                       {
  page = input.page;
  return reply(await drawn(host, input));
}

async function act(host      , action                                                                             )                {
  const inputs = action.inputs ?? {};
  if (page === "context") await contextAct(host, action.id, inputs);
  else if (action.id === "from-files") await importFiles(host, project, inputs);
  else await edit(host, action.id, inputs);
}

export { render, act };
