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
const TICK = "clock.Tick";
return { TICK };
})();

const __m2 = (() => {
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

const __m3 = (() => {
const { call, encodeU64 } = __m2;
const LIST             = {
  name: "harness.list",
  tier: "t2",
  needs: "harness.read",
};

function list(host      )                                         {
  return call(host, LIST, {}, (value) => value                         );
}

const VERSIONS             = {
  name: "harness.versions",
  tier: "t2",
  needs: "harness.read",
};

function versions(host      , id        )                                   {
  return call(host, VERSIONS, { id }, (value) => value                   );
}

const FIND             = {
  name: "harness.find",
  tier: "t2",
  needs: "harness.read",
};

function find(host      , id        )                                {
  return call(host, FIND, { id }, (value) => value                );
}

const REFUSED             = {
  name: "harness.refused",
  tier: "t2",
  needs: "harness.read",
};

function refused(host      , id        )                                 {
  return call(host, REFUSED, { id }, (value) => value                 );
}

const CHOOSE_PATH             = {
  name: "harness.choose_path",
  tier: "t3",
  needs: "harness.write",
};

function choosePath(
  host      ,
  id        ,
  path               ,
)                                {
  return call(host, CHOOSE_PATH, { id, path }, (value) => value                );
}

const SIGN_IN             = {
  name: "harness.sign_in",
  tier: "t2",
  needs: "harness.write",
};

function signIn(
  host      ,
  harness        ,
  account        ,
  device_code         ,
)                          {
  return call(
    host,
    SIGN_IN,
    {
      harness,
      account: encodeU64(account),
      device_code,
    },
    (value) => value          ,
  );
}

const SIGN_IN_STATUS             = {
  name: "harness.sign_in_status",
  tier: "t2",
  needs: "harness.read",
};

function signInStatus(
  host      ,
  harness        ,
  account        ,
)                          {
  return call(
    host,
    SIGN_IN_STATUS,
    {
      harness,
      account: encodeU64(account),
    },
    (value) => value          ,
  );
}

const SIGN_IN_CODE             = {
  name: "harness.sign_in_code",
  tier: "t2",
  needs: "harness.write",
};

function signInCode(
  host      ,
  harness        ,
  account        ,
  code        ,
)                        {
  return call(host, SIGN_IN_CODE, { harness, account: encodeU64(account), code }, () => null);
}

const SIGN_IN_CANCEL             = {
  name: "harness.sign_in_cancel",
  tier: "t2",
  needs: "harness.write",
};

function signInCancel(host      , harness        , account        )                        {
  return call(host, SIGN_IN_CANCEL, { harness, account: encodeU64(account) }, () => null);
}

const SIGN_OUT             = {
  name: "harness.sign_out",
  tier: "t2",
  needs: "harness.write",
};

function signOut(host      , harness        , account        )                        {
  return call(host, SIGN_OUT, { harness, account: encodeU64(account) }, () => null);
}

const HARNESS_EVENT_KINDS = ["HarnessPathChosen"]         ;

function decodeHarnessEvent(kind        , body      )                      {
  switch (kind) {
    case "HarnessPathChosen":
      return { kind: "HarnessPathChosen", body: body                      };
    default:
      return null;
  }
}
return { LIST, list, VERSIONS, versions, FIND, find, REFUSED, refused, CHOOSE_PATH, choosePath, SIGN_IN, signIn, SIGN_IN_STATUS, signInStatus, SIGN_IN_CODE, signInCode, SIGN_IN_CANCEL, signInCancel, SIGN_OUT, signOut, HARNESS_EVENT_KINDS, decodeHarnessEvent };
})();

const __m4 = (() => {
const { call, decodeU64, encodeU64 } = __m2;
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

const __m5 = (() => {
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

const __m6 = (() => {
const { accounts } = __m4;
const { button, clean, el, stack, text } = __m0;
const { UNWRITTEN } = __m5;
const PAGE_SIZE = 32;
const PAGES_MAX = 2;

const WORDS                                      = {
  account_name_invalid: "Use an account name of up to 60 characters on one line.",
  account_url_invalid: "Enter a full URL that starts with https://, or http://127.0.0.1 for this computer.",
  account_url_required: "Enter a full URL that starts with https://, or http://127.0.0.1 for this computer.",
  account_url_port_refused: "Use the server's https port, such as 443. Ports 80, 988 and 32526 on another machine are refused, since cloud metadata services answer there.",
  account_local_url_required: "Enter a URL on this computer, such as http://127.0.0.1:11434.",
  account_model_required: "Choose a model.",
  account_model_invalid: "Use a model name without spaces.",
  account_models_unavailable: "Couldn't list models at this URL. Type the model name instead.",
  account_check_unsupported: "This account can't be checked.",
  account_key_missing: "This account has no saved key.",
  account_not_found: "This account is gone.",
  account_busy: "This account is already being saved.",
  account_key_unsaved: "Couldn't save the key in the keychain, so no account was added.",
  account_key_kept: "The keychain didn't remove its key, so the account is kept.",
  account_plan_invalid: "That rank or reserve isn't valid.",
  pool_members_invalid: "A pool can hold up to 15 accounts. Remove one to add another.",
  pool_not_found: "This pool is gone.",
  agents_sign_ins_full: "Too many sign-ins are open. Finish or cancel one first.",
  agents_sign_in_failed: "Sign-in didn't finish.",
  agents_sign_in_keychain: "Couldn't prepare the keychain this account signs in to.",
  agents_sign_in_code_invalid: "Paste the code exactly as Claude shows it.",
  agents_sign_in_not_waiting: "This sign-in isn't waiting for a code.",
  agents_sign_out_unconfirmed: "Signed out here, but the program didn't confirm it.",
  agents_no_account: "This account is gone.",
  exec_program_missing: "Its program isn't installed. Install it in Settings, Harnesses.",
  exec_program_replaceable:
    "Someone else who uses this computer could replace its program, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  exec_program_second_name:
    "Its program has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. If you installed it with pnpm, install it again with npm. Otherwise install it again with its own installer. Then try again.",
  capability_needs_owner: "Not confirmed, so nothing changed.",
  owner_declined: "Not confirmed, so nothing changed.",
};

function why(refusal         )         {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return Object.hasOwn(WORDS, code) ? WORDS[code]           : `It didn't work (${clean(code)}).`;
}

function pickRefused(refusal         )         {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return Object.hasOwn(WORDS, code) ? `Your pick wasn't saved. ${WORDS[code]          }` : UNWRITTEN;
}

async function allAccounts(
  host                                ,
  after               ,
)                                                                                  {
  const items            = [];
  let from = after;
  for (let page = 0; page < PAGES_MAX; page += 1) {
    const read = await accounts(host, from, PAGE_SIZE);
    if (!read.ok) return read;
    items.push(...read.value.items);
    const last = read.value.items.at(-1);
    if (!read.value.more || last === undefined) return { ok: true, value: { items, more: false } };
    from = last.id;
  }
  return { ok: true, value: { items, more: true } };
}

const andList = (names                   )         =>
  names.length <= 1 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;

const note = (value        , tone       = "muted")                  =>
  value === "" ? [] : [el({ kind: "notice", text: clean(value), tone })];

const failed = (message        )       =>
  stack(el({ kind: "load_error", text: message }), button("Try again", "retry"));

const field = (id        , label        , value        )       =>
  el({ kind: "field", id, label, value: value.replace(/[\p{Cc}\p{Cf}]/gu, " "), multiline: false });

const hint = (value        )       => text(value, "muted");

function picker(
  kind                        ,
  id        ,
  label        ,
  offered                   ,
  value        ,
  change         ,
)       {
  const choices = offered.map((choice) => ({ value: choice.value, label: choice.label }));
  const selected = Math.max(0, choices.findIndex((choice) => choice.value === value));
  return el({ kind, id, label, choices, selected, ...(change === undefined ? {} : { change: { id: change, inputs: [id] } }) });
}

const form = (id        , label        , action        , inputs                   , ...kids                 )       =>
  el({ kind: "form", id, label, submit: { id: action, inputs } }, ...kids);
return { why, pickRefused, allAccounts, andList, note, failed, field, hint, picker, form };
})();

const __m7 = (() => {
const { signIn, signInCancel, signInCode, signInStatus } = __m3;
const { button, clean, el, heading, row, stack, text } = __m0;
const { field, form, hint, note, why } = __m6;
const MAKERS                                                                                        = {
  chatgpt: { harness: "codex", maker: "ChatGPT" },
  claude: { harness: "claude-code", maker: "Claude" },
};

const UNDRAWABLE = /[\p{Cc}\p{Cf}]/gu;
const LINK_CHARS_MAX = 8192;

const subscriptionProvider = (provider        )          => Object.hasOwn(MAKERS, provider);

const harnessOf = (provider        )         => MAKERS[provider]?.harness ?? "";

const openPanel = (account        , provider        )        =>
  ({ account, provider, started: false, codeSent: false, cancelled: false, problem: "" });

let pending = false;

const waitsOnSignIn = ()          => pending;

const forgetWait = ()       => {
  pending = false;
};

const cancelButton = (label        )       => button(label, "signin-cancel");

function starts(provider        , inputs                    = [])       {
  if (provider === "chatgpt") {
    return row(
      button("Get sign-in code", "signin-start", inputs),
      button("Sign in in this browser instead", "signin-browser", inputs),
    );
  }
  return row(button("Open Claude sign-in", "signin-start", inputs));
}

const address = (url        )         => url.replace(UNDRAWABLE, " ").slice(0, LINK_CHARS_MAX);

function codeForm()       {
  return stack(
    form("signin-code-form", "Send code", "signin-send", ["signin-code"],
      field("signin-code", "Paste the code from the Claude page", "")),
    hint("Only if Claude shows you a code. It's sent once and not kept."),
  );
}

function waiting(panel       , read        )                  {
  const kids         = [];
  if (read.code !== "") {
    kids.push(text("Enter this code on the sign-in page:"), text(clean(read.code), "accent"), hint("Sign-in page"));
  } else kids.push(hint("Open this page in your browser to sign in"));
  if (read.url !== "") kids.push(text(address(read.url)));
  if (read.wants_code && !panel.codeSent) kids.push(codeForm());
  kids.push(
    text(panel.codeSent ? "Code sent. Waiting for Claude to finish signing in..." : "Waiting for you to finish signing in..."),
    row(cancelButton("Cancel sign-in")),
  );
  return kids;
}

function body(panel       , read        )                  {
  if (read.state === "starting") {
    return [text("Starting sign-in..."), row(cancelButton("Cancel sign-in"))];
  }
  if (read.state === "waiting") return waiting(panel, read);
  if (read.state === "failed") {
    return [text("Sign-in didn't finish.", "danger"), starts(panel.provider)];
  }
  return [starts(panel.provider)];
}

async function readSignIn(host      , panel       )                                 {
  return panel.started ? signInStatus(host, harnessOf(panel.provider), panel.account) : null;
}

function signInPanel(panel       , read                       , unfinished                  = [])       {
  const maker = MAKERS[panel.provider]?.maker ?? "";
  const head = [heading(`Sign in with ${maker}`), ...note(panel.problem, "danger")];
  if (read === null) {
    const cancelled = panel.cancelled ? [text("Sign-in cancelled.", "danger")] : [];
    return stack(...head, ...cancelled, starts(panel.provider), ...unfinished);
  }
  if (!read.ok) {
    pending = true;
    const refused = el({ kind: "notice", text: why(read.refusal), tone: "danger" });
    return stack(...head, refused, row(cancelButton("Cancel sign-in")), ...unfinished);
  }
  pending = read.value.state === "starting" || read.value.state === "waiting";
  return stack(...head, ...body(panel, read.value), ...unfinished);
}

async function signInAct(
  host      ,
  panel       ,
  id        ,
  inputs                                   ,
)                 {
  const harness = harnessOf(panel.provider);
  if (id === "signin-start" || id === "signin-browser") {
    const device = panel.provider === "chatgpt" && id === "signin-start";
    const begun = await signIn(host, harness, panel.account, device);
    if (!begun.ok) return { ...panel, problem: why(begun.refusal) };
    return { ...panel, started: true, codeSent: false, cancelled: false, problem: "" };
  }
  if (id === "signin-send") {
    const code = (inputs["signin-code"] ?? "").trim();
    if (code === "") return { ...panel, problem: "Paste the code first." };
    const sent = await signInCode(host, harness, panel.account, code);
    return sent.ok ? { ...panel, codeSent: true, problem: "" } : { ...panel, problem: why(sent.refusal) };
  }
  if (id === "signin-cancel") {
    const stopped = await signInCancel(host, harness, panel.account);
    return stopped.ok ? { ...panel, started: false, cancelled: true, problem: "" } : { ...panel, problem: why(stopped.refusal) };
  }
  return { ...panel, problem: "" };
}
return { subscriptionProvider, harnessOf, openPanel, waitsOnSignIn, forgetWait, starts, readSignIn, signInPanel, signInAct };
})();

const __m8 = (() => {
const { add, catalog, check, localModels, pools, remove, savePool } = __m4;
const { button, clean, el, heading, row, stack, text } = __m0;
const { signInStatus } = __m3;
const { allAccounts, failed, field, form, hint, note, picker, why } = __m6;
const { harnessOf, openPanel, readSignIn, signInAct, signInPanel, starts, subscriptionProvider } = __m7;
const MODELS_MAX = 64;
const MEMBERS_MAX = 15;

const TILES                                                                                    = {
  chatgpt: { name: "ChatGPT", line: "Sign in with your ChatGPT subscription." },
  claude: { name: "Claude", line: "Sign in with your Claude subscription." },
  openai_api: { name: "OpenAI", line: "Use an OpenAI API key." },
  anthropic_api: { name: "Anthropic", line: "Use an Anthropic API key." },
  gemini: { name: "Gemini", line: "Pay-as-you-go Google Gemini API key." },
  openrouter: { name: "OpenRouter", line: "One key for many models." },
  openai_compatible: { name: "OpenAI-compatible URL", line: "Any server that speaks the OpenAI API." },
  local: { name: "Local models (Ollama)", line: "Ollama, LM Studio or a server on this computer." },
};

let step       = { kind: "closed" };

const adding = ()          => step.kind !== "closed";

async function offers(host      )                                   {
  const read = await catalog(host);
  if (!read.ok) return null;
  return read.value.providers
    .flatMap((provider) => {
      const own = subscriptionProvider(provider.provider);
      const entry = provider.methods.find((method) => (method.method === "subscription") === own);
      return entry === undefined ? [] : [{ provider, entry }];
    });
}

const tileOf = (provider               )                                                   =>
  Object.hasOwn(TILES, provider.provider)
    ? TILES[provider.provider]
    : { name: clean(provider.name), line: "" };

async function defaultName(host      , provider               )                  {
  const read = await allAccounts(host, null);
  const taken = new Set(read.ok ? read.value.items.map((account) => account.label) : []);
  const short = (provider.name.split(" / ")[0]          ).replace(/ \(.*\)$/u, "");
  let index = 1;
  while (taken.has(`${short} ${index}`)) index += 1;
  return `${short} ${index}`;
}

function tiles(list                  )       {
  return stack(
    heading("Add an account"),
    ...list.map(({ provider }) => el(
      { kind: "card", action: { id: `add-pick:${provider.provider}` } },
      heading(tileOf(provider).name),
      hint(tileOf(provider).line),
    )),
    button("Cancel", "add-close"),
  );
}

async function entryForm(host      , offer       , at                                 )                {
  const { entry, provider } = offer;
  const local = provider.provider === "local";
  const draft = at.draft ?? {
    name: await defaultName(host, provider),
    url: entry.url_preset ?? "",
    model: "",
    keyed: false,
  };
  const inputs = ["account-name"];
  const kids         = [field("account-name", "Account name", draft.name)];
  if (entry.url !== "hidden") {
    inputs.push("account-url");
    kids.push(
      field("account-url", "Base URL", draft.url),
      hint(local ? "Ollama listens on http://127.0.0.1:11434/v1 by default." : "For example https://api.together.xyz/v1"),
    );
  }
  if (entry.key === "optional") {
    inputs.push("account-keyed");
    kids.push(el({ kind: "switch", id: "account-keyed", label: "This server needs an API key", on: draft.keyed }));
  }
  if (entry.key !== "hidden") {
    kids.push(hint("CrazyAgent asks you for the key after you choose Save. You won't see it again."));
  }
  if (entry.model !== "hidden") {
    inputs.push("account-model");
    const label = local || entry.method === "url" ? "Model" : "Default model";
    kids.push(at.found.length > 0
      ? picker("select", "account-model", label, at.found.map((model, index) => ({ value: `m${index}`, label: model })), `m${at.found.indexOf(draft.model)}`)
      : field("account-model", label, draft.model));
  }
  if (local) kids.push(row(button("Find models", "add-find", ["account-name", "account-url", "account-model"])));
  return stack(
    heading(clean(entry.label)),
    ...(entry.method === "subscription"
      ? [...kids, starts(provider.provider, inputs)]
      : [form("add-account", "Add account", "add-save", inputs, ...kids)]),
    ...note(at.error, "danger"),
    row(button("Back", "add-open"), button("Cancel", "add-close")),
  );
}

const doneWith = (account        , name        , line        )       =>
  ({ kind: "done", account, name, line, pool: { kind: "offer" } });

async function pooled(host      , at                                 )                           {
  if (at.pool.kind === "added") return [text(`Added to ${clean(at.pool.name)}.`, "success")];
  const read = await pools(host);
  if (at.pool.kind === "offer") {
    const held = read.ok ? read.value.pools.find((pool) => pool.members.includes(at.account)) : undefined;
    return held === undefined ? [row(button("Add to a pool", "add-pool-open"))]
      : [text(`Added to ${clean(held.name)}.`, "success")];
  }
  if (!read.ok) return [el({ kind: "notice", text: "Couldn't load pools.", tone: "danger" })];
  const open = read.value.pools
    .filter((pool) => pool.members.length < MEMBERS_MAX && !pool.members.includes(at.account));
  if (open.length === 0) return [hint("No pool can take this account."), row(button("New pool", "go:settings:pools"))];
  const offered = open.map((pool, index) => ({ value: `p${index}`, label: clean(pool.name) }));
  return [
    picker("select", "add-pool-choice", "Pool", offered, "p0"),
    row(button("Add to pool", "add-pool", ["add-pool-choice"])),
    ...note(at.pool.error, "danger"),
  ];
}

async function addPage(host      )                {
  if (step.kind === "signin") {
    const read = await readSignIn(host, step.panel);
    if (read?.ok === true && read.value.state === "signed_in") {
      step = doneWith(step.panel.account, step.name, "Signed in.");
    } else {
      return signInPanel(step.panel, read, [
        hint("Leaving before it's signed in removes this account."),
        row(button("Stop signing in", "add-close")),
      ]);
    }
  }
  const at = step;
  if (at.kind === "done") {
    return stack(
      heading("Account added"),
      text(clean(at.name)),
      text(at.line),
      ...await pooled(host, at),
      row(button("Done", "add-close"), button("Add another account", "add-open")),
    );
  }
  const list = await offers(host);
  if (list === null) return stack(failed("Couldn't load the kinds of account."), button("Cancel", "add-close"));
  if (at.kind === "form") {
    const offer = list.find((each) => each.provider.provider === at.provider);
    if (offer !== undefined) return entryForm(host, offer, at);
  }
  return tiles(list);
}

async function addedLine(host      , account        , method        )                  {
  if (method === "api_key") return "Key saved. CrazyAgent will check it the first time an agent uses it.";
  const checked = await check(host, account);
  if (!checked.ok) {
    const unsupported = "code" in checked.refusal && checked.refusal.code === "account_check_unsupported";
    return unsupported ? "Saved." : `Saved. ${why(checked.refusal)}`;
  }
  if (!checked.value.reachable) return "Saved. Can't reach this URL. Check the address and that the server is running.";
  if (!checked.value.accepted) return "Saved. This URL didn't accept the key. Check it and try again.";
  const count = checked.value.models.length;
  return `Connected. ${count} ${count === 1 ? "model" : "models"} found.`;
}

async function find(host      , url        )                                                                         {
  const read = await localModels(host, url);
  if (!read.ok) return { found: [], error: why(read.refusal) };
  const found = [...new Set(read.value.models.filter((model) => clean(model) === model && model !== ""))]
    .slice(0, MODELS_MAX);
  const error = found.length > 0 ? ""
    : `No models found. Pull one on the local server at ${url}, then try again.`;
  return { found, error };
}

function typedModel(at                                 , inputs        )         {
  const value = (inputs["account-model"] ?? "").trim();
  return at.found.length > 0 ? at.found[Number(value.slice(1))] ?? "" : value;
}

async function save(
  host      ,
  at                                 ,
  inputs        ,
  press        ,
)                {
  const offer = (await offers(host))?.find((each) => each.provider.provider === at.provider);
  if (offer === undefined) return;
  const { entry, provider } = offer;
  const name = (inputs["account-name"] ?? "").trim();
  const url = (inputs["account-url"] ?? "").trim();
  const model = typedModel(at, inputs);
  const keyed = entry.key === "required" || (entry.key === "optional" && inputs["account-keyed"] === "true");
  const draft = { name, url, model, keyed };
  const refuse = (error        )       => {
    step = { ...at, draft, error };
  };
  if (name === "" || [...name].length > 60 || /\p{Cc}/u.test(name)) {
    return refuse("Use an account name of up to 60 characters on one line.");
  }
  if (entry.url === "required" && url === "") {
    return refuse("Enter a full URL that starts with https://, or http://127.0.0.1 for this computer.");
  }
  if (entry.model === "required" && model === "") return refuse("Choose a model.");
  if (/\s/u.test(model)) return refuse("Use a model name without spaces.");
  const added = await add(host, {
    provider: provider.provider,
    method: entry.method,
    name,
    url: entry.url === "hidden" || url === "" ? null : url,
    model: entry.model === "hidden" || model === "" ? null : model,
    with_key: keyed,
  });
  if (!added.ok) return refuse(why(added.refusal));
  if (entry.method === "subscription") {
    const panel = await signInAct(host, openPanel(added.value, provider.provider), press, inputs);
    step = { kind: "signin", name, panel };
    return;
  }
  step = doneWith(added.value, name, await addedLine(host, added.value, entry.method));
}

async function abandon(host      , panel       )                  {
  const harness = harnessOf(panel.provider);
  if (panel.started) {
    const read = await signInStatus(host, harness, panel.account);
    if (read.ok && read.value.state === "signed_in") return "";
    await signInAct(host, panel, "signin-cancel", {});
  }
  const removed = await remove(host, panel.account);
  return removed.ok ? "" : why(removed.refusal);
}

async function onSignIn(host      , at                                   , id        , inputs        )                {
  step = { ...at, panel: await signInAct(host, at.panel, id, inputs) };
}

async function toPool(host      , at                                 , inputs        )                {
  const refuse = (error        )       => {
    step = { ...at, pool: { kind: "picking", error } };
  };
  const read = await pools(host);
  if (!read.ok) return refuse(why(read.refusal));
  const open = read.value.pools
    .filter((pool) => pool.members.length < MEMBERS_MAX && !pool.members.includes(at.account));
  const picked = open[Number((inputs["add-pool-choice"] ?? "").slice(1))];
  if (picked === undefined) return refuse("Choose a pool.");
  const saved = await savePool(host, { ...picked, members: [...picked.members, at.account] });
  if (!saved.ok) return refuse(why(saved.refusal));
  step = { ...at, pool: { kind: "added", name: picked.name } };
}

async function addAct(host      , id        , inputs        )                {
  const at = step;
  if (at.kind === "signin") {
    if (id === "add-close") {
      await abandon(host, at.panel);
      step = { kind: "closed" };
    } else await onSignIn(host, at, id, inputs);
    return;
  }
  if (id === "add-open") step = { kind: "tiles" };
  else if (id === "add-close") step = { kind: "closed" };
  else if (id.startsWith("add-pick:")) {
    step = { kind: "form", provider: id.slice("add-pick:".length), draft: null, found: [], error: "" };
  } else if (at.kind === "done") {
    if (id === "add-pool-open") step = { ...at, pool: { kind: "picking", error: "" } };
    else if (id === "add-pool") await toPool(host, at, inputs);
  } else if (at.kind !== "form") return;
  else if (["add-save", "signin-start", "signin-browser"].includes(id)) await save(host, at, inputs, id);
  else if (id === "add-find") {
    const url = (inputs["account-url"] ?? "").trim();
    const draft = {
      name: inputs["account-name"] ?? "", url, model: typedModel(at, inputs), keyed: false,
    };
    step = { ...at, draft, ...await find(host, url) };
  }
}
return { adding, addPage, addAct };
})();

const __m9 = (() => {
const { list } = __m3;
const { button, clean, heading, row, stack, text } = __m0;
const { harnessOf, subscriptionProvider } = __m7;
const blocker = (words        , ...fix                 )       =>
  fix.length === 0 ? text(words, "warning") : row(text(words, "warning"), ...fix);

async function harnessBlocker(host      , provider        )                           {
  const listed = await list(host);
  if (!listed.ok) return [];
  const needed = listed.value.find((one) => one.id === harnessOf(provider));
  if (needed === undefined || needed.path !== null) return [];
  return [blocker(clean(`${needed.name} isn't installed.`), button("View harnesses", "go:settings:harnesses"))];
}

async function readyPart(
  host      ,
  account         ,
  set                       ,
  pools                        ,
  signIn             ,
)                           {
  if (set === null) return [];
  const own = set.method === "subscription" && subscriptionProvider(account.provider);
  const blockers         = [];
  if (!own) {
    blockers.push(blocker("Agents run only on a ChatGPT or Claude sign-in for now."));
  } else {
    blockers.push(...await harnessBlocker(host, account.provider));
    if (!account.signed_in) blockers.push(blocker("It isn't signed in.", ...(signIn === null ? [] : [signIn])));
  }
  if (pools !== null && !pools.some((pool) => pool.members.includes(account.id) && pool.projects.length > 0)) {
    blockers.push(blocker("No project uses a pool with this account.", button("Open pools", "go:settings:pools")));
  }
  return [stack(
    heading("Get ready for agents"),
    ...(blockers.length === 0 ? [text("Ready for agents.", "success")] : blockers),
  )];
}
return { readyPart };
})();

const __m10 = (() => {
const { signOut } = __m3;
const { check, pools, profile, remove, rename } = __m4;
const { button, clean, el, heading, list: rowsOf, row, stack, text } = __m0;
const { adding, addAct, addPage } = __m8;
const { readyPart } = __m9;
const { harnessOf, openPanel, readSignIn, signInAct, signInPanel, subscriptionProvider } = __m7;
const { allAccounts, andList, failed, field, form, hint, note, picker, why } = __m6;
let after                = null;
let opened                = null;
let confirming = false;
let search = "";
let provider = "";
let message = "";
let problem = "";
let checkLine = "";
let panel               = null;

function status({ account, profile: held }       )         {
  if (account.limited) return "At a limit";
  if (account.signed_in) return "Signed in";
  if (held?.keyed === true) return "Key saved";
  return held?.method === "subscription" ? "Not signed in" : "Saved";
}

const TONES                                 = {
  "At a limit": "warning", "Not signed in": "warning", "Signed in": "success", "Key saved": "success",
};

async function entry(host      , account         )                 {
  const read = await profile(host, account.id);
  return { account, profile: read.ok ? read.value : null };
}

const providerName = (held       )         => clean(held.profile?.provider_name ?? held.account.provider);

const memberOf = (list                 , account        )                  =>
  list.filter((pool) => pool.members.includes(account));

function poolEffect(list                 , account        )         {
  const left = memberOf(list, account);
  if (left.length === 0) return "";
  const emptied = left.filter((pool) => pool.members.length === 1).map((pool) => clean(pool.name));
  const names = andList(left.map((pool) => clean(pool.name)));
  const words = `It leaves ${left.length === 1 ? "pool" : "pools"} ${names}.`;
  if (emptied.length === 0) return words;
  return `${words} ${andList(emptied)} ${emptied.length === 1 ? "has" : "have"} no other account.`;
}

function confirmDelete(held       , list                 )       {
  const name = clean(held.account.label);
  const effect = poolEffect(list, held.account.id);
  const removed = held.profile?.keyed === true
    ? `${name} and its saved key are removed from CrazyAgent.`
    : `${name} is removed from CrazyAgent.`;
  return el(
    { kind: "dialog", title: `Delete ${name}?`, close: "delete-no" },
    stack(
      text(removed),
      ...(effect === "" ? [] : [text(effect)]),
      row(
        button(effect === "" ? "Delete account" : "Remove from pools and delete", "delete-yes"),
        button("Cancel", "delete-no"),
      ),
    ),
  );
}

const subscribed = (held       )          =>
  held.profile?.method === "subscription" && subscriptionProvider(held.account.provider);

function signInPart(held       , signing         )                  {
  if (!subscribed(held)) return [];
  if (panel?.account === held.account.id) return [signInPanel(panel, signing)];
  if (!held.account.signed_in) return [];
  return [row(button("Sign in again", "signin-open"), button("Sign out", "signin-out"))];
}

function details(held       , list                 , signing                 )       {
  const { account, profile: set } = held;
  const id = `rename-${account.id}`;
  const facts = [{ key: "Status", value: status(held), tone: "normal"          }];
  if (set?.url != null) facts.push({ key: "Base URL", value: clean(set.url), tone: "normal" });
  if (set !== null && set.model !== "native-default") {
    facts.push({ key: "Default model", value: clean(set.model), tone: "normal" });
  }
  if (set?.keyed === true) facts.push({ key: "Key", value: "Key saved", tone: "normal" });
  const inside = memberOf(list, account.id).map((pool) => clean(pool.name));
  facts.push({ key: "Pools", value: inside.length === 0 ? "Not in a pool" : clean(inside.join(", ")), tone: "normal" });
  const checks = set?.method === "url"
    ? [row(button("Check again", "check")), ...(checkLine === "" ? [] : [text(checkLine)])]
    : [];
  return el(
    { kind: "drawer", title: clean(account.label), close: "close" },
    stack(
      hint(clean(`${providerName(held)}. ${set?.method_label ?? ""}`)),
      form(`form-${id}`, "Rename account", "rename", [id], field(id, "Name", account.label)),
      el({ kind: "kv", rows: facts }),
      ...signing,
      ...checks,
      row(button("Delete account", "delete"), button("Close", "close")),
      ...note(poolEffect(list, account.id)),
    ),
  );
}

function filtered(held                  )                   {
  const needle = search.trim().toLowerCase();
  return held.filter((each) => (provider === "" || each.account.provider === provider)
    && (needle === "" || [each.account.label, providerName(each), each.profile?.method_label ?? ""]
      .some((value) => value.toLowerCase().includes(needle))));
}

function table(shown                  , list                        )       {
  return rowsOf(...shown.map((held) => {
    const word = status(held);
    const inside = list === null ? null : memberOf(list, held.account.id).length;
    const about = [
      providerName(held),
      ...(held.profile === null ? [] : [held.profile.method_label]),
      ...(inside === null ? [] : [inside === 0 ? "Not in a pool" : `In ${inside} ${inside === 1 ? "pool" : "pools"}`]),
    ];
    return el(
      { kind: "list_row", action: { id: `open:${held.account.id}` } },
      text(clean(held.account.label)),
      hint(clean(about.join(" · "))),
      el({ kind: "status_chip", text: word, tone: TONES[word] ?? "muted" }),
    );
  }));
}

function listed(held                  , more         , list                        )                  {
  const shown = filtered(held);
  const providers = new Map(held.map((each) => [each.account.provider, providerName(each)]));
  const total = `${held.length} ${held.length === 1 ? "account" : "accounts"}`;
  const count = shown.length === held.length ? total : `${shown.length} of ${total}`;
  const pager         = [];
  if (after !== null) pager.push(button("First accounts", "first"));
  if (more) pager.push(button("More accounts", `more:${held.at(-1)?.account.id}`));
  return [
    form("filter-accounts", "Search", "filter", ["account-search", "account-provider"], row(
      field("account-search", "Search accounts", search),
      picker("select", "account-provider", "Provider", [
        { value: "all", label: "All providers" },
        ...[...providers].map(([value, label]) => ({ value, label })),
      ], provider === "" ? "all" : provider, "filter-provider"),
    )),
    hint(count),
    shown.length === 0
      ? stack(text("No accounts match."), button("Clear filters", "clear"))
      : table(shown, list),
    row(...pager),
  ];
}

async function accountsPage(host      )                {
  if (adding()) return addPage(host);
  const signing = panel === null ? null : await readSignIn(host, panel);
  if (signing?.ok === true && signing.value.state === "signed_in") {
    panel = null;
    message = "Signed in.";
  }
  const read = await allAccounts(host, after);
  if (!read.ok) return failed("Couldn't load accounts.");
  const held = await Promise.all(read.value.items.map((account) => entry(host, account)));
  const none = held.length === 0 && after === null;
  const add = button("Add account", "add-open", [], { look: "primary", icon: "plus" });
  const head = [
    none ? heading("Accounts") : row(heading("Accounts"), add),
    hint("ChatGPT, Claude, API key and local model accounts your agents can use."),
    ...note(problem, "danger"),
    ...note(message, "success"),
  ];
  if (none) {
    return stack(
      ...head,
      el({ kind: "empty", text: "No accounts yet" }),
      hint("Add a ChatGPT, Claude, API key or local model account. You can add as many as you like."),
      add,
    );
  }
  const poolRead = await pools(host);
  const list = poolRead.ok ? poolRead.value.pools : null;
  const current = held.find((each) => each.account.id === opened);
  const drawer = current === undefined ? []
    : [confirming ? confirmDelete(current, list ?? []) : details(current, list ?? [], [
      ...await readyPart(host, current.account, current.profile, list,
        panel?.account === current.account.id ? null : button("Sign in", "signin-open")),
      ...signInPart(current, signing),
    ])];
  return stack(...head, ...drawer, ...listed(held, read.value.more, list));
}

async function leavePanel(host      )                {
  if (panel?.started === true) await signInAct(host, panel, "signin-cancel", {});
  panel = null;
}

async function signedOut(host      , account         )                   {
  const out = await signOut(host, harnessOf(account.provider), account.id);
  if (out.ok) return true;
  problem = why(out.refusal);
  const code = "code" in out.refusal ? out.refusal.code : "";
  return ["agents_sign_out_unconfirmed", "exec_program_missing", "exec_program_replaceable", "exec_program_second_name"].includes(code);
}

async function onSignIn(host      , held         , id        , inputs                                   )                {
  if (id === "signin-open") panel = openPanel(held.id, held.provider);
  else if (id === "signin-out") {
    if (await signedOut(host, held) && problem === "") message = "Signed out.";
  } else if (panel === null) return;
  else panel = await signInAct(host, panel, id, inputs);
}

async function onDelete(host      , held         )                {
  confirming = false;
  await leavePanel(host);
  if (held.signed_in && subscriptionProvider(held.provider) && !await signedOut(host, held)) return;
  const removed = await remove(host, held.id);
  if (removed.ok) {
    opened = null;
    message = "Account deleted.";
  } else problem = `Couldn't delete the account. ${why(removed.refusal)}`;
}

async function accountOf(host      , account        )                               {
  const read = await allAccounts(host, after);
  return read.ok ? read.value.items.find((each) => each.id === account) : undefined;
}

async function onOpened(host      , account        , id        , inputs                                   )                {
  if (id.startsWith("signin-") || (id === "delete-yes" && confirming)) {
    const held = await accountOf(host, account);
    if (held === undefined) return;
    if (id === "delete-yes") await onDelete(host, held);
    else await onSignIn(host, held, id, inputs);
  } else if (id === "rename") {
    const name = (inputs[`rename-${account}`] ?? "").trim();
    const renamed = await rename(host, account, name);
    if (renamed.ok) message = "Account renamed.";
    else problem = why(renamed.refusal);
  } else if (id === "check") {
    const checked = await check(host, account);
    if (!checked.ok) checkLine = why(checked.refusal);
    else if (!checked.value.reachable) checkLine = "Can't reach this URL. Check the address and that the server is running.";
    else if (!checked.value.accepted) checkLine = "This URL didn't accept the key. Check it and try again.";
    else {
      const count = checked.value.models.length;
      checkLine = `Connected. ${count} ${count === 1 ? "model" : "models"} found.`;
    }
  }
}

async function accountsAct(host      , id        , inputs                                   )                {
  message = "";
  problem = "";
  if (id.startsWith("add-") || (adding() && id.startsWith("signin-"))) {
    await leavePanel(host);
    opened = null;
    await addAct(host, id, inputs);
  } else if (id.startsWith("open:")) {
    await leavePanel(host);
    opened = BigInt(id.slice("open:".length));
    confirming = false;
    checkLine = "";
  } else if (id === "close") {
    await leavePanel(host);
    opened = null;
  }
  else if (id === "delete") confirming = true;
  else if (id === "delete-no") confirming = false;
  else if (id === "filter" || id === "filter-provider") {
    if (id === "filter") search = inputs["account-search"] ?? "";
    const chosen = inputs["account-provider"] ?? "all";
    provider = chosen === "all" ? "" : chosen;
  } else if (id === "clear") {
    search = "";
    provider = "";
  } else if (id === "first") after = null;
  else if (id.startsWith("more:")) after = BigInt(id.slice("more:".length));
  else if (opened !== null) await onOpened(host, opened, id, inputs);
}
return { accountsPage, accountsAct };
})();

const __m11 = (() => {
const { schedule, setLiveMaster, setPlan, setStrategy } = __m4;
const { heading, list, listRow, row, stack } = __m0;
const { ELSEWHERE, picks } = __m5;
const { field, form, hint, picker, pickRefused, why } = __m6;
const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

const STRATEGIES = [
  { value: "use_it_or_lose_it", label: "Use it or lose it", hint: "The account whose weekly limit resets soonest goes first, then your rank." },
  { value: "manual_rank", label: "Manual rank", hint: "Accounts go in the order you rank them." },
  { value: "balanced", label: "Balanced", hint: "The account with the least weekly use goes first." },
];

const LIVE_MASTER = [
  { value: "keep", label: "Keep start account", hint: "A live master stays on the account it started on until it restarts." },
  { value: "move_when_idle", label: "Move when idle", hint: "An idle live master moves to its pool's top account once that account is clearly first (under Balanced: at least 5 points less weekly use), at most once every 15 minutes. The conversation carries over, as a summary unless both accounts are subscriptions." },
];

const PINS = [
  { value: "none", label: "None" },
  { value: "use_last", label: "Use last" },
  { value: "never_use", label: "Never use" },
];

const made = picks();

const strategyLabel = (word        )         =>
  STRATEGIES.find((item) => item.value === word)?.label ?? word;

const planOf = (view              , account        )              =>
  view.accounts.find((plan) => plan.account === account) ?? { account, rank: null, reserve_percent: 0, pin: null };

function planLine(plan             )         {
  const { pin, rank, reserve_percent: kept } = plan;
  if (pin === "never_use") return "Never used";
  const place = rank === null ? "No rank" : `Rank ${rank}`;
  const week = kept === 0 ? "used to 100%" : `keeps ${kept}% of its week`;
  const last = pin === "use_last" ? ", used last" : "";
  return `${place}, ${week}${last}`;
}

const atText = (ms        )         => {
  const at = new Date(Number(ms));
  const two = (value        )         => String(value).padStart(2, "0");
  return `${WEEKDAYS[at.getDay()]} ${two(at.getHours())}:${two(at.getMinutes())}`;
};

function heldLine(held      , reserve        )         {
  const until = held.resets_at_ms === null ? null : atText(held.resets_at_ms);
  if (held.reason === "never_use") return "Never use. You pinned it.";
  if (held.reason === "five_hour_cap") return until === null ? "5-hour cap reached" : `5-hour cap until ${until}`;
  if (reserve > 0) return `Reserve reached (${reserve}%)`;
  return until === null ? "Weekly limit used up" : `Weekly limit used up until ${until}`;
}

function appChoices(view              )       {
  const strategy = STRATEGIES.find((item) => item.value === view.strategy);
  const master = LIVE_MASTER.find((item) => item.value === view.live_master);
  made.drawn("app-strategy", view.strategy);
  made.drawn("live-master", view.live_master);
  return list(
    listRow(
      null,
      picker("segmented", "app-strategy", "How every pool picks an account", STRATEGIES, view.strategy,
        `app-strategy:${view.strategy}`),
      hint(strategy?.hint ?? ""),
    ),
    listRow(
      null,
      picker("segmented", "live-master", "Live master account", LIVE_MASTER, view.live_master,
        `live-master:${view.live_master}`),
      hint(master?.hint ?? ""),
    ),
  );
}

function planPanel(view              , account        , name        )       {
  const plan = planOf(view, account);
  const rank = `rank-${account}`;
  const reserve = `reserve-${account}`;
  const pin = plan.pin ?? "none";
  made.drawn(`pin:${account}`, pin);
  return stack(
    heading(`Schedule for ${name}`),
    hint("Applies in every pool this account is in."),
    form("form-plan", "Save schedule", "plan-save", [rank, reserve], row(
      field(rank, "Rank", plan.rank === null ? "" : String(plan.rank)),
      field(reserve, "Reserve %", String(plan.reserve_percent)),
    )),
    picker("segmented", `pin-${account}`, `Pin for ${name}`, PINS, pin, `pin:${account}:${pin}`),
  );
}

async function savePlan(host      , account        , inputs        )                {
  const rankText = (inputs[`rank-${account}`] ?? "").trim();
  const reserveText = (inputs[`reserve-${account}`] ?? "").trim().replace(/%$/u, "").trim();
  if (rankText !== "" && !(/^\d{1,3}$/u.test(rankText) && Number(rankText) >= 1)) {
    return { ok: false, words: "Use a rank from 1 to 999, or leave it empty." };
  }
  if (reserveText !== "" && !/^\d{1,2}$/u.test(reserveText)) {
    return { ok: false, words: "Use a reserve from 0 to 99 percent." };
  }
  const read = await schedule(host);
  if (!read.ok) return { ok: false, words: why(read.refusal) };
  const saved = await setPlan(host, {
    account,
    rank: rankText === "" ? null : Number(rankText),
    reserve_percent: Number(reserveText),
    pin: planOf(read.value, account).pin,
  });
  return saved.ok ? { ok: true, words: "Schedule saved." } : { ok: false, words: why(saved.refusal) };
}

async function saveChoice(host      , id        , inputs        )                       {
  const [verb, first, second] = id.split(":");
  const account = verb === "pin" && /^\d+$/u.test(first ?? "") ? BigInt(first          ) : null;
  const [key, seen, input, offered] = account !== null
    ? [`pin:${account}`, second, `pin-${account}`, PINS]
    : verb === "app-strategy" ? ["app-strategy", first, "app-strategy", STRATEGIES]
    : ["live-master", first, "live-master", LIVE_MASTER]         ;
  const value = inputs[input];
  if (value === undefined || !offered.some((choice) => choice.value === value)) return null;
  const read = await schedule(host);
  if (!read.ok) return { ok: false, words: pickRefused(read.refusal) };
  const plan = account === null ? null : planOf(read.value, account);
  const stored = plan !== null ? plan.pin ?? "none"
    : verb === "app-strategy" ? read.value.strategy : read.value.live_master;
  if (value === stored) return null;
  if (made.older(key, seen, stored)) return { ok: false, words: ELSEWHERE };
  const saved = plan !== null ? await setPlan(host, { ...plan, pin: value === "none" ? null : value })
    : verb === "app-strategy" ? await setStrategy(host, null, value)
    : await setLiveMaster(host, value);
  if (!saved.ok) return { ok: false, words: pickRefused(saved.refusal) };
  made.wrote(key, value);
  const done = plan !== null ? "Pin saved."
    : verb === "app-strategy" ? "Every pool now defaults to it." : "Live master account saved.";
  return { ok: true, words: done };
}
return { STRATEGIES, made, strategyLabel, planOf, planLine, heldLine, appChoices, planPanel, savePlan, saveChoice };
})();

const __m12 = (() => {
const { providerRetry, setProviderRetry } = __m4;
const { el, heading } = __m0;
const { form, hint, picker, why } = __m6;
const CHOICES = [
  { value: "stop_at_once", label: "Stop at once", summary: "Runs fail with the provider's error instead of retrying, where the harness allows it." },
  { value: "retry_briefly", label: "Retry briefly", summary: "Harnesses keep their own retries, but none waits for the network without end." },
  { value: "harness_default", label: "Harness default", summary: "CrazyAgent sets nothing, so each harness does what it does on its own." },
];

let picked                = null;

function pickRetry(value        )       {
  if (CHOICES.some((choice) => choice.value === value)) picked = value;
}

async function retrySection(host      )                {
  const read = await providerRetry(host);
  if (!read.ok) return el({ kind: "load_error", text: "Couldn't load the setting for model providers that can't be reached." });
  const value = picked ?? read.value;
  return el(
    { kind: "card", action: null },
    heading("When a model provider can't be reached"),
    form("form-retry", "Save changes", "retry-save", ["provider-retry"],
      picker("segmented", "provider-retry", "What harnesses do", CHOICES, value, "retry-pick"),
      hint(CHOICES.find((choice) => choice.value === value)?.summary ?? "")),
    hint("New runs take the choice; runs already going keep theirs."),
  );
}

async function saveRetry(host      , choice        )                                                            {
  const saved = await setProviderRetry(host, choice);
  if (saved.ok) picked = null;
  return saved.ok ? { ok: true, words: "Model provider setting saved." } : { ok: false, words: why(saved.refusal) };
}
return { pickRetry, retrySection, saveRetry };
})();

const __m13 = (() => {
const { catalog, pools, ranking, removePool, savePool, schedule } = __m4;
const { actionable, button, clean, el, heading, list: rowsOf, listRow, row, stack, text } = __m0;
const { appChoices, heldLine, made, planOf, planLine, planPanel, saveChoice, savePlan, STRATEGIES, strategyLabel } = __m11;
const { allAccounts, andList, failed, field, form, hint, note, picker, pickRefused, why } = __m6;
const { pickRetry, retrySection, saveRetry } = __m12;
const { ELSEWHERE } = __m5;
const MEMBERS_MAX = 15;
const FIRST_POOL = "first-pool";
const MADE = "CrazyAgent made this pool when you had one account, and you can rename it, change its accounts or delete it.";
const FULL = "A pool can hold up to 15 accounts. Remove one to add another.";

let selected                = null;
let creating = false;
let confirming                = null;
let scheduling                = null;
let message = "";
let problem = "";

async function providerNames(host      )                     {
  const read = await catalog(host);
  return new Map(read.ok ? read.value.providers.map((each) => [each.provider, clean(each.name)]) : []);
}

const used = (count        )         =>
  count === 0 ? "Not used" : count === 1 ? "Used by 1 project" : `Used by ${count} projects`;

const size = (count        )         =>
  count === 0 ? "No accounts" : `${count} ${count === 1 ? "account" : "accounts"}`;

function newPool(accounts                    )       {
  if (accounts.length === 0) {
    return stack(
      text("Add an account first, then put it in a pool."),
      row(button("Add account", "go:settings:accounts"), button("Cancel", "new-cancel")),
    );
  }
  return el(
    { kind: "card", action: null },
    heading("New pool"),
    hint("This pool is created with its first account."),
    form("form-new", "Create pool", "new-save", ["new-name", "new-first"],
      field("new-name", "Pool name", "New pool"),
      picker("select", "new-first", "First account",
        accounts.map((account) => ({ value: String(account.id), label: clean(account.label) })), "")),
    button("Cancel", "new-cancel"),
  );
}

function orderLine(view              , pool      )         {
  const word = pool.strategy ?? view.strategy;
  const choice = STRATEGIES.find((item) => item.value === word);
  if (choice === undefined) return "";
  const from = pool.strategy === null ? "the default for every pool" : "this pool";
  const own = view.projects.filter((project) => pool.projects.includes(project.project)).length;
  const line = `Order comes from ${choice.label}, ${from}: ${choice.hint}`;
  if (own === 0) return line;
  return `${line} ${own === 1 ? "1 project using this pool sets its own order." : `${own} projects using this pool set their own order.`}`;
}

function place(account        , ranked                         , view                     )                                                   {
  const at = ranked?.ready.indexOf(account) ?? -1;
  if (at >= 0) return { chip: `Position ${at + 1}`, line: "" };
  const held = ranked?.held.find((each) => each.account === account);
  return { chip: "", line: held === undefined ? "" : heldLine(held, view === null ? 0 : planOf(view, account).reserve_percent) };
}

function member(
  pool      ,
  account        ,
  at        ,
  name        ,
  provider        ,
  ranked                         ,
  view                     ,
)       {
  const { chip, line } = place(account, ranked, view);
  const items         = [];
  if (at > 0) items.push(button("Move up", `up:${account}`));
  if (at < pool.members.length - 1) items.push(button("Move down", `down:${account}`));
  if (view !== null) items.push(button("Schedule", `plan:${account}`));
  items.push(button("Remove from pool", `drop:${account}`, [], { look: "danger" }));
  const about = [provider, view === null ? "" : planLine(planOf(view, account))].filter((part) => part !== "");
  return listRow(
    null,
    row(text(name), ...(chip === "" ? [] : [el({ kind: "status_chip", text: chip, tone: "muted" })])),
    ...(about.length === 0 ? [] : [hint(`${about.join(". ")}.`)]),
    ...(line === "" ? [] : [text(line, "warning")]),
    el({ kind: "menu", label: `More for ${name}` }, ...items),
    ...(view !== null && scheduling === account ? [planPanel(view, account, name)] : []),
  );
}

function additions(pool      , accounts                    , providers           )                  {
  if (pool.members.length >= MEMBERS_MAX) return [hint(FULL)];
  const open = accounts.filter((account) => !pool.members.includes(account.id));
  if (open.length === 0) return [];
  return [el(
    { kind: "fold", title: "Add account", open: pool.members.length === 0 },
    rowsOf(...open.map((account) => {
      const provider = providers.get(account.provider);
      return el(
        { kind: "list_row", action: { id: `join:${account.id}` }, icon: "plus" },
        text(clean(account.label)),
        ...(provider === undefined ? [] : [hint(provider)]),
      );
    })),
  )];
}

function confirmDelete(pool      )       {
  const count = pool.projects.length;
  const name = clean(pool.name);
  const projects = `${count} ${count === 1 ? "project" : "projects"}`;
  return el(
    { kind: "dialog", title: `Delete ${name}?`, close: "delete-no" },
    stack(
      text(count === 0 ? "Its accounts stay in your list. Only the pool goes away."
        : `Used by ${projects}. ${count === 1 ? "It" : "They"} will have no pool until you pick one. Its accounts stay in your list.`),
      row(button(count === 0 ? "Delete pool" : "Unassign and delete", "delete-yes"), button("Cancel", "delete-no")),
    ),
  );
}

function detail(
  pool      ,
  accounts                    ,
  providers           ,
  view                     ,
  ranked                         ,
)       {
  const known = new Map(accounts.map((account) => [account.id, account]));
  const strategy = `strategy-${pool.id}`;
  const rename = `name-${pool.id}`;
  const stored = pool.strategy ?? "default";
  made.drawn(`order:${pool.id}`, stored);
  const none = ranked !== undefined && pool.members.length > 0 && ranked.ready.length === 0;
  const order         = view === null ? [] : [
    picker("segmented", strategy, "Account order", [
      { value: "default", label: `Default (${strategyLabel(view.strategy)})` },
      ...STRATEGIES,
    ], stored, `order:${pool.id}:${stored}`),
    hint(orderLine(view, pool)),
  ];
  return el(
    { kind: "card", action: null },
    row(heading(clean(pool.name)), button("Delete pool", `delete:${pool.id}`, [], { look: "quiet" })),
    hint(`${used(pool.projects.length)}. ${size(pool.members.length)}. Shown on each project's pool picker.`),
    ...(pool.id === FIRST_POOL ? [hint(MADE)] : []),
    ...(confirming === pool.id ? [confirmDelete(pool)] : []),
    form("form-rename", "Rename pool", "rename-save", [rename], row(field(rename, "Pool name", pool.name))),
    ...order,
    ...(pool.members.length === 0 ? [text("No accounts yet. Use Add account to put one in this pool.")] : []),
    ...(none ? [text("No account can take work now.", "warning")] : []),
    rowsOf(...pool.members.map((id, at) => {
      const account = known.get(id);
      const name = account === undefined ? `Account ${id}` : clean(account.label);
      return member(pool, id, at, name, providers.get(account?.provider ?? "") ?? "", ranked, view);
    })),
    ...additions(pool, accounts, providers),
  );
}

async function poolsPage(host      )                {
  const read = await pools(host);
  if (!read.ok) return failed("Couldn't load pools.");
  const list = read.value.pools.filter((pool) => actionable(pool.id));
  const accounts = await allAccounts(host, null);
  const scheduled = await schedule(host);
  const view = scheduled.ok ? scheduled.value : null;
  const ranked = await ranking(host);
  const current = list.find((pool) => pool.id === selected) ?? list[0];
  const items = accounts.ok ? accounts.value.items : [];
  const body         = [];
  if (!accounts.ok) body.push(el({ kind: "load_error", text: "Couldn't load accounts." }));
  if (creating) body.push(newPool(items));
  if (list.length === 0) {
    if (!creating) {
      body.push(
        el({ kind: "empty", text: "No pools yet" }),
        hint("A pool groups up to 15 accounts for your projects to use."),
        button("New pool", "new"),
      );
    }
  } else {
    body.push(
      row(heading("Your pools"), button("New pool", "new", [], { icon: "plus" })),
      el({ kind: "list", selectable: true }, ...list.map((pool) => el(
        { kind: "list_row", action: { id: `pool:${pool.id}` }, current: pool.id === current?.id },
        text(clean(pool.name)),
        hint(`${size(pool.members.length)}. ${used(pool.projects.length)}.`),
      ))),
    );
  }
  if (current !== undefined) {
    const order = ranked.ok ? ranked.value.pools.find((each) => each.pool === current.id) : undefined;
    if (!ranked.ok) body.push(hint("Couldn't load the account order."));
    body.push(detail(current, items, await providerNames(host), view, order));
  }
  const retry = await retrySection(host);
  const whole = accounts.ok && scheduled.ok && ranked.ok && retry.component.kind !== "load_error";
  return stack(
    heading("Pools"),
    hint("A pool is a group of accounts for a project. When one account runs out, agents move to the next one in the pool."),
    ...note(problem, "danger"),
    ...note(message, "success"),
    ...body,
    ...(view === null ? [hint("Couldn't load account choice.")] : [appChoices(view)]),
    retry,
    ...(whole ? [] : [button("Try again", "retry")]),
  );
}

function said(outcome                                                  )       {
  if (outcome.ok) message = outcome.words;
  else problem = outcome.words;
}

async function held(host      )                                  {
  const read = await pools(host);
  if (read.ok) return read.value.pools;
  problem = why(read.refusal);
  return null;
}

async function store(host      , pool      , done        )                   {
  const saved = await savePool(host, pool);
  said(saved.ok ? { ok: true, words: done } : { ok: false, words: why(saved.refusal) });
  return saved.ok;
}

async function create(host      , inputs        )                {
  const list = await held(host);
  if (list === null) return;
  const name = (inputs["new-name"] ?? "").trim();
  const first = inputs["new-first"] ?? "";
  if (name === "" || !/^\d+$/u.test(first)) {
    problem = "Name the pool and pick its first account.";
    return;
  }
  let index = 1;
  while (list.some((pool) => pool.id === `pool-${index}`)) index += 1;
  const id = `pool-${index}`;
  const made = await store(host, {
    id, name, members: [BigInt(first)], projects: [], strategy: null, fallback_allowed: false,
  }, `${name} created.`);
  if (made) {
    creating = false;
    selected = id;
  }
}

function moved(members                   , account        , by        )                    {
  const from = members.indexOf(account);
  const to = from + by;
  if (from < 0 || to < 0 || to >= members.length) return members;
  const next = [...members];
  next.splice(from, 1);
  next.splice(to, 0, account);
  return next;
}

function changed(pool      , id        , inputs        )                                                        {
  const [verb, word] = id.split(":");
  if (id === "rename-save") {
    const name = (inputs[`name-${pool.id}`] ?? "").trim();
    if (name === "") {
      problem = "Name the pool.";
      return null;
    }
    return { pool: { ...pool, name }, done: "Pool name saved." };
  }
  if (word === undefined || !/^\d+$/u.test(word)) return null;
  const account = BigInt(word);
  if (verb === "up" || verb === "down") {
    return { pool: { ...pool, members: moved(pool.members, account, verb === "up" ? -1 : 1) }, done: "Order saved." };
  }
  if (verb === "drop") {
    return { pool: { ...pool, members: pool.members.filter((each) => each !== account) }, done: "Removed. It stays in your list." };
  }
  if (verb !== "join" || pool.members.includes(account)) return null;
  return { pool: { ...pool, members: [...pool.members, account] }, done: "Added." };
}

async function destroy(host      , id        )                {
  const list = await held(host);
  const pool = list?.find((each) => each.id === id);
  if (pool === undefined) return;
  const removed = await removePool(host, id);
  said(removed.ok ? { ok: true, words: `${clean(pool.name)} deleted.` } : { ok: false, words: why(removed.refusal) });
  if (removed.ok) selected = null;
}

async function pickOrder(host      , id        , seen                    , inputs        )                {
  const value = inputs[`strategy-${id}`];
  if (value !== "default" && !STRATEGIES.some((choice) => choice.value === value)) return;
  const read = await pools(host);
  if (!read.ok) {
    problem = pickRefused(read.refusal);
    return;
  }
  const pool = read.value.pools.find((each) => each.id === id);
  if (pool === undefined) {
    problem = pickRefused({ kind: "rejected", code: "pool_not_found" });
    return;
  }
  const stored = pool.strategy ?? "default";
  if (value === stored) return;
  if (made.older(`order:${id}`, seen, stored)) {
    problem = ELSEWHERE;
    return;
  }
  const saved = await savePool(host, { ...pool, strategy: value === "default" ? null : value });
  if (!saved.ok) {
    problem = pickRefused(saved.refusal);
    return;
  }
  made.wrote(`order:${id}`, value);
  message = "Account order saved.";
}

async function onPool(host      , id        , inputs        )                {
  const list = await held(host);
  if (list === null) return;
  const pool = list.find((each) => each.id === selected) ?? list[0];
  if (pool === undefined) return;
  selected = pool.id;
  const next = changed(pool, id, inputs);
  if (next !== null) await store(host, next.pool, next.done);
}

async function poolsAct(host      , id        , inputs        )                {
  message = "";
  problem = "";
  const asked = confirming;
  confirming = null;
  if (id === "new") creating = true;
  else if (id === "new-cancel") creating = false;
  else if (id === "new-save") await create(host, inputs);
  else if (id.startsWith("pool:")) {
    selected = id.slice("pool:".length);
    scheduling = null;
  } else if (id.startsWith("delete:")) {
    confirming = id.slice("delete:".length);
    selected = confirming;
  } else if (id === "delete-yes") {
    if (asked !== null) await destroy(host, asked);
  }
  else if (id.startsWith("plan:")) {
    const account = BigInt(id.slice("plan:".length));
    scheduling = scheduling === account ? null : account;
  } else if (id === "plan-save") {
    if (scheduling !== null) said(await savePlan(host, scheduling, inputs));
  } else if (id.startsWith("order:")) {
    const [, pool = "", seen] = id.split(":");
    await pickOrder(host, pool, seen, inputs);
  } else if (/^(app-strategy|live-master|pin):/u.test(id)) {
    const outcome = await saveChoice(host, id, inputs);
    if (outcome !== null) said(outcome);
  }
  else if (id === "retry-pick") pickRetry(inputs["provider-retry"] ?? "");
  else if (id === "retry-save") said(await saveRetry(host, inputs["provider-retry"] ?? ""));
  else if (id !== "retry" && id !== "delete-no") await onPool(host, id, inputs);
}
return { poolsPage, poolsAct };
})();

const { reply } = __m0;
const { TICK } = __m1;
const { accountsAct, accountsPage } = __m10;
const { poolsAct, poolsPage } = __m13;
const { forgetWait, waitsOnSignIn } = __m7;

const KINDS = ["model.ModelChanged"];

let page = "accounts";

async function render(host      , input             )                       {
  page = input.page;
  forgetWait();
  const tree = page === "pools" ? await poolsPage(host) : await accountsPage(host);
  return reply(tree, waitsOnSignIn() ? [...KINDS, TICK] : KINDS);
}

async function act(
  host      ,
  action                                                                             ,
)                {
  await (page === "pools" ? poolsAct : accountsAct)(host, action.id, action.inputs);
}

export { render, act };
