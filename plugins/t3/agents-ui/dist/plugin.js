const __m0 = (() => {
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

function decodeBytes(value      )             {
  if (typeof value !== "string" || value.length % 4 !== 0) {
    throw new TypeError("sdk_wire_bytes");
  }
  const pad = value.endsWith("==") ? 2 : value.endsWith("=") ? 1 : 0;
  const out = new Uint8Array((value.length / 4) * 3 - pad);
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

const __m1 = (() => {
const { call, decodeBytes, decodeU64, encodeBytes, encodeU64 } = __m0;
function encodeAgentOutput(value             )       {
  return {
    data: encodeBytes(value.data),
    next: encodeU64(value.next),
    ended: value.ended,
    dropped: encodeU64(value.dropped),
  };
}

function decodeAgentOutput(value      )              {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_agent_output");
  }
  const record = value                                    ;
  return {
    data: decodeBytes(record.data),
    next: decodeU64(record.next),
    ended: record.ended           ,
    dropped: decodeU64(record.dropped),
  };
}

const START             = {
  name: "agent_desk.start",
  tier: "t2",
  needs: "agent_desk.write",
};

function start(
  host      ,
  project        ,
  harness        ,
  task        ,
)                         {
  return call(host, START, { project, harness, task }, (value) => value         );
}

const LIST             = {
  name: "agent_desk.list",
  tier: "t2",
  needs: "agent_desk.read",
};

function list(host      , project        )                             {
  return call(host, LIST, { project }, (value) => value             );
}

const OUTPUT             = {
  name: "agent_desk.output",
  tier: "t2",
  needs: "agent_desk.read",
};

function output(host      , id        , from        )                               {
  return call(host, OUTPUT, { id, from: encodeU64(from) }, decodeAgentOutput);
}

const SEND             = {
  name: "agent_desk.send",
  tier: "t2",
  needs: "agent_desk.write",
};

function send(host      , id        , text        )                        {
  return call(host, SEND, { id, text }, () => null);
}

const STOP             = {
  name: "agent_desk.stop",
  tier: "t2",
  needs: "agent_desk.write",
};

function stop(host      , id        )                        {
  return call(host, STOP, { id }, () => null);
}

const INTERRUPT             = {
  name: "agent_desk.interrupt",
  tier: "t2",
  needs: "agent_desk.write",
};

function interrupt(host      , id        )                        {
  return call(host, INTERRUPT, { id }, () => null);
}

const RESTART             = {
  name: "agent_desk.restart",
  tier: "t2",
  needs: "agent_desk.write",
};

function restart(host      , id        )                        {
  return call(host, RESTART, { id }, () => null);
}

const CHANGES             = {
  name: "agent_desk.changes",
  tier: "t2",
  needs: "agent_desk.read",
};

function changes(host      , id        , after        )                              {
  return call(host, CHANGES, { id, after }, (value) => value              );
}

const ACCEPT             = {
  name: "agent_desk.accept",
  tier: "t2",
  needs: "agent_desk.write",
};

function accept(host      , id        )                            {
  return call(host, ACCEPT, { id }, (value) => value            );
}

const DISCARD             = {
  name: "agent_desk.discard",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function discard(host      , id        )                        {
  return call(host, DISCARD, { id }, () => null);
}

const RESTORE             = {
  name: "agent_desk.restore",
  tier: "t2",
  needs: "agent_desk.write",
};

function restore(host      , id        )                        {
  return call(host, RESTORE, { id }, () => null);
}

const UNDO             = {
  name: "agent_desk.undo",
  tier: "t2",
  needs: "agent_desk.write",
};

function undo(host      , id        )                        {
  return call(host, UNDO, { id }, () => null);
}

const UPDATE             = {
  name: "agent_desk.update",
  tier: "t2",
  needs: "agent_desk.write",
};

function update(host      , id        )                        {
  return call(host, UPDATE, { id }, () => null);
}

const BRANCHES             = {
  name: "agent_desk.branches",
  tier: "t2",
  needs: "agent_desk.read",
};

function branches(host      , project        )                              {
  return call(host, BRANCHES, { project }, (value) => value              );
}

const COMMIT_OWNER_FILES             = {
  name: "agent_desk.commit_owner_files",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function commitOwnerFiles(
  host      ,
  project        ,
  message        ,
)                            {
  return call(host, COMMIT_OWNER_FILES, { project, message }, (value) => value            );
}

const FINISHED             = {
  name: "agent_desk.finished",
  tier: "t2",
  needs: "agent_desk.read",
};

function finished(host      , project        )                             {
  return call(host, FINISHED, { project }, (value) => value             );
}

const REMOVE             = {
  name: "agent_desk.remove",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function remove(host      , id        )                        {
  return call(host, REMOVE, { id }, () => null);
}

const CLEANUP             = {
  name: "agent_desk.cleanup",
  tier: "t2",
  needs: "agent_desk.read",
};

function cleanup(host      )                                   {
  return call(host, CLEANUP, {}, (value) => value                   );
}

const SAVE_CLEANUP             = {
  name: "agent_desk.save_cleanup",
  tier: "t2",
  needs: "agent_desk.write",
};

function saveCleanup(host      , settings                 )                        {
  return call(host, SAVE_CLEANUP, { settings }, () => null);
}

const LEFTOVERS             = {
  name: "agent_desk.leftovers",
  tier: "t2",
  needs: "agent_desk.read",
};

function leftovers(host      , project        )                                {
  return call(host, LEFTOVERS, { project }, (value) => value                );
}

const REMOVE_LEFTOVER             = {
  name: "agent_desk.remove_leftover",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function removeLeftover(host      , project        , name        )                        {
  return call(host, REMOVE_LEFTOVER, { project, name }, () => null);
}
return { encodeAgentOutput, decodeAgentOutput, START, start, LIST, list, OUTPUT, output, SEND, send, STOP, stop, INTERRUPT, interrupt, RESTART, restart, CHANGES, changes, ACCEPT, accept, DISCARD, discard, RESTORE, restore, UNDO, undo, UPDATE, update, BRANCHES, branches, COMMIT_OWNER_FILES, commitOwnerFiles, FINISHED, finished, REMOVE, remove, CLEANUP, cleanup, SAVE_CLEANUP, saveCleanup, LEFTOVERS, leftovers, REMOVE_LEFTOVER, removeLeftover };
})();

const __m2 = (() => {
const UNDRAWABLE = /[\p{Cc}\p{Cf}]/gu;
const ACTION_PART = /^[A-Za-z0-9_.-]{1,128}$/u;
const TEXT_MAX = 256;

function el(component           , ...kids                 )       {
  return { component, kids };
}

const stack = (...kids                 )       => el({ kind: "stack", direction: "column", gap: 3 }, ...kids);
const row = (...kids                 )       => el({ kind: "stack", direction: "row", gap: 2 }, ...kids);
const heading = (text        )       => el({ kind: "heading", text });
const text = (value        , tone       = "normal")       => el({ kind: "text", text: value, tone });
const button = (label        , id        , inputs                    = [])       =>
  el({ kind: "button", label, action: { id, inputs } });

function clean(value        )         {
  const drawn = value.replace(UNDRAWABLE, " ");
  return [...drawn].length > TEXT_MAX ? `${[...drawn].slice(0, TEXT_MAX - 1).join("")}…` : drawn;
}

function actionable(value        )          {
  return ACTION_PART.test(value);
}

function reply(root      , kinds                    = [])              {
  const nodes         = [];
  const place = (tree      )         => {
    const at = nodes.length;
    nodes.push({ component: tree.component });
    const children = tree.kids.map(place);
    if (children.length > 0) nodes[at] = { component: tree.component, children };
    return at;
  };
  return { page: { root: place(root), nodes }, kinds };
}
return { el, stack, row, heading, text, button, clean, actionable, reply };
})();

const __m3 = (() => {
const NODES_MAX = 2_048;
const ITEMS_MAX = 64;
const TABLE_COLUMNS_MAX = 8;
const DIFF_LINES_MAX = 512;
const REPLY_BYTES_MAX = 4_194_304;

const TONES = ["normal", "muted", "accent", "success", "warning", "danger"]         ;
const DIFF_KINDS = ["hunk", "context", "add", "remove", "no_newline"]         ;
const SPECS                                                                  = {
  stack: { direction: ["row", "column"], gap: "u8" },
  heading: { text: "text" },
  text: { text: "text", tone: TONES },
  button: { label: "text", action: "action", key: "text?" },
  list: { selectable: "bool" },
  list_row: { action: "action?" },
  card: { action: "action?" },
  key_list: { title: "text", rows: "rows", key_width: "u8?" },
  field: { id: "text", label: "text", value: "text", multiline: "bool" },
  select: { id: "text", label: "text", choices: "choices", selected: "u16" },
  segmented: { id: "text", label: "text", choices: "choices", selected: "u16" },
  switch: { id: "text", label: "text", on: "bool" },
  dialog: { title: "text" },
  drawer: { title: "text" },
  tabs: { id: "text", labels: "labels", selected: "u16" },
  status_chip: { text: "text", tone: TONES },
  notice: { text: "text", tone: TONES },
  empty: { text: "text" },
  loading: { text: "text" },
  load_error: { text: "text" },
  icon: { name: "text" },
  desktop_only: { feature: ["chart", "terminal", "graph"], title: "text" },
  split: { direction: ["row", "column"], ratio: "u8" },
  table: { columns: "columns", rows: "table_rows" },
  kv: { rows: "kv_rows" },
  form: { id: "text", label: "text", submit: "action" },
  markdown: { text: "text" },
  diff: { path: "text", lines: "diff_lines" },
  grid: { columns: "u8" },
  message: { author: "text", tone: TONES, text: "text", time: "text?" },
  chart: { title: "text", series: "labels", bars: "bars" },
  owner_confirmation: {},
};

function invariant(belief         , name        )                 {
  if (!belief) {
    throw new Error(`ui invariant broken: ${name}`);
  }
}

class Spent {}

function charge(budget        , work        )       {
  budget.left -= work;
  if (budget.left < 0) throw new Spent();
}

function isBag(value         , budget        )               {
  charge(budget, 1);
  if (typeof value !== "object" || value === null) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

function hasKeys(
  bag     ,
  required                   ,
  optional                   ,
  budget        ,
)          {
  const keys = Object.keys(bag);
  charge(budget, keys.length);
  return required.every((key) => key in bag)
    && keys.every((key) => required.includes(key) || optional.includes(key));
}

function utf8Bytes(text        )         {
  let bytes = 0;
  for (let index = 0; index < text.length; index += 1) {
    const unit = text.charCodeAt(index);
    if (unit < 0x80) bytes += 1;
    else if (unit < 0x800) bytes += 2;
    else if (unit >= 0xd800 && unit <= 0xdbff) {
      const next = text.charCodeAt(index + 1);
      if (!(next >= 0xdc00 && next <= 0xdfff)) return -1;
      bytes += 4;
      index += 1;
    } else if (unit >= 0xdc00 && unit <= 0xdfff) return -1;
    else bytes += 3;
  }
  invariant(bytes >= text.length, "utf8 length covers every unit");
  return bytes;
}

function isText(value         , budget        )                  {
  charge(budget, 1);
  if (typeof value !== "string") return false;
  charge(budget, value.length);
  const bytes = utf8Bytes(value);
  if (bytes < 0) return false;
  charge(budget, bytes - value.length);
  return true;
}

function isUint(value         , max        , budget        )                  {
  charge(budget, 1);
  return typeof value === "number" && Number.isInteger(value) && value >= 0 && value <= max;
}

function isAbsent(value         , budget        )          {
  charge(budget, 1);
  return value === undefined || value === null;
}

function isArrayOf(
  value         ,
  item                            ,
  budget        ,
)                     {
  charge(budget, 1);
  if (!Array.isArray(value) || Object.getPrototypeOf(value) !== Array.prototype) return false;
  const length = value.length;
  for (let index = 0; index < length; index += 1) {
    charge(budget, 1);
    if (!Object.prototype.propertyIsEnumerable.call(value, index)) return false;
    if (!item(value[index])) return false;
  }
  return Object.keys(value).length === length;
}

function isAction(value         , budget        )          {
  return isBag(value, budget) && hasKeys(value, ["id"], ["inputs"], budget)
    && isText(value.id, budget)
    && (value.inputs === undefined || isArrayOf(value.inputs, (each) => isText(each, budget), budget));
}

function fits(value         , spec      , budget        )          {
  if (typeof spec !== "string") {
    charge(budget, 1);
    return typeof value === "string" && spec.includes(value);
  }
  const text = (each         )          => isText(each, budget);
  switch (spec) {
    case "text": case "id": return isText(value, budget);
    case "text?": return isAbsent(value, budget) || isText(value, budget);
    case "u8": return isUint(value, 0xff, budget);
    case "u8?": return isAbsent(value, budget) || isUint(value, 0xff, budget);
    case "u16": return isUint(value, 0xffff, budget);
    case "bool": charge(budget, 1); return typeof value === "boolean";
    case "action": return isAction(value, budget);
    case "action?": return isAbsent(value, budget) || isAction(value, budget);
    case "labels": return isArrayOf(value, text, budget);
    case "rows": return isArrayOf(value, (row) => isBag(row, budget)
      && hasKeys(row, ["keys", "meaning"], [], budget) && text(row.keys) && text(row.meaning),
    budget);
    case "choices": return isArrayOf(value, (choice) => isBag(choice, budget)
      && hasKeys(choice, ["value", "label"], [], budget) && text(choice.value) && text(choice.label),
    budget);
    case "columns": return isArrayOf(value, (column) => isBag(column, budget)
      && hasKeys(column, ["label"], ["width"], budget) && text(column.label)
      && (column.width === undefined || isAbsent(column.width, budget)
        || isUint(column.width, 0xff, budget)),
    budget);
    case "table_rows": return isArrayOf(value, (row) => isBag(row, budget)
      && hasKeys(row, ["cells"], ["action"], budget)
      && isArrayOf(row.cells, text, budget)
      && (row.action === undefined || isAbsent(row.action, budget) || isAction(row.action, budget)),
    budget);
    case "kv_rows": return isArrayOf(value, (row) => isBag(row, budget)
      && hasKeys(row, ["key", "value", "tone"], [], budget) && text(row.key) && text(row.value)
      && fits(row.tone, TONES, budget),
    budget);
    case "bars": return isArrayOf(value, (bar) => isBag(bar, budget)
      && hasKeys(bar, ["label", "values", "texts"], [], budget) && text(bar.label)
      && isArrayOf(bar.values, (each) => isUint(each, 0xffff_ffff, budget), budget)
      && isArrayOf(bar.texts, text, budget),
    budget);
    case "diff_lines": return isArrayOf(value, (line) => isBag(line, budget)
      && hasKeys(line, ["kind", "text", "clipped"], [], budget) && fits(line.kind, DIFF_KINDS, budget)
      && text(line.text) && fits(line.clipped, "bool", budget),
    budget);
  }
}

function isComponent(value         , budget        )          {
  if (!isBag(value, budget) || typeof value.kind !== "string" || !Object.hasOwn(SPECS, value.kind)) {
    return false;
  }
  const spec = SPECS[value.kind];
  invariant(spec !== undefined, "a known kind has a spec");
  const fields = Object.keys(spec);
  const optional = fields.filter((field) => {
    const each = spec[field];
    return each === "text?" || each === "action?" || each === "u8?";
  });
  const required = ["kind", ...fields.filter((field) => !optional.includes(field))];
  return hasKeys(value, required, optional, budget)
    && fields.every((field) => fits(value[field], spec[field] , budget));
}

function isNode(node         , budget        )          {
  return isBag(node, budget)
    && hasKeys(node, ["component"], ["children", "width"], budget)
    && isComponent(node.component, budget)
    && (node.width === undefined || isAbsent(node.width, budget) || isUint(node.width, 0xffff, budget))
    && (node.children === undefined
      || isArrayOf(node.children, (at) => isUint(at, 0xffff, budget), budget));
}

function replyShape(value         )        {
  const budget         = { left: REPLY_BYTES_MAX };
  try {
    if (!isBag(value, budget) || !hasKeys(value, ["page", "kinds"], [], budget)) return "malformed";
    const page = value.page;
    if (!isBag(page, budget) || !hasKeys(page, ["nodes", "root"], [], budget)
      || !isUint(page.root, 0xffff, budget)) {
      return "malformed";
    }
    const nodes = isArrayOf(page.nodes, (node) => isNode(node, budget), budget);
    return nodes && isArrayOf(value.kinds, (kind) => isText(kind, budget), budget)
      ? "fits" : "malformed";
  } catch (error) {
    if (error instanceof Spent) return "too_large";
    throw error;
  }
}
return { NODES_MAX, ITEMS_MAX, TABLE_COLUMNS_MAX, DIFF_LINES_MAX, REPLY_BYTES_MAX, invariant, utf8Bytes, replyShape };
})();

const __m4 = (() => {
const { invariant, utf8Bytes } = __m3;
const TEXT_BYTES_MAX = 8_192;

const BIDI_CONTROL = /[؜‎‏‪-‮⁦-⁩]/u;
const REFUSED_CONTROL = /[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/u;

const TAB_COLUMNS = 4;

function hiddenChar(point        )          {
  if (point <= 0x1f) return point !== 0x0a && point !== 0x09;
  return (point >= 0x7f && point <= 0x9f) || point === 0x00ad || point === 0x034f
    || point === 0x061c || point === 0x115f || point === 0x1160 || point === 0x17b4
    || point === 0x17b5 || (point >= 0x180b && point <= 0x180f)
    || (point >= 0x200b && point <= 0x200f) || (point >= 0x2028 && point <= 0x202e)
    || (point >= 0x2060 && point <= 0x206f) || point === 0x3164
    || (point >= 0xfe00 && point <= 0xfe0f) || point === 0xfeff || point === 0xffa0
    || (point >= 0xfff0 && point <= 0xfffb) || (point >= 0x1bca0 && point <= 0x1bca3)
    || (point >= 0x1d173 && point <= 0x1d17a) || (point >= 0xe0000 && point <= 0xe0fff);
}

function emojiBase(point                    )          {
  if (point === undefined) return false;
  return point === 0x00a9 || point === 0x00ae || point === 0x203c || point === 0x2049
    || point === 0x2122 || point === 0x2139 || (point >= 0x2194 && point <= 0x21aa)
    || (point >= 0x231a && point <= 0x23ff) || point === 0x24c2
    || (point >= 0x25aa && point <= 0x27bf) || point === 0x2934 || point === 0x2935
    || (point >= 0x2b05 && point <= 0x2b55) || point === 0x3030 || point === 0x303d
    || point === 0x3297 || point === 0x3299 || (point >= 0x1f000 && point <= 0x1faff);
}

function emojiPart(points                   , at        )          {
  const before = points[at - 1];
  const after = points[at + 1];
  const point = points[at];
  if (point === 0xfe0e || point === 0xfe0f) {
    return emojiBase(before) && !(after !== undefined && after >= 0xfe00 && after <= 0xfe0f);
  }
  if (point === 0x200d) {
    const base = before === 0xfe0f ? points[at - 2] : before;
    return emojiBase(base) && emojiBase(after);
  }
  return false;
}

function plainText(raw        )         {
  const points = Array.from(raw, (character) => {
    if (character !== "\t" && (REFUSED_CONTROL.test(character) || BIDI_CONTROL.test(character))) {
      return 0xfffd;
    }
    const point = character.codePointAt(0) ?? 0xfffd;
    return point >= 0xd800 && point <= 0xdfff ? 0xfffd : point;
  });
  let visible = "";
  points.forEach((point, at) => {
    if (!hiddenChar(point) || emojiPart(points, at)) visible += String.fromCodePoint(point);
    else if (point > 0xffff) visible += `\\u{${point.toString(16)}}`;
    else visible += `\\u${point.toString(16).padStart(4, "0")}`;
  });
  let out = "";
  let column = 0;
  for (const character of visible) {
    if (character === "\n") {
      out += "\n";
      column = 0;
    } else if (character === "\t") {
      const spaces = TAB_COLUMNS - (column % TAB_COLUMNS);
      out += " ".repeat(spaces);
      column += spaces;
    } else {
      out += character;
      column += 1;
    }
  }
  invariant(!REFUSED_CONTROL.test(out) && !BIDI_CONTROL.test(out), "plain text passes the text rule");
  invariant(utf8Bytes(out) >= 0, "plain text holds no lone surrogate");
  return out;
}

function lossyUtf8(bytes            )         {
  const out           = [];
  let at = 0;
  while (at < bytes.length) {
    const first = bytes[at];
    if (first < 0x80) {
      out.push(String.fromCharCode(first));
      at += 1;
      continue;
    }
    let need = 0;
    let point = 0;
    let lower = 0x80;
    let upper = 0xbf;
    if (first >= 0xc2 && first <= 0xdf) {
      need = 1;
      point = first & 0x1f;
    } else if (first >= 0xe0 && first <= 0xef) {
      need = 2;
      point = first & 0x0f;
      if (first === 0xe0) lower = 0xa0;
      if (first === 0xed) upper = 0x9f;
    } else if (first >= 0xf0 && first <= 0xf4) {
      need = 3;
      point = first & 0x07;
      if (first === 0xf0) lower = 0x90;
      if (first === 0xf4) upper = 0x8f;
    }
    let next = at + 1;
    let taken = 0;
    while (taken < need && next < bytes.length && bytes[next] >= lower && bytes[next] <= upper) {
      point = (point << 6) | (bytes[next] & 0x3f);
      lower = 0x80;
      upper = 0xbf;
      next += 1;
      taken += 1;
    }
    out.push(need > 0 && taken === need ? String.fromCodePoint(point) : "\ufffd");
    invariant(next > at, "each step consumes a byte");
    at = next;
  }
  return out.join("");
}

function diffLine(kind          , raw            , clipped         )           {
  const decoded = lossyUtf8(raw);
  const characters = Array.from(decoded, (character) => (character === "\n" ? "\ufffd" : character));
  const shown = (count        ) => plainText(characters.slice(0, count).join(""));
  let low = characters.length;
  if (utf8Bytes(shown(low)) > TEXT_BYTES_MAX) {
    let high = low;
    low = 0;
    while (low + 1 < high) {
      const middle = low + Math.floor((high - low) / 2);
      if (utf8Bytes(shown(middle)) <= TEXT_BYTES_MAX) low = middle;
      else high = middle;
    }
    const past = [high + 2, high + 1].find((count) => count <= characters.length && utf8Bytes(shown(count)) <= TEXT_BYTES_MAX);
    if (past !== undefined) low = past;
  }
  const text = shown(low);
  invariant(utf8Bytes(text) <= TEXT_BYTES_MAX, "a diff line fits the text bound");
  invariant(!text.includes("\n") && !REFUSED_CONTROL.test(text) && !BIDI_CONTROL.test(text), "a diff line passes the diff rule");
  return { kind, text, clipped: clipped || low < characters.length };
}
return { TEXT_BYTES_MAX, BIDI_CONTROL, REFUSED_CONTROL, plainText, diffLine };
})();

const __m5 = (() => {
const { output } = __m1;
const { plainText } = __m4;
const { el, stack, text } = __m2;
const ENTRIES_MAX = 40;
const ENTRY_CHARS_MAX = 2_000;
const LINE_CHARS_MAX = 262_144;
const READS_PER_DRAW = 16;

function transcript()             {
  return { next: 0n, rest: "", entries: [], cut: false, ended: false, decoder: new TextDecoder() };
}

const record = (value                  )                                          =>
  value !== null && typeof value === "object" && !Array.isArray(value)
    ? value                                     : null;

function entries(line        )          {
  let parsed      ;
  try {
    parsed = JSON.parse(line)        ;
  } catch {
    return [{ author: "Output", body: line }];
  }
  const top = record(parsed);
  if (top === null) return [{ author: "Output", body: line }];
  if (top["type"] === "result") {
    const result = top["result"];
    return [{ author: "Result", body: typeof result === "string" ? result : "The turn ended." }];
  }
  if (top["type"] !== "assistant") return [];
  const content = record(top["message"])?.["content"];
  if (!Array.isArray(content)) return [];
  return content.flatMap((part)          => {
    const block = record(part);
    const body = block?.["text"];
    const tool = block?.["name"];
    if (block?.["type"] === "text" && typeof body === "string") return [{ author: "Agent", body }];
    if (block?.["type"] === "tool_use" && typeof tool === "string") return [{ author: "Tool", body: `Used ${tool}` }];
    return [];
  });
}

function take(held            , chunk        , dropped         )       {
  if (dropped) {
    held.cut = true;
    held.rest = "";
  }
  const lines = `${held.rest}${chunk}`.split("\n");
  held.rest = (lines.pop() ?? "").slice(-LINE_CHARS_MAX);
  for (const line of lines) {
    if (line.trim() !== "") held.entries.push(...entries(line));
  }
  if (held.entries.length > ENTRIES_MAX) {
    held.cut = true;
    held.entries.splice(0, held.entries.length - ENTRIES_MAX);
  }
}

async function follow(host      , id        , held            )                {
  for (let reads = 0; reads < READS_PER_DRAW; reads += 1) {
    const read = await output(host, id, held.next);
    if (!read.ok) return;
    const { data, next, ended, dropped } = read.value;
    take(held, held.decoder.decode(data, { stream: true }), dropped > 0n);
    held.ended = ended;
    const moved = next > held.next;
    held.next = next;
    if (!moved) return;
  }
}

const drawn = (value        )         => {
  const plain = plainText(value);
  const points = [...plain];
  return points.length > ENTRY_CHARS_MAX ? `${points.slice(0, ENTRY_CHARS_MAX - 1).join("")}…` : plain;
};

function shown(held                        )       {
  if (held === undefined || held.entries.length === 0) return text("No output yet.", "muted");
  return stack(
    ...(held.cut ? [text("Earlier output is not shown.", "muted")] : []),
    ...held.entries.map((entry) => el({
      kind: "message", author: entry.author, tone: entry.author === "Tool" ? "muted" : "normal", text: drawn(entry.body),
    })),
  );
}
return { transcript, entries, follow, shown };
})();

const __m6 = (() => {
const { button, el, stack, text } = __m2;
const WORDS                                      = {
  agents_harness_unserved: "This build can't run that harness yet.",
  agents_running_full: "Too many agents are running. Stop one and try again.",
  agents_task_invalid: "Write what the agent should do, in 32 KB or less.",
  agents_message_invalid: "Write a message of 32 KB or less.",
  agents_commit_message_invalid: "Write a commit message of 32 KB or less.",
  agents_cleanup_days_invalid: "Enter a whole number of days from 1 to 365.",
  agents_program_unreadable: "The harness program couldn't be read. Check it in Settings, Harnesses.",
  agents_sandbox_refused: "The agent sandbox couldn't start, so the agent didn't.",
  agents_project_missing: "The project folder is missing.",
  agents_project_unknown: "This project is no longer listed.",
  agents_head_detached: "Your project is not on a branch. Check one out and try again.",
  agents_unknown: "That agent is no longer listed.",
  agents_not_running: "That agent is not running.",
  agents_already_closed: "Those changes were already accepted or discarded.",
  agents_still_open: "Accept or discard this agent's changes first.",
  agents_leftover_unknown: "That copy is no longer there.",
  agents_nothing_to_accept: "This agent changed nothing.",
  agents_nothing_to_undo: "There is nothing to undo.",
  agents_accept_conflict: "These changes conflict with your branch. Update from your branch first.",
  agents_update_conflict: "Your branch and the agent's changes conflict. The agent's copy is unchanged.",
  agents_target_not_checked_out: "Check out the branch these changes go to, then try again.",
  agents_your_files_in_the_way: "Your uncommitted files are in the way. Commit them first.",
  agents_branch_moved: "Your branch moved since then, so nothing changed.",
  agents_changes_lost: "These changes can no longer be read.",
  capability_needs_owner: "Nothing was done. This needs your confirmation.",
};

function words(refusal         )         {
  if (refusal.kind === "plugin_off") return "Agents are turned off in Settings.";
  if (refusal.kind !== "rejected" && refusal.kind !== "failed") return "This screen isn't allowed to do that.";
  return WORDS[refusal.code] ?? `That didn't work (${refusal.code.replace(/[^a-z0-9_]/gu, "").slice(0, 64)}).`;
}

function failed(what        , refusal         )       {
  return stack(el({ kind: "load_error", text: `Couldn't load ${what}.` }), text(words(refusal), "muted"),
    button("Try again", `retry:${what.replaceAll(" ", "-")}`));
}
return { words, failed };
})();

const { finished, interrupt, leftovers, list, remove, removeLeftover, restart, send, start, stop } = __m1;
const { actionable, button, clean, el, heading, reply, row, stack, text } = __m2;
const { follow, shown, transcript } = __m5;
const { failed, words } = __m6;

const HARNESSES = [
  { value: "claude-code", label: "Claude Code" },
  { value: "codex", label: "Codex" },
]         ;
const STATES                                                                                                                     = {
  running: { word: "Running", tone: "accent" },
  stopped: { word: "Stopped", tone: "warning" },
  finished: { word: "Finished", tone: "muted" },
  accepted: { word: "Accepted", tone: "success" },
  discarded: { word: "Discarded", tone: "muted" },
};

const page = {
  project: "",
  open: null                 ,
  problem: "",
  turn: 0,
  unserved: new Set        (),
  read: new Map                    (),
};

const harnessName = (id        )         => HARNESSES.find((known) => known.value === id)?.label ?? clean(id);

function startForm()       {
  const offered = HARNESSES.filter((harness) => !page.unserved.has(harness.value));
  if (offered.length === 0) return el({ kind: "notice", text: "No harness can run agents in this build.", tone: "warning" });
  const harness = "harness";
  const task = `task.${page.turn}`;
  return el(
    { kind: "form", id: "start", label: "Start agent", submit: { id: "start", inputs: [harness, task] } },
    el({ kind: "select", id: harness, label: "Harness", choices: [...offered], selected: 0 }),
    el({ kind: "field", id: task, label: "Task", value: "", multiline: true }),
  );
}

function buttons(agent       )         {
  const id = agent.id;
  if (!actionable(id)) return [];
  const open = page.open === id;
  const output = button(open ? "Hide output" : "Show output", open ? "hide" : `show:${id}`);
  if (agent.state === "running") return [output, button("Interrupt", `interrupt:${id}`), button("Stop", `stop:${id}`)];
  const kept = page.read.has(id) ? [output] : [];
  if (agent.state === "stopped" || agent.state === "finished") return [...kept, button("Start again", `restart:${id}`)];
  return [...kept, button("Remove copy", `remove:${id}`)];
}

async function card(host      , agent       )                {
  const state = STATES[agent.state] ?? { word: clean(agent.state), tone: "muted"          };
  const open = page.open === agent.id;
  const below         = [];
  if (open) {
    let held = page.read.get(agent.id);
    if (agent.state === "running") {
      held ??= transcript();
      page.read.set(agent.id, held);
      await follow(host, agent.id, held);
    }
    below.push(shown(held));
    if (agent.state === "running") {
      const field = `message.${page.turn}`;
      below.push(el(
        { kind: "form", id: "send", label: "Send", submit: { id: `send:${agent.id}`, inputs: [field] } },
        el({ kind: "field", id: field, label: "Message to the agent", value: "", multiline: true }),
      ));
    }
  }
  return el(
    { kind: "card", action: null },
    heading(clean(agent.task)),
    row(el({ kind: "status_chip", text: state.word, tone: state.tone }),
      text(`${harnessName(agent.harness)} on ${clean(agent.branch)}`, "muted")),
    row(...buttons(agent)),
    ...below,
  );
}

async function section(host      , title        , agents                  )                  {
  if (agents.length === 0) return [];
  const cards         = [];
  for (const agent of agents) cards.push(await card(host, agent));
  return [heading(title), ...cards];
}

function copies(names                   )         {
  if (names.length === 0) return [];
  return [
    heading("Left over copies"),
    text("Agent copies of your project that no agent owns any more.", "muted"),
    ...names.map((name) => row(text(clean(name)), ...(actionable(name) ? [button("Remove", `leftover:${name}`)] : []))),
  ];
}

async function agentsPage(host      , project        )                {
  const all = await list(host, project);
  if (!all.ok) return failed("agents", all.refusal);
  const done = await finished(host, project);
  const left = await leftovers(host, project);
  const open = all.value.items.filter((agent) => agent.state === "running" || agent.state === "stopped");
  const closed = done.ok ? done.value.items : [];
  const empty = open.length + closed.length === 0;
  return stack(
    heading("Agents"),
    row(button("Refresh", "refresh"),
      ...(actionable(project) ? [button("Review changes", `go:project:changes:${project}`)] : [])),
    ...(page.problem === "" ? [] : [el({ kind: "notice", text: page.problem, tone: "danger" })]),
    startForm(),
    ...(empty ? [el({ kind: "empty", text: "No agents yet" })] : []),
    ...await section(host, "Agents", open),
    ...(done.ok ? await section(host, "Finished", closed) : [failed("finished agents", done.refusal)]),
    ...(left.ok ? copies(left.value.items) : [failed("left over copies", left.refusal)]),
  );
}

async function render(host      , input             )                       {
  if (input.target.kind !== "project") return reply(el({ kind: "load_error", text: "No project is open." }));
  if (input.target.id !== page.project) {
    page.project = input.target.id;
    page.open = null;
    page.problem = "";
    page.read.clear();
  }
  return reply(await agentsPage(host, page.project));
}

function settled(result                 )          {
  page.problem = result.ok ? "" : words(result.refusal);
  return result.ok;
}

async function startAgent(host      , inputs                                   )                {
  const harness = inputs["harness"] ?? "";
  const task = inputs[`task.${page.turn}`] ?? "";
  if (task.trim() === "") {
    page.problem = "Write what the agent should do.";
    return;
  }
  const started = await start(host, page.project, harness, task);
  if (!started.ok && "code" in started.refusal && started.refusal.code === "agents_harness_unserved") {
    page.unserved.add(harness);
  }
  if (settled(started) && started.ok) {
    page.turn += 1;
    page.open = started.value.id;
  }
}

async function act(
  host      , action                                                                              ,
)                {
  const [verb = "", ...parts] = action.id.split(":");
  const id = parts.join(":");
  if (verb === "show") page.open = id;
  else if (verb === "hide") page.open = null;
  else if (verb === "refresh") page.problem = "";
  else if (verb === "start") await startAgent(host, action.inputs ?? {});
  else if (verb === "send") {
    const message = action.inputs?.[`message.${page.turn}`] ?? "";
    if (message.trim() !== "" && settled(await send(host, id, message))) page.turn += 1;
  } else if (verb === "stop") settled(await stop(host, id));
  else if (verb === "interrupt") settled(await interrupt(host, id));
  else if (verb === "restart") {
    if (settled(await restart(host, id))) page.read.delete(id);
  } else if (verb === "remove") settled(await remove(host, id));
  else if (verb === "leftover") settled(await removeLeftover(host, page.project, id));
}

export { render, act };
