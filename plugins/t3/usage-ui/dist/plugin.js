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

const __m3 = (() => {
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

const __m4 = (() => {
const { list } = __m3;
const { actionable, clean, el, text } = __m0;
const PAGE = 32;
const PAGES = 2;
const LISTED_MAX = 63;
const EVERY = ":all";

let picked                = null;

function pickProject(id        )       {
  picked = id;
}

async function projects(host      )                                                                                     {
  const found                = [];
  let after                = null;
  let more = false;
  for (let page = 0; page < PAGES; page += 1) {
    const listed                                   = await list(host, after, PAGE);
    if (!listed.ok) return null;
    found.push(...listed.value.items.filter((item) => actionable(item.id)));
    after = listed.value.items.at(-1)?.id ?? null;
    more = listed.value.more;
    if (!more || after === null) break;
  }
  return { items: found.slice(0, LISTED_MAX), more: more || found.length > LISTED_MAX };
}

async function projectFilter(host      , kept        )

   {
  const found = await projects(host);
  if (found === null) return { project: null, listed: [], cut: false, tree: [] };
  const wanted = picked ?? kept;
  const at = found.items.findIndex((item) => item.id === wanted);
  const project = at < 0 ? null : wanted;
  const choices = [{ value: EVERY, label: "All projects" }, ...found.items.map((item) => ({ value: item.id, label: clean(item.name) }))];
  return {
    project,
    listed: found.items,
    cut: found.more,
    keep: project ?? "",
    tree: [
      el({ kind: "select", id: "project", label: "Project", choices, selected: at + 1, change: { id: "project:pick", inputs: ["project"] } }),
      ...(found.more ? [text(`Only the first ${LISTED_MAX} projects are listed.`, "muted")] : []),
    ],
  };
}
return { pickProject, projectFilter };
})();

const __m5 = (() => {
const WEEKDAY_REACH_MS = 6 * 86_400_000;
const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

const pad = (value        )         => String(value).padStart(2, "0");

function atText(atMs        , now        )         {
  const at = new Date(atMs);
  const time = `${pad(at.getHours())}:${pad(at.getMinutes())}`;
  if (at.toDateString() === new Date(now).toDateString()) return time;
  if (Math.abs(atMs - now) < WEEKDAY_REACH_MS) return `${WEEKDAYS[at.getDay()]} ${time}`;
  return `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())} ${time}`;
}
return { atText };
})();

const __m6 = (() => {
const { pools, resets, spendReset, spendResetNow } = __m2;
const { actionable, button, clean, el, row, text } = __m0;
const { atText } = __m5;
const LIKELY_USED = "This account holds fewer resets than before, so the last try likely used one. It is not sent again.";
const ENDED                                   = {
  reset: "A free reset was used.",
  nothing_to_reset: "The provider found nothing to reset.",
  no_credit: "The provider said this account holds no free reset.",
  already_redeemed: "The provider said this request had already used a reset.",
  curl_missing: "This computer has no curl, so no reset was used; install curl and try again.",
  usage_spend_refused: "The provider refused, so no reset was used.",
  usage_sign_in_lapsed: "Signed out, so no reset was used. Sign in again.",
  usage_rate_limited: "Too many requests, so no reset was used. Try again later.",
  usage_spend_off: "Using free resets was turned off, so none was used.",
  usage_spend_unconfirmed: "The setting changed, so no reset was used.",
  usage_spend_not_signed_in: "Couldn't read the sign-in, so no reset was used.",
  usage_spend_not_sent: "The app stopped before the request left, so no reset was used.",
  usage_no_reset: "No free reset was left, so nothing was sent.",
  usage_reset_unknown: "How many free resets the account held was not known, so nothing was sent.",
  usage_reset_likely_used: "The provider's answer was lost. The account held fewer resets after it, so one was likely used.",
  usage_reading_old: "The limits were not read lately enough, so nothing was sent.",
  usage_spend_signed_out: "The account signed out before the request left, so no reset was used.",
  usage_spend_signed_out_unknown: "The account signed out before the provider answered, so it is not known whether a reset was used.",
  usage_reset_just_used: "This pool already had a try open or made within the hour, so no second reset was used.",
  usage_pool_open: "The pool was no longer at its limit, so no reset was used.",
};
const REFUSED                                   = {
  usage_spend_off: "Using free resets is off.",
  usage_spend_unconfirmed: "The setting changed, so no reset was used.",
  usage_reset_unknown: "How many free resets this account holds is not known yet.",
  usage_no_reset: "This account holds no free reset.",
  usage_reset_likely_used: LIKELY_USED,
};
const USED = ["reset", "already_redeemed"];
const MAYBE_USED = ["usage_reset_likely_used", "usage_spend_signed_out_unknown"];
const SECOND = "One was used within the last hour, so this would be a second.";
const MAYBE_SECOND = "One may have been used within the last hour, so this could be a second.";
const HOUR_MS = 3_600_000;
const DECLINED = ["owner_declined", "confirm_refused", "capability_needs_owner"];

let notice = "";

async function heldResets(host      , confirm        , source        )                  {
  const read = await resets(host);
  return { held: read.ok ? read.value.items : null, confirm, source };
}

function resetNotice()         {
  return notice === "" ? [] : [el({ kind: "notice", text: notice, tone: "danger" })];
}

function countLine(held               , now        )         {
  if (held.count === null) return "Free resets: not reported";
  if (held.count === 0) return "No free resets held";
  const some = `${held.count} free reset${held.count === 1 ? "" : "s"} held`;
  if (held.expires_ms === null) return `${some}, expiry not reported`;
  return `${some}, the next expires ${atText(Number(held.expires_ms), now)}`;
}

function attemptLines(held               , now        )         {
  if (held.state === "queued" || held.state === "sent") return [text("Using a free reset now.")];
  if (held.state === "unknown") {
    return [
      text("It is not known whether the last try used a reset.", "danger"),
      ...(held.blocked === "usage_reset_likely_used" ? [text(LIKELY_USED, "muted")] : []),
    ];
  }
  if (held.state !== "settled") return [];
  const when = held.settled_ms === null ? "" : ` (${atText(Number(held.settled_ms), now)})`;
  const reading = held.blocked === "usage_reset_unknown" && held.count !== null;
  const own = held.origin === "auto" ? "On its own: " : "";
  return [
    text(`${own}${ENDED[held.outcome ?? ""] ?? "It is not known how the last try ended."}${when}`, "muted"),
    ...(reading ? [text("The new count is read before another can be used.", "muted")] : []),
  ];
}

function second(held               , now        )         {
  const lately = held.settled_ms !== null && now - Number(held.settled_ms) < HOUR_MS;
  if (held.state !== "settled" || !lately) return [];
  const outcome = held.outcome ?? "";
  if (USED.includes(outcome)) return [text(SECOND, "muted")];
  return MAYBE_USED.includes(outcome) ? [text(MAYBE_SECOND, "muted")] : [];
}

function use(account        , held               , confirm        , now        )         {
  if (confirm === "off") return held.count === 0 ? [] : [text("Using free resets is off.", "muted")];
  const out = held.state === "queued" || held.state === "sent";
  if (!held.ready || out || !actionable(account)) return [];
  const label = held.state === "unknown" ? "Try the same request again" : "Use a free reset";
  const how = confirm === "one_click" ? "now" : "ask";
  return [...second(held, now), row(button(label, `reset:${how}:${account}`, [], { icon: "zap" }))];
}

const atLimit = (account         )          =>
  [account.five_hour, account.weekly].some((use) => (use?.percent ?? 0) >= 100);

async function limitedPools(host      , accounts                    , all        )                  {
  if (!accounts.some(atLimit) || all.held === null) return [];
  const read = await pools(host);
  if (!read.ok) return [];
  return read.value.pools.flatMap((pool) => {
    const members = pool.members.map((id) => accounts.find((account) => account.id === id));
    if (members.length === 0 || !members.every((member) => member !== undefined && atLimit(member))) return [];
    const holders = members.flatMap((member) =>
      (all.held?.find((one) => one.account === member?.id)?.count ?? 0) > 0 ? [clean(member?.label ?? "")] : []);
    const who = holders.length === 0 ? "None is known to hold a free reset." : `A free reset is held by ${holders.join(", ")}.`;
    return [el({ kind: "notice", text: `Every account in ${clean(pool.name)} is at its limit. ${who}`, tone: "danger" })];
  });
}

function resetLines(account         , all        , now        )         {
  if (all.held === null) return [text("Couldn't load free resets.", "muted")];
  const held = all.held.find((one) => one.account === account.id);
  if (held === undefined) return [];
  if (account.provider !== "chatgpt") {
    const unread = all.source === "off";
    const count = unread ? "Free resets: not read. Settings, Pools turns reading on." : countLine(held, now);
    return [text(count, "muted"), text("CrazyAgent can't use a Claude free reset. Use it in Claude's own app.", "muted")];
  }
  return [text(countLine(held, now)), ...attemptLines(held, now), ...use(String(account.id), held, all.confirm, now)];
}

async function resetsAct(host      , id        )                {
  const [, how, account = ""] = id.split(":");
  notice = "";
  if (!/^\d+$/u.test(account) || (how !== "ask" && how !== "now")) return;
  const used = await (how === "now" ? spendResetNow : spendReset)(host, BigInt(account));
  if (used.ok) return;
  const code = "code" in used.refusal ? used.refusal.code : "";
  if (!DECLINED.includes(code)) notice = REFUSED[code] ?? "Couldn't use a free reset.";
}
return { heldResets, resetNotice, limitedPools, resetLines, resetsAct };
})();

const __m7 = (() => {
const { checkLimits, setReset } = __m2;
const { actionable, button, clean, el, heading, row, stack, text } = __m0;
const { resetLines, resetNotice } = __m6;
const { atText } = __m5;
const NEAR_LIMIT_PERCENT = 80;
const FULL_PERCENT = 100;
const RESET_TEXT = /^(\d{4})-(\d{2})-(\d{2})[ T](\d{2}):(\d{2})$/u;
const WHY                                   = {
  usage_sign_in_lapsed: "this account is signed out. Sign in again",
  usage_rate_limited: "the provider got too many requests",
  curl_missing: "this computer has no curl, so install curl and try again",
  usage_unreachable: "no network, or the provider did not answer",
  usage_reply_invalid: "the provider's answer could not be read",
};
const WHY_ELSE = "the provider could not give the limits";

let editing                                                               = null;
let notice                                                                         = null;

function windowUse(label        , use                  , now        )       {
  if (use === null) return text(`${label}: not reported`);
  const at = use.resets_at_ms === null ? null : atText(Number(use.resets_at_ms), now);
  if (use.percent === null) return text(`${label}: not reported since the reset at ${at}`);
  const when = at === null ? "when last read, reset time not reported" : `, resets ${at}`;
  return el({
    kind: "meter", label, percent: Math.min(FULL_PERCENT, use.percent),
    text: `${use.percent}% used${at === null ? " " : ""}${when}`,
    tone: use.percent >= FULL_PERCENT ? "danger" : use.percent >= NEAR_LIMIT_PERCENT ? "warning" : "accent",
  });
}

function editor(account        , window        )       {
  const field = `at-${account}-${window}`;
  return row(
    el({ kind: "field", id: field, label: "Resets at (YYYY-MM-DD HH:MM)", value: "", multiline: false }),
    button("Save", `save:${account}:${window}`, [field], { look: "primary" }),
    button("Use provider's time", `clear:${account}:${window}`),
    button("Cancel", "cancel", [], { look: "quiet" }),
  );
}

function windowRows(account        , window        , label        , use                  , now        )       {
  const near = use !== null && use.percent !== null && use.percent >= NEAR_LIMIT_PERCENT;
  const said = [
    windowUse(label, use, now),
    ...(near ? [el({ kind: "status_chip", text: "Near limit", tone: "warning" })] : []),
  ];
  if (!actionable(account)) return row(...said);
  if (editing?.account === account && editing.window === window) return stack(row(...said), editor(account, window));
  const set = button("Set reset time", `edit:${account}:${window}`, [], { look: "quiet", icon: "clock" });
  return row(...said, set);
}

function readLines(read           , now        )         {
  const when = (ms        )         => atText(Number(ms), now);
  const lines = [text(read.read_ms === null ? "Not read yet" : `Last read ${when(read.read_ms)}`, "muted")];
  if (read.failed !== null && read.tried_ms !== null) {
    lines.push(text(`Check at ${when(read.tried_ms)} failed: ${WHY[read.failed] ?? WHY_ELSE}.`, "danger"));
  }
  if (read.asked) lines.push(text("Checking now", "muted"));
  else if (Number(read.next_ms) > now) lines.push(text(`Can be checked again from ${when(read.next_ms)}`, "muted"));
  return lines;
}

function accountCard(account         , read                       , resets        , now        )       {
  const id = String(account.id);
  const chips = [
    ...(account.limited ? [el({ kind: "status_chip", text: "At a limit", tone: "warning" })] : []),
    ...(account.signed_in ? [] : [el({ kind: "status_chip", text: "Not signed in", tone: "muted" })]),
  ];
  return el(
    { kind: "card" },
    row(heading(clean(account.label)), ...chips),
    windowRows(id, "five_hour", "5-hour", account.five_hour, now),
    windowRows(id, "weekly", "Weekly", account.weekly, now),
    ...(read === undefined ? [] : readLines(read, now)),
    ...resetLines(account, resets, now),
  );
}

function limitsSection(all                    , reads                             , resets        , now        )         {
  return [
    row(
      heading("Account limits"),
      ...(reads === null || reads.length === 0 ? [] : [button("Check limits now", "check", [], { icon: "refresh-cw" })]),
    ),
    ...(reads === null ? [text("Couldn't load when limits were last checked.", "muted")] : []),
    ...(notice === null ? [] : [el({ kind: "notice", text: notice.words, tone: notice.tone })]),
    ...resetNotice(),
    ...(all.length === 0 ? [text("No accounts yet.", "muted")] : all.map((account) => accountCard(account, reads?.find((read) => read.account === account.id), resets, now))),
  ];
}

function typedTime(value        , now        )                                                     {
  const parts = RESET_TEXT.exec(value.trim());
  if (parts === null) return { why: "Pick a date and time." };
  const [year, month, day, hour, minute] = parts.slice(1).map(Number)                                            ;
  const at = new Date(year, month - 1, day, hour, minute);
  if (at.getMonth() !== month - 1 || at.getDate() !== day || hour > 23 || minute > 59) {
    return { why: "Pick a date and time." };
  }
  return at.getTime() > now ? { at: at.getTime() } : { why: "Pick a time in the future." };
}

async function store(host      , account        , window        , at               )                {
  const saved = await setReset(host, BigInt(account), window, at);
  if (!saved.ok) {
    notice = { words: "Couldn't save the reset time.", tone: "danger" };
    return;
  }
  editing = null;
  notice = { words: at === null ? "Using the provider's reset time." : "Reset time saved.", tone: "success" };
}

async function limitsAct(host      , id        , inputs                                   )                {
  const [verb, account = "", window = ""] = id.split(":");
  notice = null;
  if (verb === "edit") editing = { account, window };
  else if (verb === "cancel") editing = null;
  else if (verb === "check") {
    const asked = await checkLimits(host);
    if (!asked.ok) notice = { words: "Couldn't check the limits.", tone: "danger" };
  }
  else if (verb === "clear") await store(host, account, window, null);
  else if (verb === "save") {
    const typed = typedTime(String(inputs[`at-${account}-${window}`] ?? ""), Date.now());
    if ("why" in typed) notice = { words: typed.why, tone: "danger" };
    else await store(host, account, window, BigInt(typed.at));
  }
}
return { limitsSection, limitsAct };
})();

const __m8 = (() => {
const { allowSpend, money, setMoney } = __m2;
const { el } = __m0;
const OPTIONS                                             = {
  main_number: [["dollars", "Dollars"], ["tokens", "Tokens"]],
  prices: [["bundled", "Bundled"], ["off", "Off"]],
  project_limits: [["hidden", "Hidden"], ["shown", "Shown"]],
  spend_confirm: [["confirm_each", "Confirm each"], ["one_click", "One click"], ["off", "Off"]],
  all_limited: [["notice", "Notice"], ["no_hint", "No hint"], ["auto_spend", "Spend on its own"]],
  resets_source: [["off", "Don't read"], ["through_claude_code", "Through Claude Code"], ["as_claude_code", "As Claude Code"]],
};

const LOOSE = ["spend_confirm:one_click", "all_limited:auto_spend"];

let refusedSave = "";

async function stored(host      )                                {
  const read = await money(host);
  return read.ok ? read.value : null;
}

function segmented(id        , label        , options                   , value        , action        )       {
  const choices = options.map(([option, words]) => ({ value: option, label: words }));
  const selected = Math.max(0, options.findIndex(([option]) => option === value));
  return el({ kind: "segmented", id, label, choices, selected, change: { id: action, inputs: [id] } });
}

function choice(field       , label        , value        )       {
  return segmented(field, label, OPTIONS[field], value, `money:${field}`);
}

function saveNotice()         {
  return refusedSave === "" ? [] : [el({ kind: "notice", text: refusedSave, tone: "danger" })];
}

async function save(host      , field        , value        )                {
  if (!Object.hasOwn(OPTIONS, field) || !OPTIONS[field         ].some(([option]) => option === value)) return;
  const loose = LOOSE.includes(`${field}:${value}`);
  const saved = await (loose ? allowSpend : setMoney)(host, field, value);
  const code = saved.ok || !("code" in saved.refusal) ? "" : saved.refusal.code;
  const declined = loose && (code === "owner_declined" || code === "confirm_refused");
  refusedSave = saved.ok || declined ? "" : "Couldn't save that choice.";
}
return { stored, segmented, choice, saveNotice, save };
})();

const __m9 = (() => {
const { accounts, limitReads, projectUsage, usageTable } = __m2;
const { button, clean, el, heading, row, stack, text } = __m0;
const { pickProject, projectFilter } = __m4;
const { limitsAct, limitsSection } = __m7;
const { heldResets, limitedPools } = __m6;
const { choice, saveNotice, segmented, stored } = __m8;
const ACCOUNTS_PER_READ = 32;
const ACCOUNT_READS = 4;
const BARS_MAX = 64;
const ROWS_MAX = 64;
const VALUE_MAX = 4_294_967_295n;
const DAY_MS = 86_400_000;

const RANGES                    = [["today", "Today"], ["7d", "7 days"], ["30d", "30 days"], ["all", "All"]];
const SPAN                                   = { today: "Used today", "7d": "Used in the last 7 days", "30d": "Used in the last 30 days", all: "Used so far" };
const DAYS_BACK                                   = { today: 0, "7d": 6, "30d": 29 };
const LIMITS_HIDDEN_NOTE = "Limits belong to accounts, not projects. Pick All projects to see them, or show them here.";
const COMPACT = typeof Intl === "undefined"
  ? null
  : new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 });

let range = "7d";

function rangeStart(now        )         {
  const back = DAYS_BACK[range];
  if (back === undefined) return 0n;
  const today = new Date(now).setHours(0, 0, 0, 0);
  return BigInt(Math.max(0, today - back * DAY_MS));
}

const dollars = (cents        )         => `$${cents / 100n}.${String(cents % 100n).padStart(2, "0")}`;
const tokens = (count        )         => COMPACT?.format(count) ?? `${count}`;
const desc = (a        , b        )         => (a > b ? -1 : a < b ? 1 : 0);
const sum = (rows                       , of                             )         => rows.reduce((total, row) => total + of(row), 0n);
const counted = (row            )         => row.input_tokens + row.output_tokens;
const less = (a        , b        )         => (a > b ? a - b : 0n);
const costText = (cents        , unpriced        )         => (cents === 0n && unpriced > 0n ? "no price" : dollars(cents));

async function allAccounts(host      )                                     {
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

const named = (all                    , id        )         =>
  clean(all.find((account) => account.id === id)?.label ?? `Removed account ${id}`);

function chart(rows                       , all                    , inDollars         )       {
  const size = (row            )         => (inDollars ? row.cents : row.input_tokens + row.output_tokens);
  const top = [...rows].sort((a, b) => desc(size(a), size(b))).slice(0, BARS_MAX);
  const scale = (top[0] === undefined ? 0n : size(top[0])) / VALUE_MAX + 1n;
  const scaled = (value        )         => Number(value / scale);
  return el({
    kind: "chart",
    title: inDollars ? "Spend by account and model" : "Tokens by account and model",
    series: inDollars ? ["Dollars"] : ["Input", "Output"],
    bars: top.map((row) => ({
      label: clean(`${named(all, row.account)}, ${row.model || "unnamed model"}`),
      values: inDollars ? [scaled(row.cents)] : [scaled(row.input_tokens), scaled(row.output_tokens)],
      texts: inDollars ? [costText(row.cents, row.unpriced_tokens)] : [tokens(row.input_tokens), tokens(row.output_tokens)],
    })),
  });
}

function table(usage            , all                    , priced         )       {
  const columns = ["Account", "Model", "Input with cache", "Output tokens", ...(priced ? ["Cost"] : [])];
  return el({
    kind: "table",
    columns: columns.map((label) => ({ label })),
    rows: usage.rows.slice(0, ROWS_MAX).map((row) => ({
      cells: [
        named(all, row.account), clean(row.model || "unnamed model"),
        tokens(row.input_tokens), tokens(row.output_tokens), ...(priced ? [costText(row.cents, row.unpriced_tokens)] : []),
      ],
    })),
  });
}

function usageSection(usage            , all                    , priced         , dollarsAsked         )         {
  if (usage.rows.length === 0) {
    return [
      el({ kind: "empty", text: "No usage in this range" }),
      text("Runs show up here a few seconds after an agent works.", "muted"),
    ];
  }
  const all_tokens = sum(usage.rows, counted);
  const unpriced = priced ? sum(usage.rows, (row) => row.unpriced_tokens) : 0n;
  const inDollars = dollarsAsked && (unpriced === 0n || unpriced < all_tokens);
  const cut = usage.more || usage.rows.length > ROWS_MAX;
  return [
    el({ kind: "card" },
      text(SPAN[range] ?? "Used", "muted"),
      heading(inDollars ? dollars(sum(usage.rows, (row) => row.cents)) : `${tokens(all_tokens)} tokens`),
      ...(unpriced > 0n ? [text(`${tokens(unpriced)} tokens have no price, so they are left out of the dollars.`, "muted")] : []),
    ),
    chart(usage.rows, all, inDollars),
    table(usage, all, priced),
    ...(cut ? [text("There are more rows than this page shows, so the total is partial.", "muted")] : []),
  ];
}

async function byProject(host      , since        , total            , listed                        , cut         , priced         )                  {
  if (total.rows.length === 0) return [];
  const reads = await Promise.all(listed.map(async (project) => ({ project, read: await projectUsage(host, project.id, since) })));
  const held               = [];
  const lines                                                                    = [];
  let partial = total.more;
  for (const { project, read } of reads) {
    if (!read.ok) return [el({ kind: "load_error", text: "Couldn't load usage by project." })];
    partial ||= read.value.more;
    held.push(...read.value.rows);
    if (read.value.rows.length > 0) lines.push({ name: clean(project.name), rows: read.value.rows });
  }
  lines.sort((a, b) => desc(sum(a.rows, counted), sum(b.rows, counted)));
  const cells = (name        , count        , cents        , unpriced        )                      =>
    ({ cells: [name, tokens(count), ...(priced ? [costText(cents, unpriced)] : [])] });
  const rows = lines.map((line) => cells(line.name, sum(line.rows, counted), sum(line.rows, (row) => row.cents), sum(line.rows, (row) => row.unpriced_tokens)));
  const rest = (of                             )         => less(sum(total.rows, of), sum(held, of));
  if (!partial && rest(counted) > 0n) {
    rows.push(cells(cut ? "Other and removed projects" : "Removed projects", rest(counted), rest((row) => row.cents), rest((row) => row.unpriced_tokens)));
  }
  const columns = ["Project", "Tokens", ...(priced ? ["Cost"] : [])];
  return [
    el({ kind: "table", columns: columns.map((label) => ({ label })), rows }),
    ...(partial ? [text("There are more rows than this page reads, so the split by project is partial.", "muted")] : []),
  ];
}

async function metricsPage(host      , kept        )                                                           {
  const settings = await stored(host);
  const { project, listed, cut, tree: filter, keep } = await projectFilter(host, kept);
  const asked = keep === undefined ? {} : { keep };
  const since = rangeStart(Date.now());
  const usage = await (project === null ? usageTable(host, since) : projectUsage(host, project, since));
  const all = await allAccounts(host);
  const reads = await limitReads(host);
  const resets = await heldResets(host, settings?.spend_confirm ?? "off", settings?.resets_source ?? "off");
  const priced = settings !== null && settings.prices !== "off";
  const choices = row(
    segmented("range", "Range", RANGES, range, "range:pick"),
    ...(settings === null ? [] : [choice("prices", "Prices", settings.prices)]),
    ...(settings === null || !priced ? [] : [choice("main_number", "Main number", settings.main_number)]),
    ...filter,
  );
  const head = [heading("Metrics"), choices];
  if (settings === null || !usage.ok || all === null) {
    return { ...asked, tree: stack(...head, el({ kind: "load_error", text: "Couldn't load usage." }), button("Try again", "retry")) };
  }
  const inDollars = priced && settings.main_number === "dollars";
  const accountWide = project === null || settings.project_limits === "shown";
  const notices = accountWide && settings.all_limited === "notice" ? await limitedPools(host, all, resets) : [];
  const split = project === null ? await byProject(host, since, usage.value, listed, cut, priced) : [];
  return { ...asked, tree: stack(
    ...head,
    ...(project === null ? [] : [choice("project_limits", "Account limits here", settings.project_limits)]),
    ...saveNotice(),
    ...(accountWide ? [] : [text("Tokens this project's agents used. Counts come from each run's own record.", "muted")]),
    ...usageSection(usage.value, all, priced, inDollars),
    ...split,
    ...notices,
    ...(accountWide ? limitsSection(all, reads.ok ? reads.value.items : null, resets, Date.now()) : [text(LIMITS_HIDDEN_NOTE, "muted")]),
  ) };
}

async function metricsAct(host      , id        , inputs                                   )                {
  const [verb] = id.split(":");
  if (verb === "project") pickProject(String(inputs.project ?? ""));
  else if (verb === "range" && RANGES.some(([value]) => value === inputs.range)) range = String(inputs.range);
  await limitsAct(host, id, inputs);
}
return { allAccounts, metricsPage, metricsAct };
})();

const __m10 = (() => {
const { button, clean, el, heading, list, listRow, stack, text } = __m0;
const { choice, saveNotice, stored } = __m8;
const { allAccounts } = __m9;
const { heldResets, limitedPools, resetLines, resetNotice } = __m6;
const CONFIRM_HELP                                   = {
  confirm_each: "Each free reset asks you before CrazyAgent uses it.",
  one_click: "A free reset is used as soon as you click.",
  off: "CrazyAgent never uses a free reset. Use them in the provider's own app.",
};
const ALL_LIMITED_HELP                                   = {
  notice: "When every account in a pool is at its limit, Pools names the accounts that hold a free reset.",
  no_hint: "Nothing is shown when every account in a pool is at its limit.",
  auto_spend: "When every account in a pool is at its limit, CrazyAgent uses one free reset on its own: at most once an hour per pool, once per limit window per account, and only on a fresh count. A reset you use yourself counts too.",
};
const TERMS = "Anthropic may treat this as against its terms, and the risk falls on your Claude accounts.";
const SOURCE_HELP                                   = {
  off: "CrazyAgent never asks for Claude free resets, and Claude accounts say off in Settings. Don't read is the default.",
  through_claude_code: `Until Claude Code can report free resets itself, CrazyAgent asks Anthropic as Claude Code, the same as As Claude Code. ${TERMS}`,
  as_claude_code: `CrazyAgent asks Anthropic for free resets as Claude Code, the way Claude Code itself asks. ${TERMS}`,
};

const line = (field       , label        , value        , help = "")       =>
  listRow(null, choice(field, label, value), ...(help === "" ? [] : [text(help, "muted")]));

async function held(host      , settings               )                  {
  const all = await allAccounts(host);
  const resets = await heldResets(host, settings.spend_confirm, settings.resets_source);
  if (all === null || resets.held === null) return [text("Couldn't load free resets.", "muted")];
  const now = Date.now();
  const rows = all.flatMap((account) => {
    const lines = resetLines(account, resets, now);
    return lines.length === 0 ? [] : [listRow(null, text(clean(account.label)), ...lines)];
  });
  const notices = settings.all_limited === "notice" ? await limitedPools(host, all, resets) : [];
  return rows.length === 0 ? [...notices] : [...notices, ...resetNotice(), list(...rows)];
}

async function spendPage(host      )                {
  const settings = await stored(host);
  if (settings === null) {
    return stack(el({ kind: "load_error", text: "Couldn't load your free resets settings." }), button("Try again", "retry"));
  }
  const spendingOff = settings.spend_confirm === "off" && settings.all_limited === "auto_spend";
  const limitedHelp = spendingOff
    ? "Spending is off, so CrazyAgent never uses a free reset on its own."
    : ALL_LIMITED_HELP[settings.all_limited];
  return stack(
    heading("Free resets"),
    text("Some accounts hold free resets that start their limits over. These choose how CrazyAgent uses them.", "muted"),
    ...(await held(host, settings)),
    list(
      line("spend_confirm", "Spend confirmation", settings.spend_confirm, CONFIRM_HELP[settings.spend_confirm]),
      line("all_limited", "When every pool account is limited", settings.all_limited, limitedHelp),
      line("resets_source", "Claude free resets", settings.resets_source, SOURCE_HELP[settings.resets_source]),
    ),
    ...saveNotice(),
  );
}
return { spendPage };
})();

const { reply } = __m0;
const { metricsAct, metricsPage } = __m9;
const { save } = __m8;
const { resetsAct } = __m6;
const { spendPage } = __m10;

const KINDS = ["model.ModelChanged"];

async function render(host      , input             )                       {
  if (input.page === "spend") return reply(await spendPage(host), KINDS);
  const { tree, keep } = await metricsPage(host, input.keep ?? "");
  return reply(tree, KINDS, keep === undefined ? {} : { keep });
}

async function act(host      , action                                                                             )                {
  const [verb, field = ""] = action.id.split(":");
  if (verb === "money") await save(host, field, String(action.inputs[field] ?? ""));
  else if (verb === "reset") await resetsAct(host, action.id);
  else await metricsAct(host, action.id, action.inputs);
}

export { render, act };
