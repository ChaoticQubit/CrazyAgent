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
function encodeStatus(value        )       {
  return {
    state: value.state,
    login: value.login,
    method: value.method,
    user_code: value.user_code,
    url: value.url,
    expires_ms: value.expires_ms === null ? null : encodeU64(value.expires_ms),
    problem: value.problem,
  };
}

function decodeStatus(value      )         {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_status");
  }
  const record = value                                    ;
  return {
    state: record.state               ,
    login: record.login                 ,
    method: record.method                       ,
    user_code: record.user_code                 ,
    url: record.url                 ,
    expires_ms: record.expires_ms === null ? null : decodeU64(record.expires_ms),
    problem: record.problem                 ,
  };
}

function encodeRepoPage(value          )       {
  return {
    items: value.items,
    more: value.more,
    read_ms: value.read_ms === null ? null : encodeU64(value.read_ms),
    loading: value.loading,
    problem: value.problem,
  };
}

function decodeRepoPage(value      )           {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_repo_page");
  }
  const record = value                                    ;
  return {
    items: record.items                   ,
    more: record.more           ,
    read_ms: record.read_ms === null ? null : decodeU64(record.read_ms),
    loading: record.loading           ,
    problem: record.problem                 ,
  };
}

function encodeOwnerList(value           )       {
  return {
    logins: value.logins,
    more: value.more,
    read_ms: value.read_ms === null ? null : encodeU64(value.read_ms),
    loading: value.loading,
    problem: value.problem,
  };
}

function decodeOwnerList(value      )            {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_owner_list");
  }
  const record = value                                    ;
  return {
    logins: record.logins                     ,
    more: record.more           ,
    read_ms: record.read_ms === null ? null : decodeU64(record.read_ms),
    loading: record.loading           ,
    problem: record.problem                 ,
  };
}

function encodeRuleReport(value            )       {
  return {
    full_name: value.full_name,
    is_private: value.is_private,
    rules: value.rules,
    checks: value.checks,
    read_ms: value.read_ms === null ? null : encodeU64(value.read_ms),
    loading: value.loading,
    problem: value.problem,
  };
}

function decodeRuleReport(value      )             {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_rule_report");
  }
  const record = value                                    ;
  return {
    full_name: record.full_name                 ,
    is_private: record.is_private           ,
    rules: record.rules                        ,
    checks: record.checks                     ,
    read_ms: record.read_ms === null ? null : decodeU64(record.read_ms),
    loading: record.loading           ,
    problem: record.problem                 ,
  };
}

function encodeEnded(value       )       {
  return {
    job: value.job,
    project: value.project,
    code: value.code,
    output: encodeBytes(value.output),
    ended_ms: encodeU64(value.ended_ms),
  };
}

function decodeEnded(value      )        {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_ended");
  }
  const record = value                                    ;
  return {
    job: record.job          ,
    project: record.project                 ,
    code: record.code                 ,
    output: decodeBytes(record.output),
    ended_ms: decodeU64(record.ended_ms),
  };
}

const STATUS             = {
  name: "github.status",
  tier: "t2",
  needs: "github.read",
};

function status(host      )                          {
  return call(host, STATUS, {}, decodeStatus);
}

const SIGN_IN             = {
  name: "github.sign_in",
  tier: "t2",
  needs: "github.account",
};

function signIn(host      )                        {
  return call(host, SIGN_IN, {}, () => null);
}

const CANCEL_SIGN_IN             = {
  name: "github.cancel_sign_in",
  tier: "t2",
  needs: "github.account",
};

function cancelSignIn(host      )                        {
  return call(host, CANCEL_SIGN_IN, {}, () => null);
}

const USE_CLI             = {
  name: "github.use_cli",
  tier: "t2",
  needs: "github.write",
};

function useCli(host      )                        {
  return call(host, USE_CLI, {}, () => null);
}

const SAVE_TOKEN             = {
  name: "github.save_token",
  tier: "t2",
  needs: "github.account",
};

function saveToken(host      )                        {
  return call(host, SAVE_TOKEN, {}, () => null);
}

const SIGN_OUT             = {
  name: "github.sign_out",
  tier: "t2",
  needs: "github.account",
};

function signOut(host      )                        {
  return call(host, SIGN_OUT, {}, () => null);
}

const REPOS             = {
  name: "github.repos",
  tier: "t2",
  needs: "github.clone",
};

function repos(host      , page        )                            {
  return call(host, REPOS, { page }, decodeRepoPage);
}

const REPOS_LOAD             = {
  name: "github.repos_load",
  tier: "t2",
  needs: "github.clone",
};

function reposLoad(host      , page        )                        {
  return call(host, REPOS_LOAD, { page }, () => null);
}

const CLONE             = {
  name: "github.clone",
  tier: "t2",
  needs: "github.clone",
};

function clone(host      , full_name        )                        {
  return call(host, CLONE, { full_name }, () => null);
}

const CLONE_STATUS             = {
  name: "github.clone_status",
  tier: "t2",
  needs: "github.clone",
};

function cloneStatus(host      )                               {
  return call(host, CLONE_STATUS, {}, (value) => value               );
}

const OWNERS             = {
  name: "github.owners",
  tier: "t2",
  needs: "github.publish",
};

function owners(host      )                             {
  return call(host, OWNERS, {}, decodeOwnerList);
}

const OWNERS_LOAD             = {
  name: "github.owners_load",
  tier: "t2",
  needs: "github.publish",
};

function ownersLoad(host      )                        {
  return call(host, OWNERS_LOAD, {}, () => null);
}

const PUBLISH_START             = {
  name: "github.publish_start",
  tier: "t2",
  needs: "github.publish",
};

function publishStart(host      , project        , plan      )                        {
  return call(host, PUBLISH_START, { project, plan }, () => null);
}

const PUBLISH             = {
  name: "github.publish",
  tier: "t2",
  needs: "github.publish",
};

function publish(host      , project        )                           {
  return call(host, PUBLISH, { project }, (value) => value           );
}

const PUBLISH_APPROVE             = {
  name: "github.publish_approve",
  tier: "t2",
  needs: "github.publish",
};

function publishApprove(
  host      ,
  project        ,
  account        ,
  full_name        ,
  is_private         ,
  description        ,
  docs         ,
  sends        ,
  older                   ,
  older_count        ,
  lines        ,
)                        {
  return call(
    host,
    PUBLISH_APPROVE,
    {
      project,
      account,
      full_name,
      is_private,
      description,
      docs,
      sends,
      older,
      older_count,
      lines,
    },
    () => null,
  );
}

const PUBLISH_EXCLUDE             = {
  name: "github.publish_exclude",
  tier: "t2",
  needs: "github.publish",
};

function publishExclude(host      , project        , path        )                        {
  return call(host, PUBLISH_EXCLUDE, { project, path }, () => null);
}

const PUBLISH_RECHECK             = {
  name: "github.publish_recheck",
  tier: "t2",
  needs: "github.publish",
};

function publishRecheck(host      , project        )                        {
  return call(host, PUBLISH_RECHECK, { project }, () => null);
}

const PUBLISH_CONTINUE             = {
  name: "github.publish_continue",
  tier: "t2",
  needs: "github.publish",
};

function publishContinue(host      , project        )                        {
  return call(host, PUBLISH_CONTINUE, { project }, () => null);
}

const PUBLISH_DISCARD             = {
  name: "github.publish_discard",
  tier: "t2",
  needs: "github.publish",
};

function publishDiscard(host      , project        )                        {
  return call(host, PUBLISH_DISCARD, { project }, () => null);
}

const PROMPT             = {
  name: "github.prompt",
  tier: "t2",
  needs: "github.publish",
};

function prompt(host      , project        )                           {
  return call(host, PROMPT, { project }, (value) => value           );
}

const PROMPT_LOAD             = {
  name: "github.prompt_load",
  tier: "t2",
  needs: "github.publish",
};

function promptLoad(host      , project        )                        {
  return call(host, PROMPT_LOAD, { project }, () => null);
}

const ANSWER_PROMPT             = {
  name: "github.answer_prompt",
  tier: "t2",
  needs: "github.publish",
};

function answerPrompt(
  host      ,
  project        ,
  answer              ,
)                        {
  return call(host, ANSWER_PROMPT, { project, answer }, () => null);
}

const DEFAULTS             = {
  name: "github.defaults",
  tier: "t2",
  needs: "github.read",
};

function defaults(host      )                                         {
  return call(host, DEFAULTS, {}, (value) => value                         );
}

const SAVE_DEFAULTS             = {
  name: "github.save_defaults",
  tier: "t2",
  needs: "github.publish",
};

function saveDefaults(host      , rules                       )                        {
  return call(host, SAVE_DEFAULTS, { rules }, () => null);
}

const RULES             = {
  name: "github.rules",
  tier: "t2",
  needs: "github.publish",
};

function rules(host      , project        )                              {
  return call(host, RULES, { project }, decodeRuleReport);
}

const RULES_LOAD             = {
  name: "github.rules_load",
  tier: "t2",
  needs: "github.publish",
};

function rulesLoad(host      , project        )                        {
  return call(host, RULES_LOAD, { project }, () => null);
}

const SET_RULE             = {
  name: "github.set_rule",
  tier: "t2",
  needs: "github.publish",
};

function setRule(
  host      ,
  project        ,
  rule        ,
  on         ,
)                        {
  return call(host, SET_RULE, { project, rule, on }, () => null);
}

const TAKE             = {
  name: "github.take",
  tier: "t2",
  needs: "github.drain",
};

function take(host      , now_ms        )                               {
  return call(host, TAKE, { now_ms: encodeU64(now_ms) }, (value) => value               );
}

const RUN             = {
  name: "github.run",
  tier: "t2",
  needs: "github.drain",
};

function run(host      , work      )                         {
  return call(host, RUN, { work }, decodeEnded);
}

const FINISH             = {
  name: "github.finish",
  tier: "t2",
  needs: "github.drain",
};

function finish(host      , ended       )                        {
  return call(host, FINISH, { ended: encodeEnded(ended) }, () => null);
}

const GITHUB_EVENT_KINDS = ["GithubChanged"]         ;

function decodeGithubEvent(kind        , body      )                     {
  switch (kind) {
    case "GithubChanged":
      return { kind: "GithubChanged", body: body                  };
    default:
      return null;
  }
}
return { encodeStatus, decodeStatus, encodeRepoPage, decodeRepoPage, encodeOwnerList, decodeOwnerList, encodeRuleReport, decodeRuleReport, encodeEnded, decodeEnded, STATUS, status, SIGN_IN, signIn, CANCEL_SIGN_IN, cancelSignIn, USE_CLI, useCli, SAVE_TOKEN, saveToken, SIGN_OUT, signOut, REPOS, repos, REPOS_LOAD, reposLoad, CLONE, clone, CLONE_STATUS, cloneStatus, OWNERS, owners, OWNERS_LOAD, ownersLoad, PUBLISH_START, publishStart, PUBLISH, publish, PUBLISH_APPROVE, publishApprove, PUBLISH_EXCLUDE, publishExclude, PUBLISH_RECHECK, publishRecheck, PUBLISH_CONTINUE, publishContinue, PUBLISH_DISCARD, publishDiscard, PROMPT, prompt, PROMPT_LOAD, promptLoad, ANSWER_PROMPT, answerPrompt, DEFAULTS, defaults, SAVE_DEFAULTS, saveDefaults, RULES, rules, RULES_LOAD, rulesLoad, SET_RULE, setRule, TAKE, take, RUN, run, FINISH, finish, GITHUB_EVENT_KINDS, decodeGithubEvent };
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
const { promptLoad } = __m2;
const { adopt, cards, found, home, list: projects } = __m3;
const { button, clean, heading, list, listRow, row, stack, text } = __m0;
const NAMES_PAGE = 32;
const NAME_PAGES_MAX = 8;
const FOUND_PAGE = 32;

const folders                                                                                                      = { after: null, shown: [], turn: 0, next: null, note: "" };

function show(shown                   )       {
  if (JSON.stringify(shown) !== JSON.stringify(folders.shown)) folders.turn += 1;
  folders.shown = shown;
}

async function readNames(host      )                                              {
  const names = new Map                ();
  let after                = null;
  for (let page = 0; page < NAME_PAGES_MAX; page += 1) {
    const read = await projects(host, after, NAMES_PAGE);
    if (!read.ok) return null;
    for (const item of read.value.items) names.set(item.id, item.name);
    after = read.value.items.at(-1)?.id ?? null;
    if (!read.value.more || after === null) break;
  }
  return names;
}

async function takenFolders(host      )                                      {
  const taken = new Set        ();
  let after                = null;
  for (let page = 0; page < NAME_PAGES_MAX; page += 1) {
    const read = await cards(host, after, NAMES_PAGE);
    if (!read.ok) return null;
    for (const card of read.value.cards) taken.add(card.folder);
    after = read.value.cards.at(-1)?.id ?? null;
    if (!read.value.more || after === null) break;
  }
  return taken;
}

async function foundSection(host      , names                                    )                  {
  const saved = await home(host);
  if (!saved.ok || !saved.value.set) {
    show([]);
    return [];
  }
  const note = folders.note === "" ? [] : [text(folders.note, "accent")];
  const taken = await takenFolders(host);
  const read = await found(host, folders.after, FOUND_PAGE);
  if (!read.ok || !read.value.readable || names === null || taken === null) {
    show([]);
    return [stack(heading("In your projects folder"), ...note, text("Couldn't read your projects folder.", "warning"), button("Try again", "retry"))];
  }
  show(read.value.folders.filter((folder) => !taken.has(folder)));
  const last = read.value.folders.at(-1);
  const pager         = [];
  if (folders.after !== null) pager.push(button("First folders", "found:first"));
  if (read.value.more && last !== undefined) pager.push(button("More folders", "found:more"));
  folders.next = last ?? null;
  if (folders.shown.length === 0 && pager.length === 0 && note.length === 0) return [];
  return [stack(
    heading("In your projects folder"),
    ...note,
    ...(folders.shown.length === 0 ? [] : [list(...folders.shown.map((folder, at) =>
      listRow("folder", row(text(clean(folder)), button("Add project", `adopt:${folders.turn}:${at}`)))))]),
    ...(pager.length > 0 ? [row(...pager)] : []),
  )];
}

const WORDS                                   = {
  projects_folder_unknown: "That folder is no longer in your projects folder.",
  fs_scope: "That folder's name can't be used for a project.",
};

const CHANGED = "The list of folders changed, so nothing was added. Press Add project on the folder you want.";

async function addFolder(host      , turn        , at        )                {
  if (turn !== folders.turn) {
    folders.note = CHANGED;
    return;
  }
  const folder = folders.shown[at];
  if (folder === undefined) return;
  const added = await adopt(host, folder);
  if (added.ok) await promptLoad(host, added.value.id);
  folders.note = added.ok ? clean(`${added.value.name} was added.`) : refusal(added.refusal);
}

function refusal(value         )         {
  const code = "code" in value ? value.code : value.kind;
  return Object.hasOwn(WORDS, code) ? WORDS[code]  : clean(`Couldn't add the folder (${code}).`);
}
return { folders, readNames, foundSection, addFolder };
})();

const __m5 = (() => {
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

const __m6 = (() => {
const { counts } = __m5;
const { actionable, button, clean, heading, list, listRow, row, stack, text } = __m0;
const NEEDS_SHOWN = 3;
const NEEDS_MAX = 60;
const COUNT_PAGES_MAX = 4;

async function readCounts(host      )                                          {
  const found                 = [];
  let after                = null;
  for (let page = 0; page < COUNT_PAGES_MAX; page += 1) {
    const read = await counts(host, after);
    if (!read.ok) return null;
    found.push(...read.value.counts.filter((item) => item.pending > 0));
    after = read.value.next;
    if (after === null) break;
  }
  return found;
}

function needs(waiting                         , names                             , owned                    )         {
  const all         = [];
  for (const { project, pending } of waiting) {
    if (!actionable(project)) continue;
    const words = pending === 1 ? "1 question waits for you." : `${pending} questions wait for you.`;
    all.push({ icon: "inbox", text: clean(`${names.get(project) ?? project}: ${words}`), action: "Answer", id: `go:project:questions:${project}` });
  }
  const unsigned = new Map                   ();
  for (const account of owned.filter((each) => !each.signed_in)) {
    const same = `${account.provider}\n${account.label}`;
    unsigned.set(same, [...unsigned.get(same) ?? [], account]);
  }
  for (const [first, ...rest] of unsigned.values()) {
    const words = rest.length === 0
      ? `${first .label} isn't signed in.`
      : `${rest.length + 1} ${first .provider} accounts named ${first .label} aren't signed in.`;
    all.push({ icon: "user-round", text: clean(words), action: "Open accounts", id: "go:settings:accounts" });
  }
  return all.slice(0, NEEDS_MAX);
}

function needsList(waiting                                , names                             , owned                    , expanded         )         {
  const all = needs(waiting ?? [], names, owned);
  const failed = waiting === null ? [text("Couldn't load your questions.", "warning"), button("Try again", "retry")] : [];
  if (all.length === 0) return failed.length === 0 ? [] : [stack(...failed)];
  const used = new Set        ();
  const rows = (expanded ? all : all.slice(0, NEEDS_SHOWN)).map((need) => {
    const first = !used.has(need.id);
    used.add(need.id);
    return listRow(need.icon, first ? row(text(need.text), button(need.action, need.id)) : text(need.text));
  });
  const more = all.length > NEEDS_SHOWN ? [button(expanded ? "Show fewer" : `Show all (${all.length})`, "needs:toggle")] : [];
  return [stack(heading("Needs you"), ...failed, list(...rows), ...more)];
}
return { readCounts, needsList };
})();

const __m7 = (() => {
const { list: projects, overview, roadmap } = __m3;
const { actionable, button, clean, heading, list, listRow, row, stack, text } = __m0;
const PAGE = 32;
const PAGES = 2;

async function waiting(host      , project        )                           {
  const tabs = await overview(host, project);
  const plan = await roadmap(host, project);
  if (!tabs.ok || !plan.ok) return null;
  return [
    ...(tabs.value.tabs.some((tab) => tab.proposal !== null) ? ["overview"] : []),
    ...(plan.value.proposal !== null ? ["roadmap"] : []),
  ];
}

async function proposalsSection(host      )                  {
  const lines         = [];
  const notes         = [];
  let after                = null;
  let unread = false;
  let more = false;
  for (let page = 0; page < PAGES; page += 1) {
    const listed = await projects(host, after, PAGE);
    if (!listed.ok) return [text("Couldn't check for waiting proposals.", "muted")];
    for (const project of listed.value.items) {
      const found = await waiting(host, project.id);
      if (found === null) unread = true;
      else if (found.length > 0 && actionable(project.id)) {
        lines.push(listRow("file-text", row(
          text(clean(`${project.name}: a proposed ${found.join(" and ")} ${found.length > 1 ? "wait" : "waits"} for you.`)),
          button("Review", `go:project:overview:${project.id}`),
        )));
      }
    }
    const last = listed.value.items.at(-1);
    more = listed.value.more && last !== undefined;
    if (!more) break;
    after = last .id;
  }
  if (unread) notes.push(text("Couldn't check some projects for waiting proposals.", "muted"));
  if (lines.length + notes.length === 0) return [];
  if (more) notes.push(text("Only the first 64 projects are checked here.", "muted"));
  return [stack(heading("Proposals"), ...(lines.length === 0 ? [] : [list(...lines)]), ...notes)];
}
return { proposalsSection };
})();

const __m8 = (() => {
const { call, encodeU64 } = __m1;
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

const __m9 = (() => {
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

const __m10 = (() => {
const { call } = __m1;
const STATUS             = {
  name: "setup.status",
  tier: "t2",
  needs: "setup.read",
};

function status(host      )                                   {
  return call(host, STATUS, {}, (value) => value                   );
}

const RUN             = {
  name: "setup.run",
  tier: "t3",
  needs: "setup.write",
};

function run(host      , id        )                        {
  return call(host, RUN, { id }, () => null);
}

const REMOVE             = {
  name: "setup.remove",
  tier: "t3",
  needs: "setup.write",
};

function remove(host      , id        )                        {
  return call(host, REMOVE, { id }, () => null);
}

const SKIPPED             = {
  name: "setup.skipped",
  tier: "t2",
  needs: "setup.read",
};

function skipped(host      )                                     {
  return call(host, SKIPPED, {}, (value) => value                     );
}

const SKIP             = {
  name: "setup.skip",
  tier: "t3",
  needs: "setup.write",
};

function skip(host      , step        )                        {
  return call(host, SKIP, { step }, () => null);
}

const SETUP_EVENT_KINDS = ["SetupQueued", "SetupSkipped"]         ;

function decodeSetupEvent(kind        , body      )                    {
  switch (kind) {
    case "SetupQueued":
      return { kind: "SetupQueued", body: body                };
    case "SetupSkipped":
      return { kind: "SetupSkipped", body: body                 };
    default:
      return null;
  }
}
return { STATUS, status, RUN, run, REMOVE, remove, SKIPPED, skipped, SKIP, skip, SETUP_EVENT_KINDS, decodeSetupEvent };
})();

const __m11 = (() => {
const { accounts } = __m9;
const ACCOUNTS_PAGE = 32;
const ACCOUNT_PAGES = 2;

async function firstAccounts(host      )                                     {
  const found            = [];
  let after                       = null;
  for (let page = 0; page < ACCOUNT_PAGES; page += 1) {
    const read = await accounts(host, after, ACCOUNTS_PAGE);
    if (!read.ok) return null;
    found.push(...read.value.items);
    const last                      = read.value.items.at(-1);
    if (!read.value.more || last === undefined) break;
    after = last.id;
  }
  return found;
}

function firstRun(
  harnesses                              ,
  owned                           ,
  tools                        ,
  skipped                   ,
  picked = false,
  profiled                 = null,
)           {
  const signedIn = owned === null ? null : owned.some((account) => account.signed_in);
  const done                                 = {
    profile: profiled,
    tools: tools === null ? null : !tools.some((one) => one.installable && one.path === null),
    harnesses: harnesses === null
      ? null
      : harnesses.every((one) => one.path !== null) || picked,
    accounts: signedIn,
  };
  const over = harnesses === null || (signedIn !== false && harnesses.some((one) => one.path !== null));
  const order                    = ["profile", "tools", "harnesses", "accounts"];
  const current = over ? undefined : order.find((step) => done[step] === false && !skipped.includes(step));
  return { done, current: current ?? null };
}
return { firstAccounts, firstRun };
})();

const __m12 = (() => {
const { list: harnesses } = __m8;
const { accounts, pools } = __m9;
const { home } = __m3;
const { skipped, status } = __m10;
const { button, clean, el, heading, list, listRow, row, stack, text } = __m0;
const { firstAccounts, firstRun } = __m11;
async function readSetup(host      )                 {
  const owned = await firstAccounts(host);
  const grouped = await pools(host);
  const listed = await harnesses(host);
  const tools = await status(host);
  const left = await skipped(host);
  const folder = await home(host);
  return {
    accounts: owned,
    pools: grouped.ok ? grouped.value.pools.length : null,
    harnesses: listed.ok ? listed.value : null,
    tools: tools.ok ? tools.value : null,
    skipped: left.ok ? left.value : [],
    folderUnset: folder.ok && !folder.value.set,
  };
}

function accountBody(owned                    )         {
  const usable = owned.filter((account) => account.signed_in);
  if (usable.length === 1) return clean(`${usable[0] .label} is ready for agents.`);
  if (usable.length > 1) return `${usable.length} accounts are ready for agents.`;
  if (owned.length > 0) return "No account is ready for agents yet. Sign one in or check its key or URL.";
  return "Sign in with ChatGPT or Claude, or add an API key or local model.";
}

function step(title        , done         , body        , action        , id               )       {
  return listRow(
    done ? "circle-check" : "circle-dashed",
    row(heading(title), el({ kind: "status_chip", text: done ? "Done" : "To do", tone: done ? "success" : "muted" })),
    text(body, "muted"),
    ...(id === null ? [] : [button(action, id)]),
  );
}

function harnessBody(listed                       )         {
  const ready = listed.filter((one) => one.path !== null).length;
  return `${ready} of ${listed.length} harnesses ready on this computer.`;
}

function toolBody(tools                 )         {
  const missing = tools.filter((one) => one.installable && one.path === null).map((one) => one.id);
  return missing.length === 0 ? "The tools agents need are installed." : clean(`Missing: ${missing.join(", ")}.`);
}

function setupPanel(setup       , linked         )         {
  if (setup.folderUnset || setup.accounts === null || setup.pools === null) return [];
  if (firstRun(setup.harnesses, setup.accounts, setup.tools, setup.skipped).current !== null) return [];
  const accountsDone = setup.accounts.some((account) => account.signed_in);
  const poolsDone = setup.pools > 0;
  const toolsDone = setup.tools === null ? null : !setup.tools.some((one) => one.installable && one.path === null);
  const harnessesDone = setup.harnesses !== null && setup.harnesses.length > 0 && setup.harnesses.every((one) => one.path !== null);
  if (accountsDone && poolsDone && toolsDone !== false) return [];
  const steps                                  = [
    { done: accountsDone, line: step("Add an account", accountsDone, accountBody(setup.accounts), setup.accounts.length === 0 ? "Add account" : "Open accounts", linked ? null : "go:settings:accounts") },
    { done: poolsDone, line: step("Create a pool", poolsDone, "Group up to 15 accounts for your projects to use.", "Create pool", "go:settings:pools") },
    ...(setup.harnesses === null ? [] : [{ done: harnessesDone, line: step("Check your harnesses", harnessesDone, harnessBody(setup.harnesses), "View harnesses", toolsDone === false ? null : "go:settings:harnesses") }]),
    ...(setup.tools === null ? [] : [{ done: toolsDone === true, line: step("Install tools", toolsDone === true, toolBody(setup.tools), "Set up tools", toolsDone === false ? "go:settings:harnesses" : null) }]),
  ];
  return [stack(
    heading("Get set up"),
    text(`${steps.filter((one) => one.done).length} of ${steps.length} done`, "muted"),
    list(...steps.map((one) => one.line)),
  )];
}
return { readSetup, setupPanel };
})();

const { reply, stack } = __m0;
const { addFolder, folders, foundSection, readNames } = __m4;
const { needsList, readCounts } = __m6;
const { proposalsSection } = __m7;
const { readSetup, setupPanel } = __m12;
const { firstAccounts } = __m11;

const NEEDS_KINDS = ["questions.QuestionAsked", "questions.QuestionSettled", "projects.ProjectsChanged", "model.ModelChanged"];
const FOUND_KINDS = ["projects.ProjectsChanged", "setup.SetupQueued", "setup.SetupSkipped", "window.Focused"];
const SETUP_KINDS = [
  "projects.ProjectsChanged",
  "model.ModelChanged",
  "harness.HarnessPathChosen",
  "installer.HarnessQueued",
  "installer.HarnessInstallEnded",
  "setup.SetupQueued",
  "setup.SetupSkipped",
];
const DONE = "done";

let expanded = false;

async function needsPage(host      )                       {
  const owned = await firstAccounts(host);
  const waiting = await readCounts(host);
  const names = await readNames(host);
  const needs = needsList(waiting, names ?? new Map(), owned ?? [], expanded);
  return reply(stack(...needs, ...await proposalsSection(host)), NEEDS_KINDS);
}

async function setupPage(host      , keep                    )                       {
  if (keep === DONE) return reply(stack(), [], { keep: DONE });
  const setup = await readSetup(host);
  const linked = setup.accounts?.some((account) => !account.signed_in) ?? false;
  const finished = (setup.accounts?.some((account) => account.signed_in) ?? false) && (setup.pools ?? 0) > 0
    && (setup.tools?.every((tool) => !tool.installable || tool.path !== null) ?? false);
  return reply(stack(...setupPanel(setup, linked)), SETUP_KINDS, finished ? { keep: DONE } : {});
}

async function render(host      , input             )                       {
  if (input.page === "found") return reply(stack(...await foundSection(host, await readNames(host))), FOUND_KINDS);
  if (input.page === "setup") return setupPage(host, input.keep);
  return needsPage(host);
}

async function act(host      , action                         )                {
  folders.note = "";
  if (action.id === "needs:toggle") expanded = !expanded;
  else if (action.id === "found:first") folders.after = null;
  else if (action.id === "found:more") folders.after = folders.next;
  else if (action.id.startsWith("adopt:")) {
    const [turn, at] = action.id.slice("adopt:".length).split(":");
    await addFolder(host, Number(turn), Number(at));
  }
}

export { render, act };
