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
function encodeNewQuestion(value             )       {
  return {
    project: value.project,
    key: value.key,
    run: encodeU64(value.run),
    workflow: value.workflow,
    question: value.question,
    kind: value.kind,
    options: value.options,
    recommended: value.recommended,
    context: value.context,
  };
}

function decodeNewQuestion(value      )              {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_new_question");
  }
  const record = value                                    ;
  return {
    project: record.project          ,
    key: record.key          ,
    run: decodeU64(record.run),
    workflow: record.workflow          ,
    question: record.question          ,
    kind: record.kind                ,
    options: record.options                     ,
    recommended: record.recommended                 ,
    context: record.context                 ,
  };
}

function encodeQuestion(value          )       {
  return {
    id: encodeU64(value.id),
    project: value.project,
    asker: value.asker,
    asker_task: value.asker_task,
    question: value.question,
    kind: value.kind,
    options: value.options,
    recommended: value.recommended,
    context: value.context,
    status: value.status,
    version: encodeU64(value.version),
    answer: value.answer,
    created: encodeU64(value.created),
    settled: value.settled === null ? null : encodeU64(value.settled),
    closed_by: value.closed_by,
  };
}

function decodeQuestion(value      )           {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_question");
  }
  const record = value                                    ;
  return {
    id: decodeU64(record.id),
    project: record.project          ,
    asker: record.asker          ,
    asker_task: record.asker_task          ,
    question: record.question          ,
    kind: record.kind                ,
    options: record.options                     ,
    recommended: record.recommended                 ,
    context: record.context                 ,
    status: record.status                  ,
    version: decodeU64(record.version),
    answer: record.answer                 ,
    created: decodeU64(record.created),
    settled: record.settled === null ? null : decodeU64(record.settled),
    closed_by: record.closed_by                   ,
  };
}

function encodeQuestionPage(value              )       {
  return {
    items: value.items.map(encodeQuestion),
    next: value.next === null ? null : encodeU64(value.next),
  };
}

function decodeQuestionPage(value      )               {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_question_page");
  }
  const record = value                                    ;
  return {
    items: (record.items                   ).map(decodeQuestion),
    next: record.next === null ? null : decodeU64(record.next),
  };
}

function encodeRead(value      )       {
  return {
    id: encodeU64(value.id),
    version: encodeU64(value.version),
  };
}

function decodeRead(value      )       {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_read");
  }
  const record = value                                    ;
  return {
    id: decodeU64(record.id),
    version: decodeU64(record.version),
  };
}

function encodeRefused(value         )       {
  return {
    id: encodeU64(value.id),
    code: value.code,
  };
}

function decodeRefused(value      )          {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_refused");
  }
  const record = value                                    ;
  return {
    id: decodeU64(record.id),
    code: record.code          ,
  };
}

function encodeDismissed(value           )       {
  return {
    settled: value.settled.map(encodeU64),
    stale: value.stale.map(encodeU64),
    refused: value.refused.map(encodeRefused),
  };
}

function decodeDismissed(value      )            {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_dismissed");
  }
  const record = value                                    ;
  return {
    settled: (record.settled                   ).map(decodeU64),
    stale: (record.stale                   ).map(decodeU64),
    refused: (record.refused                   ).map(decodeRefused),
  };
}

const ASK             = {
  name: "questions.ask",
  tier: "kernel",
  needs: "questions.ask",
};

function ask(host      , question             )                          {
  return call(host, ASK, { question: encodeNewQuestion(question) }, decodeU64);
}

const WITHDRAW             = {
  name: "questions.withdraw",
  tier: "kernel",
  needs: "questions.ask",
};

function withdraw(host      , id        , version        )                              {
  return call(
    host,
    WITHDRAW,
    {
      id: encodeU64(id),
      version: encodeU64(version),
    },
    (value) => value              ,
  );
}

const LIST             = {
  name: "questions.list",
  tier: "kernel",
  needs: "questions.read",
};

function list(
  host      ,
  project        ,
  after               ,
)                                {
  return call(
    host,
    LIST,
    {
      project,
      after: after === null ? null : encodeU64(after),
    },
    decodeQuestionPage,
  );
}

const COUNTS             = {
  name: "questions.counts",
  tier: "kernel",
  needs: "questions.read",
};

function counts(host      , after               )                             {
  return call(host, COUNTS, { after }, (value) => value             );
}

const ANSWER             = {
  name: "questions.answer",
  tier: "kernel",
  needs: "questions.answer",
};

function answer(
  host      ,
  id        ,
  version        ,
  picks                   ,
  comment               ,
)                              {
  return call(
    host,
    ANSWER,
    {
      id: encodeU64(id),
      version: encodeU64(version),
      picks,
      comment,
    },
    (value) => value              ,
  );
}

const DISMISS             = {
  name: "questions.dismiss",
  tier: "kernel",
  needs: "questions.answer",
};

function dismiss(host      , id        , version        )                              {
  return call(
    host,
    DISMISS,
    {
      id: encodeU64(id),
      version: encodeU64(version),
    },
    (value) => value              ,
  );
}

const DISMISS_MANY             = {
  name: "questions.dismiss_many",
  tier: "kernel",
  needs: "questions.answer",
};

function dismissMany(host      , items                 )                             {
  return call(host, DISMISS_MANY, { items: items.map(encodeRead) }, decodeDismissed);
}

function decodeQuestionAsked(value      )                {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_question_asked");
  }
  const record = value                                    ;
  return {
    id: decodeU64(record.id),
    project: record.project          ,
  };
}

function decodeQuestionSettled(value      )                  {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_question_settled");
  }
  const record = value                                    ;
  return {
    id: decodeU64(record.id),
    project: record.project          ,
    status: record.status                  ,
  };
}

const QUESTIONS_EVENT_KINDS = ["QuestionAsked", "QuestionSettled"]         ;

function decodeQuestionsEvent(kind        , body      )                        {
  switch (kind) {
    case "QuestionAsked":
      return { kind: "QuestionAsked", body: decodeQuestionAsked(body) };
    case "QuestionSettled":
      return { kind: "QuestionSettled", body: decodeQuestionSettled(body) };
    default:
      return null;
  }
}
return { encodeNewQuestion, decodeNewQuestion, encodeQuestion, decodeQuestion, encodeQuestionPage, decodeQuestionPage, encodeRead, decodeRead, encodeRefused, decodeRefused, encodeDismissed, decodeDismissed, ASK, ask, WITHDRAW, withdraw, LIST, list, COUNTS, counts, ANSWER, answer, DISMISS, dismiss, DISMISS_MANY, dismissMany, decodeQuestionAsked, decodeQuestionSettled, QUESTIONS_EVENT_KINDS, decodeQuestionsEvent };
})();

const __m3 = (() => {
const NODES_MAX = 2_048;
const ITEMS_MAX = 64;
const TABLE_COLUMNS_MAX = 8;
const DIFF_LINES_MAX = 512;
const KEEP_BYTES_MAX = 1_024;
const ICON_NAMES                      = new Set(`
arrow-left arrow-right blocks book-open bot boxes brain check chevron-down chevron-left
chevron-right circle-alert circle-check circle-dashed circle-pause circle-stop circle-x clock
copy cpu ellipsis external-link file file-code file-image file-spreadsheet file-text folder
folder-input folder-open folder-plus funnel git-branch globe hard-drive hourglass house inbox
info key-round layers layout-template lightbulb link list-checks loader-circle lock log-in
log-out message-square minus monitor moon palette pencil plug plus power-off puzzle
refresh-cw search send server settings shield-check sparkles square square-terminal sun
swords terminal trash trending-up triangle-alert upload user-round users wifi-off wrench x
zap
`.trim().split(/\s+/u));
const REPLY_BYTES_MAX = 4_194_304;

const LOOKS = ["primary", "quiet", "danger"]         ;
const TONES = ["normal", "muted", "accent", "success", "warning", "danger"]         ;
const DIFF_KINDS = ["hunk", "context", "add", "remove", "no_newline"]         ;
const SPECS                                                                  = {
  stack: { direction: ["row", "column"], gap: "u8" },
  heading: { text: "text" },
  text: { text: "text", tone: TONES },
  button: { label: "text", action: "action", key: "text?", look: "look?", icon: "text?", needs: "needs?" },
  list: { selectable: "bool" },
  list_row: { action: "action?", icon: "text?", current: "bool?" },
  card: { action: "action?" },
  key_list: { title: "text", rows: "rows", key_width: "u8?" },
  field: { id: "text", label: "text", value: "text", multiline: "bool", focus: "bool?" },
  select: { id: "text", label: "text", choices: "choices", selected: "u16", change: "action?" },
  segmented: { id: "text", label: "text", choices: "choices", selected: "u16", change: "action?" },
  radio_group: { id: "text", label: "text", choices: "choices", selected: "u16?" },
  switch: { id: "text", label: "text", on: "bool", change: "action?" },
  dialog: { title: "text", close: "text?" },
  drawer: { title: "text", close: "text?" },
  tabs: { id: "text", labels: "labels", selected: "u16", change: "action?" },
  status_chip: { text: "text", tone: TONES },
  notice: { text: "text", tone: TONES },
  empty: { text: "text" },
  loading: { text: "text" },
  load_error: { text: "text" },
  icon: { name: "text" },
  desktop_only: { feature: ["chart", "terminal", "graph", "editor"], title: "text", handle: "text?" },
  split: { direction: ["row", "column"], ratio: "u8", fill: "bool?" },
  table: { columns: "columns", rows: "table_rows" },
  kv: { rows: "kv_rows" },
  form: { id: "text", label: "text", submit: "action" },
  markdown: { text: "text" },
  diff: { path: "text", lines: "diff_lines" },
  grid: { columns: "u8" },
  message: { author: "text", tone: TONES, text: "text", time: "text?" },
  chart: { title: "text", series: "labels", bars: "bars" },
  meter: { label: "text", percent: "u8", text: "text", tone: TONES },
  menu: { label: "text" },
  fold: { title: "text", open: "bool" },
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

function isNeeds(value         , budget        )          {
  return isBag(value, budget) && hasKeys(value, ["any", "why"], [], budget)
    && isArrayOf(value.any, (each) => isText(each, budget), budget) && isText(value.why, budget);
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
    case "u16?": return isAbsent(value, budget) || isUint(value, 0xffff, budget);
    case "bool": charge(budget, 1); return typeof value === "boolean";
    case "bool?": return isAbsent(value, budget) || typeof value === "boolean";
    case "look?": return isAbsent(value, budget) || fits(value, LOOKS, budget);
    case "needs?": return isAbsent(value, budget) || isNeeds(value, budget);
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
    return typeof each === "string" && each.endsWith("?");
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
    if (!isBag(value, budget) || !hasKeys(value, ["page", "kinds"], ["keep", "go"], budget)
      || ![value.keep, value.go].every((each) => isAbsent(each, budget) || isText(each, budget))) {
      return "malformed";
    }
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
return { NODES_MAX, ITEMS_MAX, TABLE_COLUMNS_MAX, DIFF_LINES_MAX, KEEP_BYTES_MAX, ICON_NAMES, REPLY_BYTES_MAX, invariant, utf8Bytes, replyShape };
})();

const __m4 = (() => {
const { clean } = __m0;
const PICK_COMMENT_BYTES_MAX = 2048;
const LONE_ANSWER_BYTES_MAX = 4096;
const WAITS = Object.freeze({
  single: "Pick one, or add a comment.",
  multi: "Pick at least one, or add a comment.",
  text: "Write your answer first.",
});
const STALE_LINE = "This question changed. Review it again.";
const EMPTY_LINE = `Pick an option or add a comment. A comment can be up to ${PICK_COMMENT_BYTES_MAX} bytes with a pick, ${LONE_ANSWER_BYTES_MAX} on its own.`;

const HIDDEN = /[^\P{Cc}\n]|\p{Cf}/gu;
const LONE = /\p{Cs}/gu;
const TITLE_CHARS_MAX = 60;

function prose(value        )         {
  return value.replace(HIDDEN, " ");
}

function askerLabel(asker        )         {
  const [kind, ...rest] = asker.split(":");
  const tail = rest.join(":");
  if (kind === "master") return "Master";
  if (kind === "agent" && tail !== "") return clean(`Agent ${tail}`);
  if (kind === "terminal" && tail !== "") return clean(`Asked in the terminal of agent ${tail}`);
  if (kind === "engine") {
    if (tail === "mapping") return "Project mapping";
    if (tail === "planning") return "Roadmap planning";
    if (tail.startsWith("research:")) return clean(`Research: ${tail.slice("research:".length).replaceAll("_", " ")}`);
    if (tail.startsWith("landing:")) return "Landing changes";
    if (tail.startsWith("github-rule:")) return clean(`GitHub rule proposal ${tail.slice("github-rule:".length)}`);
  }
  return clean(asker);
}

function askerTitle(question          )         {
  const [line = ""] = question.asker.startsWith("agent:") ? question.asker_task.trimStart().split("\n", 1) : [];
  const points = [...clean(line.replace(LONE, " ")).trim()];
  if (points.length === 0) return askerLabel(question.asker);
  return points.length > TITLE_CHARS_MAX ? `${points.slice(0, TITLE_CHARS_MAX - 1).join("").trimEnd()}…` : points.join("");
}

function statusChip(question          )                                                 {
  if (question.status !== "pending") {
    if (question.closed_by === "asker") return { word: "Withdrawn by the agent", tone: "muted" };
    if (question.closed_by === "replaced") return { word: "Asked again as a choice", tone: "muted" };
    if (question.closed_by === "run_ended") return { word: "Its run ended", tone: "muted" };
  }
  if (question.status === "pending") return { word: "Waiting for you", tone: "warning" };
  if (question.status === "answered") return { word: "Answered", tone: "success" };
  if (question.status === "answered_in_terminal") return { word: "Answered in the terminal", tone: "success" };
  return { word: "Dismissed", tone: "muted" };
}

function ago(at        , now        )         {
  const elapsed = now - at;
  const whole = (unit        )         => Math.floor(elapsed / unit);
  const days = whole(86_400_000);
  if (days > 1) return `${days} days ago`;
  if (days === 1) return "Yesterday";
  if (whole(3_600_000) > 0) return `${whole(3_600_000)} h ago`;
  return whole(60_000) > 0 ? `${whole(60_000)} min ago` : "Just now";
}

function settledNote(kind                          , asker        )         {
  const source = asker.split(":", 1)[0];
  const asked = {
    answered: "Answered. The agent that asked gets your answer once.",
    dismissed: "Dismissed. The agent that asked is told once.",
  };
  if (source === "engine") {
    return {
      answered: "Answered. The project's master gets your answer once, if its conversation has room.",
      dismissed: "Dismissed. The project's master is told once, if its conversation has room.",
    }[kind];
  }
  if (source === "terminal") {
    return { ...asked, dismissed: "Dismissed. Nothing is sent to the agent's terminal." }[kind];
  }
  return asked[kind];
}

const REFUSALS                                   = {
  questions_stale: STALE_LINE,
  questions_not_found: "This question is no longer there. The list shows what is left.",
  questions_answer_invalid: EMPTY_LINE,
  questions_option_invalid: "That option isn't on this question. Review it again.",
  questions_text_invalid: "The answer has hidden characters CrazyAgent can't keep. Remove them, then answer again.",
  questions_project_missing: "This project is no longer in CrazyAgent.",
  questions_unavailable: "Questions aren't ready in this engine yet.",
  questions_outcome_unknown: "CrazyAgent couldn't confirm what happened. Check the list before you try again.",
  questions_in_terminal: "This question was asked in an agent's terminal. Answer it there.",
  questions_delivery_full: "The master's conversation is full right now. Try again after it reads its messages.",
  questions_bulk_invalid: "Dismiss between 1 and 50 waiting questions at once.",
  confirm_refused: "Nothing was sent.",
};

function refusalLine(code        )         {
  return Object.hasOwn(REFUSALS, code) ? REFUSALS[code]  : clean(`The engine couldn't take this request (${code}).`);
}

function codeOf(refusal         )         {
  return "code" in refusal ? refusal.code : refusal.kind;
}

function bulkDismissedLine(settled        , stale        , refused                    )         {
  const parts = [`Dismissed ${settled} ${settled === 1 ? "question" : "questions"}.`];
  if (stale > 0) parts.push(`${stale} changed since you read them. Review them again.`);
  if (refused.length > 0) parts.push(`${refused.length} could not be dismissed: ${refusalLine(refused[0] .code)}`);
  return parts.join(" ");
}
return { PICK_COMMENT_BYTES_MAX, LONE_ANSWER_BYTES_MAX, WAITS, STALE_LINE, EMPTY_LINE, prose, askerLabel, askerTitle, statusChip, ago, settledNote, refusalLine, codeOf, bulkDismissedLine };
})();

const __m5 = (() => {
const { list } = __m2;
const { actionable, button, clean, el, heading, reply, row, stack, text } = __m0;
const { WAITS, ago, askerTitle, codeOf, prose, refusalLine, statusChip } = __m4;
const fresh = (project        )       => ({
  project, after: null, note: "", waiting: [], askers: new Map(), suggested: new Set(), commenting: new Set(),
});

const view       = fresh("");

const KINDS = ["questions.QuestionAsked", "questions.QuestionSettled"];

function enter(project        )       {
  if (view.project === project) return;
  Object.assign(view, fresh(project));
}

const fromTerminal = (question          )          => question.asker.startsWith("terminal:");

function mark(words        )         {
  let hash = 0xcbf29ce484222325n;
  for (let at = 0; at < words.length; at += 1) hash = BigInt.asUintN(64, (hash ^ BigInt(words.charCodeAt(at))) * 0x100000001b3n);
  return hash.toString(16).padStart(16, "0");
}

function choices(question          , key        )          {
  const options = question.options.map((option, at) => ({
    value: `${at}-${mark(option)}`, label: option === question.recommended ? `${clean(option)} (recommended)` : clean(option),
  }));
  if (question.kind !== "multi") {
    const id = `pick-${key}`;
    return { ids: [id], trees: [el({ kind: "radio_group", id, label: "Pick one", choices: options, selected: null })] };
  }
  const ids = options.map(({ value }) => `pick-${key}-${value}`);
  const rows = options.map(({ label }, at) => el({ kind: "list_row", action: null }, el({ kind: "switch", id: ids[at] , label, on: false })));
  return { ids, trees: [text("Pick any", "muted"), el({ kind: "list", selectable: false }, ...rows)] };
}

const isTyped = (question          )          => question.kind === "text" || question.options.length === 0;

function form(question          )          {
  const key = `${question.id}.${question.version}`;
  const typing = isTyped(question);
  const { ids, trees: offered } = typing ? { ids: [], trees: [] } : choices(question, key);
  const trees         = [...offered];
  const suggestion = typing ? question.recommended : null;
  if (suggestion !== null) {
    trees.push(row(text(`Suggested: ${clean(suggestion)}`, "muted"), button("Use suggested answer", `suggest:${question.id}`)));
  }
  const commenting = view.commenting.has(key);
  if (!typing) {
    trees.push(row(button(commenting ? "Remove comment" : "Add a comment", `comment:${key}`, [], { look: "quiet", icon: "message-square" })));
  }
  if (!typing && !commenting) return { ids, trees };
  const value = suggestion !== null && view.suggested.has(String(question.id)) ? prose(suggestion) : "";
  trees.push(el({ kind: "field", id: `note-${key}`, label: typing ? "Your answer" : "Your comment", value, multiline: true }));
  return { ids: [...ids, `note-${key}`], trees };
}

function card(question          , now        )       {
  const chip = statusChip(question);
  const body         = [
    row(heading(askerTitle(question)), el({ kind: "status_chip", text: chip.word, tone: chip.tone })),
    text(ago(Number(question.created), now), "muted"),
    text(prose(question.question)),
  ];
  if (question.context !== null) {
    body.push(el({ kind: "fold", title: "Context", open: false }, text(prose(question.context), "muted")));
  }
  if (question.status === "pending") {
    const target = `${question.id}:${question.version}`;
    const dismissal = button("Dismiss", `dismiss:${target}`, [], { look: "quiet" });
    if (fromTerminal(question)) {
      body.push(text("Answer it in that agent's terminal. It is marked answered here when the question leaves the screen.", "muted"), row(dismissal));
    } else {
      const drawn = form(question);
      const needs = { any: drawn.ids, why: isTyped(question) ? WAITS.text : question.kind === "multi" ? WAITS.multi : WAITS.single };
      body.push(...drawn.trees, row(button("Answer", `answer:${target}`, drawn.ids, { look: "primary", needs }), dismissal));
    }
  } else if (question.answer !== null) {
    body.push(text(`Answer: ${prose(question.answer)}`));
  }
  return el({ kind: "card", action: null }, ...body);
}

function remember(items                     )       {
  view.askers = new Map(items.map((item) => [String(item.id), item.asker]));
}

function body(page              , now        )         {
  const waiting = page.items.filter((item) => item.status === "pending");
  view.waiting = waiting.map((item) => ({ id: item.id, version: item.version }));
  remember(page.items);
  const parts         = [];
  if (page.items.length === 0) {
    parts.push(
      el({ kind: "empty", text: "No questions yet" }),
      text("When the master, a sub-agent or a CrazyAgent step needs a decision from you, its question waits here.", "muted"),
    );
  }
  if (waiting.length >= 2) {
    parts.push(row(text(`${waiting.length} questions wait for you.`, "muted"), button("Dismiss all", "dismiss-all")));
  }
  parts.push(...page.items.map((item) => card(item, now)));
  const pager         = [];
  if (view.after !== null) pager.push(button("Newest questions", "newest"));
  if (page.next !== null && actionable(String(page.next))) pager.push(button("Show older questions", `older:${page.next}`));
  if (pager.length > 0) parts.push(row(...pager));
  return parts;
}

async function questions(host      , project        )                       {
  enter(project);
  const read = await list(host, project, view.after);
  const note = view.note === "" ? [] : [el({ kind: "notice", text: view.note, tone: "accent" })];
  if (!read.ok) {
    return reply(stack(
      heading("Questions"),
      ...note,
      el({ kind: "load_error", text: `Couldn't load questions. ${refusalLine(codeOf(read.refusal))}` }),
      button("Try again", "retry"),
    ), KINDS);
  }
  return reply(stack(heading("Questions"), ...note, ...body(read.value, Date.now())), KINDS);
}
return { view, KINDS, enter, fromTerminal, card, remember, questions };
})();

const __m6 = (() => {
const { answer, dismiss, dismissMany } = __m2;
const { utf8Bytes } = __m3;
const { view } = __m5;
const { EMPTY_LINE, LONE_ANSWER_BYTES_MAX, PICK_COMMENT_BYTES_MAX, STALE_LINE, bulkDismissedLine, codeOf, refusalLine, settledNote } = __m4;
function choice(key        , inputs        )                                                                {
  const group = `pick-${key}`;
  const chosen = inputs[group] ?? "";
  const on = Object.entries(inputs)
    .filter(([id, value]) => id.startsWith(`${group}-`) && value === "true")
    .map(([id]) => id.slice(group.length + 1));
  const picks = [...(chosen === "" ? [] : [chosen]), ...on]
    .map((option) => Number(option.split("-")[0]))
    .sort((left, right) => left - right);
  const words = (inputs[`note-${key}`] ?? "").trim();
  return { picks, comment: words === "" ? null : words };
}

function settle(result                    , kind                          , id        )       {
  if (!result.ok) view.note = refusalLine(codeOf(result.refusal));
  else if (result.value === "stale") view.note = STALE_LINE;
  else view.note = settledNote(kind, view.askers.get(id) ?? "");
}

async function answerOne(host      , id        , version        , inputs        )                {
  const { picks, comment } = choice(`${id}.${version}`, inputs);
  const bytesMax = picks.length > 0 ? PICK_COMMENT_BYTES_MAX : LONE_ANSWER_BYTES_MAX;
  if (picks.length === 0 && comment === null) view.note = EMPTY_LINE;
  else if (comment !== null && utf8Bytes(comment) > bytesMax) view.note = `Write at most ${bytesMax} bytes.`;
  else {
    settle(await answer(host, BigInt(id), BigInt(version), picks, comment), "answered", id);
    view.after = null;
  }
}

async function dismissAll(host      )                {
  if (view.waiting.length === 0) return;
  const result = await dismissMany(host, view.waiting);
  view.note = result.ok
    ? bulkDismissedLine(result.value.settled.length, result.value.stale.length, result.value.refused)
    : refusalLine(codeOf(result.refusal));
  view.after = null;
}

async function press(host      , id        , inputs        )                {
  view.note = "";
  const [verb, first, second] = id.split(":");
  if (verb === "newest") view.after = null;
  else if (verb === "older" && first !== undefined) view.after = BigInt(first);
  else if (verb === "suggest" && first !== undefined) view.suggested.add(first);
  else if (verb === "comment" && first !== undefined) {
    if (!view.commenting.delete(first)) view.commenting.add(first);
  }
  else if (verb === "answer" && first !== undefined && second !== undefined) await answerOne(host, first, second, inputs);
  else if (verb === "dismiss" && first !== undefined && second !== undefined) {
    settle(await dismiss(host, BigInt(first), BigInt(second)), "dismissed", first);
    view.after = null;
  } else if (verb === "dismiss-all") await dismissAll(host);
}
return { press };
})();

const { reply, stack, text } = __m0;
const { press } = __m6;
const { KINDS, questions } = __m5;

async function render(host      , input             )                       {
  if (input.target.kind !== "project") return reply(stack(text("Open a project to see its questions.", "muted")), KINDS);
  return questions(host, input.target.id);
}

async function act(host      , action                                                                             )                {
  await press(host, action.id, action.inputs ?? {});
}

export { render, act };
