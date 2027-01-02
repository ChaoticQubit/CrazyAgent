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
const { call, decodeBytes, decodeU64, encodeBytes, encodeU64 } = __m1;
function encodeAgent(value       )       {
  return {
    id: value.id,
    project: value.project,
    harness: value.harness,
    task: value.task,
    state: value.state,
    branch: value.branch,
    base: value.base,
    target: value.target,
    terminal: value.terminal,
    started_ms: encodeU64(value.started_ms),
    session: value.session,
    refused: value.refused,
    copy_left: value.copy_left,
  };
}

function decodeAgent(value      )        {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_agent");
  }
  const record = value                                    ;
  return {
    id: record.id          ,
    project: record.project          ,
    harness: record.harness          ,
    task: record.task          ,
    state: record.state          ,
    branch: record.branch          ,
    base: record.base          ,
    target: record.target          ,
    terminal: record.terminal           ,
    started_ms: decodeU64(record.started_ms),
    session: record.session           ,
    refused: record.refused                 ,
    copy_left: record.copy_left           ,
  };
}

function encodeActivity(value          )       {
  return {
    at_ms: encodeU64(value.at_ms),
    agent: value.agent,
    kind: value.kind,
    goal: value.goal,
    text: value.text,
  };
}

function decodeActivity(value      )           {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_activity");
  }
  const record = value                                    ;
  return {
    at_ms: decodeU64(record.at_ms),
    agent: record.agent          ,
    kind: record.kind          ,
    goal: record.goal          ,
    text: record.text          ,
  };
}

function encodeActivityList(value              )       {
  return {
    items: value.items.map(encodeActivity),
    more: value.more,
  };
}

function decodeActivityList(value      )               {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_activity_list");
  }
  const record = value                                    ;
  return {
    items: (record.items                   ).map(decodeActivity),
    more: record.more           ,
  };
}

function encodeAgentList(value           )       {
  return {
    items: value.items.map(encodeAgent),
    more: value.more,
  };
}

function decodeAgentList(value      )            {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_agent_list");
  }
  const record = value                                    ;
  return {
    items: (record.items                   ).map(decodeAgent),
    more: record.more           ,
  };
}

function encodeGraph(value       )       {
  return {
    state: value.state,
    built_ms: value.built_ms === null ? null : encodeU64(value.built_ms),
    commit: value.commit,
    reason: value.reason,
  };
}

function decodeGraph(value      )        {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_graph");
  }
  const record = value                                    ;
  return {
    state: record.state              ,
    built_ms: record.built_ms === null ? null : decodeU64(record.built_ms),
    commit: record.commit                 ,
    reason: record.reason                 ,
  };
}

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

function encodeDiff(value      )       {
  return {
    files: value.files,
    total: value.total,
    cut: value.cut,
    tree: value.tree,
    pages: value.pages,
    continued: value.continued,
    lines: encodeBytes(value.lines),
    large: value.large,
  };
}

function decodeDiff(value      )       {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_diff");
  }
  const record = value                                    ;
  return {
    files: record.files                       ,
    total: record.total          ,
    cut: record.cut           ,
    tree: record.tree          ,
    pages: record.pages          ,
    continued: record.continued           ,
    lines: decodeBytes(record.lines),
    large: record.large                    ,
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
  return call(host, START, { project, harness, task }, decodeAgent);
}

const OPEN             = {
  name: "agent_desk.open",
  tier: "t2",
  needs: "agent_desk.write",
};

function open(
  host      ,
  project        ,
  harness        ,
  task        ,
)                         {
  return call(host, OPEN, { project, harness, task }, decodeAgent);
}

const COUNTS             = {
  name: "agent_desk.counts",
  tier: "t2",
  needs: "agent_desk.read",
};

function counts(host      )                               {
  return call(host, COUNTS, {}, (value) => value               );
}

const LIST             = {
  name: "agent_desk.list",
  tier: "t2",
  needs: "agent_desk.read",
};

function list(host      , project        , after        )                             {
  return call(host, LIST, { project, after }, decodeAgentList);
}

const GIVEN             = {
  name: "agent_desk.given",
  tier: "t2",
  needs: "agent_desk.read",
};

function given(host      , id        )                             {
  return call(host, GIVEN, { id }, (value) => value             );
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

const DIFF             = {
  name: "agent_desk.diff",
  tier: "t2",
  needs: "agent_desk.read",
};

function diff(host      , id        , after        )                        {
  return call(host, DIFF, { id, after }, decodeDiff);
}

const ACCEPT             = {
  name: "agent_desk.accept",
  tier: "t2",
  needs: "agent_desk.write",
};

function accept(
  host      ,
  id        ,
  tree        ,
  message        ,
)                            {
  return call(host, ACCEPT, { id, tree, message }, (value) => value            );
}

const ACCEPT_UNSHOWN             = {
  name: "agent_desk.accept_unshown",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function acceptUnshown(
  host      ,
  id        ,
  tree        ,
  message        ,
)                            {
  return call(host, ACCEPT_UNSHOWN, { id, tree, message }, (value) => value            );
}

const DISCARD             = {
  name: "agent_desk.discard",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function discard(host      , id        , tree        )                        {
  return call(host, DISCARD, { id, tree }, () => null);
}

const UNKEPT             = {
  name: "agent_desk.unkept",
  tier: "t2",
  needs: "agent_desk.read",
};

function unkept(host      , id        )                          {
  return call(host, UNKEPT, { id }, (value) => value          );
}

const DISCARD_WITHOUT             = {
  name: "agent_desk.discard_without",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function discardWithout(
  host      ,
  id        ,
  tree        ,
  files                   ,
)                        {
  return call(host, DISCARD_WITHOUT, { id, tree, files }, () => null);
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

const REPOSITORY             = {
  name: "agent_desk.repository",
  tier: "t2",
  needs: "agent_desk.read",
};

function repository(host      , project        )                              {
  return call(host, REPOSITORY, { project }, (value) => value              );
}

const CREATE_REPOSITORY             = {
  name: "agent_desk.create_repository",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function createRepository(
  host      ,
  project        ,
  commit                   ,
  left_out                   ,
  digest        ,
)                            {
  return call(
    host,
    CREATE_REPOSITORY,
    {
      project,
      commit,
      left_out,
      digest,
    },
    (value) => value            ,
  );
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

function finished(host      , project        , after        )                             {
  return call(host, FINISHED, { project, after }, decodeAgentList);
}

const REMOVE             = {
  name: "agent_desk.remove",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function remove(host      , id        )                        {
  return call(host, REMOVE, { id }, () => null);
}

const LANDING             = {
  name: "agent_desk.landing",
  tier: "t2",
  needs: "agent_desk.read",
};

function landing(host      , project        )                           {
  return call(host, LANDING, { project }, (value) => value           );
}

const SAVE_LANDING             = {
  name: "agent_desk.save_landing",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function saveLanding(host      , project        , landing         )                        {
  return call(host, SAVE_LANDING, { project, landing }, () => null);
}

const GRAPH             = {
  name: "agent_desk.graph",
  tier: "t2",
  needs: "agent_desk.read",
};

function graph(host      , project        )                         {
  return call(host, GRAPH, { project }, decodeGraph);
}

const SAVE_GRAPH             = {
  name: "agent_desk.save_graph",
  tier: "t2",
  needs: "agent_desk.write",
};

function saveGraph(host      , project        , on         )                        {
  return call(host, SAVE_GRAPH, { project, on }, () => null);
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

function leftovers(
  host      ,
  project        ,
  after        ,
)                                {
  return call(host, LEFTOVERS, { project, after }, (value) => value                );
}

const REMOVE_LEFTOVER             = {
  name: "agent_desk.remove_leftover",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function removeLeftover(host      , project        , name        )                        {
  return call(host, REMOVE_LEFTOVER, { project, name }, () => null);
}

const ACTIVITY             = {
  name: "agent_desk.activity",
  tier: "t2",
  needs: "agent_desk.read",
};

function activity(
  host      ,
  project        ,
  after        ,
)                                {
  return call(host, ACTIVITY, { project, after }, decodeActivityList);
}

const AGENT_DESK_EVENT_KINDS = ["AgentsChanged"]         ;

function decodeAgentDeskEvent(kind        , body      )                        {
  switch (kind) {
    case "AgentsChanged":
      return { kind: "AgentsChanged", body: body                  };
    default:
      return null;
  }
}
return { encodeAgent, decodeAgent, encodeActivity, decodeActivity, encodeActivityList, decodeActivityList, encodeAgentList, decodeAgentList, encodeGraph, decodeGraph, encodeAgentOutput, decodeAgentOutput, encodeDiff, decodeDiff, START, start, OPEN, open, COUNTS, counts, LIST, list, GIVEN, given, OUTPUT, output, SEND, send, STOP, stop, INTERRUPT, interrupt, RESTART, restart, CHANGES, changes, DIFF, diff, ACCEPT, accept, ACCEPT_UNSHOWN, acceptUnshown, DISCARD, discard, UNKEPT, unkept, DISCARD_WITHOUT, discardWithout, RESTORE, restore, UNDO, undo, UPDATE, update, BRANCHES, branches, REPOSITORY, repository, CREATE_REPOSITORY, createRepository, COMMIT_OWNER_FILES, commitOwnerFiles, FINISHED, finished, REMOVE, remove, LANDING, landing, SAVE_LANDING, saveLanding, GRAPH, graph, SAVE_GRAPH, saveGraph, CLEANUP, cleanup, SAVE_CLEANUP, saveCleanup, LEFTOVERS, leftovers, REMOVE_LEFTOVER, removeLeftover, ACTIVITY, activity, AGENT_DESK_EVENT_KINDS, decodeAgentDeskEvent };
})();

const __m3 = (() => {
const { call, decodeU64, encodeU64 } = __m1;
function encodeWindowUse(value           )       {
  return {
    percent: value.percent,
    resets_at_ms: value.resets_at_ms === null ? null : encodeU64(value.resets_at_ms),
  };
}

function decodeWindowUse(value      )            {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_window_use");
  }
  const record = value                                    ;
  return {
    percent: record.percent                 ,
    resets_at_ms: record.resets_at_ms === null ? null : decodeU64(record.resets_at_ms),
  };
}

function encodeAccount(value         )       {
  return {
    id: encodeU64(value.id),
    provider: value.provider,
    label: value.label,
    limited: value.limited,
    signed_in: value.signed_in,
    five_hour: value.five_hour === null ? null : encodeWindowUse(value.five_hour),
    weekly: value.weekly === null ? null : encodeWindowUse(value.weekly),
  };
}

function decodeAccount(value      )          {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_account");
  }
  const record = value                                    ;
  return {
    id: decodeU64(record.id),
    provider: record.provider          ,
    label: record.label          ,
    limited: record.limited           ,
    signed_in: record.signed_in           ,
    five_hour: record.five_hour === null ? null : decodeWindowUse(record.five_hour),
    weekly: record.weekly === null ? null : decodeWindowUse(record.weekly),
  };
}

function encodeAccountPage(value             )       {
  return {
    items: value.items.map(encodeAccount),
    more: value.more,
  };
}

function decodeAccountPage(value      )              {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_account_page");
  }
  const record = value                                    ;
  return {
    items: (record.items                   ).map(decodeAccount),
    more: record.more           ,
  };
}

function encodePick(value      )       {
  return {
    account: encodeU64(value.account),
    model: value.model,
  };
}

function decodePick(value      )       {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_pick");
  }
  const record = value                                    ;
  return {
    account: decodeU64(record.account),
    model: record.model          ,
  };
}

function encodeUsage(value       )       {
  return {
    account: encodeU64(value.account),
    input_tokens: encodeU64(value.input_tokens),
    output_tokens: encodeU64(value.output_tokens),
    cents: encodeU64(value.cents),
  };
}

function decodeUsage(value      )        {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_usage");
  }
  const record = value                                    ;
  return {
    account: decodeU64(record.account),
    input_tokens: decodeU64(record.input_tokens),
    output_tokens: decodeU64(record.output_tokens),
    cents: decodeU64(record.cents),
  };
}

function encodeAccountProfile(value                )       {
  return {
    account: encodeU64(value.account),
    provider: value.provider,
    provider_name: value.provider_name,
    method: value.method,
    method_label: value.method_label,
    name: value.name,
    url: value.url,
    model: value.model,
    keyed: value.keyed,
    signed_in: value.signed_in,
  };
}

function decodeAccountProfile(value      )                 {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_account_profile");
  }
  const record = value                                    ;
  return {
    account: decodeU64(record.account),
    provider: record.provider          ,
    provider_name: record.provider_name          ,
    method: record.method          ,
    method_label: record.method_label          ,
    name: record.name          ,
    url: record.url                 ,
    model: record.model          ,
    keyed: record.keyed           ,
    signed_in: record.signed_in           ,
  };
}

function encodePool(value      )       {
  return {
    id: value.id,
    name: value.name,
    members: value.members.map(encodeU64),
    projects: value.projects,
    strategy: value.strategy,
    fallback_allowed: value.fallback_allowed,
  };
}

function decodePool(value      )       {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_pool");
  }
  const record = value                                    ;
  return {
    id: record.id          ,
    name: record.name          ,
    members: (record.members                   ).map(decodeU64),
    projects: record.projects                     ,
    strategy: record.strategy                 ,
    fallback_allowed: record.fallback_allowed           ,
  };
}

function encodePoolList(value          )       {
  return {
    pools: value.pools.map(encodePool),
  };
}

function decodePoolList(value      )           {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_pool_list");
  }
  const record = value                                    ;
  return {
    pools: (record.pools                   ).map(decodePool),
  };
}

function encodeAccountPlan(value             )       {
  return {
    account: encodeU64(value.account),
    rank: value.rank,
    reserve_percent: value.reserve_percent,
    pin: value.pin,
  };
}

function decodeAccountPlan(value      )              {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_account_plan");
  }
  const record = value                                    ;
  return {
    account: decodeU64(record.account),
    rank: record.rank                 ,
    reserve_percent: record.reserve_percent          ,
    pin: record.pin                 ,
  };
}

function encodeScheduleView(value              )       {
  return {
    strategy: value.strategy,
    live_master: value.live_master,
    projects: value.projects,
    accounts: value.accounts.map(encodeAccountPlan),
  };
}

function decodeScheduleView(value      )               {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_schedule_view");
  }
  const record = value                                    ;
  return {
    strategy: record.strategy          ,
    live_master: record.live_master          ,
    projects: record.projects                              ,
    accounts: (record.accounts                   ).map(decodeAccountPlan),
  };
}

function encodeHeld(value      )       {
  return {
    account: encodeU64(value.account),
    reason: value.reason,
    resets_at_ms: value.resets_at_ms === null ? null : encodeU64(value.resets_at_ms),
  };
}

function decodeHeld(value      )       {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_held");
  }
  const record = value                                    ;
  return {
    account: decodeU64(record.account),
    reason: record.reason          ,
    resets_at_ms: record.resets_at_ms === null ? null : decodeU64(record.resets_at_ms),
  };
}

function encodePoolRanking(value             )       {
  return {
    pool: value.pool,
    strategy: value.strategy,
    ready: value.ready.map(encodeU64),
    held: value.held.map(encodeHeld),
  };
}

function decodePoolRanking(value      )              {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_pool_ranking");
  }
  const record = value                                    ;
  return {
    pool: record.pool          ,
    strategy: record.strategy          ,
    ready: (record.ready                   ).map(decodeU64),
    held: (record.held                   ).map(decodeHeld),
  };
}

function encodeRankings(value          )       {
  return {
    pools: value.pools.map(encodePoolRanking),
  };
}

function decodeRankings(value      )           {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_rankings");
  }
  const record = value                                    ;
  return {
    pools: (record.pools                   ).map(decodePoolRanking),
  };
}

function encodeModelUsage(value            )       {
  return {
    account: encodeU64(value.account),
    model: value.model,
    input_tokens: encodeU64(value.input_tokens),
    output_tokens: encodeU64(value.output_tokens),
    cents: encodeU64(value.cents),
    unpriced_tokens: encodeU64(value.unpriced_tokens),
  };
}

function decodeModelUsage(value      )             {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_model_usage");
  }
  const record = value                                    ;
  return {
    account: decodeU64(record.account),
    model: record.model          ,
    input_tokens: decodeU64(record.input_tokens),
    output_tokens: decodeU64(record.output_tokens),
    cents: decodeU64(record.cents),
    unpriced_tokens: decodeU64(record.unpriced_tokens),
  };
}

function encodeUsageTable(value            )       {
  return {
    rows: value.rows.map(encodeModelUsage),
    more: value.more,
  };
}

function decodeUsageTable(value      )             {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_usage_table");
  }
  const record = value                                    ;
  return {
    rows: (record.rows                   ).map(decodeModelUsage),
    more: record.more           ,
  };
}

function encodeLimitRead(value           )       {
  return {
    account: encodeU64(value.account),
    read_ms: value.read_ms === null ? null : encodeU64(value.read_ms),
    tried_ms: value.tried_ms === null ? null : encodeU64(value.tried_ms),
    failed: value.failed,
    asked: value.asked,
    next_ms: encodeU64(value.next_ms),
  };
}

function decodeLimitRead(value      )            {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_limit_read");
  }
  const record = value                                    ;
  return {
    account: decodeU64(record.account),
    read_ms: record.read_ms === null ? null : decodeU64(record.read_ms),
    tried_ms: record.tried_ms === null ? null : decodeU64(record.tried_ms),
    failed: record.failed                 ,
    asked: record.asked           ,
    next_ms: decodeU64(record.next_ms),
  };
}

function encodeLimitReads(value            )       {
  return {
    items: value.items.map(encodeLimitRead),
  };
}

function decodeLimitReads(value      )             {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_limit_reads");
  }
  const record = value                                    ;
  return {
    items: (record.items                   ).map(decodeLimitRead),
  };
}

function encodeAccountResets(value               )       {
  return {
    account: encodeU64(value.account),
    count: value.count,
    expires_ms: value.expires_ms === null ? null : encodeU64(value.expires_ms),
    read_ms: value.read_ms === null ? null : encodeU64(value.read_ms),
    ready: value.ready,
    blocked: value.blocked,
    state: value.state,
    outcome: value.outcome,
    origin: value.origin,
    requested_ms: value.requested_ms === null ? null : encodeU64(value.requested_ms),
    settled_ms: value.settled_ms === null ? null : encodeU64(value.settled_ms),
  };
}

function decodeAccountResets(value      )                {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_account_resets");
  }
  const record = value                                    ;
  return {
    account: decodeU64(record.account),
    count: record.count                 ,
    expires_ms: record.expires_ms === null ? null : decodeU64(record.expires_ms),
    read_ms: record.read_ms === null ? null : decodeU64(record.read_ms),
    ready: record.ready           ,
    blocked: record.blocked                 ,
    state: record.state                 ,
    outcome: record.outcome                 ,
    origin: record.origin                 ,
    requested_ms: record.requested_ms === null ? null : decodeU64(record.requested_ms),
    settled_ms: record.settled_ms === null ? null : decodeU64(record.settled_ms),
  };
}

function encodeResetList(value           )       {
  return {
    items: value.items.map(encodeAccountResets),
  };
}

function decodeResetList(value      )            {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_reset_list");
  }
  const record = value                                    ;
  return {
    items: (record.items                   ).map(decodeAccountResets),
  };
}

const ACCOUNTS             = {
  name: "model.accounts",
  tier: "t1",
  needs: "model.read",
};

function accounts(
  host      ,
  after               ,
  limit        ,
)                               {
  return call(
    host,
    ACCOUNTS,
    {
      after: after === null ? null : encodeU64(after),
      limit,
    },
    decodeAccountPage,
  );
}

const PICK             = {
  name: "model.pick",
  tier: "t1",
  needs: "model.pick",
};

function pick(
  host      ,
  harness        ,
  role               ,
  project               ,
  task        ,
)                        {
  return call(host, PICK, { harness, role, project, task }, decodePick);
}

const USAGE             = {
  name: "model.usage",
  tier: "t1",
  needs: "model.read",
};

function usage(host      , account        , since_ms        )                         {
  return call(
    host,
    USAGE,
    {
      account: encodeU64(account),
      since_ms: encodeU64(since_ms),
    },
    decodeUsage,
  );
}

const CATALOG             = {
  name: "model.catalog",
  tier: "t1",
  needs: "model.read",
};

function catalog(host      )                           {
  return call(host, CATALOG, {}, (value) => value           );
}

const PROFILE             = {
  name: "model.profile",
  tier: "t1",
  needs: "model.read",
};

function profile(host      , account        )                                  {
  return call(host, PROFILE, { account: encodeU64(account) }, decodeAccountProfile);
}

const ADD             = {
  name: "model.add",
  tier: "t1",
  needs: "model.write",
};

function add(host      , draft              )                          {
  return call(host, ADD, { draft }, decodeU64);
}

const RENAME             = {
  name: "model.rename",
  tier: "t1",
  needs: "model.write",
};

function rename(host      , account        , name        )                        {
  return call(host, RENAME, { account: encodeU64(account), name }, () => null);
}

const REMOVE             = {
  name: "model.remove",
  tier: "t1",
  needs: "model.write",
};

function remove(host      , account        )                        {
  return call(host, REMOVE, { account: encodeU64(account) }, () => null);
}

const CHECK             = {
  name: "model.check",
  tier: "t1",
  needs: "model.write",
};

function check(host      , account        )                               {
  return call(host, CHECK, { account: encodeU64(account) }, (value) => value               );
}

const LOCAL_MODELS             = {
  name: "model.local_models",
  tier: "t1",
  needs: "model.write",
};

function localModels(host      , url        )                              {
  return call(host, LOCAL_MODELS, { url }, (value) => value              );
}

const POOLS             = {
  name: "model.pools",
  tier: "t1",
  needs: "model.read",
};

function pools(host      )                            {
  return call(host, POOLS, {}, decodePoolList);
}

const SAVE_POOL             = {
  name: "model.save_pool",
  tier: "t1",
  needs: "model.write",
};

function savePool(host      , pool      )                        {
  return call(host, SAVE_POOL, { pool: encodePool(pool) }, () => null);
}

const REMOVE_POOL             = {
  name: "model.remove_pool",
  tier: "t1",
  needs: "model.write",
};

function removePool(host      , id        )                        {
  return call(host, REMOVE_POOL, { id }, () => null);
}

const SCHEDULE             = {
  name: "model.schedule",
  tier: "t1",
  needs: "model.read",
};

function schedule(host      )                                {
  return call(host, SCHEDULE, {}, decodeScheduleView);
}

const SET_STRATEGY             = {
  name: "model.set_strategy",
  tier: "t1",
  needs: "model.write",
};

function setStrategy(
  host      ,
  project               ,
  strategy               ,
)                        {
  return call(host, SET_STRATEGY, { project, strategy }, () => null);
}

const SET_LIVE_MASTER             = {
  name: "model.set_live_master",
  tier: "t1",
  needs: "model.write",
};

function setLiveMaster(host      , choice        )                        {
  return call(host, SET_LIVE_MASTER, { choice }, () => null);
}

const SET_PLAN             = {
  name: "model.set_plan",
  tier: "t1",
  needs: "model.write",
};

function setPlan(host      , plan             )                        {
  return call(host, SET_PLAN, { plan: encodeAccountPlan(plan) }, () => null);
}

const RANKING             = {
  name: "model.ranking",
  tier: "t1",
  needs: "model.read",
};

function ranking(host      )                            {
  return call(host, RANKING, {}, decodeRankings);
}

const PROVIDER_RETRY             = {
  name: "model.provider_retry",
  tier: "t1",
  needs: "model.read",
};

function providerRetry(host      )                          {
  return call(host, PROVIDER_RETRY, {}, (value) => value          );
}

const SET_PROVIDER_RETRY             = {
  name: "model.set_provider_retry",
  tier: "t1",
  needs: "model.write",
};

function setProviderRetry(host      , choice        )                        {
  return call(host, SET_PROVIDER_RETRY, { choice }, () => null);
}

const MONEY             = {
  name: "model.money",
  tier: "t1",
  needs: "model.read",
};

function money(host      )                                 {
  return call(host, MONEY, {}, (value) => value                 );
}

const SET_MONEY             = {
  name: "model.set_money",
  tier: "t1",
  needs: "model.write",
};

function setMoney(host      , field        , value        )                        {
  return call(host, SET_MONEY, { field, value }, () => null);
}

const USAGE_TABLE             = {
  name: "model.usage_table",
  tier: "t1",
  needs: "model.read",
};

function usageTable(host      , since_ms        )                              {
  return call(host, USAGE_TABLE, { since_ms: encodeU64(since_ms) }, decodeUsageTable);
}

const PROJECT_USAGE             = {
  name: "model.project_usage",
  tier: "t1",
  needs: "model.read",
};

function projectUsage(
  host      ,
  project        ,
  since_ms        ,
)                              {
  return call(host, PROJECT_USAGE, { project, since_ms: encodeU64(since_ms) }, decodeUsageTable);
}

const SET_RESET             = {
  name: "model.set_reset",
  tier: "t1",
  needs: "model.write",
};

function setReset(
  host      ,
  account        ,
  window        ,
  at_ms               ,
)                        {
  return call(
    host,
    SET_RESET,
    {
      account: encodeU64(account),
      window,
      at_ms: at_ms === null ? null : encodeU64(at_ms),
    },
    () => null,
  );
}

const LIMIT_READS             = {
  name: "model.limit_reads",
  tier: "t1",
  needs: "model.read",
};

function limitReads(host      )                              {
  return call(host, LIMIT_READS, {}, decodeLimitReads);
}

const CHECK_LIMITS             = {
  name: "model.check_limits",
  tier: "t1",
  needs: "model.write",
};

function checkLimits(host      )                        {
  return call(host, CHECK_LIMITS, {}, () => null);
}

const RESETS             = {
  name: "model.resets",
  tier: "t1",
  needs: "model.read",
};

function resets(host      )                             {
  return call(host, RESETS, {}, decodeResetList);
}

const SPEND_RESET             = {
  name: "model.spend_reset",
  tier: "t1",
  needs: "model.write",
};

function spendReset(host      , account        )                        {
  return call(host, SPEND_RESET, { account: encodeU64(account) }, () => null);
}

const SPEND_RESET_NOW             = {
  name: "model.spend_reset_now",
  tier: "t1",
  needs: "model.write",
};

function spendResetNow(host      , account        )                        {
  return call(host, SPEND_RESET_NOW, { account: encodeU64(account) }, () => null);
}

const ALLOW_SPEND             = {
  name: "model.allow_spend",
  tier: "t1",
  needs: "model.write",
};

function allowSpend(host      , field        , value        )                        {
  return call(host, ALLOW_SPEND, { field, value }, () => null);
}

const MODEL_EVENT_KINDS = ["ModelChanged"]         ;

function decodeModelEvent(kind        , body      )                    {
  switch (kind) {
    case "ModelChanged":
      return { kind: "ModelChanged", body: body                 };
    default:
      return null;
  }
}
return { encodeWindowUse, decodeWindowUse, encodeAccount, decodeAccount, encodeAccountPage, decodeAccountPage, encodePick, decodePick, encodeUsage, decodeUsage, encodeAccountProfile, decodeAccountProfile, encodePool, decodePool, encodePoolList, decodePoolList, encodeAccountPlan, decodeAccountPlan, encodeScheduleView, decodeScheduleView, encodeHeld, decodeHeld, encodePoolRanking, decodePoolRanking, encodeRankings, decodeRankings, encodeModelUsage, decodeModelUsage, encodeUsageTable, decodeUsageTable, encodeLimitRead, decodeLimitRead, encodeLimitReads, decodeLimitReads, encodeAccountResets, decodeAccountResets, encodeResetList, decodeResetList, ACCOUNTS, accounts, PICK, pick, USAGE, usage, CATALOG, catalog, PROFILE, profile, ADD, add, RENAME, rename, REMOVE, remove, CHECK, check, LOCAL_MODELS, localModels, POOLS, pools, SAVE_POOL, savePool, REMOVE_POOL, removePool, SCHEDULE, schedule, SET_STRATEGY, setStrategy, SET_LIVE_MASTER, setLiveMaster, SET_PLAN, setPlan, RANKING, ranking, PROVIDER_RETRY, providerRetry, SET_PROVIDER_RETRY, setProviderRetry, MONEY, money, SET_MONEY, setMoney, USAGE_TABLE, usageTable, PROJECT_USAGE, projectUsage, SET_RESET, setReset, LIMIT_READS, limitReads, CHECK_LIMITS, checkLimits, RESETS, resets, SPEND_RESET, spendReset, SPEND_RESET_NOW, spendResetNow, ALLOW_SPEND, allowSpend, MODEL_EVENT_KINDS, decodeModelEvent };
})();

const __m4 = (() => {
const { call, decodeBytes, decodeU64, encodeBytes, encodeU64 } = __m1;
function encodeStoredPolicy(value              )       {
  return {
    policy: value.policy,
    read_paths: value.read_paths,
    hidden_paths: value.hidden_paths,
    version: encodeU64(value.version),
    hidden_unheld: value.hidden_unheld,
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
    hidden_unheld: record.hidden_unheld           ,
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

function shell(host      , project        )                                {
  return call(host, SHELL, { project }, (value) => value                );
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

const FOLDER_HISTORY             = {
  name: "project_policy.folder_history",
  tier: "kernel",
  needs: "project_policy.read",
};

function folderHistory(
  host      ,
  project        ,
  folder        ,
)                                  {
  return call(host, FOLDER_HISTORY, { project, folder }, (value) => value                  );
}

const READ_FOLDERS             = {
  name: "project_policy.read_folders",
  tier: "kernel",
  needs: "project_policy.read",
};

function readFolders(host      , project        )                                         {
  return call(host, READ_FOLDERS, { project }, (value) => value                         );
}
return { encodeStoredPolicy, decodeStoredPolicy, encodeReadme, decodeReadme, CHOICES, choices, GET, get, SAVE, save, SAVE_FULL_ACCESS, saveFullAccess, INSTRUCTION_FILE, instructionFile, SHELL, shell, PLACED_OUTSIDE, placedOutside, MOVE_STATE, moveState, README, readme, FILES, files, FOLDER_HISTORY, folderHistory, READ_FOLDERS, readFolders };
})();

const __m5 = (() => {
const { call, decodeBytes, decodeU64, encodeBytes, encodeU64 } = __m1;
function encodeOverviewTab(value             )       {
  return {
    tab: value.tab,
    text: encodeBytes(value.text),
    version: encodeU64(value.version),
    edited: value.edited,
    proposal: value.proposal === null ? null : encodeBytes(value.proposal),
    proposal_version: encodeU64(value.proposal_version),
  };
}

function decodeOverviewTab(value      )              {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_overview_tab");
  }
  const record = value                                    ;
  return {
    tab: record.tab                 ,
    text: decodeBytes(record.text),
    version: decodeU64(record.version),
    edited: record.edited           ,
    proposal: record.proposal === null ? null : decodeBytes(record.proposal),
    proposal_version: decodeU64(record.proposal_version),
  };
}

function encodeOverview(value          )       {
  return {
    tabs: value.tabs.map(encodeOverviewTab),
    refresh: value.refresh,
  };
}

function decodeOverview(value      )           {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_overview");
  }
  const record = value                                    ;
  return {
    tabs: (record.tabs                   ).map(decodeOverviewTab),
    refresh: record.refresh                   ,
  };
}

function encodeRoadmapStatus(value               )       {
  return {
    pages: value.pages,
    checked_ms: value.checked_ms === null ? null : encodeU64(value.checked_ms),
    running: value.running,
    stale: value.stale,
    refresh: value.refresh,
    problem: value.problem,
  };
}

function decodeRoadmapStatus(value      )                {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_roadmap_status");
  }
  const record = value                                    ;
  return {
    pages: record.pages                              ,
    checked_ms: record.checked_ms === null ? null : decodeU64(record.checked_ms),
    running: record.running           ,
    stale: record.stale           ,
    refresh: record.refresh               ,
    problem: record.problem                 ,
  };
}

function encodeRoadmap(value         )       {
  return {
    text: encodeBytes(value.text),
    version: encodeU64(value.version),
    edited: value.edited,
    proposal: value.proposal === null ? null : encodeBytes(value.proposal),
    proposal_version: encodeU64(value.proposal_version),
  };
}

function decodeRoadmap(value      )          {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_roadmap");
  }
  const record = value                                    ;
  return {
    text: decodeBytes(record.text),
    version: decodeU64(record.version),
    edited: record.edited           ,
    proposal: record.proposal === null ? null : decodeBytes(record.proposal),
    proposal_version: decodeU64(record.proposal_version),
  };
}

function encodeCommandList(value             )       {
  return {
    items: value.items,
    mode: value.mode,
    version: encodeU64(value.version),
  };
}

function decodeCommandList(value      )              {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_command_list");
  }
  const record = value                                    ;
  return {
    items: record.items                             ,
    mode: record.mode               ,
    version: decodeU64(record.version),
  };
}

const LIST             = {
  name: "projects.list",
  tier: "t1",
  needs: "projects.read",
};

function list(
  host      ,
  after               ,
  limit        ,
)                               {
  return call(host, LIST, { after, limit }, (value) => value               );
}

const CARDS             = {
  name: "projects.cards",
  tier: "t1",
  needs: "projects.read",
};

function cards(host      , after               , limit        )                            {
  return call(host, CARDS, { after, limit }, (value) => value            );
}

const FOUND             = {
  name: "projects.found",
  tier: "t1",
  needs: "projects.read",
};

function found(host      , after               , limit        )                             {
  return call(host, FOUND, { after, limit }, (value) => value             );
}

const HOME             = {
  name: "projects.home",
  tier: "t1",
  needs: "projects.read",
};

function home(host      )                              {
  return call(host, HOME, {}, (value) => value              );
}

const SETUP             = {
  name: "projects.setup",
  tier: "t1",
  needs: "projects.read",
};

function setup(host      , project        )                               {
  return call(host, SETUP, { project }, (value) => value               );
}

const SAVE_SETUP             = {
  name: "projects.save_setup",
  tier: "t1",
  needs: "projects.write",
};

function saveSetup(host      , project        , setup             )                        {
  return call(host, SAVE_SETUP, { project, setup }, () => null);
}

const ADOPT             = {
  name: "projects.adopt",
  tier: "t1",
  needs: "projects.write",
};

function adopt(host      , folder        )                               {
  return call(host, ADOPT, { folder }, (value) => value               );
}

const REMOVE             = {
  name: "projects.remove",
  tier: "t1",
  needs: "projects.remove",
};

function remove(host      , project        )                           {
  return call(host, REMOVE, { project }, (value) => value           );
}

const RENAME             = {
  name: "projects.rename",
  tier: "t1",
  needs: "projects.write",
};

function rename(host      , project        , name        )                        {
  return call(host, RENAME, { project, name }, () => null);
}

const MOVE_PROJECT             = {
  name: "projects.move_project",
  tier: "t1",
  needs: "projects.move",
};

function moveProject(
  host      ,
  project        ,
  name        ,
)                                {
  return call(host, MOVE_PROJECT, { project, name }, (value) => value                );
}

const END_MOVE             = {
  name: "projects.end_move",
  tier: "t1",
  needs: "projects.move",
};

function endMove(host      , finish         )                        {
  return call(host, END_MOVE, { finish }, () => null);
}

const MOVE_HOME             = {
  name: "projects.move_home",
  tier: "t1",
  needs: "projects.move",
};

function moveHome(host      , target          )                                     {
  return call(host, MOVE_HOME, { target }, (value) => value                     );
}

const ROADMAP             = {
  name: "projects.roadmap",
  tier: "t1",
  needs: "projects.read",
};

function roadmap(host      , project        )                           {
  return call(host, ROADMAP, { project }, decodeRoadmap);
}

const ROADMAP_ACCEPT             = {
  name: "projects.roadmap_accept",
  tier: "t1",
  needs: "projects.write",
};

function roadmapAccept(
  host      ,
  project        ,
  version        ,
  proposal_version        ,
)                          {
  return call(
    host,
    ROADMAP_ACCEPT,
    {
      project,
      version: encodeU64(version),
      proposal_version: encodeU64(proposal_version),
    },
    decodeU64,
  );
}

const ROADMAP_REJECT             = {
  name: "projects.roadmap_reject",
  tier: "t1",
  needs: "projects.write",
};

function roadmapReject(host      , project        )                        {
  return call(host, ROADMAP_REJECT, { project }, () => null);
}

const ROADMAP_STATUS             = {
  name: "projects.roadmap_status",
  tier: "t1",
  needs: "projects.read",
};

function roadmapStatus(host      , project        )                                 {
  return call(host, ROADMAP_STATUS, { project }, decodeRoadmapStatus);
}

const ROADMAP_STATUS_REFRESH             = {
  name: "projects.roadmap_status_refresh",
  tier: "t1",
  needs: "projects.write",
};

function roadmapStatusRefresh(host      , project        )                        {
  return call(host, ROADMAP_STATUS_REFRESH, { project }, () => null);
}

const OVERVIEW_REFRESH             = {
  name: "projects.overview_refresh",
  tier: "t1",
  needs: "projects.write",
};

function overviewRefresh(host      , project        )                        {
  return call(host, OVERVIEW_REFRESH, { project }, () => null);
}

const OVERVIEW             = {
  name: "projects.overview",
  tier: "t1",
  needs: "projects.read",
};

function overview(host      , project        )                            {
  return call(host, OVERVIEW, { project }, decodeOverview);
}

const COMMANDS             = {
  name: "projects.commands",
  tier: "t1",
  needs: "projects.read",
};

function commands(host      , project        )                               {
  return call(host, COMMANDS, { project }, decodeCommandList);
}

const SAVE_COMMAND_MODE             = {
  name: "projects.save_command_mode",
  tier: "t1",
  needs: "projects.write",
};

function saveCommandMode(
  host      ,
  project        ,
  mode             ,
)                        {
  return call(host, SAVE_COMMAND_MODE, { project, mode }, () => null);
}

const OVERVIEW_SAVE             = {
  name: "projects.overview_save",
  tier: "t1",
  needs: "projects.write",
};

function overviewSave(
  host      ,
  project        ,
  tab               ,
  text            ,
  version        ,
)                          {
  return call(
    host,
    OVERVIEW_SAVE,
    {
      project,
      tab,
      text: encodeBytes(text),
      version: encodeU64(version),
    },
    decodeU64,
  );
}

const OVERVIEW_ACCEPT             = {
  name: "projects.overview_accept",
  tier: "t1",
  needs: "projects.write",
};

function overviewAccept(
  host      ,
  project        ,
  tab               ,
  version        ,
  proposal_version        ,
)                          {
  return call(
    host,
    OVERVIEW_ACCEPT,
    {
      project,
      tab,
      version: encodeU64(version),
      proposal_version: encodeU64(proposal_version),
    },
    decodeU64,
  );
}

const OVERVIEW_REJECT             = {
  name: "projects.overview_reject",
  tier: "t1",
  needs: "projects.write",
};

function overviewReject(
  host      ,
  project        ,
  tab               ,
)                        {
  return call(host, OVERVIEW_REJECT, { project, tab }, () => null);
}

const SAVE_REFRESH             = {
  name: "projects.save_refresh",
  tier: "t1",
  needs: "projects.write",
};

function saveRefresh(
  host      ,
  project        ,
  settings                 ,
)                        {
  return call(host, SAVE_REFRESH, { project, settings }, () => null);
}

const PROJECTS_EVENT_KINDS = ["ProjectsChanged"]         ;

function decodeProjectsEvent(kind        , body      )                       {
  switch (kind) {
    case "ProjectsChanged":
      return { kind: "ProjectsChanged", body: body                    };
    default:
      return null;
  }
}
return { encodeOverviewTab, decodeOverviewTab, encodeOverview, decodeOverview, encodeRoadmapStatus, decodeRoadmapStatus, encodeRoadmap, decodeRoadmap, encodeCommandList, decodeCommandList, LIST, list, CARDS, cards, FOUND, found, HOME, home, SETUP, setup, SAVE_SETUP, saveSetup, ADOPT, adopt, REMOVE, remove, RENAME, rename, MOVE_PROJECT, moveProject, END_MOVE, endMove, MOVE_HOME, moveHome, ROADMAP, roadmap, ROADMAP_ACCEPT, roadmapAccept, ROADMAP_REJECT, roadmapReject, ROADMAP_STATUS, roadmapStatus, ROADMAP_STATUS_REFRESH, roadmapStatusRefresh, OVERVIEW_REFRESH, overviewRefresh, OVERVIEW, overview, COMMANDS, commands, SAVE_COMMAND_MODE, saveCommandMode, OVERVIEW_SAVE, overviewSave, OVERVIEW_ACCEPT, overviewAccept, OVERVIEW_REJECT, overviewReject, SAVE_REFRESH, saveRefresh, PROJECTS_EVENT_KINDS, decodeProjectsEvent };
})();

const __m6 = (() => {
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

const __m7 = (() => {
const TICK = "clock.Tick";
return { TICK };
})();

const __m8 = (() => {
const { list } = __m5;
const { button, clean, el, heading, row, text } = __m0;
const NAME_PAGE = 32;
const NAME_PAGES = 16;
const HIDDEN = /(?![\n\t])[\p{Cc}\p{Cf}]/gu;

const PLATFORMS                                                                         = [
  { value: "website", label: "Website" },
  { value: "mobile_app", label: "Mobile app" },
  { value: "desktop_app", label: "Desktop app" },
  { value: "cli", label: "CLI" },
  { value: "api_backend", label: "API or backend" },
  { value: "other", label: "Other" },
];

const LEFT_RUNNING                                   = {
  projects_terminals_unended: "A program started in one of this project's terminals may still be running, so the project stays as it is. Restart this computer to end it for sure.",
};

async function projectName(host      , project        )                         {
  let after                = null;
  for (let page = 0; page < NAME_PAGES; page += 1) {
    const listed = await list(host, after, NAME_PAGE);
    if (!listed.ok) return null;
    const found = listed.value.items.find((item) => item.id === project);
    if (found !== undefined) return found.name;
    const last = listed.value.items.at(-1);
    if (!listed.value.more || last === undefined) return null;
    after = last.id;
  }
  return null;
}

function prose(value        )         {
  return value.replace(/\r\n?/gu, "\n").replace(HIDDEN, " ");
}

const HIDDEN_SAVE_REFUSALS                                      = {
  hidden_path_profile_refused: "The sandbox couldn't load the rules for these hidden folders, so nothing was saved. Hide fewer folders, or ones with shorter paths.",
  hidden_path_profile_unchecked: "CrazyAgent couldn't try these hidden folders in the sandbox, so nothing was saved. Try again.",
};

function codeOf(refusal         )         {
  return refusal.kind === "rejected" || refusal.kind === "failed" ? refusal.code : refusal.kind;
}

function unread(what        , refusal         )         {
  return [el({ kind: "load_error", text: `Couldn't load ${what}. (${clean(codeOf(refusal))})` }), button("Try again", "retry")];
}

const titled = (name        , saved         )       =>
  (saved ? row(heading(name), text("Saved", "success")) : heading(name));

const option = (label        , means        , on         , id        )       =>
  el(
    { kind: "card", action: { id, inputs: [] } },
    row(text(label), ...(on ? [el({ kind: "status_chip", text: "Selected", tone: "normal" })] : [])),
    ...(means === "" ? [] : [text(means, "muted")]),
  );

const declined = (code        )          => code === "owner_declined";

function utf8(value        )             {
  const encoded = encodeURIComponent(value.replace(/\p{Surrogate}/gu, String.fromCharCode(0xfffd)));
  const bytes           = [];
  for (let at = 0; at < encoded.length; at += 1) {
    if (encoded[at] === "%") {
      bytes.push(Number.parseInt(encoded.slice(at + 1, at + 3), 16));
      at += 2;
    } else {
      bytes.push(encoded.charCodeAt(at));
    }
  }
  return Uint8Array.from(bytes);
}

function fromUtf8(bytes            )         {
  return decodeURIComponent(Array.from(bytes, (byte) => `%${byte.toString(16).padStart(2, "0")}`).join(""));
}
return { PLATFORMS, LEFT_RUNNING, projectName, prose, HIDDEN_SAVE_REFUSALS, codeOf, unread, titled, option, declined, utf8, fromUtf8 };
})();

const __m9 = (() => {
const { counts: working, list, stop } = __m2;
const { pools } = __m3;
const { choices } = __m4;
const { setup } = __m5;
const { counts: asked } = __m6;
const { actionable, button, clean, el, heading, text } = __m0;
const { TICK } = __m7;
const { codeOf, projectName, prose } = __m8;
const HEAD_KINDS = [
  "projects.ProjectsChanged",
  "agent_desk.AgentsChanged",
  "questions.QuestionAsked",
  "questions.QuestionSettled",
  "model.ModelChanged",
  TICK,
];

const AGENT_PAGES = 16;
const COUNT_PAGES = 16;
const NAME_SHOWN = 48;
const ABOUT_SHOWN = 120;
const FACT_SHOWN = 64;

const LEVELS                                        = {
  sandboxed: "Sandboxed",
  own_branch: "Own branch",
  full: "Full access",
};

let project                = null;
let asking = false;
let drawn                    = [];
let note = "";

const many = (count        , one        )         => `${count} ${one}${count === 1 ? "" : "s"}`;

function short(value        , max        )         {
  const chars = [...value];
  return chars.length <= max ? value : `${chars.slice(0, max - 1).join("")}…`;
}

const line = (gap        , ...kids                 )       => el({ kind: "stack", direction: "row", gap }, ...kids);
const chip = (words        , tone                       )       => el({ kind: "status_chip", tone, text: words });

async function runningAgents(host      , id        )                          {
  const ids           = [];
  let sessions = 0;
  let after = 0;
  for (let page = 0; page < AGENT_PAGES; page += 1) {
    const read = await list(host, id, after);
    if (!read.ok) return null;
    const running = read.value.items.filter((agent) => agent.state === "running");
    ids.push(...running.map((agent) => agent.id));
    sessions += running.filter((agent) => agent.session).length;
    after += read.value.items.length;
    if (!read.value.more || read.value.items.length === 0) return { ids, sessions, more: false };
  }
  return { ids, sessions, more: true };
}

async function waitingIn(host      , id        )                         {
  let after                = null;
  for (let page = 0; page < COUNT_PAGES; page += 1) {
    const read                                    = await asked(host, after);
    if (!read.ok) return null;
    const found = read.value.counts.find((item) => item.project === id);
    if (found !== undefined) return found.pending;
    after = read.value.next;
    if (after === null) return 0;
  }
  return null;
}

async function workingIn(host      , id        )                         {
  const read = await working(host);
  if (!read.ok) return null;
  const found = read.value.items.find((item) => item.project === id);
  if (found !== undefined) return found.running;
  return read.value.more ? null : 0;
}

function title(name               )                                                           {
  if (name === null) return { shown: heading("Project name unavailable"), full: [] };
  const full = clean(name);
  if ([...full].length <= NAME_SHOWN) return { shown: heading(full), full: [] };
  return { shown: heading(short(full, NAME_SHOWN)), full: [el({ kind: "fold", title: "Full name", open: false }, text(full))] };
}

function chips(agents               , waiting               )         {
  const found         = [];
  if (agents === null) found.push(text("Agents unavailable", "muted"));
  else if (agents > 0) found.push(chip(`${many(agents, "agent")} working`, "success"));
  if (waiting === null) found.push(text("Questions unavailable", "muted"));
  else if (waiting > 0) found.push(chip(many(waiting, "question"), "warning"));
  return found;
}

async function description(host      , id        )                  {
  const read = await setup(host, id);
  if (!read.ok) return [text("Description unavailable", "muted")];
  const about = prose(read.value.about).trim();
  if (about === "") return [];
  const first = about.split("\n", 1)[0] ;
  if (first === about && [...about].length <= ABOUT_SHOWN) return [text(about)];
  const start = short(first, ABOUT_SHOWN);
  return [el(
    { kind: "fold", title: start.endsWith("…") ? start : `${start} …`, open: false },
    el({ kind: "markdown", text: about }),
  )];
}

function fact(icon        , value        , section        , id        )       {
  if ([...value].length > FACT_SHOWN) {
    return line(1, el({ kind: "icon", name: icon }), el({ kind: "fold", title: short(value, FACT_SHOWN), open: false }, text(value, "muted")));
  }
  return actionable(id)
    ? button(value, `go:project:${section}:${id}`, [], { look: "quiet", icon })
    : line(1, el({ kind: "icon", name: icon }), text(value, "muted"));
}

async function accessFact(host      , id        )                {
  const read = await choices(host, id);
  if (!read.ok) {
    const words = codeOf(read.refusal) === "projects_moving" ? "Move or copy not finished" : "Access unavailable";
    return fact("shield-check", words, "settings-access", id);
  }
  const level = LEVELS[read.value.access] ?? clean(read.value.access);
  const tools = read.value.toolchains.filter((row) => row.allowed).map((row) => clean(row.label));
  return fact("shield-check", `${level} · ${tools.length > 0 ? tools.join(", ") : "no toolchains"}`, "settings-access", id);
}

async function poolFact(host      , id        )                  {
  const read = await pools(host);
  if (!read.ok) return [fact("users", "Pool unavailable", "settings-pool", id)];
  const held = read.value.pools.find((pool) => pool.projects.includes(id));
  return held === undefined ? [] : [fact("users", `${clean(held.name)}, ${many(held.members.length, "account")}`, "settings-pool", id)];
}

function menu(id        , running                )       {
  return el(
    { kind: "menu", label: "Project actions" },
    ...(running !== null && running.ids.length > 0
      ? [button("Stop all", "head:stop-ask", [], { look: "danger", icon: "circle-stop" })]
      : []),
    button("Project settings", `go:project:settings:${id}`, [], { icon: "settings" }),
  );
}

function stopWords(running         )                                                                              {
  const agents = running.ids.length - running.sessions;
  const count = many(agents, "agent");
  if (running.sessions === 0) {
    return {
      title: "Stop all agents?",
      body: `This stops ${count} in this project, open terminal sessions included. Their changes are kept.`,
      confirm: `Stop ${count}`,
    };
  }
  if (agents === 0) {
    return {
      title: "Stop the terminal?",
      body: "This stops the project's terminal session. Its changes are kept.",
      confirm: "Stop terminal",
    };
  }
  return {
    title: "Stop all?",
    body: `This stops ${count} and the project's terminal session. Their changes are kept.`,
    confirm: "Stop all",
  };
}
function question(running         )       {
  const ask = stopWords(running);
  return el(
    { kind: "dialog", title: ask.title, close: "head:stop-cancel" },
    text(ask.body),
    ...(running.more ? [text("More are running. Choose Stop all again for the rest.", "muted")] : []),
    line(
      2,
      button("Cancel", "head:stop-cancel"),
      button(ask.confirm, "head:stop-confirm", [], { look: "danger" }),
    ),
  );
}

async function headPage(host      , id        )                {
  if (id !== project) {
    project = id;
    asking = false;
    note = "";
  }
  const name = await projectName(host, id);
  const running = await runningAgents(host, id);
  const agents = await workingIn(host, id);
  const waiting = await waitingIn(host, id);
  const about = await description(host, id);
  const facts = [await accessFact(host, id), ...await poolFact(host, id)];
  if (running === null || running.ids.length === 0) asking = false;
  drawn = asking ? running .ids : [];
  const named = title(name);
  return el(
    { kind: "stack", direction: "column", gap: 1 },
    line(3, named.shown, ...chips(agents, waiting), ...(actionable(id) ? [menu(id, running)] : [])),
    ...named.full,
    ...about,
    line(4, ...facts),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    ...(asking ? [question(running )] : []),
  );
}

async function stopDrawn(host      , id        )                {
  const still = await runningAgents(host, id);
  if (still === null) {
    note = "Couldn't read the agents, so none were stopped. Try again.";
    return;
  }
  const codes           = [];
  for (const agent of drawn.filter((each) => still.ids.includes(each))) {
    const done = await stop(host, agent);
    if (!done.ok) codes.push(codeOf(done.refusal));
  }
  if (codes.length > 0) note = `${many(codes.length, "agent")} couldn't be stopped (${clean(codes[0] )}).`;
}

async function headAct(host      , action        )                {
  if (project === null) return;
  note = "";
  if (action === "head:stop-ask") asking = true;
  if (action === "head:stop-cancel") asking = false;
  if (action === "head:stop-confirm" && asking) {
    await stopDrawn(host, project);
    asking = false;
  }
}
return { HEAD_KINDS, headPage, headAct };
})();

const __m10 = (() => {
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

const __m11 = (() => {
const { activity } = __m2;
const { actionable, button, clean, el, heading, list, listRow, row, text } = __m0;
const { ago } = __m10;
const { codeOf } = __m8;
const PAGE_ROWS = 64;
const GOAL_ROWS = 8;
const UNNAMED = "Without a goal";
const ICONS                                      = {
  started: "zap", resumed: "refresh-cw", finished: "circle-check", failed: "circle-x", stopped: "circle-stop",
  accepted: "check", undone: "refresh-cw", discarded: "x", restored: "inbox",
  run_started: "search", run_saved: "file-text", run_failed: "circle-x",
  landing_finished: "check", landing_undone: "refresh-cw", files_kept: "inbox", files_left: "circle-x", index_left: "circle-x",
  not_accepted: "circle-x", end_unknown: "circle-x",
};

let project                = null;
let timeline = false;
let skip = 0;
let goals           = [];
let whole = new Set        ();
let newest                      ;

const nameOf = (item          )         => clean(item.goal) || UNNAMED;

function grouped(items                     )         {
  const found = new Map                    ();
  for (const item of items) {
    const rows = found.get(nameOf(item));
    if (rows === undefined) found.set(nameOf(item), [item]);
    else rows.push(item);
  }
  return [...found].map(([goal, rows]) => ({ goal, rows }));
}

function line(item          , id        , now        , goal               )       {
  const when = ago(Number(item.at_ms), now);
  const leads = item === newest && actionable(id)
    ? [button("Open Changes", `go:project:changes:${id}`)]
    : [];
  return listRow(ICONS[item.kind] ?? "clock", row(
    text(clean(item.text)),
    text(goal === null ? when : `${when} · ${goal}`, "muted"),
    ...leads,
  ));
}

function folded(group      , at        , id        , now        , part         )       {
  const count = group.rows.length;
  const all = whole.has(group.goal);
  const items = `${count} ${count === 1 ? "item" : "items"}${part ? " on this page" : ""}`;
  const last = skip === 0 ? ` · last ${ago(Number(group.rows[0] .at_ms), now).toLowerCase()}` : "";
  return el(
    { kind: "fold", title: `${group.goal} · ${items}${last}`, open: true },
    list(...(all ? group.rows : group.rows.slice(0, GOAL_ROWS)).map((item) => line(item, id, now, null))),
    ...(all || count <= GOAL_ROWS ? [] : [button(`Show all (${count})`, `activity:all:${at}`)]),
  );
}

function rows(read              , id        , now        )         {
  if (read.items.length === 0) return [text("Nothing has happened here yet.", "muted")];
  newest = read.items.find((item) => item.kind === "accepted");
  if (timeline) return [list(...read.items.map((item) => line(item, id, now, nameOf(item))))];
  const found = grouped(read.items);
  goals = found.map((each) => each.goal);
  return found.map((group, at) => folded(group, at, id, now, read.more || skip > 0));
}

async function activityCard(host      , id        )                {
  if (id !== project) {
    project = id;
    timeline = false;
    skip = 0;
    whole = new Set();
  }
  const read = await activity(host, id, skip);
  if (!read.ok) {
    const words = `Couldn't load the activity. (${clean(codeOf(read.refusal))})`;
    return el({ kind: "card" }, heading("Activity"), el({ kind: "load_error", text: words }), button("Try again", "retry"));
  }
  const pages = [
    ...(skip === 0 ? [] : [button("Newer", "activity:newer")]),
    ...(read.value.more ? [button("Older", "activity:older")] : []),
  ];
  const view = el({
    kind: "segmented", id: "activity", label: "Activity",
    choices: [{ value: "goals", label: "By goal" }, { value: "timeline", label: "Timeline" }],
    selected: timeline ? 1 : 0, change: { id: "activity:view", inputs: ["activity"] },
  });
  return el(
    { kind: "card" },
    heading("Activity"),
    ...(read.value.items.length === 0 ? [] : [view]),
    ...rows(read.value, id, Date.now()),
    ...(pages.length === 0 ? [] : [row(...pages)]),
  );
}

function activityAct(id        , inputs                                    )       {
  if (id === "activity:view") timeline = inputs.activity === "timeline";
  if (id === "activity:older") skip += PAGE_ROWS;
  if (id === "activity:newer") skip = Math.max(0, skip - PAGE_ROWS);
  const goal = id.startsWith("activity:all:") ? goals[Number(id.slice("activity:all:".length))] : undefined;
  if (goal !== undefined) whole.add(goal);
}
return { activityCard, activityAct };
})();

const __m12 = (() => {
const { shell } = __m4;
const { commands } = __m5;
const { actionable, button, clean, el, heading, list, listRow, row, stack, text } = __m0;
const { codeOf } = __m8;
const REASONS                                                   = {
  part_of_longer_command: "it may be part of a longer command above it.",
  too_long: "it is longer than 512 bytes.",
  line_break: "it holds a line break.",
  hidden_character: "it holds a hidden or direction character.",
  look_alike_character: "it holds a character that is not plain English text and can look like another.",
  chaining: "it chains, pipes or runs in the background.",
  redirect: "it redirects to or from a file.",
  variable: "the shell would replace part of it with something else.",
  substitution: "it runs another command inside it.",
  backslash: "it holds a backslash.",
  wildcard: "it holds wildcards or braces the shell expands.",
  comment: "a # can hide part of it.",
  history: "it can repeat an earlier command.",
  open_quote: "a quote is not closed.",
  leading_dash: "it starts with a dash.",
  assignment: "it starts by setting a variable.",
  keyword: "it is shell syntax, not one command.",
  not_a_program: "it does not start with a program's name.",
};

const CHANGED                                     = new Set                       ([
  "part_of_longer_command", "too_long", "line_break", "hidden_character", "look_alike_character",
]);

const UNSEEN = /(?!\t)[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u;
const OFF = "Running commands is turned off for this project.";
const ELSEWHERE = "To run a command, use the desktop app.";
const NO_SHELL = "Run is not offered: a project shell cannot open on this computer.";

async function offer(host      , project        , desktop         )                                                           {
  const no = (...why        ) => ({ run: false, why });
  if (!desktop) return no(text(ELSEWHERE, "muted"));
  if (!actionable(project)) return no();
  const read = await shell(host, project);
  if (!read.ok) {
    return no(el({ kind: "load_error", text: "Couldn't tell whether commands can run here." }), button("Try again", "retry"));
  }
  return read.value.unserved === null ? { run: true, why: [] } : no(text(NO_SHELL, "muted"));
}

async function commandsSection(host      , project        , selected        , desktop         )                  {
  if (selected !== "install_and_use") return [];
  const read = await commands(host, project);
  if (!read.ok) {
    const words = `Couldn't load the commands. (${clean(codeOf(read.refusal))})`;
    return [el({ kind: "load_error", text: words }), button("Try again", "retry")];
  }
  const { items, mode, version } = read.value;
  if (version === 0n) return [];
  const offered = items.some((item) => item.problem === null);
  const { run, why } = !offered ? { run: false, why: [] }
    : mode === "off" ? { run: false, why: [text(OFF, "muted")] }
    : await offer(host, project, desktop);
  const rows = items.map((item, at) => {
    const shown = UNSEEN.test(item.text) ? clean(item.text) : item.text;
    return listRow("terminal", row(
      text(shown),
      ...(desktop && shown === item.text && !CHANGED.has(item.problem) ? [button("Copy", `copy-line:${at}`)] : []),
      ...(item.problem !== null ? [text(`Not offered: ${REASONS[item.problem]}`, "muted")]
        : run ? [
          button("Run", `term:run:${project}:${version}:${at}`),
          button("Run in editor", `editor:run:${project}:${version}:${at}`, [], { look: "quiet" }),
        ] : []),
    ));
  });
  return [
    stack(
      heading("Commands"),
      ...why,
      ...(rows.length === 0 ? [text("No commands found. They are read from shell code blocks.", "muted")] : [list(...rows)]),
    ),
  ];
}
return { commandsSection };
})();

const __m13 = (() => {
const { actionable, button, clean, el, heading, row } = __m0;
const { PLATFORMS } = __m8;
const RESEARCH                                      = {
  market_research: "Market research", competitor_research: "Competitor research",
  design_research: "Design research", tech_stack_research: "Tech stack research",
};

function factsCard(id        , fields             )       {
  const platforms = PLATFORMS.filter((each) => fields.platforms.includes(each.value)).map((each) => each.label);
  const research = fields.research.map((kind) => RESEARCH[kind] ?? clean(kind));
  const fact = (key        , value        ) => ({ key, value: value || "None", tone: "normal"          });
  return el(
    { kind: "card" },
    heading("Details"),
    el({
      kind: "kv",
      rows: [
        fact("Tech stack", clean(fields.tech_stack.join(", "))),
        fact("Platforms", platforms.join(", ")),
        fact("Research", research.join(", ")),
      ],
    }),
    ...(actionable(id) ? [row(button("Change", `go:project:settings:${id}`))] : []),
  );
}
return { factsCard };
})();

const __m14 = (() => {
const { readme } = __m4;
const { clean, el, stack, text } = __m0;
const { codeOf, fromUtf8, prose } = __m8;
const OWN = "This is the project's own file. Edit it in the project.";
const CUT = " Showing the first part of a long file.";
const NONE = "This project has no README file.";

async function readmePanel(host      , id        )                                                         {
  const read = await readme(host, id);
  if (!read.ok) {
    const code = clean(codeOf(read.refusal));
    return { ok: false, tree: el({ kind: "load_error", text: `Couldn't load the README. (${code})` }) };
  }
  const file = read.value;
  if (file === null) return { ok: true, tree: text(NONE, "muted") };
  const about = `${clean(file.name)} ${OWN}${file.cut ? CUT : ""}`;
  const shown = el({ kind: "markdown", text: prose(fromUtf8(file.text)) });
  return { ok: true, tree: stack(text(about, "muted"), shown) };
}
return { readmePanel };
})();

const __m15 = (() => {
const { roadmap, roadmapAccept, roadmapReject } = __m5;
const { button, clean, el, heading, row, stack, text } = __m0;
const { codeOf, fromUtf8, prose } = __m8;
const FAILURES                                      = {
  overview_tab_changed: "Someone changed the roadmap since you opened it. Look it over and choose again.",
  overview_no_proposal: "There is no proposed roadmap any more.",
  overview_proposal_changed: "A newer proposal replaced the one you opened. Look it over and choose again.",
};

let shown                                                                 = null;
let reviewing = false;
let note = "";

const OWN_TITLE = /^\s*#[ \t]+(?:project[ \t]+)?roadmap[ \t]*(?:\r?\n|$)/iu;

const body = (bytes            )       => el({ kind: "markdown", text: prose(fromUtf8(bytes)) });

const saved = (bytes            )       => {
  const whole = prose(fromUtf8(bytes));
  const rest = whole.replace(OWN_TITLE, "");
  return el({ kind: "markdown", text: rest.trim() === "" ? whole : rest });
};

function proposed(read         , proposal            )       {
  if (!reviewing) return row(text("A refresh proposes a new roadmap."), button("Review roadmap", "roadmap:review"));
  return stack(
    heading("Proposed roadmap"),
    ...(read.edited
      ? [el({ kind: "notice", text: "You edited the roadmap. Accept replaces your text with the proposal; Reject keeps yours.", tone: "warning" })]
      : []),
    text("The roadmap now", "muted"),
    read.text.length > 0 ? body(read.text) : text("Not written yet.", "muted"),
    text("Proposed", "muted"),
    body(proposal),
    row(button("Accept", "roadmap:accept"), button("Reject", "roadmap:reject"), button("Close", "roadmap:close")),
  );
}

async function roadmapSection(host      , project        )                                                              {
  if (shown !== null && shown.project !== project) {
    reviewing = false;
    note = "";
  }
  const read = await roadmap(host, project);
  if (!read.ok) {
    shown = null;
    const failed = el({ kind: "load_error", text: `Couldn't load the roadmap. (${clean(codeOf(read.refusal))})` });
    return { tree: el({ kind: "card" }, heading("Roadmap"), failed, button("Try again", "retry")), waiting: false };
  }
  shown = { project, roadmap: read.value };
  const { proposal } = read.value;
  if (proposal === null) reviewing = false;
  const written = read.value.text.length > 0 ? saved(read.value.text) : text("Not written yet.", "muted");
  return {
    tree: el({ kind: "card" },
      heading("Roadmap"),
      ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
      ...(proposal === null ? [written] : reviewing ? [proposed(read.value, proposal)] : [proposed(read.value, proposal), written]),
    ),
    waiting: proposal !== null,
  };
}

async function settle(result                          )                {
  const done = await result;
  if (done.ok) {
    reviewing = false;
    return;
  }
  const code = codeOf(done.refusal);
  note = FAILURES[code] ?? `That didn't work (${clean(code)}). Try again.`;
}

async function roadmapAct(host      , id        )                {
  note = "";
  if (id === "roadmap:review") reviewing = true;
  if (id === "roadmap:close") reviewing = false;
  if (shown === null || shown.roadmap.proposal === null) return;
  const { project, roadmap: held } = shown;
  if (id === "roadmap:accept") await settle(roadmapAccept(host, project, held.version, held.proposal_version));
  if (id === "roadmap:reject") await settle(roadmapReject(host, project));
}
return { roadmapSection, roadmapAct };
})();

const __m16 = (() => {
const { accounts, money, projectUsage } = __m3;
const { clean, el, heading, stack, text } = __m0;
const { codeOf } = __m8;
const ACCOUNTS_PER_READ = 32;
const ACCOUNT_READS = 4;
const ROWS_MAX = 64;
const DAYS_BEFORE = 6;
const DAY_MS = 86_400_000;
const COMPACT = typeof Intl === "undefined"
  ? null
  : new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 });
const compact = (value        )         => COMPACT?.format(value) ?? `${value}`;

const tokens = (row                        )         => (row === undefined ? 0n : row.input_tokens + row.output_tokens);
const cents = (row                        )         => row?.cents ?? 0n;
const dollars = (value        )         => `$${value / 100n}.${String(value % 100n).padStart(2, "0")}`;
const unpriced = (row                        )         => row?.unpriced_tokens ?? 0n;
const costText = (row                        )         => (cents(row) === 0n && unpriced(row) > 0n ? "no price" : dollars(cents(row)));
const desc = (a        , b        )         => (a > b ? -1 : a < b ? 1 : 0);
const key = (row            )         => `${row.account} ${row.model}`;

async function accountNames(host      )                                     {
  const found            = [];
  let after                = null;
  for (let read = 0; read < ACCOUNT_READS; read += 1) {
    const page                                       = await accounts(host, after, ACCOUNTS_PER_READ);
    if (!page.ok) return null;
    found.push(...page.value.items);
    after = page.value.items.at(-1)?.id ?? null;
    if (!page.value.more || after === null) break;
  }
  return found;
}

function card(...body        )       {
  return stack(heading("Usage"), ...body);
}

function failed(code        )       {
  return card(el({ kind: "load_error", text: `Couldn't load usage.${code}` }));
}

function table(today                       , week                       , all                    , priced         )       {
  const now = new Map(today.map((row) => [key(row), row]));
  const long = new Map(week.map((row) => [key(row), row]));
  const rows = [...new Map([...long, ...now]).keys()]
    .map((id) => ({ day: now.get(id), week: long.get(id), of: (long.get(id) ?? now.get(id))               }))
    .sort((a, b) => desc(tokens(a.week), tokens(b.week)) || desc(cents(a.week), cents(b.week)))
    .slice(0, ROWS_MAX);
  const span = (row                        )           => [compact(tokens(row)), ...(priced ? [costText(row)] : [])];
  const columns = ["Account", "Model", "Tokens today", ...(priced ? ["Cost today"] : []), "Tokens, 7 days", ...(priced ? ["Cost, 7 days"] : [])];
  return el({
    kind: "table",
    columns: columns.map((label) => ({ label })),
    rows: rows.map(({ day, week: seven, of }) => ({
      cells: [
        clean(all.find((account) => account.id === of.account)?.label ?? `Removed account ${of.account}`),
        clean(of.model || "unnamed model"),
        ...span(day),
        ...span(seven),
      ],
    })),
  });
}

async function usageCard(host      , project        )                {
  const midnight = new Date().setHours(0, 0, 0, 0);
  const today = await projectUsage(host, project, BigInt(midnight));
  const week = await projectUsage(host, project, BigInt(midnight - DAYS_BEFORE * DAY_MS));
  const choices = await money(host);
  const all = await accountNames(host);
  if (!today.ok) return failed(` (${clean(codeOf(today.refusal))})`);
  if (!week.ok) return failed(` (${clean(codeOf(week.refusal))})`);
  if (!choices.ok || all === null) return failed("");
  if (today.value.rows.length === 0 && week.value.rows.length === 0) {
    return card(text("No agent used tokens in the last 7 days.", "muted"));
  }
  const cut = today.value.more || week.value.more;
  const priced = choices.value.prices !== "off";
  const left = priced ? week.value.rows.reduce((total, row) => total + row.unpriced_tokens, 0n) : 0n;
  return card(
    table(today.value.rows, week.value.rows, all, priced),
    ...(left > 0n ? [text(`${compact(left)} tokens have no price, so they are left out of the dollars.`, "muted")] : []),
    ...(cut ? [text("There are more rows than this card shows, so it is partial.", "muted")] : []),
  );
}
return { usageCard };
})();

const __m17 = (() => {
const { overview, overviewAccept, overviewReject, overviewSave, setup } = __m5;
const { actionable, button, clean, el, heading, list, listRow, row, stack, text } = __m0;
const { activityAct, activityCard } = __m11;
const { commandsSection } = __m12;
const { codeOf, fromUtf8, prose, utf8 } = __m8;
const { factsCard } = __m13;
const { readmePanel } = __m14;
const { roadmapAct, roadmapSection } = __m15;
const { usageCard } = __m16;
const TABS                                                                    = [
  { id: "quick_info", label: "Quick info" },
  { id: "features", label: "Features" },
  { id: "competitors", label: "Competitors" },
  { id: "install_and_use", label: "Install & use" },
];

const FAILURES                                      = {
  overview_tab_changed: "Someone changed this tab since you opened it. Your text is kept below; compare and save again.",
  overview_tab_too_large: "This text is too long for a tab. Shorten it and save again.",
  overview_tab_empty: "A tab can't be saved empty. Write something, or choose Cancel.",
  overview_no_proposal: "There is no proposal for this tab any more.",
  overview_proposal_changed: "A newer proposal replaced the one you opened. Look it over and choose again.",
};

let project                = null;
let selected                           = "quick_info";
let shown                     = null;
let editing                 = null;
let reviewing = false;
let note = "";

const MAIN_SHARE = 68;

const pickedTab = ()         => selected;

const failure = (code        )         => FAILURES[code] ?? `That didn't work (${clean(code)}). Try again.`;

function body(value        )       {
  return el({ kind: "markdown", text: prose(value) });
}

function tabs()       {
  const choices = [...TABS.map(({ id, label }) => ({ value: id          , label })), { value: "readme", label: "README" }];
  const at = Math.max(0, choices.findIndex((each) => each.value === selected));
  return el({ kind: "segmented", id: "tab", label: "Overview", choices, selected: at, change: { id: "tab", inputs: ["tab"] } });
}

function editor(tab             , draft               )       {
  const label = TABS.find((each) => each.id === tab.tab)?.label ?? "Overview";
  const field = `body-${tab.tab}`;
  return stack(
    el({ kind: "field", id: field, label, value: draft ?? prose(fromUtf8(tab.text)), multiline: true }),
    text("Markdown.", "muted"),
    row(button("Save", "save", [field]), button("Cancel", "cancel")),
    ...(draft === null || tab.text.length === 0 ? [] : [text("The tab as it is now:", "muted"), body(fromUtf8(tab.text))]),
  );
}

function proposed(tab             , proposal            )       {
  if (!reviewing) return row(text("A refresh proposes changes to this tab."), button("Review", "review"));
  return stack(
    heading("Proposed changes"),
    ...(tab.edited
      ? [el({ kind: "notice", text: "You edited this tab. Accept replaces your text with the proposal; Reject keeps yours.", tone: "warning" })]
      : []),
    text("The tab now", "muted"),
    body(fromUtf8(tab.text)),
    text("Proposed", "muted"),
    body(fromUtf8(proposal)),
    row(button("Accept", "accept"), button("Reject", "reject"), button("Close", "close")),
  );
}

function unwritten(off         )         {
  if (!off) return [text("Not written yet.", "muted")];
  const leads = project !== null && actionable(project)
    ? [row(button("Open Overview settings", `go:project:settings-overview:${project}`))]
    : [];
  return [text("Overview tabs are off for this project.", "muted"), ...leads];
}

function panel(read          , about        )       {
  const tab = read.tabs.find((each) => each.tab === selected) ?? null;
  shown = tab;
  if (tab === null) return el({ kind: "load_error", text: "Couldn't load this tab." });
  if (editing !== null) {
    if (editing.version === null) editing = { ...editing, version: tab.version };
    return editor(tab, editing.draft);
  }
  const own = selected === "quick_info" && about.trim() !== "" ? [heading("About"), body(about)] : [];
  const written = tab.text.length > 0
    ? [body(fromUtf8(tab.text))]
    : unwritten(read.refresh.overview === "off");
  return stack(
    ...own,
    ...(tab.proposal === null ? [] : [proposed(tab, tab.proposal)]),
    ...(tab.proposal !== null && reviewing ? [] : written),
  );
}

function queue(read          , roadmapWaits         )         {
  const tabs = TABS.filter((each) => read.tabs.some((tab) => tab.tab === each.id && tab.proposal !== null));
  const line = (label        , id        ) =>
    listRow("file-text", row(text(`${label} has a proposed change.`), button(`Review ${label}`, `waiting:${id}`)));
  const lines = [...tabs.map((each) => line(each.label, each.id)), ...(roadmapWaits ? [line("Roadmap", "roadmap")] : [])];
  return lines.length === 0 ? [] : [stack(heading("Proposals waiting for you"), list(...lines))];
}

function refused(what        , result                 )       {
  const code = result.ok ? "" : ` (${clean(codeOf(result.refusal))})`;
  return el({ kind: "load_error", text: `Couldn't load ${what}.${code}` });
}

async function overviewPage(host      , id        , desktop         , kept         )                {
  if (id !== project) {
    project = id;
    selected = kept === "readme" ? kept : TABS.find((each) => each.id === kept)?.id ?? "quick_info";
    editing = null;
    reviewing = false;
    note = "";
  }
  const read = await overview(host, id);
  const fields = await setup(host, id);
  const plan = await roadmapSection(host, id);
  const current = TABS.find((each) => each.id === selected)?.label ?? "README";
  const file = selected === "readme" ? await readmePanel(host, id) : null;
  if (file !== null || !read.ok) shown = null;
  const main = file?.tree ?? (read.ok ? panel(read.value, fields.ok ? fields.value.about : "") : refused("the Overview tabs", read));
  const column = stack(
    heading("Overview"),
    tabs(),
    ...(read.ok ? queue(read.value, plan.waiting) : []),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    el({ kind: "card" }, row(heading(current), ...(shown === null || editing !== null ? [] : [button("Edit", "edit")])), main),
    ...(read.ok ? await commandsSection(host, id, selected, desktop) : []),
    await activityCard(host, id),
    plan.tree,
    await usageCard(host, id),
    ...(read.ok && fields.ok && file?.ok !== false ? [] : [button("Try again", "retry")]),
  );
  const beside = fields.ok ? factsCard(id, fields.value) : refused("project details", fields);
  return el({ kind: "split", direction: "row", ratio: MAIN_SHARE }, column, beside);
}

async function settle(result                          )                         {
  const done = await result;
  if (done.ok) return null;
  const code = codeOf(done.refusal);
  note = failure(code);
  return code;
}

async function overviewAct(host      , id        , inputs                                    )                {
  if (id === "waiting:roadmap") return roadmapAct(host, "roadmap:review");
  if (id.startsWith("roadmap:")) return roadmapAct(host, id);
  if (id.startsWith("activity:")) return activityAct(id, inputs);
  note = "";
  if (id.startsWith("waiting:")) {
    selected = TABS.find((each) => each.id === id.slice("waiting:".length))?.id ?? selected;
    editing = null;
    reviewing = true;
    return;
  }
  if (id === "tab") {
    const wanted = inputs.tab;
    selected = wanted === "readme" ? wanted : (TABS.find((each) => each.id === wanted)?.id ?? selected);
    editing = null;
    reviewing = false;
    return;
  }
  if (id === "cancel") editing = null;
  if (id === "review") reviewing = true;
  if (id === "close") reviewing = false;
  if (project === null || shown === null) return;
  const tab = shown;
  if (id === "edit") editing = { tab: tab.tab, version: tab.version, draft: null };
  if (id === "save" && editing !== null && editing.version !== null) {
    const typed = inputs[`body-${editing.tab}`] ?? "";
    const code = await settle(overviewSave(host, project, editing.tab, utf8(typed), editing.version));
    if (code === null) editing = null;
    else editing = { tab: editing.tab, version: code === "overview_tab_changed" ? null : editing.version, draft: typed };
  }
  if (id === "accept" && tab.proposal !== null) {
    if (await settle(overviewAccept(host, project, tab.tab, tab.version, tab.proposal_version)) === null) reviewing = false;
  }
  if (id === "reject" && tab.proposal !== null) {
    if (await settle(overviewReject(host, project, tab.tab)) === null) reviewing = false;
  }
}
return { pickedTab, overviewPage, overviewAct };
})();

const __m18 = (() => {
const { actionable, button, row, stack, text } = __m0;
const SECTIONS                                         = [
  ["settings", "General"], ["settings-overview", "Overview"], ["settings-pool", "Pool"], ["settings-mcp", "MCP servers"], ["settings-skills", "Skills and hooks"],
  ["settings-memory", "Memory"],
  ["settings-access", "Agent access"], ["settings-sandbox", "Sandbox"], ["settings-github", "GitHub"], ["settings-remove", "Remove project"],
];

function underSections(input                                        , tab        , drawn      )       {
  const { client, target } = input;
  if (client !== "tui" || target.kind !== "project" || !actionable(target.id)) return drawn;
  const ways = SECTIONS.map(([each, label]) => each === tab ? text(label, "accent") : button(label, `go:project:${each}:${target.id}`));
  return stack(stack(row(...ways.slice(0, 5)), row(...ways.slice(5))), drawn);
}
return { underSections };
})();

const __m19 = (() => {
const ELSEWHERE = "This changed elsewhere, so your pick wasn't saved. What's saved now is shown.";

const UNWRITTEN = "Your pick wasn't saved because CrazyAgent couldn't write it.";

function picks() {
  const saved = new Map                ();
  return {
    drawn(key        , stored        )       {
      if (saved.get(key) !== stored) saved.delete(key);
    },
    older(key        , seen                    , stored        )          {
      return seen !== stored && saved.get(key) !== stored;
    },
    wrote(key        , value        )       {
      saved.set(key, value);
    },
  };
}
return { ELSEWHERE, UNWRITTEN, picks };
})();

const __m20 = (() => {
const { get, save } = __m4;
const { el, text } = __m0;
const { ELSEWHERE, UNWRITTEN, picks } = __m19;
const { codeOf, declined, HIDDEN_SAVE_REFUSALS, titled } = __m8;
const FILES                                                                                       = [
  { value: "allow_all", label: "Allow all changes", means: "The editor, its terminals and its tasks may edit, delete and rename files in agent folders." },
  { value: "no_delete_or_rename", label: "No delete or rename", means: "Files in agent folders can be edited, with Edit anyway too, but not deleted or renamed. Tools that delete as they go fail there." },
  { value: "read_only", label: "Read only", means: "Nothing in the editor may write in agent folders, and Edit anyway is refused." },
];
const FULL = "Full access runs the editor without a sandbox, so this choice doesn't apply.";
const HOOKS_HELP = "On, a commit made in the editor runs the scripts the project has as git hooks. Off, it runs none.";
const RESTART = "A change closes this project's open editor. It takes effect when you open it again.";
const WAITS = "Save or undo your change above first. Then you can change what the editor may do.";
const UNSAVED = { access: "sandboxed", toolchains: [] };

let note = "";
let saved = false;
const made = picks();

const policyOf = (held              )         => (held.policy === null ? UNSAVED : JSON.parse(held.policy))          ;
const filesOf = (policy        )        => FILES.find((each) => each.value === policy.ide_agent_files)?.value ?? "allow_all";
const hooksOf = (policy        )         => String(policy.ide_git_hooks === true);

function editorChoices(held              , waiting         )         {
  if (waiting) return [titled("IDE", false), text(WAITS, "muted")];
  const policy = policyOf(held);
  const [files, hooks] = [filesOf(policy), hooksOf(policy)];
  made.drawn("files", files);
  made.drawn("hooks", hooks);
  const selected = FILES.findIndex((each) => each.value === files);
  return [
    titled("IDE", saved),
    el({
      kind: "segmented", id: "editor-files", label: "IDE changes in agent folders", choices: FILES.map(({ value, label }) => ({ value, label })),
      selected, change: { id: `editor:files:${files}`, inputs: ["editor-files"] },
    }),
    text(policy.access === "full" ? FULL : FILES[selected].means, "muted"),
    el({
      kind: "switch", id: "editor-hooks", label: "IDE git runs the project's hooks", on: hooks === "true",
      change: { id: `editor:hooks:${hooks}`, inputs: ["editor-hooks"] },
    }),
    text(HOOKS_HELP, "muted"),
    text(RESTART, "muted"),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
  ];
}

async function store(host      , project        , which                   , seen                    , wanted        )                  {
  const held = await get(host, project);
  if (!held.ok) return UNWRITTEN;
  const policy = policyOf(held.value);
  const now = which === "files" ? filesOf(policy) : hooksOf(policy);
  if (wanted === now) return "";
  if (made.older(which, seen, now)) return ELSEWHERE;
  const next = which === "files" ? { ide_agent_files: wanted } : { ide_git_hooks: wanted === "true" };
  const { read_paths, hidden_paths, version } = held.value;
  const done = await save(host, project, JSON.stringify({ ...policy, ...next }), read_paths, hidden_paths, version);
  if (!done.ok) return declined(codeOf(done.refusal)) ? "" : HIDDEN_SAVE_REFUSALS[codeOf(done.refusal)] ?? UNWRITTEN;
  made.wrote(which, wanted);
  saved = true;
  return "";
}

async function editorAct(
  host      ,
  project        ,
  id        ,
  inputs                                    ,
  waiting         ,
)                   {
  const [own, which, seen] = id.split(":");
  note = "";
  saved = false;
  if (own !== "editor") return false;
  const wanted = inputs[`editor-${which}`];
  const offered = which === "files" ? FILES.some((each) => each.value === wanted) : which === "hooks" && ["true", "false"].includes(wanted);
  if (offered && !waiting) note = await store(host, project, which                     , seen, wanted);
  return true;
}
return { editorChoices, editorAct };
})();

const __m21 = (() => {
const { choices, get, save, saveFullAccess } = __m4;
const { button, clean, el, heading, row, stack, text } = __m0;
const { codeOf, declined, HIDDEN_SAVE_REFUSALS, option, titled, unread } = __m8;
const { editorAct, editorChoices } = __m20;
const FULL_ACCESS_WARNING = "Agents run with your user's permissions: they can read your keys and change any file. Processes an agent starts outside its terminal can keep running after it stops. They can also act as you in CrazyAgent, such as asking or answering questions in another agent's name.";
const CHANGED = "Agent access changed since you opened it. The page now shows the saved access; make your change again.";

const LEVELS                   = [
  { value: "sandboxed", label: "Sandboxed", means: "Edits only its own worktree and makes no git commits. Your keys and other folders stay out of reach." },
  { value: "own_branch", label: "Own branch", means: "Full git on its own branch in its own git folder. Its work reaches your branch only when you Accept." },
  { value: "full", label: "Full access", means: "Agents run with your user's permissions: they can read your keys and change any file." },
];
const NETWORKS                   = [
  { value: "open", label: "Open", means: "Public web addresses on any port, for programs that use the proxy CrazyAgent sets." },
  { value: "https", label: "Port 443 only", means: "Public web addresses on port 443, for programs that use the proxy CrazyAgent sets." },
  { value: "none", label: "None", means: "Only the model the agent runs on." },
];
const CACHES                   = [
  { value: "shared", label: "Shared by agents with the same access", means: "Only agents with the same account, access settings, folders and tool servers share downloads, but one can change what another installs." },
  { value: "per_agent", label: "One per agent", means: "No agent sees what another downloaded, but each downloads its own packages." },
];

const HOME_CACHES                   = [
  { value: "keep", label: "Keep", means: "An agent keeps its .cache and npm cache from start to start, even when a run on another account or with less access filled them, so tools download less." },
  { value: "clear_when_raised", label: "Clear when access is raised", means: "An agent loses its .cache and npm cache when it starts with more access than a run that filled them, so nothing a narrower run left there reaches a wider one. What it left on another account waits until it runs on that account again." },
  { value: "clear_every_launch", label: "Clear every launch", means: "An agent loses its .cache and npm cache at every start; tools download what they need again." },
];

let shown               = null;
let draft                                                                                                       = null;
let note                                                           = null;
let saved               = null;

const offered = (read               )                   =>
  LEVELS.filter((level) => read.levels.some((each) => each.id === level.value && each.unavailable === ""));

const usage = (tool              )         => {
  if (tool.used) return tool.installed ? "Used by this project." : "Used by this project, not found in your home folder.";
  return tool.installed ? "Installed, not used by this project." : "Not found.";
};

const stored = (read               )         => ({
  access: read.access,
  network: read.network,
  allowed: new Set(read.toolchains.filter((each) => each.allowed).map((each) => each.id)),
  cache: read.tool_cache,
  homeCaches: read.home_caches,
});

const same = (a        , b        )          =>
  a.access === b.access && a.network === b.network && a.cache === b.cache && a.homeCaches === b.homeCaches && a.allowed.size === b.allowed.size && [...a.allowed].every((id) => b.allowed.has(id));

const cards = (group       , list                  , value        )         =>
  list.map((each) => option(each.label, each.means, each.value === value, `${group}:${each.value}`));

const saving = (group       )         => [
  ...(note?.group !== group ? [] : [el({ kind: "notice", text: note.words, tone: "warning" })]),
  ...(draft?.group !== group ? [] : [row(
    button("Save agent access", "access-save", [], { look: "primary" }),
    button("Undo", "access-undo"),
    text("Not saved yet.", "muted"),
  )]),
];

function toolchains(rows                         , allowed                     )         {
  if (rows.length === 0) return [];
  return [
    titled("Toolchains", saved === "toolchains"),
    el({ kind: "card" }, ...rows.map((each) => row(
      el({
        kind: "switch", id: `toolchain-${each.id}`, label: clean(each.label), on: allowed.has(each.id),
        change: { id: `toolchain:${each.id}`, inputs: [`toolchain-${each.id}`] },
      }),
      text(usage(each), "muted"),
    ))),
  ];
}

function toolCache(read               , picked        )         {
  const title = titled("Tool cache for uv and pnpm", saved === "tool_cache");
  if (read.tool_cache_unavailable !== "") return [title, text(clean(read.tool_cache_unavailable), "muted")];
  return [
    title,
    text(picked.access === "full"
      ? "Full access runs agents without a sandbox, so their tools use their own caches."
      : "When an agent's account, access settings, folders or tool servers change, its tools may download packages again.", "muted"),
    ...cards("tool_cache", CACHES, picked.cache),
  ];
}

function homeCaches(read               , picked        )         {
  const title = titled("Tool caches in agent homes", saved === "home_caches");
  if (read.home_caches_unavailable !== "") return [title, text(clean(read.home_caches_unavailable), "muted")];
  return [
    title,
    ...HOME_CACHES.map((each) => option(each.label, each.value === picked.homeCaches ? each.means : "", each.value === picked.homeCaches, `home_caches:${each.value}`)),
    el(
      { kind: "fold", title: "More about these caches", open: false },
      text("A new choice counts from an agent's next start. If CrazyAgent stops unexpectedly, running agents lose these caches. Caches kept elsewhere, such as pip, Go and Homebrew, are cleared at every start.", "muted"),
    ),
  ];
}

async function accessSection(host      , project        )                {
  shown = null;
  const held = await get(host, project);
  if (!held.ok) return stack(heading("Agent access"), ...unread("agent access", held.refusal));
  const read = await choices(host, project);
  if (!read.ok) return stack(heading("Agent access"), ...unread("the access level", read.refusal));
  shown = { held: held.value, read: read.value };
  if (draft !== null && draft.version !== held.value.version) {
    note = { group: draft.group, words: CHANGED };
    draft = null;
  }
  const levels = offered(read.value);
  const picked = draft?.picked ?? stored(read.value);
  const full = picked.access === "full";
  const unoffered = read.value.levels.filter((each) => each.unavailable !== "");
  const stale = levels.every((each) => each.value !== read.value.access);
  return stack(
    titled("Agent access", saved === "access"),
    ...(stale ? [el({ kind: "notice", text: "The saved access level can't run here, so agents don't start. Pick another and save.", tone: "warning" })] : []),
    ...cards("access", levels, picked.access),
    ...unoffered.map((each) => text(clean(each.unavailable), "muted")),
    ...(full ? [el({ kind: "notice", text: FULL_ACCESS_WARNING, tone: "warning" })] : []),
    ...saving("access"),
    titled("Network", saved === "network"),
    text(full
      ? "Full access runs agents without a sandbox, so this choice and the Sandbox folders don't apply."
      : "Your computer, your local network and cloud metadata addresses stay closed.", "muted"),
    ...cards("network", NETWORKS, picked.network),
    ...saving("network"),
    ...toolchains(read.value.toolchains, picked.allowed),
    ...saving("toolchains"),
    ...toolCache(read.value, picked),
    ...saving("tool_cache"),
    ...homeCaches(read.value, picked),
    ...saving("home_caches"),
    el(
      { kind: "fold", title: "What a change does to running agents", open: false },
      text("A change reaches each agent and shell when it next starts.", "muted"),
      text("Lowering the level, narrowing the network or turning a toolchain off stops the agents and shells running with more. Choosing one tool cache per agent stops the agents that share one. An agent with its own branch can't restart once the project is Sandboxed.", "muted"),
    ),
    ...(full || levels.every((each) => each.value !== "full") ? [] : [el(
      { kind: "fold", title: "What Full access allows", open: false },
      text(FULL_ACCESS_WARNING, "muted"),
    )]),
    ...editorChoices(held.value, draft !== null),
  );
}

function composed({ held, read }       , picked        )         {
  const before = (held.policy === null ? {} : JSON.parse(held.policy))          ;
  const changed = read.toolchains
    .filter((each) => picked.allowed.has(each.id) !== each.allowed)
    .map((each) => ({ toolchain: each.id, allowed: !each.allowed }));
  const kept = (before.toolchains ?? []).filter((each) => changed.every((next) => next.toolchain !== each.toolchain));
  const cache = before.tool_cache !== undefined || picked.cache !== read.tool_cache ? { tool_cache: picked.cache } : {};
  const home = before.home_caches !== undefined || picked.homeCaches !== read.home_caches ? { home_caches: picked.homeCaches } : {};
  return JSON.stringify({ ...before, access: picked.access, network: picked.network, toolchains: [...kept, ...changed], ...cache, ...home });
}

function change({ held, read }       , group       , next                 )       {
  const picked = { ...(draft?.picked ?? stored(read)), ...next };
  draft = same(picked, stored(read)) ? null : { picked, version: held.version, group };
}

function pick(at       , group                    , value        , inputs                                    )       {
  if (group === "access" && offered(at.read).some((each) => each.value === value)) change(at, "access", { access: value });
  if (group === "network" && NETWORKS.some((each) => each.value === value)) change(at, "network", { network: value });
  if (group === "tool_cache" && at.read.tool_cache_unavailable === "" && CACHES.some((each) => each.value === value)) change(at, "tool_cache", { cache: value });
  if (group === "home_caches" && at.read.home_caches_unavailable === "" && HOME_CACHES.some((each) => each.value === value)) change(at, "home_caches", { homeCaches: value });
  if (group !== "toolchain" || at.read.toolchains.every((each) => each.id !== value)) return;
  const allowed = new Set((draft?.picked ?? stored(at.read)).allowed);
  if (inputs[`toolchain-${value}`] === "true") allowed.add(value);
  else allowed.delete(value);
  change(at, "toolchains", { allowed });
}

async function commit(host      , project        , at       , picked        , group       )                {
  const { held, read } = at;
  const policy = composed(at, picked);
  const raised = picked.access === "full" && read.access !== "full";
  const done = raised
    ? await saveFullAccess(host, FULL_ACCESS_WARNING, project, policy, held.read_paths, held.hidden_paths, held.version)
    : await save(host, project, policy, held.read_paths, held.hidden_paths, held.version);
  if (done.ok) {
    draft = null;
    saved = group;
    return;
  }
  const code = codeOf(done.refusal);
  if (declined(code)) return;
  if (code === "stale_revision") draft = null;
  const words = code === "sandbox_full_unavailable_windows"
    ? "Full access isn't available on Windows in this version."
    : code === "stale_revision" ? CHANGED : HIDDEN_SAVE_REFUSALS[code] ?? `The access wasn't saved (${clean(code)}).`;
  note = { group, words };
}

async function accessAct(host      , project        , id        , inputs                                    )                {
  if (shown === null) return;
  note = null;
  saved = null;
  if (await editorAct(host, project, id, inputs, draft !== null)) return;
  const at = id.indexOf(":");
  if (at > 0) pick(shown, id.slice(0, at), id.slice(at + 1), inputs);
  if (id === "access-undo") draft = null;
  if (id === "access-save" && draft !== null) await commit(host, project, shown, draft.picked, draft.group);
}
return { accessSection, accessAct };
})();

const __m22 = (() => {
const { folderHistory, get, readFolders, save } = __m4;
const { button, clean, el, heading, row, stack, text } = __m0;
const { codeOf, declined, HIDDEN_SAVE_REFUSALS, titled, unread } = __m8;
const LISTS

    = [
  {
    kind: "read", title: "Extra read-only folders", means: "Agents can read these folders and never change them.",
    none: "No extra folders.", add: "Add folder", save: "Save folders",
    changed: "These folders changed since you opened them. The list now shows the saved folders; make your change again.",
  },
  {
    kind: "hidden", title: "Folders agents can't open",
    means: "Folders inside this project that Git doesn't track. Agents that start after you save can't open them, here or in any agent's copy. Agents with Full access still can. An agent may be able to open one by moving a copy that was made, or got the folder, after it started. Files Git once saved from one, even if only staged or stashed, can stay readable in the project's Git data.",
    none: "No hidden folders.", add: "Hide folder", save: "Save hidden folders",
    changed: "These hidden folders changed since you opened them. The list now shows the saved folders; make your change again.",
  },
];

const UNHELD = "Hidden folders work only on macOS and Linux for now.";

const FAILURES                                      = {
  stale_revision: "Agent access changed since you opened it. The page now shows the saved access; make your change again.",
  read_path_not_absolute: "Type the full path of a folder.",
  read_path_missing: "That folder isn't there on this computer.",
  read_path_not_folder: "That path is a file. Add a folder.",
  read_path_holds_home: "Agents can't read your whole home folder. Add a folder inside it.",
  read_path_credentials: "That folder holds or sits in a place for keys or sign-ins, such as .ssh or .aws, so agents can never read it.",
  read_path_engine_data: "That folder holds CrazyAgent's own data, so agents can never read it.",
  read_path_refused: "Each folder must be one plain path of up to 1024 characters, without quotes or backslashes.",
  read_path_owner_unknown: "CrazyAgent couldn't find your home folder, so it can't check that path.",
  read_paths_too_many: "A project can share at most 8 extra folders.",
  hidden_path_not_absolute: "Type the full path of a folder.",
  hidden_path_missing: "That folder isn't there. Pick a folder that exists.",
  hidden_path_not_folder: "That path isn't a folder. Pick a folder.",
  hidden_path_outside_project: "A hidden folder must be inside the project. Pick a folder within it.",
  hidden_path_not_plain: "Each folder must be one plain path of up to 1024 characters, without quotes or backslashes.",
  hidden_path_tracked: "Git tracks files in that folder. Pick a folder Git ignores.",
  hidden_path_unchecked: "CrazyAgent couldn't check that folder against Git. Try again.",
  hidden_path_name_unchecked: "A folder path with non-English letters or symbols can't be checked against Git on this system yet. Pick another.",
  hidden_paths_need_macos: "Hidden folders work only on macOS and Linux for now. Remove them all and save.",
  ...HIDDEN_SAVE_REFUSALS,
  hidden_paths_too_many: "A project can hide at most 8 folders. Remove one and save again.",
};

const LEFT_OUT = "Left out, agents can't read this folder:";

const READS                                                   = {
  whole: null,
  listed: null,
  unlisted: "Agents can open its files by name but can't list it, because it holds a place for keys or sign-ins.",
  too_many: `${LEFT_OUT} it holds more than 32,768 files and folders. Add a smaller folder inside it.`,
  too_deep: `${LEFT_OUT} it holds folders more than 64 levels down. Add a folder inside it.`,
  unreadable: `${LEFT_OUT} CrazyAgent couldn't open it.`,
  needs_landlock: `${LEFT_OUT} Landlock, the part of Linux needed to open one folder safely, is missing or turned off. It needs Linux 6.7 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer.`,
  missing: `${LEFT_OUT} it isn't there any more.`,
  not_folder: `${LEFT_OUT} it is no longer a folder.`,
  credentials: `${LEFT_OUT} it now holds or sits in a place for keys or sign-ins, such as .ssh or .aws.`,
  refused: `${LEFT_OUT} the sandbox no longer allows it.`,
};

const BY_FILE = "Agents read these folders as they were when the agent started: a file added later can be read after its next start. A folder that holds a place for keys or sign-ins can be read but not listed.";

async function readsOf(host      , project        , saved                   )                 {
  if (saved.length === 0) return { of: new Map(), unchecked: null };
  const told = await readFolders(host, project);
  return told.ok
    ? { of: new Map(told.value.map(({ path, read }) => [path, read])), unchecked: null }
    : { of: new Map(), unchecked: codeOf(told.refusal) };
}

function readNotes({ of, unchecked }       )         {
  if (unchecked !== null) {
    return [text(`CrazyAgent couldn't check whether agents can read these folders (${clean(unchecked)}).`, "muted")];
  }
  const byFile = [...of.values()].some((read) => read === "listed" || read === "unlisted");
  return byFile ? [text(BY_FILE, "muted")] : [];
}

let shown                      = null;
let drafts                             = {};
let tracked                                      = new Map();
let typed = 0;
let notes                              = {};
let saved = false;

const stored = (held              , kind      )                    =>
  kind === "read" ? held.read_paths : held.hidden_paths;

const same = (a                   , b                   )          =>
  a.length === b.length && a.every((value, at) => value === b[at]);

function inHistory(path        )                {
  const known = tracked.get(path);
  if (known === undefined) return null;
  if (known === false) {
    return `CrazyAgent found no commit that holds files from ${clean(path)}. Files that Git has staged or stashed from it may still be readable.`;
  }
  return known
    ? `Git tracked files in ${clean(path)} before. Agents can still read those files in the project's Git history. Replace any key that was in them.`
    : `CrazyAgent couldn't tell whether Git ever tracked files in ${clean(path)}. If it did, agents can still read them in the project's Git data. Replace any key that was in them.`;
}

function folders(held              , each                        , means        , reads        )       {
  const draft = drafts[each.kind];
  const list = draft?.list ?? stored(held, each.kind);
  const field = `${each.kind}-path.turn${typed}`;
  const note = notes[each.kind];
  const kept = each.kind === "hidden" && draft !== undefined
    ? draft.list.filter((path) => !draft.base.includes(path)).flatMap((path) => inHistory(path) ?? [])
    : [];
  return stack(
    heading(each.title),
    text(means, "muted"),
    el(
      { kind: "card" },
      ...(list.length === 0 ? [text(each.none, "muted")] : list.flatMap((path, at) => {
        const read = reads?.of.get(path);
        const said = read === undefined ? null : READS[read];
        return [
          row(text(clean(path)), button("Remove", `${each.kind}-remove:${at}`)),
          ...(said === null ? [] : [text(said, read === "unlisted" ? "muted" : "warning")]),
        ];
      })),
      ...(reads === undefined ? [] : readNotes(reads)),
      el({ kind: "field", id: field, label: "Folder path", value: "", multiline: false }),
      row(button(each.add, `${each.kind}-add`, [field])),
    ),
    ...kept.map((line) => el({ kind: "notice", text: line, tone: "warning" })),
    ...(note === undefined ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    ...(draft === undefined ? [] : [row(
      button(each.save, `${each.kind}-save`, [], { look: "primary" }),
      button("Undo", `${each.kind}-undo`),
      text("Not saved yet.", "muted"),
    )]),
  );
}

async function foldersSection(host      , project        )                {
  const read = await get(host, project);
  if (!read.ok) {
    shown = null;
    return stack(heading("Sandbox"), ...unread("agent access", read.refusal));
  }
  shown = read.value;
  for (const each of LISTS) {
    const draft = drafts[each.kind];
    if (draft !== undefined && !same(draft.base, stored(read.value, each.kind))) {
      delete drafts[each.kind];
      notes[each.kind] = each.changed;
    }
  }
  return stack(
    titled("Sandbox", saved),
    folders(read.value, LISTS[0] , LISTS[0] .means, await readsOf(host, project, read.value.read_paths)),
    folders(read.value, LISTS[1] , read.value.hidden_unheld ? UNHELD : LISTS[1] .means),
  );
}

function change(held              , kind      , list                   )       {
  const base = drafts[kind]?.base ?? stored(held, kind);
  if (same(base, list)) delete drafts[kind];
  else drafts[kind] = { base, list };
}

async function look(host      , project        , path        )                {
  const asked = await folderHistory(host, project, path);
  if (!asked.ok && codeOf(asked.refusal).startsWith("hidden_path")) return;
  tracked = new Map(tracked).set(path, asked.ok ? asked.value : null);
}

async function commit(host      , project        , held              , kind      )                {
  const draft = drafts[kind];
  if (draft === undefined) return;
  const done = await save(
    host,
    project,
    held.policy,
    kind === "read" ? draft.list : held.read_paths,
    kind === "hidden" ? draft.list : held.hidden_paths,
    held.version,
  );
  if (done.ok) {
    delete drafts[kind];
    saved = true;
    return;
  }
  const code = codeOf(done.refusal);
  if (declined(code)) return;
  if (code === "stale_revision") drafts = {};
  notes[kind] = FAILURES[code] ?? `The folders weren't saved (${clean(code)}).`;
}

async function foldersAct(host      , project        , id        , inputs                                    )                {
  const kind              = id.startsWith("read-") ? "read" : id.startsWith("hidden-") ? "hidden" : null;
  if (kind === null || shown === null) return;
  notes = {};
  saved = false;
  const list = drafts[kind]?.list ?? stored(shown, kind);
  if (id === `${kind}-add`) {
    const path = (inputs[`${kind}-path.turn${typed}`] ?? "").trim();
    if (path === "") notes[kind] = "Type the full path of a folder.";
    else if (list.includes(path)) notes[kind] = "That folder is already in the list.";
    else {
      if (kind === "hidden") await look(host, project, path);
      change(shown, kind, [...(drafts[kind]?.list ?? stored(shown, kind)), path]);
      typed += 1;
    }
  }
  if (id.startsWith(`${kind}-remove:`)) {
    const at = Number(id.slice(`${kind}-remove:`.length));
    change(shown, kind, list.filter((_, index) => index !== at));
  }
  if (id === `${kind}-undo`) delete drafts[kind];
  if (id === `${kind}-save`) await commit(host, project, shown, kind);
}
return { foldersSection, foldersAct };
})();

const __m23 = (() => {
const { button, el, stack, text } = __m0;
const WORDS                                      = {
  project_files_no_git: "Files can be found once the project has a first commit.",
  project_files_unavailable: "Files can't be listed in this project.",
  project_files_query_invalid: "Type a shorter search on one line.",
  hidden_path_missing: "A hidden folder of this project is gone. Fix the list in the project's settings.",
  hidden_path_not_absolute: "A hidden folder of this project can't be used. Fix the list in the project's settings.",
  hidden_path_name_unchecked: "A hidden folder with non-English letters or symbols can't be checked against Git on this system yet. Fix the list in the project's settings.",
  hidden_path_not_folder: "A hidden folder of this project is no longer a folder. Fix the list in the project's settings.",
  hidden_path_unchecked: "CrazyAgent couldn't check this project's hidden folders against Git, so the agent didn't start. Try again.",
  hidden_paths_too_many: "This project hides more than 8 folders. Fix the list in the project's settings.",
  hidden_path_not_plain: "A hidden folder of this project can't be used. Fix the list in the project's settings.",
  hidden_path_outside_project: "A hidden folder is outside this project. Fix the list in the project's settings.",
  hidden_path_profile_refused: "The sandbox couldn't load the rules for this project's hidden folders, so the agent didn't start. Hide fewer folders, or shorter paths, in the project's settings.",
  hidden_path_tracked: "A hidden folder holds files git tracks. Fix the list in the project's settings.",
  project_files_unreadable: "The project's files couldn't be read. Try again.",
  agents_project_not_a_repo: "This project isn't a git repository yet, so agents have nothing to work on.",
  agents_project_no_commit: "This project has no commit yet, so agents have nothing to work on.",
  agent_access_lowered: "This agent has its own branch, and the project is now Sandboxed. Raise the access level or start a new agent.",
  agent_access_unavailable: "The saved access level can't run on this computer. Pick another under Agent access in the project's Settings.",
  agent_policy_invalid: "The project's saved access can't be read. Save it again under Agent access in the project's Settings.",
  agents_graph_write_failed: "Your choice couldn't be saved. Check that the disk has room, then try again.",
  agents_landing_branch_invalid: "Choose a branch your project has, not an agent's own.",
  agents_landing_branch_gone: "The branch set under Land on is no longer there. Choose another in the project's Settings.",
  agents_merge_needs_shared_history: "A merge commit would bring in commits that branch doesn't have. Choose Squash in the project's Settings.",
  agents_target_checked_out_elsewhere: "That branch is checked out in another folder, so it wasn't moved.",
  agents_own_branch_failed: "The agent's own branch couldn't be set up.",
  agents_stop_unconfirmed:
    "The app stopped this but can't tell whether everything it started has ended, so a program it started may still be running. Restart this computer to end it for sure.",
  agents_start_unconfirmed:
    "This didn't start, and the app can't tell whether everything it started on the way has ended, so a program it started may still be running. Restart this computer to end it for sure, then try again.",
  agents_graph_copy_stays:
    "The agent's copy of the code graph couldn't be removed and may list a folder that's now hidden, so the agent didn't start. Delete the graphify-out folder in the agent's copy, then start the agent again.",
  agents_copy_end_unknown:
    "The app can't tell whether everything that could change this agent's copy has ended, even after a restart of this computer, so the agent didn't start at Full access. Start a new agent.",
  agents_copy_nested_repository:
    "This agent's copy has another Git repository inside it, whose settings could run programs at Full access, so the agent didn't start. Remove that repository from the copy, or start a new agent.",
  agents_copy_runs_programs:
    "This agent's copy is in the middle of a rebase or cherry-pick that could run programs at Full access, so the agent didn't start. Finish it at the project's earlier access level, or start a new agent.",
  agents_copy_still_written:
    "The app can't tell whether everything this agent started before has ended, so the agent didn't start at Full access. Restart this computer, or start a new agent.",
  agents_copy_terminal_open:
    "A terminal of this project, in the app or in the project's editor, runs below Full access, so the agent didn't start at Full access. Close the project's terminals and the editor's, then try again.",
  agents_copy_terminal_unended:
    "The app can't tell whether everything a closed terminal of this project started has ended, so the agent didn't start at Full access. Restart this computer, then try again.",
  agents_start_took_long: "Checking this agent's copy took too long, so the agent didn't start and the copy is as it was. Close other programs that are using the disk, then start it again. If this keeps happening, set the project back to its earlier access level, or start a new agent.",
  agents_copy_unsafe:
    "This agent's copy has Git files the app can't make safe for Full access, so the agent didn't start. Set the project back to its earlier access level, or start a new agent.",
  agents_proxy_unavailable: "The agent's network couldn't be set up, so it didn't start.",
  agents_places_closed:
    "Agents can't start: the administrator step wasn't done on this computer, or part of it is missing. Run the CrazyAgent installer again and choose Yes when it asks. The rest of CrazyAgent works without it.",
  agents_network_unavailable: "Agents can't run with a network choice on this computer yet.",
  agents_project_no_pool: "This project has no account pool, so agents and their terminals can't start. Make a pool with your account, then pick it in the project's Settings.",
  agents_no_account: "No account in this project's pool is signed in for this harness. Check the pool's accounts.",
  agents_account_choice_refused: "The project's pool couldn't be read, so the agent didn't start. Try again.",
  agents_sign_in_missing: "The account is signed out. Sign it in again under Settings, Accounts.",
  agents_sign_in_expired: "The account's sign-in has expired. Sign it in again under Settings, Accounts.",
  agents_account_key_missing: "This account has no saved key. Add it again on Models.",
  agents_account_key_refused: "The saved key can't be sent to this account's address. Add the account again.",
  agents_key_relay_unavailable: "A saved key can't be used on this computer right now, so the agent didn't start.",
  agents_account_key_unserved: "Agents can't run on this account with this tool.",
  agents_endpoint_refused: "The model's address isn't one an agent may reach.",
  agents_repository_changed: "The files changed since you were asked. Check the list and confirm again.",
  agents_repository_exists: "This project already has a repository with a commit.",
  agents_repository_failed: "The repository couldn't be made.",
  agents_repository_name_unsupported: "A file name in this folder has a line break or isn't text. Rename it and try again.",
  agents_repository_too_many_files: "This folder holds too many files for a first commit. Add them to .gitignore and try again.",
  agents_harness_unserved: "This build can't run that harness yet.",
  agents_running_full: "Too many agents are running. Stop one and try again.",
  exec_runs_full: "Too many programs are running or kept at once, so nothing started. Accept or discard an agent that ended, or stop one, then try again.",
  agents_project_trashing: "This project's folder is on its way to the Trash, so nothing was started or changed. Try again in a minute.",
  agents_terminal_unserved: "This build can't start an agent in a terminal yet.",
  agents_task_invalid: "Write what the agent should do, in 8 KB or less.",
  agents_message_invalid: "Write a message of 8 KB or less.",
  agents_commit_message_invalid: "Write a commit message of 8 KB or less.",
  agents_cleanup_days_invalid: "Enter a whole number of days from 1 to 365.",
  agents_program_unreadable: "The harness program couldn't be read. Check it in Settings, Harnesses.",
  sandbox_full_unavailable_windows: "Full access isn't available on Windows in this version.",
  exec_launch_taken: "CrazyAgent couldn't start a program it needs for this, so it stopped. Files it had moved were put back, or the project's Activity says where they are. Check what the page shows and try again. If this stays, check that the disk has room, then restart CrazyAgent.",
  exec_program_missing: "Install Claude Code or Codex to start agents.",
  exec_program_replaceable:
    "Someone else who uses this computer could replace the program that was found, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  exec_program_second_name:
    "The program that was found has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. If you installed it with pnpm, install it again with npm or its own installer. If it is Git, uninstall it, then right-click Git's installer and choose \"Run as administrator\". Then try again.",
  agents_sandbox_refused: "The agent didn't start: the sandbox that limits what agents can reach couldn't be set up. Try again. If this stays, restart this computer, then install CrazyAgent again.",
  exec_wrap_refused: "The agent didn't start: the sandbox that limits what agents can reach couldn't be set up. Try again. If this stays, restart this computer, then install CrazyAgent again.",
  agents_supervisor_off: "Agents didn't start: a check that protects your Git history is turned off. Open Settings, Sandbox, set Linux call supervisor to On, then start the agent again.",
  agents_as_root: "Agents didn't start: CrazyAgent was opened as the administrator (root), where it can't protect your Git history. Close it, then open it from your own account, without sudo.",
  agents_need_landlock: "Agents didn't start: Landlock, the part of Linux that limits what agents can reach, is missing or turned off. It needs Linux 6.2 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer.",
  agents_need_landlock_ports: "Agents didn't start: Landlock, the part of Linux that limits what agents can reach on the network, is missing or turned off. It needs Linux 6.7 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer.",
  agents_supervisor_unavailable: "Agents didn't start: this Linux won't run the part of CrazyAgent that protects your Git history. Install your system's updates and CrazyAgent's newest version, restart this computer, then try again.",
  agents_run_group_unavailable: "Agents didn't start: CrazyAgent couldn't make sure it can stop everything they start. Close it and open it from your desktop's app menu, not from a remote session. If this stays, install the bubblewrap package from your system's software store, then try again.",
  agents_sandbox_helper_missing: "Agents didn't start: a part of CrazyAgent's sandbox is missing, so install CrazyAgent again.",
  linux_sandbox_not_full: "Agents didn't start: this Linux can't hold everything CrazyAgent limits, and your settings say to start none without that. Install your system's updates and the bubblewrap package, or turn off Refuse agents without the full Linux sandbox in Settings, Sandbox.",
  linux_limited_network_off: "Agents didn't start: your settings say to start none with a limited network on Linux. Open Settings, Sandbox and set Linux limited-network sockets to TCP only, then try again.",
  linux_resolver_needs_udp: "The agent didn't start: this agent's program can't look up internet addresses in the one way your settings allow. Install it again with its maker's own installer, or open Settings, Sandbox and set Linux limited-network sockets to TCP ports only, which also lets agents reach other computers.",
  linux_harness_unchecked: "The agent didn't start: CrazyAgent couldn't check the file that starts this agent's program. Install the program again with its maker's own installer, or open Settings, Sandbox and set Linux limited-network sockets to TCP ports only, which also lets agents reach other computers.",
  linux_hidden_needs_namespaces: "Agents didn't start: this project hides folders, which needs the bubblewrap package, and that isn't installed or isn't allowed to run here. Install it from your system's software store and restart this computer, or take the folders off \"Folders agents can't open\" in the project's settings, under Sandbox.",
  linux_hidden_mounted_again: "Agents didn't start: a hidden folder of this project can also be reached at another place on this computer, such as a connected drive. Disconnect that place, or take the folder off \"Folders agents can't open\" in the project's settings, under Sandbox.",
  linux_hidden_mounts_not_private: "Agents didn't start: this Linux can't keep this project's hidden folders out of their sight. Restart this computer and try again. If this stays, take the folders off \"Folders agents can't open\" in the project's settings, under Sandbox.",
  agents_git_supervisor_off: "The Linux call supervisor is off, so CrazyAgent can't keep this project's Git hooks and settings safe while it works there. Nothing was changed. Turn it on in Settings, Sandbox, then try again.",
  agents_git_as_root: "CrazyAgent runs as root, where its Linux call supervisor doesn't start, so it can't change this project's Git safely. Nothing was changed. Start CrazyAgent as your own user, then try again.",
  agents_git_needs_landlock: "This project's Git can't be changed safely: Landlock, the part of Linux needed for that, is missing or turned off. Nothing was changed. It needs Linux 6.7 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer.",
  agents_git_supervisor_unavailable: "This Linux won't run the part of CrazyAgent that protects this project's Git. Nothing was changed. Install your system's updates and CrazyAgent's newest version, restart this computer, then try again.",
  shared_folders_missing: "A folder chosen for agents is no longer in the project folder under that name, so nothing started. Choose the shared folders again.",
  shared_folders_link: "A folder chosen for agents is now a link, so nothing started. Make it a real folder or choose the shared folders again.",
  shared_folders_unlisted: "Git couldn't list the project's local folders, so nothing started. Check the repository, or share all folders read-only.",
  shared_folders_too_many: "This project has too many local files and folders to keep apart, so nothing started. Share all folders read-only, or tidy the project folder.",
  shared_folders_refused: "The sandbox couldn't apply the shared folders choice, so nothing started.",
  shared_folders_need_macos: "Only all folders, read-only, can start on this system. Change the shared folders choice.",
  agents_project_missing: "The project folder is missing.",
  agents_project_unknown: "This project is no longer listed.",
  agents_head_detached: "Your project is not on a branch. Check one out and try again.",
  agents_project_skills_unread: "This project's Codex skill folders can't be read to their end, so CrazyAgent can't keep its skills out. Nothing was started. Check .agents/skills and .codex/skills in the project, then start again.",
  agents_bundle_hook_unplaced: "An approved hook can't run as you approved it, because the app's copy is missing or changed. Nothing was started. Remove that plugin's hooks under Skills and hooks and add them again.",
  agents_hooks_home_unusable: "Your home folder's path has a space or a special character, so hooks can't run from it. Nothing was started. Turn your hooks off under Skills and hooks, then start again.",
  agents_hooks_folder_unsafe: "The folder the app puts hooks in can't be made, or isn't yours alone. Nothing was started. Turn your hooks off under Skills and hooks to start without them.",
  agents_bundle_too_large: "This project gives agents more MCP servers, skills or hooks than one agent can take. Turn some off, then start again.",
  agents_unknown: "That agent is no longer listed.",
  agents_not_running: "That agent is not running.",
  agents_already_closed: "Those changes were already accepted or discarded.",
  agents_still_open: "Accept or discard this agent's changes first.",
  agents_too_many_copies: "This project has more working copies than CrazyAgent can work with, so nothing was started or changed. Remove finished agents' copies you no longer need, and Git worktrees of your own that you no longer use, then try again.",
  agents_leftover_unknown: "That copy is no longer there.",
  agents_merged_other_work: "This agent merged another branch into its work, so nothing was changed. The project's Activity names the merge. If you want that branch's work, merge it into yours first, then accept. If not, ask the agent to make its changes again without it.",
  agents_accept_leaves_files: "Nothing was accepted: in place of a folder in the agent's copy, Git would give your project only a link, and its files and commits would stay behind. The project's Activity names the folder. Ask the agent to move the files to a folder without a .git in it, or to empty the folder if you want only the link, then accept.",
  agents_merges_too_many: "This agent's work has too many commits to check what it merged, so nothing was changed. Ask a new agent to make the changes in fewer commits.",
  agents_merges_unreadable: "The agent's commits couldn't be read to check what it merged, so nothing was changed. Try again. If it stays, copy the files you need out of the agent's copy and start a new agent.",
  agents_nothing_to_accept: "This agent changed nothing.",
  agents_still_running: "Stop the agent first.",
  agents_nothing_to_commit: "You have no uncommitted files.",
  agents_nothing_to_restore: "There is nothing to restore.",
  agents_nothing_to_undo: "There is nothing to undo.",
  agents_accept_conflict: "These changes conflict with your branch. Update from your branch first.",
  agents_update_conflict: "Your branch and the agent's changes conflict. The agent's copy is unchanged.",
  agents_update_unfinished: "Your branch's changes are in the agent's copy, but the agent's own Git branch couldn't be moved. Nothing was lost. Check that nothing still works in that copy, then update again.",
  agents_target_not_checked_out: "Check out the branch these changes go to, then try again.",
  agents_landing_unreadable: "CrazyAgent can't read where you chose to put accepted work, so nothing was changed. Move the file named landing out of the agent-records folder in CrazyAgent's data folder, then choose again.",
  agents_project_left_changed: "The change was stopped, but some of your files could not be put back. The project's Activity says which folder they are in.",
  agents_ignored_files_not_kept: "Nothing was discarded: some files in the agent's copy can't be kept. The Changes page lists them.",
  agents_copy_remove_failed: "The agent's copy could not be deleted. Check that you may change every file in the project's .crazyagent/worktrees folder, then try again.",
  agents_too_many_open_files: "CrazyAgent has too many files open right now, so the agent's copy was not deleted. Try again in a moment. If this stays, restart CrazyAgent.",
  agents_copy_holds_disk: "A disk is mounted inside the agent's copy, so it was not deleted. Eject the disk, then try again.",
  agents_files_set_aside: "The change was stopped and your branch is as it was. Files you saved meanwhile were moved to a folder. The project's Activity says which.",
  agents_your_files_changed: "A file in your project changed at that moment, so the change was stopped and your branch is as it was. Try again.",
  agents_landing_write_failed: "The files couldn't be written, so your project is as it was. Check that the disk has room and that the project's folders can be changed, then try again.",
  agents_landing_unsettled: "An earlier change to this project is neither finished nor undone yet. Check that the project's folders can be changed, then try again.",
  agents_project_folder_unsafe: "The project's folder or its .git folder is missing or was replaced by a link, so nothing was changed.",
  agents_index_locked: "Another git command is using this project. Wait until it ends, then try again.",
  agents_index_lock_taken: "Git's lock on this project was taken away while your files were changing, so the change was stopped and your branch is as it was. Try again.",
  agents_disk_cannot_lock: "This project is on a disk that has no safe way to lock Git's files, so nothing was changed. Move the project to the disk of this computer, then try again.",
  agents_index_left_old: "Your branch was moved, but Git's list of the project's files could not be updated, so git status shows the move backwards. Before you commit, run git reset -- followed by the files the agent changed, in the project's folder. A bare git reset would also unstage your own staged files.",
  agents_new_files_changed: "Something changed the new files before they were put in your project, so the change was stopped and your branch is as it was. Try again.",
  agents_index_write_failed: "Git's list of the project's files couldn't be written. Check that the disk has room, then try again.",
  agents_starting: "This agent is still starting. Stop it, or wait until it runs.",
  agents_start_stopped: "You stopped this agent before it ran.",
  agents_start_lost: "The start ended without an answer. Start the agent again.",
  agents_record_unreadable:
    "The app couldn't read its record of this agent, so it didn't start. Try again.",
  agents_record_write_failed: "The app couldn't save its record. Check that the disk has room, then try again.",
  diff_too_large: "This change names more files than can be read, so it can't be shown or accepted.",
  agents_your_files_in_the_way: "Your files are in the way. Commit them, or move the ones Git ignores out of the folder, then try again.",
  agents_branch_held: "Git couldn't move your branch, so your project is as it was. Another git command may be using it, or the disk may be full. Try again in a moment.",
  agents_branch_moved: "Your branch moved since then, so nothing changed.",
  agents_copy_unreadable: "The agent's copy can't be read right now, so nothing was changed. Check that the project's folder can be opened, then try again.",
  agents_changes_lost: "These changes can no longer be read.",
  agents_changes_reading: "The changes are still being read. Try again in a moment.",
  agents_changes_shown_whole: "These changes can be shown in full. Read them, then accept them.",
  agents_change_took_long: "This took too long, so it was stopped and nothing was accepted, undone, discarded or restored. If the agent was running, it has been stopped. Files it had moved were put back, or the project's Activity says where they are. Close other programs that are using the disk, then try again.",
  agents_changes_moved: "The agent's files changed since you read them. Read the new diff, then accept.",
  agents_changes_moved_after_stop:
    "The agent's files changed since you read them. The agent was stopped and nothing else was changed. Read the new diff, then decide.",
  agents_changes_unchecked:
    "The agent is still writing, or its files take too long to check, so nothing was changed. Stop the agent first, then try again.",
  agents_copy_unread:
    "Git can't read every file in the agent's copy, so nothing was changed. The Changes page names the files and can discard the copy.",
  agents_copy_locked:
    "A Git command is using the agent's copy, so nothing was changed. Try again in a moment. If this stays, stop the agent. If it still stays, restart the computer. The files in the copy are kept.",
  agents_changes_too_large: "These changes are too large to show in full, so they can't be accepted here.",
  agents_after_invalid: "That part of the diff is no longer there.",
  cap_input_too_large: "That text is too long. Use 8 KB or less.",
  capability_needs_owner: "Nothing was done. This needs your confirmation.",
};

const STARTING_WORDS = "The agent is starting. This page changes by itself when it runs.";

const refusedWords = (code        )         => words({ kind: "failed", code });

function words(refusal         )         {
  if (refusal.kind === "plugin_off") return "Agents are turned off in Settings.";
  if (refusal.kind !== "rejected" && refusal.kind !== "failed") return "This screen isn't allowed to do that.";
  return WORDS[refusal.code] ?? `That didn't work (${refusal.code.replace(/[^a-z0-9_]/gu, "").slice(0, 64)}).`;
}

function failed(what        , refusal         )       {
  return stack(el({ kind: "load_error", text: `Couldn't load ${what}.` }), text(words(refusal), "muted"),
    button("Try again", `retry:${what.replaceAll(" ", "-")}`));
}

const leftOutWords = (count        )         => count === 1
  ? "1 file is left out: its name has a quote mark, a line break or a character that does not show, or is too long."
  : `${count} files are left out: their names have a quote mark, a line break or a character that does not show, or are too long.`;
return { STARTING_WORDS, refusedWords, words, failed, leftOutWords };
})();

const __m24 = (() => {
const { graph, saveGraph } = __m2;
const { button, clean, el, heading, row, stack, text } = __m0;
const { words } = __m23;
const { ago } = __m10;
const { titled } = __m8;
const NEXT_COMMIT = "It's tried again after the next commit.";
const LATER = "It's tried again in a while.";

const WHY_NOT                                      = {
  graph_no_commit: "There is no commit to build it from yet.",
  graph_files_unreadable: `The project's committed files couldn't be read. ${NEXT_COMMIT}`,
  graph_project_too_large: `The project has more files than a graph is built from: over 50,000, or over 512 MB. ${NEXT_COMMIT}`,
  graph_took_too_long: `It took longer than 10 minutes, so it was ended. ${NEXT_COMMIT}`,
  graph_needed_too_much_memory: `It needed more than 2 GB of memory, so it was ended. ${NEXT_COMMIT}`,
  graph_build_failed: `Graphify stopped without making a graph. ${NEXT_COMMIT}`,
  graph_not_kept: `It couldn't be saved. Check that the disk has room. ${LATER}`,
  graph_sandbox_refused: `The sandbox it's built in couldn't start. ${LATER}`,
};

const HIDDEN_CHANGED = "The hidden folders changed, so the old graph isn't used. New agents start without one until it's built again.";

let told = { project: "", note: "", saved: false };

const built = (found       )                => found.built_ms === null ? null
  : `${ago(Number(found.built_ms), Date.now()).toLowerCase()}${found.commit === null ? "" : ` from commit ${clean(found.commit.slice(0, 7))}`}`;

function standing(found       )         {
  const when = built(found);
  const until = when === null ? [] : [text(`Until then new agents get the graph built ${when}.`, "muted")];
  const changed = found.reason === "graph_hidden_changed" ? [text(HIDDEN_CHANGED, "muted")] : [];
  switch (found.state) {
    case "off": return [text("Agents work without a graph.", "muted")];
    case "unsupported": return [text("CrazyAgent builds graphs on macOS only for now.", "muted")];
    case "not_installed": return [
      text("Graphify isn't installed, so no graph is built."),
      row(button("Install it in Settings", "go:settings:harnesses")),
    ];
    case "waiting": return changed.length === 0 ? [text("No graph yet. It's built in the background soon.")] : changed;
    case "building": return [text("Building it now."), ...until, ...changed];
    case "ready": return [text(when === null ? "Built." : `Built ${when}.`)];
    default: return [
      el({ kind: "notice", text: `The graph couldn't be built. ${WHY_NOT[found.reason ?? ""] ?? NEXT_COMMIT}`, tone: "warning" }),
      ...(when === null ? [text("New agents start without a graph.", "muted")] : until),
    ];
  }
}

async function graphSection(host      , project        )                {
  const read = await graph(host, project);
  if (!read.ok) {
    return stack(
      heading("Code graph"),
      el({ kind: "load_error", text: `Couldn't load the code graph. ${words(read.refusal)}` }),
      button("Try again", "retry:graph"),
    );
  }
  const { note, saved } = told.project === project ? told : { note: "", saved: false };
  return stack(
    titled("Code graph", saved),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    el({ kind: "card" }, el({
      kind: "switch", id: "graph-on", label: "Build a code graph for agents", on: read.value.state !== "off",
      change: { id: "graph", inputs: ["graph-on"] },
    })),
    text("A map of the code that agents can ask instead of reading every file. It's built on this computer from committed files, without hidden folders.", "muted"),
    ...standing(read.value),
  );
}

async function graphAct(host      , project        , id        , inputs                                    )                {
  told = { project, note: "", saved: false };
  if (id !== "graph") return;
  const done = await saveGraph(host, project, inputs["graph-on"] === "true");
  told = { project, note: done.ok ? "" : words(done.refusal), saved: done.ok };
}
return { graphSection, graphAct };
})();

const __m25 = (() => {
const { landing, saveLanding } = __m2;
const { button, clean, el, heading, row, stack, text } = __m0;
const { words } = __m23;
const { codeOf, declined, option, titled } = __m8;
const MODES                                                                                             = [
  { value: "squash", label: "Squash", means: "Each accepted change set lands as one commit." },
  { value: "merge", label: "Merge commit", means: "Every agent commit stays in your history." },
];

let note = "";
let saved = false;

async function landingSection(host      , project        )                {
  const read = await landing(host, project);
  if (!read.ok) {
    return stack(
      heading("Accepted work"),
      el({ kind: "load_error", text: `Couldn't load where accepted work lands. ${words(read.refusal)}` }),
      button("Try again", "retry:landing"),
    );
  }
  return stack(
    titled("Accepted work", saved),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    ...MODES.map((each) => option(each.label, each.means, each.value === read.value.mode, `landing:${each.value}`)),
    el({ kind: "field", id: "land-on", label: "Land on", value: clean(read.value.branch ?? ""), multiline: false }),
    text("Empty lands on the branch each agent started from. New agents start from a named branch's tip.", "muted"),
    row(button("Save branch", "save-landing", ["land-on"])),
  );
}

async function landingAct(host      , project        , id        , inputs                                    )                {
  note = "";
  saved = false;
  const mode = MODES.find((each) => id === `landing:${each.value}`)?.value;
  if (mode === undefined && id !== "save-landing") return;
  const held = await landing(host, project);
  if (!held.ok) {
    note = words(held.refusal);
    return;
  }
  if (mode === held.value.mode) return;
  const typed = (inputs["land-on"] ?? "").trim();
  const branch = mode === undefined ? (typed === "" ? null : typed) : held.value.branch;
  const done = await saveLanding(host, project, { branch, mode: mode ?? held.value.mode });
  saved = done.ok;
  note = done.ok || declined(codeOf(done.refusal)) ? "" : words(done.refusal);
}
return { landingSection, landingAct };
})();

const __m26 = (() => {
const { saveSetup, setup } = __m5;
const { button, clean, el, heading, row, stack, text } = __m0;
const { PLATFORMS, codeOf, prose, titled, unread } = __m8;
const { graphAct, graphSection } = __m24;
const { landingAct, landingSection } = __m25;
const FAILURES                                      = {
  project_about_invalid: "The description is too long or has characters that can't be saved.",
  tech_stack_too_long: "Pick at most 32 tech stack items.",
  tech_stack_entry_invalid: "Each tech stack item must be unique and at most 64 characters.",
};

let last                                                           = null;

const refusal = (part      )         =>
  (last?.part === part && last.refused !== "" ? [el({ kind: "notice", text: last.refused, tone: "warning" })] : []);
const isSaved = (part      )          => last?.part === part && last.refused === "";

function details(fields             )         {
  return [
    el(
      { kind: "card" },
      titled("About", isSaved("details")),
      ...refusal("details"),
      el({ kind: "field", id: "about", label: "What is it about?", value: prose(fields.about), multiline: true }),
      el({ kind: "field", id: "tech", label: "Tech stack, one item per line", value: prose(fields.tech_stack.join("\n")), multiline: true }),
      row(button("Save changes", "save-setup", ["about", "tech"])),
    ),
    titled("Platforms", isSaved("platforms")),
    ...refusal("platforms"),
    el({ kind: "card" }, ...PLATFORMS.map((each) => el({
      kind: "switch", id: `platform-${each.value}`, label: each.label, on: fields.platforms.includes(each.value),
      change: { id: `platform:${each.value}`, inputs: [`platform-${each.value}`] },
    }))),
  ];
}

async function generalSection(host      , project        )                {
  const read = await setup(host, project);
  return stack(
    ...(read.ok ? details(read.value) : [heading("About"), ...unread("project details", read.refusal)]),
    await landingSection(host, project),
    await graphSection(host, project),
    text(`Project id for support: ${clean(project)}`, "muted"),
  );
}

async function store(host      , project        , part      , change                                             )                {
  const held = await setup(host, project);
  const done = held.ok ? await saveSetup(host, project, { ...held.value, ...change(held.value) }) : held;
  const code = done.ok ? "" : codeOf(done.refusal);
  last = { part, refused: done.ok ? "" : FAILURES[code] ?? `That wasn't saved (${clean(code)}). Try again.` };
}

async function generalAct(host      , project        , id        , inputs                                    )                {
  last = null;
  if (id === "save-setup") {
    await store(host, project, "details", (held) => ({
      about: inputs.about ?? held.about,
      tech_stack: (inputs.tech ?? "").split("\n").map((line) => line.trim()).filter((line) => line !== ""),
    }));
  }
  const platform = PLATFORMS.find((each) => id === `platform:${each.value}`)?.value;
  if (platform !== undefined) {
    const on = inputs[`platform-${platform}`] === "true";
    await store(host, project, "platforms", ({ platforms }) => ({
      platforms: on ? [...platforms.filter((each) => each !== platform), platform] : platforms.filter((each) => each !== platform),
    }));
  }
  await landingAct(host, project, id, inputs);
  await graphAct(host, project, id, inputs);
}
return { generalSection, generalAct };
})();

const __m27 = (() => {
const { moveState, placedOutside } = __m4;
const { button, clean, el, heading, row, stack, text } = __m0;
const { LEFT_RUNNING, codeOf } = __m8;
const UNFINISHED = "projects_move_unfinished";
const UNLINKED = "projects_move_unlinked";
const DONE = "This project is in your projects folder now.";
const WORDS                                   = {
  ...LEFT_RUNNING,
  projects_move_copying: "Still copying. The project switches to the copy once it has been checked.",
  projects_move_disk_away: "The disk with this project is not there. Connect it and the move finishes by itself.",
  projects_copy_disk_away: "The disk with your projects folder is not there. Connect it and the copy is finished or cleaned up by itself.",
  projects_move_lost: "This project's folder is neither where it was nor in your projects folder. Put it in your projects folder to finish the move, or put it back where it was to cancel it.",
  projects_move_interrupted: "The copy stopped before it was done. CrazyAgent tidies up within a minute, and the project stays where it was.",
  projects_move_finished: DONE,
  projects_move_inside: DONE,
  [UNLINKED]: "The project uses its new folder now, but Git may not work in some agent copies or other worktrees inside it, because their links to the project could not be changed. Activity names the agents.",
  [UNFINISHED]: "The folder is in its new place, but CrazyAgent couldn't finish switching the project to it. Try again.",
  projects_move_stopped: "CrazyAgent closed before the folder was moved or copied, so the project stays where it was.",
  projects_move_agents: "An agent works in this project, or its work isn't accepted yet. Accept or discard it first.",
  projects_move_agents_unknown: "CrazyAgent can't tell whether agents are working, so nothing was moved.",
  projects_move_trashing: "This project's folder is on its way to the Trash. Try again in a minute.",
  projects_move_terminals: "Close this project's terminals first, those in its editor too.",
  projects_move_exists: "Your projects folder already has a folder with this name. Nothing was moved.",
  projects_move_cross_volume: "This folder is on another disk, so it can't be moved. Use Copy.",
  projects_move_changed: "The folders changed since you were asked. Nothing was moved.",
  projects_move_busy: "Another project is being moved. Try again when it has finished.",
  projects_move_home_moving: "Your projects folder itself is being moved. Try again when that has finished.",
  projects_move_holds_home: "Your projects folder is inside this project's folder, so the project stays where it is.",
  projects_move_missing: "The project's folder isn't there anymore.",
  projects_move_owner: "This folder belongs to another user, so it stays where it is.",
  projects_move_link: "This folder is a link, so it stays where it is.",
  projects_move_failed: "Couldn't move the folder. The project stays where it was.",
  projects_home_unset: "Choose a projects folder first.",
  projects_home_missing: "Your projects folder isn't there. The project stays where it was.",
  home_source_missing: "The project's folder isn't there anymore.",
  home_source_owner: "This folder or your projects folder belongs to another user, so nothing was copied.",
  home_destination_exists: "Your projects folder already has a folder with this name. Nothing was copied.",
  home_copy_linked_checkout: "This folder keeps its git data in another repository, so a copy would still share it. Use Move.",
  home_copy_special_file: "The folder holds a device or pipe file that can't be copied. The project stays where it was.",
  home_copy_too_large: "The folder has too many files or levels to copy. The project stays where it was.",
  home_copy_unverified: "The copy didn't match the original, so the project stays where it was.",
  home_copy_entry_swapped: "Something changed in the folder while it was copied, so the project stays where it was. Try again.",
  home_copy_names_fold: "Two names in the folder are the same in your projects folder, so it can't be copied.",
  home_copy_failed: "Couldn't copy the folder. The project stays where it was. Try again.",
  home_permission_denied: "CrazyAgent may not read or write part of the folder, so it wasn't copied. The project stays where it was.",
  home_icloud_not_downloaded: "Part of the folder is only in iCloud. Download it first, then copy again.",
};
const COPIED                                   = {
  projects_move_exists: "Your projects folder already has a folder with this name. Nothing was copied.",
  projects_move_changed: "The folders changed since you were asked. Nothing was copied.",
  projects_move_agents_unknown: "CrazyAgent can't tell whether agents are working, so nothing was copied.",
};
const NO_HOME = "No projects folder can be found, so nothing can be moved into it now. If yours is on a disk, connect the disk. If you have none yet, choose one first.";

const UNSEEN                    = ["projects_move_lost", "projects_move_disk_away", "projects_copy_disk_away"];
const CHOSEN                                   = {
  projects_move_settled: "The project's folder was found by itself, so your choice wasn't needed.",
  projects_folder_renamed: "In your projects folder, the folder has to have the project's own folder name. Rename it, then choose it again.",
  projects_move_changed: "The folders changed since you were asked. Choose again.",
  projects_move_agents_unknown: "CrazyAgent can't tell whether agents are working. Try again.",
  home_source_missing: "That folder isn't there anymore. Choose another.",
  home_source_not_folder: "Choose a folder, not a file or a link.",
  home_source_invalid: "Choose a folder, not a file or a link.",
  home_source_unsafe: "This is your home folder, a system folder or the app's data, or holds one, so it can't be a project.",
  home_source_owner: "This folder belongs to another user, so it can't be a project here.",
  home_source_hidden: "Hidden folders can't be projects. Rename the folder so it has a plain name first.",
  home_source_added: "This folder holds, or sits inside, another project's folder.",
};

let note                                               = null;

function said(code        , asked                                         )       {
  const table = asked === "chosen" ? CHOSEN : asked === "copied" ? COPIED : {};
  const own = Object.hasOwn(table, code) ? table[code] : undefined;
  const words = own ?? (Object.hasOwn(WORDS, code) ? WORDS[code]  : `The folder wasn't ${asked === "ended" ? "moved or copied" : asked} (${clean(code)}).`);
  return { words, tone: words === DONE ? "success" : "warning" };
}

async function moveSection(host      , project        )                {
  const [placed, state] = await Promise.all([placedOutside(host, project), moveState(host, project)]);
  const outside = placed.ok && placed.value;
  const code = state.ok ? state.value : null;
  const own = note?.project === project && !(code === UNLINKED && note.tone === "success") ? note : null;
  const line = own !== null ? own : code === null ? null : said(code, "ended");
  const unfinished = code === UNFINISHED;
  if (!placed.ok && line === null && codeOf(placed.refusal) === "fs_home_unset") {
    return stack(heading("Move into your projects folder"), text(NO_HOME, "muted"));
  }
  if (!outside && line === null) return stack();
  return stack(
    heading("Move into your projects folder"),
    ...(line === null ? [] : [el({ kind: "notice", text: line.words, tone: line.tone })]),
    ...(unfinished ? [row(button("Finish the move", "move-project"))] : []),
    ...(code !== null && UNSEEN.includes(code)
      ? [
          text("If it won't come back, or the folder is somewhere else now, choose this project's folder. Nothing is moved or deleted.", "muted"),
          row(button("Choose the folder", "find-folder")),
        ]
      : []),
    ...(outside
      ? [
          text("This project's folder is outside your projects folder. Copy leaves it where it is.", "muted"),
          row(button("Move", "move-project"), button("Copy", "copy-project")),
        ]
      : []),
  );
}

async function findAct(host      , project        )                {
  const answer = await host.call("owner.choose_project_folder", { project });
  note = null;
  if ("ok" in answer) {
    note = { project, tone: "success", words: "This project uses the folder you chose." };
    return;
  }
  const code = codeOf(answer.refused);
  if (code !== "owner_declined" && code !== UNFINISHED) note = { project, ...said(code, "chosen") };
}

async function moveAct(host      , project        , id        )                {
  const copy = id === "copy-project";
  const answer = await host.call(copy ? "owner.copy_project" : "owner.move_project", { project });
  note = null;
  if ("ok" in answer) {
    const done = answer.ok                                         ;
    if (done?.copying === true) return;
    note = { project, tone: "success", words: copy ? "Copied into your projects folder." : "Moved into your projects folder." };
    return;
  }
  const code = codeOf(answer.refused);
  if (code !== "owner_declined" && code !== UNFINISHED) note = { project, ...said(code, copy ? "copied" : "moved") };
}
return { moveSection, findAct, moveAct };
})();

const __m28 = (() => {
const { rename } = __m5;
const { button, clean, el, heading, row, stack, text } = __m0;
const { codeOf, projectName } = __m8;
const FIELD = "project-name";

let note = { project: "", words: "" };

async function nameSection(host      , project        )                {
  const name = await projectName(host, project);
  if (name === null) return stack();
  return el(
    { kind: "card" },
    heading("Name"),
    ...(note.project !== project || note.words === "" ? [] : [el({ kind: "notice", text: note.words, tone: "warning" })]),
    el({ kind: "field", id: FIELD, label: "Project name", value: clean(name), multiline: false }),
    text("The project's folder keeps its name.", "muted"),
    row(button("Rename", "rename", [FIELD])),
  );
}

async function renameAct(host      , project        , inputs                                    )                {
  const done = await rename(host, project, (inputs[FIELD] ?? "").trim());
  const code = done.ok ? "" : codeOf(done.refusal);
  const words = done.ok ? "" : code === "projects_name_invalid"
    ? "A name is 1 to 100 characters on one line."
    : `The name wasn't changed (${clean(code)}).`;
  note = { project, words };
}
return { nameSection, renameAct };
})();

const __m29 = (() => {
const { pools, savePool } = __m3;
const { actionable, button, clean, el, heading, stack, text } = __m0;
const { codeOf } = __m8;
const NONE = ":none";

async function poolSection(host      , project        )                {
  const listed = await pools(host);
  if (!listed.ok) {
    return stack(heading("Account pool"), el({ kind: "load_error", text: `Couldn't load your pools. (${clean(codeOf(listed.refusal))})` }), button("Try again", "retry"));
  }
  const offered = listed.value.pools.filter((pool) => actionable(pool.id));
  if (offered.length === 0) {
    return stack(
      heading("Account pool"),
      el({ kind: "empty", text: "No pools yet" }),
      text("Agents can't start without one.", "muted"),
      button("Open pools", "go:settings:pools"),
    );
  }
  const choices = [{ value: NONE, label: "No pool" }, ...offered.map((pool) => ({ value: pool.id, label: clean(pool.name) }))];
  const held = offered.find((pool) => pool.projects.includes(project));
  return stack(
    heading("Account pool"),
    ...(held === undefined ? [text("No pool. Agents in this project can't start until you pick one.", "muted")] : []),
    el({ kind: "select", id: "project-pool", label: "Pool", choices, selected: held === undefined ? 0 : offered.indexOf(held) + 1 }),
    button("Save pool", "save-pool", ["project-pool"]),
  );
}

async function assignPool(host      , project        , chosen               )                           {
  const listed = await pools(host);
  if (!listed.ok) return listed;
  const left = listed.value.pools.filter((pool) => pool.id !== chosen && pool.projects.includes(project));
  const joined = listed.value.pools.filter((pool) => pool.id === chosen && !pool.projects.includes(project));
  let last                  = listed;
  for (const pool of left) {
    last = await savePool(host, { ...pool, projects: pool.projects.filter((each) => each !== project) });
    if (!last.ok) return last;
  }
  for (const pool of joined) {
    last = await savePool(host, { ...pool, projects: [...pool.projects, project] });
    if (!last.ok) return last;
  }
  return last;
}

async function savePoolChoice(host      , project        , inputs                                    )                  {
  const chosen = inputs["project-pool"];
  if (chosen === undefined) return "";
  const saved = await assignPool(host, project, chosen === NONE ? null : chosen);
  return saved.ok ? "" : `The pool wasn't saved (${clean(codeOf(saved.refusal))}). Try again.`;
}
return { poolSection, assignPool, savePoolChoice };
})();

const __m30 = (() => {
const { commands, overview, saveCommandMode, saveRefresh } = __m5;
const { el, heading, stack, text } = __m0;
const { ELSEWHERE, UNWRITTEN, picks } = __m19;
const { titled, unread } = __m8;
const WRITTEN                                                                     = [
  { value: "after_landing", label: "After each landed change set and Refresh" },
  { value: "refresh_only", label: "Refresh only" },
  { value: "off", label: "Off" },
];
const APPLIED                                                                   = [
  { value: "always_ask", label: "Always ask me" },
  { value: "when_unedited", label: "Apply when I have not edited the tab" },
];

const RUN                                                                     = [
  { value: "type_and_run", label: "Type and run" },
  { value: "type_only", label: "Type only" },
  { value: "off", label: "Off, Copy only" },
];
const RUN_HELP = "What Run does with a command on the Overview, after you confirm it. "
  + "Type and run presses Enter for you. Type only leaves Enter to you. Off, Copy only shows no Run button.";

let unsaved = "";
let saved = false;
const made = picks();

async function refreshSection(host      , project        )                {
  const read = await overview(host, project);
  if (!read.ok) return stack(heading("Overview"), ...unread("the Overview settings", read.refusal));
  const settings = read.value.refresh;
  made.drawn("written", settings.overview);
  made.drawn("applied", settings.apply);
  const run = await runChoice(host, project);
  return stack(
    titled("Overview", saved),
    text("The Overview tabs describe this project: Quick info, Features, Competitors and Install & use.", "muted"),
    el({
      kind: "segmented", id: "written", label: "Overview tabs", choices: WRITTEN,
      selected: WRITTEN.findIndex((each) => each.value === settings.overview),
      change: { id: `overview:written:${settings.overview}`, inputs: ["written"] },
    }),
    el({
      kind: "segmented", id: "applied", label: "Refreshed tabs", choices: APPLIED,
      selected: APPLIED.findIndex((each) => each.value === settings.apply),
      change: { id: `overview:applied:${settings.apply}`, inputs: ["applied"] },
    }),
    ...run,
    ...(unsaved === "" ? [] : [el({ kind: "notice", text: unsaved, tone: "warning" })]),
  );
}

async function runChoice(host      , project        )                  {
  const read = await commands(host, project);
  if (!read.ok) return unread("what Run does", read.refusal);
  made.drawn("run", read.value.mode);
  return [
    el({
      kind: "segmented", id: "run", label: "Run a command", choices: RUN,
      selected: RUN.findIndex((each) => each.value === read.value.mode),
      change: { id: `overview:run:${read.value.mode}`, inputs: ["run"] },
    }),
    text(RUN_HELP, "muted"),
  ];
}

async function pickRun(host      , project        , seen                    , wanted                    )                  {
  const value = RUN.find((each) => each.value === wanted)?.value;
  if (value === undefined) return "";
  const read = await commands(host, project);
  if (!read.ok) return UNWRITTEN;
  if (value === read.value.mode) return "";
  if (made.older("run", seen, read.value.mode)) return ELSEWHERE;
  if (!(await saveCommandMode(host, project, value)).ok) return UNWRITTEN;
  made.wrote("run", value);
  saved = true;
  return "";
}

async function pick(
  host      ,
  project        ,
  which                    ,
  seen                    ,
  inputs                                    ,
)                  {
  const offered = which === "written" ? WRITTEN : APPLIED;
  const field = which === "written" ? "overview" : "apply";
  const value = offered.find((each) => each.value === inputs[which ?? ""])?.value;
  if (which === undefined || value === undefined) return "";
  const read = await overview(host, project);
  if (!read.ok) return UNWRITTEN;
  const stored = read.value.refresh[field];
  if (value === stored) return "";
  if (made.older(which, seen, stored)) return ELSEWHERE;
  const done = await saveRefresh(host, project, { ...read.value.refresh, [field]: value });
  if (!done.ok) return UNWRITTEN;
  made.wrote(which, value);
  saved = true;
  return "";
}

async function refreshAct(host      , project        , id        , inputs                                    )                {
  unsaved = "";
  saved = false;
  const [name, which, seen] = id.split(":");
  if (name !== "overview") return;
  unsaved = which === "run" ? await pickRun(host, project, seen, inputs.run) : await pick(host, project, which, seen, inputs);
}
return { refreshSection, refreshAct };
})();

const __m31 = (() => {
const { remove } = __m5;
const { button, clean, el, heading, stack, text } = __m0;
const { LEFT_RUNNING, codeOf } = __m8;
const TRASH                                   = {
  ...LEFT_RUNNING,
  projects_trash_agents: "An agent works in this project, or its work isn't accepted yet. Accept or discard it first.",
  projects_trash_terminals: "Close this project's terminals first, those in its editor too.",
  projects_trash_outside: "This folder is outside your projects folder, so CrazyAgent leaves it where it is.",
  projects_trash_not_folder: "The project's folder is a link or a file, so it stays where it is.",
  projects_trash_missing: "The project's folder isn't there anymore.",
  projects_trash_owner: "This folder belongs to another user, so it stays where it is.",
  projects_trash_unsupported: "Moving a folder to the Trash isn't available on this computer. Remove the project and delete the folder yourself.",
  projects_trash_changed: "The folder changed since you were asked. Nothing was moved.",
  projects_trash_unfinished: "The folder isn't in the Trash yet. The move goes on by itself, and nothing starts in this project until it ends. Look again in a minute.",
  projects_trash_failed: "The folder couldn't be moved to the Trash. It is still where it was.",
};

let removed = false;
let trashed = false;
let note = "";

function gone()       {
  const left = trashed ? "Its folder is in the Trash." : "Its folder stays on disk.";
  return stack(el({ kind: "empty", text: `Project removed. ${left}` }), button("Back to Home", "go:home"));
}

async function removeSection()                {
  if (removed) return gone();
  return stack(
    heading("Remove project"),
    text("CrazyAgent forgets this project, its setup, its notes and its Overview tabs.", "muted"),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    el(
      { kind: "card" },
      text("The project folder stays on disk, with every file in it."),
      button("Remove from dashboard (keep files)", "remove"),
    ),
    el(
      { kind: "card" },
      text("The project folder goes too. You can put it back from the Trash."),
      button("Move folder to Trash", "trash", [], { look: "danger" }),
    ),
  );
}

async function removeAct(host      , project        , id        )                {
  if ((id !== "remove" && id !== "trash") || removed) return;
  note = "";
  if (id === "trash") {
    const answer = await host.call("owner.trash_project", { project });
    if (!("ok" in answer)) {
      const code = codeOf(answer.refused);
      if (code !== "owner_declined") note = Object.hasOwn(TRASH, code) ? TRASH[code]  : `The folder wasn't moved (${clean(code)}).`;
      return;
    }
    trashed = true;
  }
  const done = await remove(host, project);
  if (done.ok) removed = true;
  else {
    const moved = trashed ? "The folder is in the Trash, but the" : "The";
    note = `${moved} project wasn't removed (${clean(codeOf(done.refusal))}).`;
  }
}
return { removeSection, removeAct };
})();

const __m32 = (() => {
const { el, stack } = __m0;
const { accessAct, accessSection } = __m21;
const { foldersAct, foldersSection } = __m22;
const { generalAct, generalSection } = __m26;
const { findAct, moveAct, moveSection } = __m27;
const { nameSection, renameAct } = __m28;
const { poolSection, savePoolChoice } = __m29;
const { refreshAct, refreshSection } = __m30;
const { removeAct, removeSection } = __m31;
let poolNote = "";

const SECTIONS                     = [
  {
    page: "settings",
    draw: async (host, project) =>
      stack(await nameSection(host, project), await generalSection(host, project), await moveSection(host, project)),
    act: (host, project, id, inputs) => id === "rename" ? renameAct(host, project, inputs)
      : id === "move-project" || id === "copy-project" ? moveAct(host, project, id)
      : id === "find-folder" ? findAct(host, project)
      : generalAct(host, project, id, inputs),
  },
  { page: "settings-overview", draw: refreshSection, act: refreshAct },
  {
    page: "settings-pool",
    async draw(host, project) {
      const drawn = await poolSection(host, project);
      return poolNote === "" ? drawn : stack(drawn, el({ kind: "notice", text: poolNote, tone: "warning" }));
    },
    async act(host, project, id, inputs) {
      poolNote = id === "save-pool" ? await savePoolChoice(host, project, inputs) : "";
    },
  },
  { page: "settings-access", draw: accessSection, act: accessAct },
  { page: "settings-sandbox", draw: foldersSection, act: foldersAct },
  { page: "settings-remove", draw: removeSection, act: removeAct },
];

let open                                                                 = null;

const isSettings = (page        )          => SECTIONS.some((section) => section.page === page);

async function settingsPage(host      , page        , project        )                {
  const section = SECTIONS.find((each) => each.page === page) ?? SECTIONS[0] ;
  open = { section, project };
  return section.draw(host, project);
}

async function settingsAct(host      , id        , inputs        )                {
  if (open !== null) await open.section.act(host, open.project, id, inputs);
}
return { isSettings, settingsPage, settingsAct };
})();

const { el, reply } = __m0;
const { HEAD_KINDS, headAct, headPage } = __m9;
const { overviewAct, overviewPage, pickedTab } = __m17;
const { underSections } = __m18;
const { isSettings, settingsAct, settingsPage } = __m32;

const KINDS = ["agent_desk.AgentsChanged", "projects.ProjectsChanged", "model.ModelChanged"];

let page = "overview";

async function render(host      , input             )                       {
  if (input.target.kind !== "project") return reply(el({ kind: "empty", text: "Pick a project on Home." }), KINDS);
  page = input.page;
  if (page === "head") return reply(await headPage(host, input.target.id), HEAD_KINDS);
  if (isSettings(page)) {
    return reply(underSections(input, page, await settingsPage(host, page, input.target.id)), KINDS);
  }
  const drawn = await overviewPage(host, input.target.id, input.client === "desktop", input.keep);
  return reply(drawn, KINDS, { keep: pickedTab() });
}

async function act(host      , action                                                                              )                {
  if (page === "head") return headAct(host, action.id);
  const carry = isSettings(page) ? settingsAct : overviewAct;
  await carry(host, action.id, action.inputs ?? {});
}

export { render, act };
