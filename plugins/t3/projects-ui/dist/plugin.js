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

const __m1 = (() => {
const { call, decodeBytes, decodeU64, encodeBytes, encodeU64 } = __m0;
function encodeRunView(value         )       {
  return {
    run: encodeU64(value.run),
    project: value.project,
    workflow: value.workflow,
    block: value.block,
    step: value.step,
    state: encodeBytes(value.state),
    paused: value.paused,
    gaps: value.gaps,
  };
}

function decodeRunView(value      )          {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_run_view");
  }
  const record = value                                    ;
  return {
    run: decodeU64(record.run),
    project: record.project          ,
    workflow: record.workflow          ,
    block: record.block                 ,
    step: record.step          ,
    state: decodeBytes(record.state),
    paused: record.paused                 ,
    gaps: record.gaps          ,
  };
}

function encodeRunItem(value         )       {
  return {
    run: encodeU64(value.run),
    gaps: value.gaps,
  };
}

function decodeRunItem(value      )          {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_run_item");
  }
  const record = value                                    ;
  return {
    run: decodeU64(record.run),
    gaps: record.gaps          ,
  };
}

function encodeRunPage(value         )       {
  return {
    runs: value.runs.map(encodeRunItem),
    more: value.more,
  };
}

function decodeRunPage(value      )          {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_run_page");
  }
  const record = value                                    ;
  return {
    runs: (record.runs                   ).map(decodeRunItem),
    more: record.more           ,
  };
}

function encodeRecoveryItem(value              )       {
  return {
    run: encodeU64(value.run),
    project: value.project,
    workflow: value.workflow,
    block: value.block,
    reason: value.reason,
    retry: value.retry,
  };
}

function decodeRecoveryItem(value      )               {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_recovery_item");
  }
  const record = value                                    ;
  return {
    run: decodeU64(record.run),
    project: record.project          ,
    workflow: record.workflow          ,
    block: record.block          ,
    reason: record.reason          ,
    retry: record.retry           ,
  };
}

function encodeRecoveryBanner(value                )       {
  return {
    runs: value.runs.map(encodeRecoveryItem),
  };
}

function decodeRecoveryBanner(value      )                 {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_recovery_banner");
  }
  const record = value                                    ;
  return {
    runs: (record.runs                   ).map(decodeRecoveryItem),
  };
}

const START             = {
  name: "workflow.start",
  tier: "t3",
  needs: "workflow.start",
};

function start(
  host      ,
  project        ,
  workflow        ,
  input            ,
)                          {
  return call(host, START, { project, workflow, input: encodeBytes(input) }, decodeU64);
}

const STATUS             = {
  name: "workflow.status",
  tier: "t1",
  needs: "workflow.read",
};

function status(host      , run        )                           {
  return call(host, STATUS, { run: encodeU64(run) }, decodeRunView);
}

const RUNS             = {
  name: "workflow.runs",
  tier: "t1",
  needs: "workflow.read",
};

function runs(host      , after               , limit        )                           {
  return call(
    host,
    RUNS,
    {
      after: after === null ? null : encodeU64(after),
      limit,
    },
    decodeRunPage,
  );
}

const BLOCK_DONE             = {
  name: "workflow.block_done",
  tier: "t2",
  needs: "workflow.block",
};

function blockDone(
  host      ,
  run        ,
  step        ,
  block        ,
  item               ,
  outcome         ,
  output            ,
)                             {
  return call(
    host,
    BLOCK_DONE,
    {
      run: encodeU64(run),
      step,
      block,
      item,
      outcome,
      output: encodeBytes(output),
    },
    (value) => value             ,
  );
}

const CANCEL             = {
  name: "workflow.cancel",
  tier: "t3",
  needs: "workflow.cancel",
};

function cancel(host      , run        )                        {
  return call(host, CANCEL, { run: encodeU64(run) }, () => null);
}

const RESUME             = {
  name: "workflow.resume",
  tier: "t1",
  needs: "workflow.resume",
};

function resume(host      )                          {
  return call(host, RESUME, {}, (value) => value          );
}

const RECOVERY             = {
  name: "workflow.recovery",
  tier: "t1",
  needs: "workflow.read",
};

function recovery(host      , project        )                                  {
  return call(host, RECOVERY, { project }, decodeRecoveryBanner);
}

const RETRY             = {
  name: "workflow.retry",
  tier: "t3",
  needs: "workflow.recover",
};

function retry(host      , run        )                        {
  return call(host, RETRY, { run: encodeU64(run) }, () => null);
}

const DISMISS             = {
  name: "workflow.dismiss",
  tier: "t3",
  needs: "workflow.recover",
};

function dismiss(host      , run        )                        {
  return call(host, DISMISS, { run: encodeU64(run) }, () => null);
}

function decodeWorkflowRunStarted(value      )                     {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_workflow_run_started");
  }
  const record = value                                    ;
  return {
    run: decodeU64(record.run),
    project: record.project          ,
    workflow: record.workflow          ,
  };
}

function decodeWorkflowBlockStarted(value      )                       {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_workflow_block_started");
  }
  const record = value                                    ;
  return {
    run: decodeU64(record.run),
    step: record.step          ,
    block: record.block          ,
    kind: record.kind          ,
    index: record.index                 ,
    item: record.item                 ,
  };
}

function decodeWorkflowStepped(value      )                  {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_workflow_stepped");
  }
  const record = value                                    ;
  return {
    run: decodeU64(record.run),
    step: record.step          ,
    block: record.block          ,
    outcome: record.outcome           ,
    item: record.item                 ,
    delta: record.delta          ,
  };
}

function decodeWorkflowRunEnded(value      )                   {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_workflow_run_ended");
  }
  const record = value                                    ;
  return {
    run: decodeU64(record.run),
    reason: record.reason          ,
    gaps: record.gaps          ,
  };
}

const WORKFLOW_EVENT_KINDS = [
  "WorkflowRunStarted",
  "WorkflowBlockStarted",
  "WorkflowStepped",
  "WorkflowRunEnded",
]         ;

function decodeWorkflowEvent(kind        , body      )                       {
  switch (kind) {
    case "WorkflowRunStarted":
      return { kind: "WorkflowRunStarted", body: decodeWorkflowRunStarted(body) };
    case "WorkflowBlockStarted":
      return { kind: "WorkflowBlockStarted", body: decodeWorkflowBlockStarted(body) };
    case "WorkflowStepped":
      return { kind: "WorkflowStepped", body: decodeWorkflowStepped(body) };
    case "WorkflowRunEnded":
      return { kind: "WorkflowRunEnded", body: decodeWorkflowRunEnded(body) };
    default:
      return null;
  }
}
return { encodeRunView, decodeRunView, encodeRunItem, decodeRunItem, encodeRunPage, decodeRunPage, encodeRecoveryItem, decodeRecoveryItem, encodeRecoveryBanner, decodeRecoveryBanner, START, start, STATUS, status, RUNS, runs, BLOCK_DONE, blockDone, CANCEL, cancel, RESUME, resume, RECOVERY, recovery, RETRY, retry, DISMISS, dismiss, decodeWorkflowRunStarted, decodeWorkflowBlockStarted, decodeWorkflowStepped, decodeWorkflowRunEnded, WORKFLOW_EVENT_KINDS, decodeWorkflowEvent };
})();

const __m2 = (() => {
const { call, decodeBytes, decodeU64, encodeBytes, encodeU64 } = __m0;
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
const { call, decodeBytes, decodeU64, encodeBytes, encodeU64 } = __m0;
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

const __m5 = (() => {
const { call, decodeBytes, decodeU64, encodeBytes, encodeU64 } = __m0;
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

const __m6 = (() => {
const { call, decodeU64, encodeU64 } = __m0;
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

const __m7 = (() => {
const { list } = __m3;
const { button, clean, el, heading, row, text } = __m4;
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

const __m8 = (() => {
const { pools, savePool } = __m6;
const { actionable, button, clean, el, heading, stack, text } = __m4;
const { codeOf } = __m7;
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

const __m9 = (() => {
const { button, clean, el, heading, stack, text } = __m4;
function codeOf(refusal         )         {
  return "code" in refusal ? refusal.code : refusal.kind;
}

function failed(what        , refusal         , sentences                                   = {})       {
  const code = codeOf(refusal);
  return { tone: "danger", text: Object.hasOwn(sentences, code) ? sentences[code]  : clean(`${what} (${code})`) };
}

const top = (title        , line        )       => stack(heading(title), text(line, "muted"));

const noted = (note      )         => (note === null ? [] : [el({ kind: "notice", text: note.text, tone: note.tone })]);

const unread = (sentence        )       =>
  stack(el({ kind: "load_error", text: sentence }), button("Try again", "retry"));
return { codeOf, failed, top, noted, unread };
})();

const __m10 = (() => {
const { home } = __m3;
const { button, clean, list, listRow, row, stack, text } = __m4;
const { codeOf, failed, noted, top, unread } = __m9;
const SENTENCES                                   = {
  projects_home_set: "Your projects folder is already set. Use Move projects folder to change it.",
  projects_home_unset: "Choose your projects folder first.",
  projects_home_missing: "That folder doesn't exist. Choose another one.",
  projects_home_not_folder: "Choose a folder, not a file or a link.",
  projects_home_unsafe: "Choose a separate folder for your projects, not your home folder or a system folder.",
  home_move_agents_open: "Some agents have work that isn't accepted or discarded yet. Accept or discard it in each project, then move the folder.",
  home_move_terminals_open: "Close your projects' terminals first, those in their editors too.",
  projects_terminals_unended: "A program started in a project's terminal may still be running, so nothing was moved. Restart this computer to end it for sure.",
  home_move_trashing: "A project's folder is on its way to the Trash, so nothing was moved. Try again in a minute.",
  home_move_agents_unknown: "CrazyAgent can't check your agents, so it won't move the folder. Restart CrazyAgent, then try again.",
  home_clone_running: "A repository is being cloned into your projects folder. Try again when it is done.",
  home_move_same: "This is already your projects folder.",
  home_move_nested: "Choose a projects folder that isn't inside the current one.",
  home_destination_exists: "The new folder already has a folder with one of your project names. Rename one of them first.",
  home_move_unreadable: "Your projects folder can't be read. Check its permissions.",
  home_move_too_many: "Your projects folder holds more than 512 folders, more than CrazyAgent moves at once. Move some out, then try again. Nothing was moved.",
  home_move_in_progress: "An earlier move stopped part way. Finish or undo it in Settings, under Projects folder.",
  move_project_in_progress: "A project is being moved. Try again when it is done.",
  home_move_partial: "Some projects were moved and couldn't be moved back. Finish or undo the move in Settings, under Projects folder.",
  home_move_folder_missing: "A project folder is in neither place. Put it back into one of the two folders, then try again.",
  home_copy_unverified: "Two copies of a project differ. Keep the one you want, then try again. Nothing was removed.",
  home_move_failed: "Couldn't move the folder. Nothing was removed. Try again.",
};

let note       = null;

async function chooseFolder(host      )                {
  const answer = await host.call("owner.set_projects_folder", {});
  return "ok" in answer ? null : problem("Couldn't set your projects folder.", answer.refused);
}

function problem(what        , refusal         )       {
  return codeOf(refusal) === "owner_declined" ? null : failed(what, refusal, SENTENCES);
}

async function draw(host      )                {
  const head = top("Projects folder", "CrazyAgent keeps each project in its own folder inside this one.");
  const status = await home(host);
  if (!status.ok) return unread("Couldn't read your projects folder.");
  const { set, readable, unfinished, path } = status.value;
  if (unfinished) {
    return stack(
      head,
      ...noted(note),
      text("A move of your projects folder stopped part way, so projects may be in both folders.", "warning"),
      row(button("Finish moving", "home:finish", [], { look: "primary" }), button("Undo the move", "home:undo")),
    );
  }
  return stack(
    head,
    ...noted(note),
    list(listRow("folder", row(text(!set ? "No projects folder yet. Choose one to start." : readable ? "Your projects folder is set up."
      : "Your projects folder can't be read. Check its permissions.", set && !readable ? "warning" : "normal"),
    set ? button("Move projects folder", "home:move") : button("Choose folder", "home:set")))),
    ...(path === null || path === undefined ? [] : [text(clean(path), "muted")]),
  );
}

async function change(host      , move         )                {
  if (!move) {
    note = await chooseFolder(host);
    return;
  }
  const answer = await host.call("projects.move_home", {});
  note = "ok" in answer
    ? { tone: "success", text: "Your projects moved to the new folder." }
    : problem("Couldn't move your projects folder.", answer.refused);
}

async function end(host      , finish         )                {
  const answer = await host.call("projects.end_move", { finish });
  note = "ok" in answer
    ? { tone: "success", text: finish ? "Your projects moved to the new folder." : "The move was undone." }
    : problem(finish ? "Couldn't finish the move." : "Couldn't undo the move.", answer.refused);
}

function forget()       {
  note = null;
}
return { chooseFolder, draw, change, end, forget };
})();

const __m11 = (() => {
const { call, encodeU64 } = __m0;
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

const __m12 = (() => {
const { button, el, stack, text } = __m4;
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

const __m13 = (() => {
const { find, list } = __m11;
const { accounts, pick, pools } = __m6;
const { actionable, button, row, stack, text } = __m4;
const { words } = __m12;
const HARNESS = "claude-code";
const ACCOUNTS_PAGE = 32;
const NO_POOL = "model_rows_pool";
const NO_ACCOUNT = "model_pick_none";

const SENTENCES                                   = {
  exec_program_missing: "Claude Code wasn't found on this computer.",
  exec_program_replaceable:
    "Someone else who uses this computer could replace the program that was found, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  exec_program_second_name:
    "The program that was found has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. If you installed it with pnpm, install it again with npm or its own installer. If it is Git, uninstall it, then right-click Git's installer and choose \"Run as administrator\". Then try again.",
  workflow_run_failed: "A step of this run failed.",
  workflow_graph_changed: "This build changed how that run works. Dismiss it and start again.",
  workflow_agent_refused: "The agent couldn't be started.",
  workflow_agent_lost: "The agent was lost when the app stopped.",
  workflow_agent_output_lost: "Part of what the agent wrote was lost, so its reply couldn't be used.",
  workflow_agent_output_too_long: "The agent wrote more on one line than can be read.",
  workflow_agent_ended_without_a_result: "The agent stopped before it replied.",
  workflow_agent_reported_an_error: "Claude Code reported an error instead of a reply.",
  workflow_reply_empty: "The agent sent back an empty reply.",
  workflow_reply_has_no_roadmap: "The agent's reply had no roadmap.",
  workflow_reply_has_no_release_process: "The agent's reply had no release process.",
  workflow_reply_has_no_tab: "The agent's reply had no Overview text.",
  workflow_reply_too_long: "The agent's reply was too long to keep.",
  workflow_research_kind_unknown: "This build doesn't know that kind of research.",
  workflow_role_unknown: "This build doesn't know that kind of agent.",
  overview_off: "Overview tabs are off in Project settings.",
  roadmap_status_off: "The roadmap is off in Project settings.",
};

const FIXES                                = {
  agents_project_no_pool: "pool",
  agents_no_account: "pools",
  agents_account_choice_refused: "pools",
  agents_sign_in_missing: "accounts",
  agents_sign_in_expired: "accounts",
  agents_account_key_missing: "accounts",
  agents_account_key_refused: "accounts",
  exec_program_missing: "harnesses",
  exec_program_replaceable: "harnesses",
  exec_program_second_name: "harnesses",
  agents_program_unreadable: "harnesses",
  agents_program_path_not_text: "harnesses",
  agent_access_unavailable: "settings-access",
  agent_policy_invalid: "settings-access",
  shared_folders_missing: "settings-sandbox",
  shared_folders_link: "settings-sandbox",
  shared_folders_too_many: "settings-sandbox",
  shared_folders_need_macos: "settings-sandbox",
  overview_off: "settings-overview",
  roadmap_status_off: "settings-overview",
};

const PAGES                                                             = {
  pools: button("Open Pools", "go:settings:pools"),
  accounts: button("Open Accounts", "go:settings:accounts"),
  harnesses: button("Open Harnesses", "go:settings:harnesses"),
};

function sentence(code        )         {
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code]  : words({ kind: "rejected", code });
}

const settings = (section         , project        )       => button("Open project settings", `go:project:${section}:${project}`);

async function poolButton(host      , project        )                {
  const made = await pools(host);
  return made.ok && made.value.pools.length > 0 && actionable(project) ? settings("settings-pool", project) : PAGES.pools;
}

async function fix(host      , project        , code        )                       {
  const where = Object.hasOwn(FIXES, code) ? FIXES[code]  : null;
  if (where === null) return null;
  if (where === "pool") return poolButton(host, project);
  if (where === "pools" || where === "accounts" || where === "harnesses") return PAGES[where];
  return actionable(project) ? settings(where, project) : null;
}

const blocked = (said        , opens      )       => stack(text(said, "warning"), row(opens));
const signIn = ()       => blocked("Sign in to an account to start agents.", PAGES.accounts);

let lost              = null;

const lostNow = ()                  => (lost === null ? [] : [lost]);

async function blocker(host      , project        )                       {
  lost = null;
  const listed = await list(host);
  const claude = listed.ok ? listed.value.find((harness) => harness.id === HARNESS) : undefined;
  if (listed.ok && (claude?.path ?? null) === null) {
    if (claude?.chosen !== true) return blocked("Install Claude Code to run research and planning.", PAGES.harnesses);
    const other = await find(host, HARNESS);
    if (other.ok && other.value.candidates.length === 0) return blocked("The Claude Code file you chose is gone.", PAGES.harnesses);
    if (other.ok) lost = blocked("The file you chose for Claude Code is gone, so agents run another copy.", PAGES.harnesses);
  }
  const picked = await pick(host, HARNESS, null, project, "");
  if (picked.ok || !("code" in picked.refusal)) return null;
  const { code } = picked.refusal;
  if (code !== NO_POOL && code !== NO_ACCOUNT) return null;
  const held = await accounts(host, null, ACCOUNTS_PAGE);
  if (!held.ok) return null;
  if (code === NO_ACCOUNT) {
    if (!held.value.items.some((account) => account.signed_in)) return signIn();
    return blocked(sentence("agents_no_account"), PAGES.pools);
  }
  if (held.value.items.length === 0) return signIn();
  return blocked("No pool. Pick a pool to start.", await poolButton(host, project));
}
return { sentence, fix, lostNow, blocker };
})();

const __m14 = (() => {
const { createRepository, repository } = __m5;
const { button, clean, heading, row, text } = __m4;
let drawn                                                                 = null;

const listed = (title        , lines                   )         =>
  lines.length === 0 ? [] : [text(title, "muted"), ...lines.map((line) => text(clean(line)))];

const why = (path        )         => {
  if (path.startsWith("and ")) return path;
  return path.endsWith("/")
    ? `${path} (a git repository of its own)`
    : `${path} (looks like it holds a secret)`;
};

async function gitStep(host      , project        , action        )                  {
  drawn = null;
  const read = await repository(host, project);
  if (!read.ok || read.value.state === "ready") return [];
  const held = read.value;
  drawn = { project, held };
  const missing = held.state === "no_repository" ? "a git repository" : "a first commit";
  return [
    heading("Before agents can start"),
    text(`Agents work from a git commit, and this project needs ${missing}. Nothing in your folder changes until you confirm.`),
    ...(held.commit.length === 0 ? [text("The first commit will be empty.", "muted")]
      : [text(`A first commit would hold ${held.files === 1 ? "1 file" : `${held.files} files`}.`), ...listed("Goes into the first commit", held.commit)]),
    ...listed("Stays out", held.left_out.map(why)),
    text("Files your .gitignore lists stay out too.", "muted"),
    row(button("Make the first commit", action)),
  ];
}

async function makeCommit(host      , project        )                          {
  if (drawn === null || drawn.project !== project) return null;
  const { commit, left_out, digest } = drawn.held;
  const made = await createRepository(host, project, commit, left_out, digest);
  return made.ok ? null : made.refusal;
}
return { gitStep, makeCommit };
})();

const __m15 = (() => {
const { setup } = __m3;
const { cancel, dismiss, recovery, retry, runs, start, status } = __m1;
const { gitStep, makeCommit } = __m14;
const { actionable, button, clean, el, heading, list, listRow, row, stack, text } = __m4;
const { codeOf, utf8 } = __m7;
const { blocker, fix, lostNow, sentence } = __m13;
const RUNS_PAGE = 64;
const TITLES                                   = {
  research: "Research",
  planning: "Roadmap planning",
  overview: "Overview",
};
const SENTENCES                                   = {
  workflow_runs_full: "Too many runs are open. Cancel or dismiss one, then try again.",
  workflow_run_unknown: "That run has already ended.",
  workflow_recovery_not_retryable: "That run can't be tried again. Dismiss it instead.",
};
const RESEARCH_FIELD = 0;
const LIST_VALUE = 3;
const ACT = /^run:(git|research|planning|cancel|retry|dismiss):(.+)$/u;

let problem                                                             = null;
let shown = "";

function startInput(kinds                          )             {
  const out           = [];
  const length = (value        ) => out.push(value & 255, (value >> 8) & 255, (value >> 16) & 255, (value >> 24) & 255);
  length(kinds === null ? 0 : 1);
  if (kinds !== null) {
    out.push(RESEARCH_FIELD, LIST_VALUE);
    length(kinds.length);
    for (const kind of kinds) {
      const bytes = utf8(kind);
      length(bytes.length);
      out.push(...bytes);
    }
  }
  return Uint8Array.from(out);
}

const title = (workflow        )         => (Object.hasOwn(TITLES, workflow) ? TITLES[workflow]  : clean(workflow));

const line = (name        , state        , tone                      , why        , ...buttons        )       =>
  listRow(null, row(text(name), el({ kind: "status_chip", text: state, tone })), ...why, row(...buttons));

async function runsSection(host      , project        )                {
  shown = project;
  const listed = await runs(host, null, RUNS_PAGE);
  const failed = await recovery(host, project);
  const picked = await setup(host, project);
  const stuck = failed.ok ? failed.value.runs : [];
  const lines         = [];
  const rows         = [];
  const git = actionable(project) ? await gitStep(host, project, `run:git:${project}`) : [];
  const open = new Set(stuck.map((each) => each.workflow));
  for (const item of listed.ok ? listed.value.runs : []) {
    if (stuck.some((each) => each.run === item.run)) continue;
    const view = await status(host, item.run);
    if (!view.ok || view.value.project !== project) continue;
    const paused = view.value.paused !== null;
    open.add(view.value.workflow);
    rows.push(line(title(view.value.workflow), paused ? "Paused" : "Running", paused ? "warning" : "accent", [],
      button("Cancel", `run:cancel:${item.run}`)));
  }
  const known = listed.ok && failed.ok;
  const offered = known && actionable(project);
  const research = offered && !open.has("research") && picked.ok && picked.value.research.length > 0;
  const planning = offered && !open.has("planning");
  const asked = actionable(project) && (research || planning || stuck.length > 0);
  const block = asked ? await blocker(host, project) : null;
  const fixes = new Set        ();
  for (const each of stuck) {
    const opens = block === null ? await fix(host, project, each.reason) : null;
    const shownAlready = fixes.has(JSON.stringify(opens));
    fixes.add(JSON.stringify(opens));
    rows.push(line(title(each.workflow), "Failed", "warning", [text(sentence(each.reason), "muted")],
      ...(each.retry && block === null ? [button("Retry", `run:retry:${each.run}`)] : []),
      button("Dismiss", `run:dismiss:${each.run}`),
      ...(opens === null || shownAlready ? [] : [opens])));
  }
  if (rows.length > 0) lines.push(list(...rows));
  if (!known) lines.push(text("Couldn't read this project's research and planning.", "warning"));
  const starts         = [];
  if (research) {
    lines.push(text("Research is not running.", "muted"));
    starts.push(button("Start research", `run:research:${project}`));
  }
  if (planning) starts.push(button("Plan roadmap now", `run:planning:${project}`));
  const warned = asked && block === null ? lostNow() : [];
  lines.push(...warned);
  if (block !== null) lines.push(block);
  else if (starts.length > 0) lines.push(row(...starts));
  const note = problem !== null && problem.project === project
    ? [el({ kind: "notice", text: problem.text, tone: "warning" })]
    : [];
  if (lines.length === 0 && note.length === 0) return stack(...git);
  const idle = known && rows.length === 0 && note.length === 0 && block === null && warned.length === 0;
  if (idle) return stack(...git, el({ kind: "fold", title: "Research and planning: nothing is running", open: false }, ...lines));
  return stack(...git, heading("Research and planning"), ...note, ...lines);
}

function said(what        , refusal         )         {
  const code = codeOf(refusal);
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code]  : clean(`${what} (${code})`);
}

async function started(host      , project        , workflow                         ) {
  if (workflow === "planning") return start(host, project, workflow, startInput(null));
  const picked = await setup(host, project);
  return picked.ok ? start(host, project, workflow, startInput(picked.value.research)) : picked;
}

async function runAct(host      , id        )                {
  const [, verb, rest] = ACT.exec(id) ?? [];
  if (verb === undefined || rest === undefined) return;
  if (verb === "git") {
    const refusal = await makeCommit(host, rest);
    problem = refusal === null || codeOf(refusal) === "owner_declined" ? null
      : { project: rest, text: said("Couldn't make the first commit.", refusal) };
    return;
  }
  const starting = verb === "research" || verb === "planning" ? rest : verb === "retry" ? shown : null;
  if (starting !== null && await blocker(host, starting) !== null) {
    problem = null;
    return;
  }
  let done;
  let what = "Couldn't start it.";
  if (verb === "research" || verb === "planning") {
    done = await started(host, rest, verb);
  } else if (/^[0-9]{1,19}$/u.test(rest)) {
    const run = BigInt(rest);
    what = verb === "cancel" ? "Couldn't cancel it." : verb === "retry" ? "Couldn't try it again." : "Couldn't dismiss it.";
    done = await (verb === "cancel" ? cancel : verb === "retry" ? retry : dismiss)(host, run);
  } else {
    return;
  }
  problem = done.ok || codeOf(done.refusal) === "owner_declined"
    ? null
    : { project: verb === "research" || verb === "planning" ? rest : shown, text: said(what, done.refusal) };
}
return { startInput, title, runsSection, runAct };
})();

const __m16 = (() => {
const { clean, el, text } = __m4;
const UNKNOWN = "Publishing didn't work. Try again.";
const PUSH_AGAIN = "Press Try again to send it.";

const SENTENCES                                      = {
  github_not_signed_in: "You're not signed in to GitHub. Sign in on the GitHub settings page.",
  curl_missing: "CrazyAgent needs curl and this computer doesn't have it, so install curl and try again.",
  github_unreachable: "Couldn't reach GitHub. Check your connection and try again.",
  github_rate_limited: "GitHub is limiting requests from your account. Wait a few minutes and try again.",
  github_token_refused: "GitHub no longer accepts your sign-in. Sign out and sign in again on the GitHub settings page.",
  github_access_refused: "GitHub refused access. If it is an organization, allow this sign-in for it on GitHub, then try again.",
  github_reply_invalid: "GitHub's answer couldn't be read. Try again in a few minutes.",
  github_not_granted: "GitHub isn't allowed to do that. Turn the GitHub plugin on and try again.",
  github_job_stale: "A newer request replaced that one. Press it again.",
  github_job_invalid: "The app couldn't run that request. Press it again.",
  github_input_too_large: "Something here is longer than GitHub takes. Shorten it and try again.",
  github_git_missing: "Git wasn't found on this computer. Install it, then try again.",
  github_git_replaceable:
    "Someone else who uses this computer could replace the git that was found, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  github_git_second_name:
    "The git that was found has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. Uninstall this Git. Then install Git for all users: right-click its installer and choose \"Run as administrator\", which needs an administrator once. Then try again.",
  github_orgs_refused: "GitHub did not list your organizations. Allow this sign-in for them on GitHub, then reopen this form.",
  github_orgs_cut: "Only the first organizations are listed.",
  github_scope_missing_read_org: "This sign-in can't see your organizations. Sign in again to publish under one.",
  github_repo_name_invalid: "Use only letters, digits, dots, dashes and underscores in the name.",
  github_repo_name_unsupported: "That name isn't supported. Choose another one.",
  github_repo_name_taken: "A repository with that name is already there. Choose another name.",
  github_repo_maybe_ours: "A repository with that name is there, and this publish may have made it. Check on GitHub.",
  github_repo_description_invalid: "The description is too long or has characters GitHub can't take.",
  github_repo_create_refused: "GitHub refused to create the repository. Check that you may create one under that account.",
  github_repo_not_found: "GitHub no longer shows that repository to your account.",
  github_repo_changed: "Another repository now has that name on GitHub, so nothing was sent to it.",
  github_repo_visibility_mismatch: "GitHub made the repository with another visibility, so nothing was sent to it. Fix or delete it on GitHub.",
  github_publish_approval_differs: "The project or the plan changed since it was shown. Read it again, then press Publish.",
  github_publish_busy: "Too many projects are waiting to publish. Try again shortly.",
  github_publish_running: "This publish is still working. Wait for it to finish.",
  github_publish_stopped: "Publishing stopped before this step finished.",
  github_publish_step_invalid: "That step has passed. The card shows where the publish is now.",
  github_publish_not_started: "There is no publish for this project any more.",
  github_publish_in_progress: "An earlier publish may already have made its repository. Finish or discard it first.",
  github_publish_other_account: "You're signed in to GitHub as someone else now. Sign in with the account that started this.",
  github_publish_project_invalid: "This project can't be published.",
  github_publish_project_missing: "The project's folder can't be found.",
  github_publish_private_folder: "A private folder of the app is in the way. Move it out of the project, then check again.",
  github_publish_unsupported: "Publishing isn't available on this computer yet.",
  github_publish_unsupported_repository: "This project's git setup isn't one that can be published yet.",
  github_publish_not_plain_repo: "This project's git folder is linked or unusual, so it can't be published safely.",
  github_publish_shallow_clone: "This project has only part of its history. Fetch the rest, then check again.",
  github_publish_nested_repository: "A folder inside this project is its own git repository. Leave it out or remove its .git, then check again.",
  github_publish_detached: "The project isn't on a branch. Switch to a branch, then check again.",
  github_publish_head_moved: "The project changed since it was shown, so nothing was sent. Check again.",
  github_publish_files_not_seen: "Not every file could be read before you approved. Look at the list again, then approve.",
  github_publish_older_private_files: "Older commits hold files of this app's own that weren't shown. Check again.",
  github_publish_secret_found: "These files look like they hold secrets, so nothing was published.",
  github_publish_secret_in_history: "The secret is already in a commit. Remove it from the history, then check again.",
  github_publish_exclude_invalid: "That file can't be left out this way. Add your own line and check again.",
  github_publish_ignore_invalid: "The lines have characters git can't take. Fix them and try again.",
  github_publish_ignore_file_invalid: "An ignore file in the project can't be read. Fix it, then check again.",
  github_publish_gitignore_invalid: "The project's .gitignore can't be read or is too large. Fix it, then check again.",
  github_publish_file_invalid: "A file the publish needs to write is a link or a folder. Fix it, then check again.",
  github_publish_file_changed: "A file changed while it was being read. Try again.",
  github_publish_unreadable_file: "A file in the project can't be read. Fix its permissions or leave it out, then check again.",
  github_publish_path_invalid: "A file name in the project can't be published. Rename it or leave it out.",
  github_publish_identity_invalid: "The GitHub account's name can't be used for a commit. Sign in again.",
  github_publish_index_locked: "Another git command is running in the project. Try again when it has finished.",
  github_publish_disk_cannot_lock: "This project is on a disk that has no safe way to lock Git's files, so nothing was changed. Move the project to the disk of this computer, then try again.",
  github_publish_config_locked: "The project's git settings are in use. Try again in a moment.",
  github_publish_sandbox_refused: "This computer refused to run git safely, so nothing was done.",
  github_publish_timed_out: "This took too long and was stopped. Try again.",
  github_publish_too_large: "The project is too large to publish from here. Leave large folders out.",
  github_publish_failed: "Git couldn't finish this step. Try again.",
  github_publish_workflow_scope: "This sign-in may not add GitHub Actions workflows. Sign in again with a token that may.",
  github_publish_origin_kept: "The project already had a remote, so it was left as it is.",
  github_publish_origin_invalid: "The repository's address couldn't be saved in the project.",
  github_publish_left_empty: "You discarded the publish. The empty repository is still on GitHub.",
  github_publish_left_maybe: "You discarded the publish. A repository may still be on GitHub.",
  github_publish_left_pushed: "You discarded the publish after your files were sent. They are on GitHub.",
  github_publish_left_maybe_pushed: "You discarded the publish. Your files may already be on GitHub.",
  github_rules_busy: "The rules are still being changed. Wait a moment, then try again.",
  github_rules_not_published: "Publish this project from its Overview first.",
  github_rule_is_a_file: "That rule is a file written when the project is published.",
  github_rule_unknown: "That rule isn't one the app knows.",
  github_push_failed: `GitHub didn't take the push. ${PUSH_AGAIN}`,
  github_push_stopped: `The push stopped before it finished. ${PUSH_AGAIN}`,
  github_push_timed_out: `The push took too long and was stopped. ${PUSH_AGAIN}`,
  github_push_unsupported: "Pushing isn't available on this computer yet.",
  github_push_commit_invalid: "The commit to send can't be used. Discard and start again.",
  github_push_commit_not_kept: "The checked commit is no longer kept. The project is being looked at again.",
};

const WORDS = /(?<=\.) /u;

const codeOf = (refusal         )         => ("code" in refusal ? refusal.code : refusal.kind);
const sentence = (code        )         => (Object.hasOwn(SENTENCES, code) ? SENTENCES[code]           : UNKNOWN);
const notice = (words        , tone       = "danger")       => el({ kind: "notice", text: words, tone });
const prose = (words        , tone       = "normal")                  =>
  words.split(WORDS).map((part) => text(clean(part), tone));

const RULE_LABELS                                      = {
  squash_only: "Squash merge only",
  delete_head_branches: "Delete branches after merge",
  issues_on: "Issues on",
  wiki_off: "Wiki off",
  projects_off: "Projects off",
  auto_merge_off: "Auto-merge off",
  pull_request: "Changes go through pull requests",
  conversation_resolution: "Resolve conversations before merging",
  no_force_push: "No force pushes to main",
  no_deletion: "Main can't be deleted",
  linear_history: "Linear history",
  required_checks: "Required checks pass before merging",
  signed_commits: "Signed commits",
  tag_protection: "Release tags protected",
  dependabot_alerts: "Dependabot alerts",
  dependabot_security_updates: "Dependabot security updates",
  secret_scanning: "Secret scanning",
  push_protection: "Push protection for secrets",
  private_vulnerability_reporting: "Private vulnerability reporting",
  actions_verified_only: "Actions from GitHub and verified creators only",
  actions_read_only_token: "Read-only token for Actions",
  actions_outside_pr_approval: "Approval for outside contributors' workflows",
  codeql_default_setup: "CodeQL code scanning",
  dependabot_version_updates: "Dependabot version updates",
  security_policy: "Security policy (SECURITY.md)",
};

const ruleLabel = (rule        )         => (Object.hasOwn(RULE_LABELS, rule) ? RULE_LABELS[rule]           : clean(rule));
return { codeOf, sentence, notice, prose, RULE_LABELS, ruleLabel };
})();

const __m17 = (() => {
const { el } = __m4;
const NAMES = ["owner", "name", "description", "visibility", "docs"];

const planInputs = (prefix = "")                    => NAMES.map((name) => `${prefix}${name}`);

const UNSAFE = /[^A-Za-z0-9_.-]+/gu;
const EDGES = /^[-.]+|[-.]+$/gu;
const VISIBILITY = [{ value: "private", label: "Private" }, { value: "public", label: "Public" }];

const repositoryName = (name        )         => name.replace(UNSAFE, "-").slice(0, 100).replace(EDGES, "");

const startingPlan = (owner        , project        )       =>
  ({ owner, name: repositoryName(project), description: "", is_private: true, docs: false });

function planFields(logins                   , plan      , prefix = "")                  {
  const offered = logins.includes(plan.owner) ? logins : [plan.owner, ...logins];
  return [
    el({ kind: "select", id: `${prefix}owner`, label: "Account or organization",
      choices: offered.map((login) => ({ value: login, label: login })), selected: offered.indexOf(plan.owner) }),
    el({ kind: "field", id: `${prefix}name`, label: "Repository name", value: plan.name, multiline: false }),
    el({ kind: "field", id: `${prefix}description`, label: "Description (optional)", value: plan.description, multiline: false }),
    el({ kind: "segmented", id: `${prefix}visibility`, label: "Who can see it", choices: VISIBILITY, selected: plan.is_private ? 0 : 1 }),
    el({ kind: "switch", id: `${prefix}docs`, label: "Also publish the docs folder", on: plan.docs }),
  ];
}

function readPlan(inputs                                  , prefix = "")       {
  const sent = (name        )         => inputs[`${prefix}${name}`] ?? "";
  return {
    owner: sent("owner"),
    name: sent("name").trim(),
    description: sent("description").trim(),
    is_private: sent("visibility") !== "public",
    docs: sent("docs") === "true",
  };
}
return { planInputs, repositoryName, startingPlan, planFields, readPlan };
})();

const __m18 = (() => {
const { owners, ownersLoad, promptLoad, publishStart, status } = __m2;
const { button, el, heading, row, text } = __m4;
const { sentence, codeOf } = __m16;
const { planFields, planInputs, readPlan, repositoryName } = __m17;
const PREFIX = "repo-";
const WAITS = "Sign in to GitHub, or turn publishing off.";
const HOW = "To publish this project, sign in to GitHub first.";

const PUBLISHING             = {
  on: false,
  plan: { owner: "", name: "", description: "", is_private: true, docs: false },
};

const typedPublishing = (inputs                                  )             =>
  ({ on: inputs["publish"] === "true", plan: readPlan(inputs, PREFIX) });

async function signIn(host      )                         {
  const read = await status(host);
  return read.ok && read.value.problem !== "github_sign_in_unavailable" ? read.value : null;
}

const signedIn = (read        )          => read.state === "signed_in" && read.login !== null;

async function openPublishing(host      )                      {
  await ownersLoad(host);
  const read = await signIn(host);
  return { ...PUBLISHING, on: read !== null && signedIn(read) };
}

async function publishingFields(host      , held            )                                                                                   {
  const read = await signIn(host);
  if (read === null) return { trees: [], inputs: [] };
  const toggle = el({ kind: "switch", id: "publish", label: "Publish this project on GitHub", on: held.on });
  const top = [heading("GitHub"), toggle];
  if (!signedIn(read)) {
    return {
      trees: [...top, text(HOW, "muted"), row(button("Open GitHub settings", "go:settings:github", [], { look: "quiet" }))],
      inputs: ["publish"],
    };
  }
  const accounts = await owners(host);
  const plan = { ...held.plan, owner: held.plan.owner === "" ? read.login ?? "" : held.plan.owner };
  return {
    trees: [
      ...top,
      text("Nothing is sent until you have seen it and pressed Publish. Leave the name empty to use the project's.", "muted"),
      ...planFields(accounts.ok ? accounts.value.logins : [], plan, PREFIX),
    ],
    inputs: ["publish", ...planInputs(PREFIX)],
  };
}

async function publishingWaits(host      , held            )                  {
  if (!held.on) return "";
  const read = await signIn(host);
  return read === null || signedIn(read) ? "" : WAITS;
}

async function publishCreated(host      , held            , project                                                )                                                                {
  if (!held.on) {
    await promptLoad(host, project.id);
    return { note: "", started: false };
  }
  const name = held.plan.name === "" ? repositoryName(project.name) : held.plan.name;
  const done = await publishStart(host, project.id, { ...held.plan, name });
  if (done.ok) return { note: "", started: true };
  return { note: `The project was created, but publishing wasn't started. ${sentence(codeOf(done.refusal))}`, started: false };
}
return { PUBLISHING, typedPublishing, openPublishing, publishingFields, publishingWaits, publishCreated };
})();

const __m19 = (() => {
const { createRepository, repository } = __m5;
const { pools } = __m6;
const { adopt, home, saveSetup } = __m3;
const { assignPool } = __m8;
const { actionable, button, clean, el, heading, row, stack, text } = __m4;
const { PLATFORMS, codeOf, prose } = __m7;
const { chooseFolder } = __m10;
const { blocker } = __m13;
const { startInput } = __m15;
const { PUBLISHING, openPublishing, publishCreated, publishingFields, publishingWaits, typedPublishing } = __m18;
const { start } = __m1;
const RESEARCH                                                                = [
  { value: "market_research", label: "Market research" },
  { value: "competitor_research", label: "Competitor research" },
  { value: "design_research", label: "Design research" },
  { value: "front_end_design", label: "Front-end design" },
  { value: "tech_stack_research", label: "Tech stack research" },
];
const POOL_LATER = ":default";
const RESEARCH_ON                    = ["market_research", "competitor_research", "design_research"];
const INPUTS                    = [
  "name", "about", "tech",
  ...PLATFORMS.map((each) => `platform-${each.value}`),
  ...RESEARCH.map((each) => `research-${each.value}`),
];
const SENTENCES                                   = {
  home_folder_name: "Give the project a name without slashes or colons that doesn't start or end with a dot.",
  home_folder_exists: "Your projects folder already has a folder with this name. Choose another project name, or add that folder from Home.",
  home_folder_failed: "Couldn't make the project's folder. Check your projects folder.",
  projects_home_unset: "Choose your projects folder first.",
  projects_folder_unknown: "Your projects folder can't be read. Check its permissions.",
  project_about_invalid: "The description is too long or has characters that can't be saved.",
  tech_stack_too_long: "Pick at most 32 tech stack items.",
  tech_stack_entry_invalid: "Each tech stack item must be unique and at most 64 characters.",
};

const EMPTY        = { name: "", about: "", tech: "", platforms: [], research: RESEARCH_ON, pool: "", publishing: PUBLISHING };

let flow       = { step: "closed" };

const creating = ()          => flow.step !== "closed";

const openAction = (id        )         => `go:project:overview:${id}`;

async function poolFields(host      , chosen        )                                                               {
  const listed = await pools(host);
  if (!listed.ok) return { above: [text("Couldn't read your pools, so research won't start.", "warning")], within: [] };
  const offered = listed.value.pools.filter((pool) => actionable(pool.id));
  if (offered.length === 0) {
    return {
      above: [
        text("Create a pool first: agents and research can't start without one.", "warning"),
        row(button("Create a pool", "go:settings:pools")),
      ],
      within: [],
    };
  }
  const choices = [...offered.map((pool) => ({ value: pool.id, label: clean(pool.name) })), { value: POOL_LATER, label: "Choose later" }];
  const selected = Math.max(0, choices.findIndex((each) => each.value === chosen));
  return {
    above: [],
    within: [heading("Which accounts should this project use?"), el({ kind: "select", id: "pool", label: "Account pool", choices, selected })],
  };
}

const sentence = (missed                   )         => `Did not run: ${missed.join(" and ")}.`;

async function createPage(host      )                                                               {
  if (flow.step === "created") {
    const { id, name, missed, note, published, open } = flow;
    flow = { ...flow, open: false };
    const tree = stack(
      heading(clean(`Created ${name}`)),
      ...[note, missed.length === 0 ? "" : sentence(missed)].filter((each) => each !== "")
        .map((each) => el({ kind: "notice", text: each, tone: "warning" })),
      ...(published ? [text("Open the project to check what will be sent to GitHub, then press Publish.")] : []),
      row(...(actionable(id) ? [button("Open project", openAction(id))] : []), button("Back to projects", "new:cancel")),
    );
    return { tree, go: open && actionable(id) ? openAction(id) : null };
  }
  return { tree: await formPage(host), go: null };
}

async function formPage(host      )                {
  if (flow.step !== "form") return stack(heading("New project"), text("Creating your project.", "muted"));
  const { draft, note, added } = flow;
  const status = await home(host);
  const cancel = button("Cancel", "new:cancel");
  if (!status.ok) return stack(el({ kind: "load_error", text: "Couldn't read your projects folder." }), button("Try again", "retry"), cancel);
  if (!status.value.set) {
    return stack(
      heading("New project"),
      text("Choose your projects folder first."),
      ...(note !== "" ? [el({ kind: "notice", text: note, tone: "warning" })] : []),
      row(button("Choose folder", "new:folder"), cancel),
    );
  }
  const pool = await poolFields(host, draft.pool);
  const publishing = await publishingFields(host, draft.publishing);
  const inputs = [...INPUTS, ...(pool.within.length > 0 ? ["pool"] : []), ...publishing.inputs];
  return stack(
    heading("New project"),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    ...pool.above,
    el(
      { kind: "form", id: "new-project", label: "Create project", submit: { id: "new:create", inputs: [...inputs] } },
      heading("Basics"),
      el({ kind: "field", id: "name", label: "Name", value: clean(draft.name), multiline: false, focus: true }),
      el({ kind: "field", id: "about", label: "What is it about?", value: prose(draft.about), multiline: true }),
      el({ kind: "field", id: "tech", label: "Tech stack, one item per line", value: prose(draft.tech), multiline: true }),
      text("Platforms", "muted"),
      ...PLATFORMS.map((each) => el({ kind: "switch", id: `platform-${each.value}`, label: each.label, on: draft.platforms.includes(each.value) })),
      heading("What should agents start on?"),
      text("Research left on starts when you press Create project and spends your accounts' tokens.", "muted"),
      ...RESEARCH.map((each) => el({ kind: "switch", id: `research-${each.value}`, label: each.label, on: draft.research.includes(each.value) })),
      ...pool.within,
      ...publishing.trees,
    ),
    row(cancel, ...(added !== null && actionable(added.id) ? [button("Open project", openAction(added.id))] : [])),
  );
}

function drafted(inputs                                  )        {
  const on = (prefix        , each                            ) => inputs[`${prefix}-${each.value}`] === "true";
  return {
    name: (inputs.name ?? "").trim(),
    about: inputs.about ?? "",
    tech: inputs.tech ?? "",
    platforms: PLATFORMS.filter((each) => on("platform", each)).map((each) => each.value),
    research: RESEARCH.filter((each) => on("research", each)).map((each) => each.value),
    pool: inputs.pool ?? "",
    publishing: typedPublishing(inputs),
  };
}

const chosenPool = (draft       )                => (draft.pool === "" || draft.pool === POOL_LATER ? null : draft.pool);

function fields(draft       )              {
  return {
    about: draft.about,
    tech_stack: draft.tech.split("\n").map((line) => line.trim()).filter((line) => line !== ""),
    platforms: PLATFORMS.filter((each) => draft.platforms.includes(each.value)).map((each) => each.value),
    research: [...draft.research],
    pool: chosenPool(draft),
  };
}

function problem(what        , refusal         )         {
  const code = codeOf(refusal);
  if (code === "owner_declined") return "";
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code]  : clean(`${what} (${code})`);
}

async function firstCommit(host      , project        )                   {
  const read = await repository(host, project);
  if (!read.ok) return false;
  const { state, commit, left_out, digest } = read.value;
  return state === "ready" || (await createRepository(host, project, commit, left_out, digest)).ok;
}

async function finish(host      , draft       , project       , pooled                        )                {
  const note = pooled === null || pooled.ok ? "" : problem("The project was added, but its pool wasn't saved.", pooled.refusal);
  const committed = await firstCommit(host, project.id);
  const wanted = draft.research.length > 0;
  const ready = wanted && committed && chosenPool(draft) !== null && pooled?.ok === true
    && await blocker(host, project.id) === null;
  const researched = ready && (await start(host, project.id, "research", startInput(draft.research))).ok;
  const missed = [...(committed ? [] : ["the first commit"]), ...(wanted && !researched ? ["research"] : [])];
  const sent = await publishCreated(host, draft.publishing, project);
  const said = [note, sent.note].filter((each) => each !== "").join(" ");
  return { step: "created", id: project.id, name: project.name, missed, note: said, published: sent.started, open: said === "" && committed && researched === ready };
}

async function create(host      , draft       , made               , added              )                {
  const back = (note        , folder               , held              )       =>
    ({ step: "form", draft, made: folder, added: held, note });
  let project = added;
  const waits = await publishingWaits(host, draft.publishing);
  if (waits !== "") return back(waits, made, added);
  if (project === null) {
    if (draft.name === "") return back("Give the project a name.", made, null);
    if (made !== draft.name) {
      const folder = await host.call("owner.new_project_folder", { name: draft.name });
      if (!("ok" in folder)) return back(problem("Couldn't make the project's folder.", folder.refused), made, null);
    }
    const adopted = await adopt(host, draft.name);
    if (!adopted.ok) return back(problem("Couldn't add the project.", adopted.refusal), draft.name, null);
    project = { id: adopted.value.id, name: adopted.value.name };
  }
  const pooled = draft.pool === "" ? null : await assignPool(host, project.id, chosenPool(draft));
  const saved = await saveSetup(host, project.id, fields(draft));
  if (!saved.ok) {
    const why = problem("", saved.refusal);
    return back(clean(`${project.name} was added, but its details weren't saved. ${why}`.trim()), made, project);
  }
  return finish(host, draft, project, pooled);
}

async function createAct(host      , id        , inputs                                  )                {
  if (id === "new:open") {
    flow = { step: "form", draft: { ...EMPTY, publishing: await openPublishing(host) }, made: null, added: null, note: "" };
  }
  else if (id === "new:cancel") flow = { step: "closed" };
  else if (id === "new:folder" && flow.step === "form") flow = { ...flow, note: (await chooseFolder(host))?.text ?? "" };
  else if (id === "new:create" && flow.step === "form") {
    const { made, added } = flow;
    flow = { step: "creating" };
    flow = await create(host, drafted(inputs), made, added);
  }
}
return { creating, createPage, createAct };
})();

const __m20 = (() => {
const { promptLoad } = __m2;
const { adopt } = __m3;
const { button, clean, el, heading, row, stack, text } = __m4;
const SENTENCES                                   = {
  projects_home_unset: "Choose your projects folder first, on Home.",
  home_source_missing: "That folder isn't there anymore. Choose it again.",
  home_source_not_folder: "Choose a folder, not a file or a link.",
  home_source_invalid: "Choose a folder, not a file or a link.",
  home_source_in_home: "This folder is already in your projects folder. Add it from New project by its name.",
  home_source_unsafe: "This is your home folder, a system folder or the app's data, or holds one, so it can't be added.",
  home_source_owner: "This folder belongs to another user, so it can't be added.",
  home_source_hidden: "Hidden folders can't be added. Rename the folder so it has a plain name first.",
  home_source_name: "Rename the folder so it has a plain name first.",
  home_source_added: "This folder holds, or sits inside, a folder you already added.",
  home_destination_exists: "You already have a folder with this name. Rename one of them first.",
  home_places_full: "No more folders can be added where they are. Copy it in instead.",
  home_copy_linked_checkout: "This folder is a git worktree or submodule of another repository, so a copy would still share it. Use it where it is instead.",
  home_copy_special_file: "The folder holds a device or pipe file that can't be copied.",
  home_copy_too_large: "The folder has too many files or levels to copy. Use it where it is instead.",
  home_copy_unverified: "The copy didn't match the original, so only the original was kept.",
  home_copy_failed: "Couldn't copy the folder. The original is untouched. Try again.",
  folder_dialog_failed: "The folder window couldn't open.",
  projects_folder_unknown: "The copy isn't there yet. Try Add project again in a moment. If it never appears, the copy failed and the original is untouched.",
  projects_exists: "Another project already uses that name. Rename the folder first.",
};

let flow       = { step: "closed" };

const adding = ()          => flow.step !== "closed";

function said(code        )         {
  if (code === "owner_declined") return "";
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code]  : `That didn't work (${code.replace(/[^a-z0-9_]/gu, "").slice(0, 64)}).`;
}

function existingPage()       {
  const title = heading("Add an existing folder");
  if (flow.step === "added") {
    return stack(title, text(`${clean(flow.name)} is added.`),
      row(button("Open project", `go:project:overview:${flow.id}`), button("Done", "existing:close")));
  }
  const note = flow.step !== "closed" && flow.note !== "" ? [el({ kind: "notice", text: flow.note, tone: "warning" })] : [];
  if (flow.step === "copying") {
    return stack(title, text(`${clean(flow.folder)} is still copying into your projects folder.`), ...note,
      row(button("Add project", "existing:adopt"), button("Close", "existing:close")));
  }
  return stack(title,
    text("Set up a project you already have where it is, or copy it into your projects folder. The original is never changed by a copy.", "muted"),
    ...note,
    row(button("Use where it is", "existing:here"), button("Copy it in", "existing:copy"), button("Cancel", "existing:close")));
}

async function add(host      , folder        , copying         )                {
  const added = await adopt(host, folder);
  if (added.ok) {
    await promptLoad(host, added.value.id);
    return { step: "added", id: added.value.id, name: added.value.name };
  }
  const refusal = added.refusal;
  const note = said("code" in refusal ? refusal.code : refusal.kind);
  return copying ? { step: "copying", folder, note } : { step: "open", note };
}

async function pick(host      , capability        )                {
  const answer = await host.call(capability, {});
  if (!("ok" in answer)) {
    const refusal = answer.refused;
    return { step: "open", note: said("code" in refusal ? refusal.code : refusal.kind) };
  }
  const { folder, copying } = (answer.ok ?? {})                                                       ;
  if (typeof folder !== "string") return { step: "open", note: said("sdk_reply_invalid") };
  return copying === true ? { step: "copying", folder, note: "" } : add(host, folder, false);
}

async function existingAct(host      , id        )                {
  if (id === "existing:open") flow = { step: "open", note: "" };
  else if (id === "existing:close") flow = { step: "closed" };
  else if (id === "existing:here") flow = await pick(host, "owner.add_folder_in_place");
  else if (id === "existing:copy") flow = await pick(host, "owner.copy_folder_in");
  else if (id === "existing:adopt" && flow.step === "copying") flow = await add(host, flow.folder, true);
}
return { adding, existingPage, existingAct };
})();

const __m21 = (() => {
const { call, decodeBytes, decodeU64, encodeBytes, encodeU64 } = __m0;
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

const __m22 = (() => {
const { counts, list } = __m5;
const { files } = __m21;
const { actionable, clean, el, list: rowList, stack, text } = __m4;
const { leftOutWords } = __m12;
const QUERY_MIN = 2;
const FILES_SHOWN = 8;
const NAME_MAX = 80;

const searched = { project: "", query: "" };

function search(query        )       {
  searched.query = query;
}

const line = (id        , label        )       =>
  el({ kind: "list_row", action: { id, inputs: [] } }, text(label));

const firstLine = (task        )         => [...(task.trim().split("\n")[0] ?? "")].slice(0, NAME_MAX).join("") || "Agent with no task";

async function agents(host      )                  {
  const read = await counts(host);
  if (!read.ok) return [];
  const rows         = [];
  const busy = [...read.value.items, ...read.value.places].filter(({ running }) => running > 0);
  for (const project of new Set(busy.map((count) => count.project))) {
    if (!actionable(project)) continue;
    const listed = await list(host, project, 0);
    if (!listed.ok) continue;
    for (const agent of listed.value.items) {
      if (agent.state !== "running" || !actionable(agent.id)) continue;
      rows.push(line(`open:agent:${project}:${agent.id}`, clean(firstLine(agent.task))));
    }
  }
  return rows;
}

async function found(host      , project        )                                                                                      {
  const read = searched.query.length < QUERY_MIN ? null : await files(host, project, searched.query);
  if (read === null || !read.ok) return { rows: [], cut: false, leftOut: 0 };
  const rows = read.value.paths.slice(0, FILES_SHOWN).map((path, at) => line(`open:file:${at}`, path));
  return { rows, cut: read.value.more || read.value.paths.length > FILES_SHOWN, leftOut: read.value.left_out };
}

async function gotoPage(host      , project               )                {
  if ((project ?? "") !== searched.project) {
    searched.project = project ?? "";
    searched.query = "";
  }
  const form = el(
    { kind: "form", id: "find", label: "Find", submit: { id: "find", inputs: ["find.query"] } },
    el({ kind: "field", id: "find.query", label: "Search", value: searched.query, multiline: false }),
  );
  const running = await agents(host);
  const matching = project === null ? { rows: [], cut: false, leftOut: 0 } : await found(host, project);
  const rows = [...running, ...matching.rows];
  return stack(
    form,
    ...(rows.length === 0 ? [] : [rowList(...rows)]),
    ...(matching.cut ? [text("More files match. Type more of the name.", "muted")] : []),
    ...(matching.leftOut === 0 ? [] : [text(leftOutWords(matching.leftOut), "muted")]),
  );
}
return { search, gotoPage };
})();

const __m23 = (() => {
const { call, decodeU64, encodeU64 } = __m0;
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

const __m24 = (() => {
const TICK = "clock.Tick";
return { TICK };
})();

const __m25 = (() => {
const { counts: running } = __m5;
const { list } = __m3;
const { counts: waiting } = __m23;
const { actionable, clean, el, reply, stack, text } = __m4;
const { TICK } = __m24;
const NAV_KINDS = [
  "projects.ProjectsChanged",
  "agent_desk.AgentsChanged",
  "questions.QuestionAsked",
  "questions.QuestionSettled",
];

const CARDS_PER_PAGE = 32;
const NAV_PAGES = 2;
const COUNT_PAGES = 4;

function isCard(value      )                {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    && typeof (value                 ).id === "string" && typeof (value                   ).name === "string"
    && typeof (value                     ).folder === "string";
}

async function read(host      , from               , limit        )                        {
  const served = await host.call("projects.cards", { after: from, limit });
  if ("ok" in served) {
    const value = served.ok                                                          ;
    const cards = value?.cards;
    if (Array.isArray(cards) && cards.every(isCard)) return { cards, more: value?.more === true };
    return null;
  }
  const listed = await list(host, from, limit);
  return listed.ok ? { cards: listed.value.items.map((item) => ({ ...item, folder: item.name })), more: listed.value.more } : null;
}

const opens = (id        )         => `go:project:overview:${id}`;

async function listed(host      )                        {
  const cards         = [];
  let from                = null;
  for (let at = 0; at < NAV_PAGES; at += 1) {
    const page               = await read(host, from, CARDS_PER_PAGE);
    if (page === null) return null;
    cards.push(...page.cards);
    const last = page.cards.at(-1);
    if (!page.more || last === undefined) return { cards, more: false };
    from = last.id;
  }
  return { cards, more: true };
}

async function agentsRunning(host      )                         {
  const found = await running(host);
  return found.ok ? new Map(found.value.items.map((item) => [item.project, item.running])) : null;
}

async function questionsWaiting(host      )                  {
  const found = new Map                ();
  let after                = null;
  for (let page = 0; page < COUNT_PAGES; page += 1) {
    const read                                      = await waiting(host, after);
    if (!read.ok) break;
    for (const item of read.value.counts) found.set(item.project, item.pending);
    after = read.value.next;
    if (after === null) break;
  }
  return found;
}

function liveParts(working        , asked        )         {
  return [
    ...counted(working, "success", working === 1 ? "agent working" : "agents working"),
    ...counted(asked, "warning", asked === 1 ? "question" : "questions"),
  ];
}

function counted(count        , tone                       , words        )         {
  return count > 0 ? [el({ kind: "status_chip", tone, text: `${count}` }), text(words, "muted")] : [];
}

async function navPage(host      )                       {
  const page = await listed(host);
  if (page === null) return reply(text("Projects unavailable", "muted"), [...NAV_KINDS, TICK]);
  const agents = await agentsRunning(host);
  const questions = await questionsWaiting(host);
  const rows = page.cards.map((project) => {
    return el(
      { kind: "list_row", action: actionable(project.id) ? { id: opens(project.id) } : null, icon: "folder" },
      text(clean(project.name)),
      ...liveParts(agents?.get(project.id) ?? 0, questions.get(project.id) ?? 0),
    );
  });
  return reply(stack(
    text("Projects", "muted"),
    el({ kind: "list", selectable: false }, ...rows),
    ...(page.more ? [text("More projects are on Home", "muted")] : []),
  ), NAV_KINDS);
}
return { NAV_KINDS, CARDS_PER_PAGE, read, opens, agentsRunning, questionsWaiting, liveParts, navPage };
})();

const { recovery } = __m1;
const { reposLoad } = __m2;
const { found, home } = __m3;
const { actionable, button, clean, el, heading, icon, reply, row, stack, text } = __m4;
const { createAct, createPage, creating } = __m19;
const { adding, existingAct, existingPage } = __m20;
const { gotoPage, search } = __m22;
const { agentsRunning, CARDS_PER_PAGE, liveParts, NAV_KINDS, navPage, opens, questionsWaiting, read } = __m25;
const { runAct, runsSection, title } = __m15;

const KINDS = ["projects.ProjectsChanged"];
const RUN_KINDS = [
  "workflow.WorkflowRunStarted",
  "workflow.WorkflowBlockStarted",
  "workflow.WorkflowStepped",
  "workflow.WorkflowRunEnded",
  "model.ModelChanged",
];

const HOME_KINDS = [...NAV_KINDS, ...RUN_KINDS, "window.Focused"];

const COLUMNS = 3;
const FOLDERS_PAGE = 64;
const FOLDER_PAGES = 8;
const FOLDERS_LISTED_MAX = 512;

let after                = null;
let cloning = false;

async function folderless(host      , cards                 )                               {
  const folders = new Set        ();
  let from                = null;
  let more = true;
  for (let page = 0; more && page < FOLDER_PAGES; page += 1) {
    const listed                                    = await found(host, from, FOLDERS_PAGE);
    if (!listed.ok || !listed.value.readable) return new Set();
    for (const folder of listed.value.folders) folders.add(folder);
    from = listed.value.folders.at(-1) ?? null;
    more = listed.value.more && from !== null;
  }
  if (more || folders.size >= FOLDERS_LISTED_MAX) return new Set();
  const absent = cards.filter((card) => !folders.has(card.folder)).map((card) => card.folder);
  if (absent.length === 0) return new Set();
  const saved = await home(host);
  return new Set(saved.ok && saved.value.set && !saved.value.unfinished ? absent : []);
}

async function failures(host      , project        )                  {
  const read = await recovery(host, project);
  if (!read.ok) return [];
  return read.value.runs.map((run) => el({ kind: "status_chip", tone: "warning", text: `${title(run.workflow)} failed` }));
}

function card(project      , agents               , asked        , gone         , stuck                 )       {
  const action = actionable(project.id) ? { id: opens(project.id) } : null;
  const working = agents?.get(project.id) ?? 0;
  const lost = gone
    ? [el({ kind: "status_chip", tone: "warning", text: "Folder missing" }), text("Its folder can't be found.", "warning")]
    : [];
  const live = [liveParts(working, 0), liveParts(0, asked)].filter((parts) => parts.length > 0);
  return el(
    { kind: "card", action },
    row(icon("folder"), heading(clean(project.name))),
    ...lost,
    ...(stuck.length === 0 ? [] : [row(...stuck)]),
    ...(agents !== null && working === 0 ? [text("No agents working", "muted")] : []),
    ...live.map((parts) => row(...parts)),
    row(text("Open project", "muted"), icon("chevron-right")),
  );
}

function failed()       {
  return stack(el({ kind: "load_error", text: "Couldn't load your projects." }), button("Try again", "retry"));
}

async function grid(host      )                {
  const page = await read(host, after, CARDS_PER_PAGE);
  if (page === null) return failed();
  const create = [
    button("New project", "new:open", [], { look: "primary", icon: "plus" }),
    button("Clone from GitHub", "clone:open", [], { icon: "git-branch" }),
    button("Add an existing folder", "existing:open", [], { icon: "folder-input" }),
  ];
  if (page.cards.length === 0 && after === null) {
    return stack(
      el({ kind: "empty", text: "No projects yet" }),
      text("Create a project, or add a folder from your projects folder.", "muted"),
      row(...create),
    );
  }
  const last = page.cards.at(-1)?.id;
  const pager         = [];
  if (after !== null) pager.push(button("First projects", "first"));
  if (page.more && last !== undefined && actionable(last)) pager.push(button("More projects", `more:${last}`));
  const agents = await agentsRunning(host);
  const questions = await questionsWaiting(host);
  const gone = await folderless(host, page.cards);
  const cards         = [];
  for (const project of page.cards) {
    const stuck = await failures(host, project.id);
    cards.push(card(project, agents, questions.get(project.id) ?? 0, gone.has(project.folder), stuck));
  }
  return stack(row(heading("Projects"), ...create), el({ kind: "grid", columns: COLUMNS }, ...cards), row(...pager));
}

async function render(host      , input             )                       {
  if (input.page === "nav") return navPage(host);
  if (input.page === "goto") {
    const project = input.target.kind === "project" ? input.target.id : null;
    return reply(await gotoPage(host, project), ["agent_desk.AgentsChanged"]);
  }
  if (input.page === "runs") return reply(input.target.kind === "project" ? await runsSection(host, input.target.id) : stack(), RUN_KINDS);
  if (creating()) {
    const { tree, go } = await createPage(host);
    return reply(tree, KINDS, go === null ? {} : { go });
  }
  if (adding()) return reply(existingPage(), KINDS);
  return reply(await grid(host), HOME_KINDS, cloning ? { go: "go:clone" } : {});
}

async function act(host      , action                                                                             )                {
  if (action.id === "find") return search(action.inputs?.["find.query"] ?? "");
  cloning = action.id === "clone:open";
  if (cloning) await reposLoad(host, 1);
  else if (action.id.startsWith("new:")) await createAct(host, action.id, action.inputs ?? {});
  else if (action.id.startsWith("existing:")) await existingAct(host, action.id);
  else if (action.id.startsWith("run:")) await runAct(host, action.id);
  else if (action.id === "first") after = null;
  else if (action.id.startsWith("more:")) after = action.id.slice("more:".length);
}

export { render, act };
