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

const __m2 = (() => {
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

const __m3 = (() => {
const { clone, cloneStatus, repos, reposLoad, status } = __m1;
const { button, clean, el, heading, reply, row, stack, text } = __m2;
const KINDS = ["github.GithubChanged"];
const PAGES_WALKED_MAX = 20;
const ROWS_MAX = 200;
const FULL_NAME = /^([A-Za-z0-9-]{1,39})\/([A-Za-z0-9_.-]{1,100})$/u;
const HOME_CODES = ["projects_home_unset", "projects_home_missing"];
const BY_HAND = "Clone it yourself, then add the folder from Home.";

const SENTENCES                                      = {
  github_not_signed_in: "You're not signed in to GitHub. Sign in on the GitHub settings page.",
  github_repo_page_invalid: "That page of repositories doesn't exist. Press Load again.",
  github_repo_name_invalid: "That repository name isn't valid. Load the list again and pick it there.",
  github_repo_name_unsupported: "CrazyAgent can't clone a name that starts with a dot or dash, ends in .git or has characters other than letters, digits, dots, dashes and underscores. Rename it on GitHub, or clone it yourself and add the folder.",
  github_reply_invalid: "GitHub's answer couldn't be read. Try again in a few minutes.",
  github_unreachable: "Couldn't reach GitHub. Check your connection and try again.",
  github_rate_limited: "GitHub is limiting requests from your account. Wait a few minutes and try again.",
  github_token_refused: "GitHub no longer accepts your sign-in. Sign out and sign in again on the GitHub settings page.",
  github_access_refused: "GitHub refused access. If an organization owns the repository, allow this sign-in for it on GitHub, then try again.",
  github_repo_not_found: "GitHub no longer shows this repository to your account. Load the list again.",
  github_clone_too_large: `This repository is larger than 8 GB, which CrazyAgent doesn't clone. ${BY_HAND}`,
  github_clone_failed: "Git couldn't clone it. Nothing was kept. Try again.",
  github_clone_stopped: "Cloning stopped before it finished. Nothing was kept. Try again.",
  github_clone_timed_out: "Cloning took too long and was stopped. Nothing was kept. Try again, or clone it yourself and add the folder.",
  github_clone_unsupported: `Cloning isn't available on this computer yet. ${BY_HAND}`,
  github_clone_busy: "Another clone is still running. Wait for it to finish, then try again.",
  github_job_stale: "A newer request replaced that one. Press it again.",
  github_job_invalid: "The app couldn't run that request. Press it again.",
  github_not_granted: "GitHub isn't allowed to do that. Turn the GitHub plugin on in Settings and try again.",
  github_not_ready: "This isn't in this build yet. Update CrazyAgent and try again.",
  github_input_too_large: `That repository name is too long. ${BY_HAND}`,
  github_git_missing: "Git isn't installed on this computer. Install git, then try again.",
  github_git_replaceable:
    "Someone else who uses this computer could replace the git that was found, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  github_git_second_name:
    "The git that was found has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. Uninstall this Git. Then install Git for all users: right-click its installer and choose \"Run as administrator\", which needs an administrator once. Then try again.",
  clone_destination_exists: "Your projects folder already has a folder with this repository's name. Rename or move that folder, then clone again.",
  projects_home_unset: "Choose your projects folder first, then clone again.",
  home_move_in_progress: "Your projects folder is being moved. Wait for that to finish, then clone again.",
  projects_home_missing: "Your projects folder isn't there. Choose it again, then clone again.",
  cap_provider_absent: `This computer can't clone from inside the app yet. ${BY_HAND}`,
};

const sentence = (code        )         =>
  (Object.hasOwn(SENTENCES, code) ? SENTENCES[code]           : "That didn't work. Try again.");
const codeOf = (refusal         )         => ("code" in refusal ? refusal.code : refusal.kind);
const notice = (words        , tone                                   = "danger")       => el({ kind: "notice", text: words, tone });
const homeSettings = (code        )                  =>
  (HOME_CODES.includes(code) ? [row(button("Choose projects folder", "go:settings:home"))] : []);

let query = "";
let failed = "";

async function loaded(host      )                          {
  const first = await repos(host, 1);
  if (!first.ok) return first.refusal;
  const items = new Map(first.value.items.map((item) => [item.full_name, item]));
  let last = first.value;
  let pages = 1;
  let loadingNext = false;
  let problem = first.value.problem ?? "";
  while (last.read_ms !== null && last.more && pages < PAGES_WALKED_MAX) {
    const next = await repos(host, pages + 1);
    if (!next.ok) break;
    if (next.value.read_ms === null || next.value.loading || next.value.problem !== null) {
      loadingNext = next.value.loading;
      problem = next.value.problem ?? problem;
    }
    if (next.value.read_ms === null) break;
    for (const item of next.value.items) items.set(item.full_name, item);
    last = next.value;
    pages += 1;
  }
  return {
    items: [...items.values()],
    readMs: first.value.read_ms,
    more: last.read_ms !== null && last.more && pages < PAGES_WALKED_MAX,
    pages,
    loadingFirst: first.value.loading,
    loadingNext,
    problem,
  };
}

function readAgo(at        , now        )         {
  const minutes = Math.floor((now - at) / 60_000);
  if (minutes < 1) return "Read just now.";
  if (minutes < 60) return `Read ${minutes} min ago.`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `Read ${hours} h ago.`;
  const days = Math.floor(hours / 24);
  return days === 1 ? "Read yesterday." : `Read ${days} days ago.`;
}

function progress(read             )                  {
  const name = clean(read.full_name ?? "");
  if (read.state === "running") {
    return [row(el({ kind: "status_chip", tone: "accent", text: "Working" })), text(`Cloning ${name}. You can leave this page; it carries on.`)];
  }
  if (read.state === "done") {
    return [
      notice(`${name} is cloned into ${clean(read.folder ?? "your projects folder")}.`, "success"),
      text('It is on Home under "In your projects folder".'),
      row(button("Go to Home", "go:home", [], { look: "primary" })),
    ];
  }
  if (read.state !== "stopped") return [];
  const code = read.code ?? "";
  return [notice(`Couldn't clone ${name}. ${sentence(code)}`)];
}

function repoRow(repo      , busy         )       {
  const parts = FULL_NAME.exec(repo.full_name);
  const offer = busy || repo.refused !== null || parts === null
    ? [] : [button("Clone", `clone:${parts[1]}:${parts[2]}`)];
  return el(
    { kind: "list_row", action: null },
    row(
      text(clean(repo.full_name), "accent"),
      ...(repo.is_private ? [el({ kind: "status_chip", tone: "normal", text: "Private" })] : []),
      ...offer,
    ),
    ...(repo.refused === null ? [] : [text(sentence(repo.refused), "warning")]),
  );
}

function matches(list      , busy         )                  {
  if (list.items.length === 0) return list.readMs === null ? [] : [text("No repositories on this account.", "muted")];
  const needle = query.toLowerCase();
  const found = list.items.filter((repo) => repo.full_name.toLowerCase().includes(needle));
  const search = el(
    { kind: "form", id: "find", label: "Search", submit: { id: "search", inputs: ["query"] } },
    el({ kind: "field", id: "query", label: "Search your repositories", value: query, multiline: false }),
  );
  return [
    search,
    ...(query === "" ? [] : [row(button("Clear search", "clear", [], { look: "quiet" }))]),
    ...(query !== "" && list.more ? [text(`Search covers the ${list.items.length} loaded.`, "muted")] : []),
    ...(found.length === 0 ? [text(`No repositories match "${clean(query)}".`, "muted")] : []),
    el({ kind: "list", selectable: false }, ...found.slice(0, ROWS_MAX).map((repo) => repoRow(repo, busy))),
    ...(found.length > ROWS_MAX ? [text(`Showing ${ROWS_MAX} of ${found.length}. Search to find the others.`, "muted")] : []),
  ];
}

function listing(list      , busy         )                  {
  const loading = list.loadingFirst ? [text("Loading your repositories from GitHub...")] : [];
  const problem = list.problem === "" ? [] : [notice(sentence(list.problem))];
  const read = list.readMs === null ? [] : [text(readAgo(Number(list.readMs), Date.now()), "muted")];
  const reload = list.loadingFirst ? []
    : [button(list.readMs === null ? "Load your repositories" : "Load again", "reload", [],
      { look: list.readMs === null ? "primary" : "quiet" })];
  const more = list.loadingNext ? [text("Loading more...")]
    : list.more && !list.loadingFirst ? [row(button("Show more", `load:${list.pages + 1}`))] : [];
  return [...loading, ...problem, row(...read, ...reload), ...matches(list, busy), ...more];
}

function signedOut()                  {
  return [
    text("Sign in to GitHub to see your repositories."),
    row(button("Go to GitHub settings", "go:settings:github", [], { look: "primary" })),
  ];
}

async function body(host      )                {
  const account = await status(host);
  if (!account.ok) {
    return { trees: [el({ kind: "load_error", text: "Couldn't load your GitHub sign-in." }), row(button("Try again", "retry"))], done: false };
  }
  if (account.value.state !== "signed_in") return { trees: signedOut(), done: false };
  const cloning = await cloneStatus(host);
  const list = await loaded(host);
  const busy = cloning.ok && cloning.value.state === "running";
  const top = [
    text(`Signed in as ${clean(account.value.login ?? "")}. A repository you pick is cloned into your projects folder.`, "muted"),
    ...(failed === "" ? [] : [notice(sentence(failed))]),
    ...(cloning.ok ? progress(cloning.value) : []),
    ...homeSettings(HOME_CODES.includes(failed) || !cloning.ok ? failed : cloning.value.code ?? ""),
  ];
  const done = cloning.ok && cloning.value.state === "done";
  if ("kind" in list) {
    return { trees: [...top, notice(sentence(codeOf(list))), row(button("Try again", "reload"))], done };
  }
  return { trees: [...top, ...listing(list, busy)], done };
}

async function clonePage(host      )                       {
  const shown = await body(host);
  const home = shown.done ? [] : [row(button("Back to Home", "go:home", [], { look: "quiet" }))];
  return reply(stack(...home, heading("Clone from GitHub"), ...shown.trees), KINDS);
}

async function cloneAct(host      , id        , inputs                                  )                {
  failed = "";
  if (id === "search") query = (inputs["query"] ?? "").trim();
  if (id === "clear") query = "";
  const [verb, first = "", second = ""] = id.split(":");
  const done = verb === "reload" ? await reposLoad(host, 1)
    : verb === "load" ? await reposLoad(host, Number(first))
    : verb === "clone" ? await clone(host, `${first}/${second}`)
    : null;
  if (done !== null && !done.ok && codeOf(done.refusal) !== "owner_declined") failed = codeOf(done.refusal);
}
return { clonePage, cloneAct };
})();

const __m4 = (() => {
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

const __m5 = (() => {
const { clean, el, text } = __m2;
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

const __m6 = (() => {
const { el } = __m2;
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

const __m7 = (() => {
const { answerPrompt, owners, ownersLoad, prompt, publish, publishApprove, publishContinue, publishDiscard, publishExclude, publishRecheck, publishStart, status } = __m1;
const { list: projects } = __m4;
const { button, clean, el, heading, reply, row, stack, text } = __m2;
const { codeOf, notice, prose, ruleLabel, sentence } = __m5;
const { planFields, planInputs, readPlan, startingPlan } = __m6;
const KINDS = ["github.GithubChanged"];
const PROJECT_PAGES_MAX = 20;
const FINDING_KINDS                                      = {
  token: "looks like an access token",
  private_key: "looks like a private key",
  named_value: "looks like a secret value",
};
const BUSY                                      = {
  not_started: "Working...",
  lines: "Looking at the project...",
  blocked: "Looking at the project...",
  checking: "Checking for secrets, then committing...",
  committed: "Creating the repository on GitHub...",
  creating: "Creating the repository on GitHub...",
  created: "Pushing to GitHub...",
  pushed: "Setting the branch rules...",
  done: "Finishing...",
};

const held = new Map              ();

function openOf(project        )       {
  const open = held.get(project) ?? { shown: null, form: null, discarding: false, note: "" };
  held.set(project, open);
  return open;
}

const card = (...kids                 )       => el({ kind: "card", action: null }, ...kids);
const fold = (title        , ...kids                 )       => el({ kind: "fold", title, open: false }, ...kids);
const press = (label        , verb        , project        , look                                        = null, inputs                    = [])       =>
  button(label, `publish-${verb}:${project}`, inputs, look === null ? {} : { look });
const discard = (project        )       => press("Discard", "discard", project, "danger");

async function projectName(host      , project        )                  {
  let after                = null;
  for (let walked = 0; walked < PROJECT_PAGES_MAX; walked += 1) {
    const page                                                                                                                =
      await projects(host, after, 32);
    if (!page.ok) return "";
    const found = page.value.items.find((one) => one.id === project);
    if (found !== undefined) return found.name;
    const last = page.value.items.at(-1);
    if (!page.value.more || last === undefined) return "";
    after = last.id;
  }
  return "";
}

async function formCard(host      , project        , form              )                           {
  const cancel = press("Cancel", "cancel", project, "quiet");
  const signed = await status(host);
  if (!signed.ok) return [notice("Couldn't load your GitHub sign-in."), row(cancel)];
  if (signed.value.state !== "signed_in" || signed.value.login === null) {
    return [text("Sign in to GitHub first. Then come back here."),
      row(button("Open GitHub settings", "go:settings:github", [], { look: "primary" }), cancel)];
  }
  const accounts = await owners(host);
  const logins = accounts.ok ? accounts.value.logins : [];
  const problem = accounts.ok ? accounts.value.problem : codeOf(accounts.refusal);
  const plan = form === "new" ? startingPlan(signed.value.login, await projectName(host, project)) : form;
  return [
    ...planFields(logins, plan),
    ...(accounts.ok && accounts.value.loading ? [text("Reading your organizations...", "muted")] : []),
    ...(accounts.ok && accounts.value.more ? [text("Only the first organizations are listed.", "muted")] : []),
    ...(problem === null ? [] : [notice(sentence(problem), "warning")]),
    text("Nothing is sent until you have seen it and pressed Publish.", "muted"),
    row(press("Check what will be sent", "start", project, "primary", planInputs()), cancel),
  ];
}

const target = (plan      )         => `${plan.owner}/${plan.name}`;

function chips(plan      )       {
  return row(
    text(clean(target(plan)), "accent"),
    el({ kind: "status_chip", tone: plan.is_private ? "muted" : "warning", text: plan.is_private ? "Private" : "Public" }),
  );
}

function named(title        , names                   , count        )       {
  const more = count - names.length;
  return fold(title, ...names.map((name) => text(clean(name), "muted")), ...(more > 0 ? [text(`and ${more} more`, "muted")] : []));
}

function approval(project        , shown         , plan      )                  {
  const count = shown.file_count;
  const lines = shown.lines.split("\n").map((line) => clean(line)).join("\n");
  return [
    ...(shown.stopped === null ? [] : [notice(sentence(shown.stopped), "warning")]),
    chips(plan),
    text(`Signed in as ${clean(shown.account ?? "")}`, "muted"),
    ...(plan.description === "" ? [] : [text(clean(plan.description))]),
    text(`Docs folder: ${plan.docs ? "included" : "left out"}`),
    ...prose(shown.sends),
    count === null
      ? text("The project has too many files to list.", "muted")
      : named(`Files in the project now (${count})`, shown.files, count),
    ...(shown.older_count === 0 ? [] : [
      notice(`${shown.older_count} older files of this app's own are in the history and will be published.`, "warning"),
      named("Older files", shown.older, shown.older_count),
    ]),
    fold(`Rules that will be turned on (${shown.rules.length})`,
      ...shown.rules.map((rule) => text(ruleLabel(rule))),
      text("Rules not listed here are turned off.", "muted")),
    el({ kind: "field", id: "lines", label: "Files to leave out, one .gitignore line each", value: lines, multiline: true }),
    row(
      press("Publish", "approve", project, "primary", ["lines"]),
      press("Check again", "recheck", project),
      ...(shown.full_name === null ? [press("Change", "change", project, "quiet")] : []),
      discard(project),
    ),
  ];
}

function found(finding         )         {
  const where = finding.line === 0 ? "" : `, line ${finding.line}`;
  const kind = FINDING_KINDS[finding.kind] ?? "looks like a secret";
  return `${clean(finding.path)}${where}: ${kind}`;
}

const hasHistory = (shown         )          => !shown.sends.startsWith("Every file");

function place(finding         , desktop         )                  {
  if (!desktop || clean(finding.path) !== finding.path) return [text(found(finding))];
  const kind = FINDING_KINDS[finding.kind] ?? "looks like a secret";
  const open = button("Open in editor", `editor:show:-:${finding.line}`, [], { look: "quiet" });
  return [
    row(text(finding.path), open),
    text(finding.line === 0 ? kind : `Line ${finding.line}: ${kind}`, "muted"),
  ];
}

function blocked(project        , shown         , desktop         )                  {
  const history = hasHistory(shown);
  return [
    notice(sentence("github_publish_secret_found")),
    ...shown.findings.map((finding, at) => stack(
      ...place(finding, desktop),
      ...(history ? [] : [row(button("Leave this file out", `publish-exclude:${project}:${at}`))]),
    )),
    ...(shown.more ? [text("There are more. Check again after these.", "muted")] : []),
    ...(history ? [text("This is already in a commit, so leaving the file out would not remove it. Remove it from the history, then check again.")] : []),
    row(press("Check again", "recheck", project, "primary"), press("Change", "change", project, "quiet"), discard(project)),
  ];
}

function stopped(project        , shown         )                  {
  const again = press("Try again", shown.step === "lines" ? "recheck" : "continue", project, "primary");
  const unmade = shown.full_name === null && (shown.step === "lines" || shown.step === "committed");
  const made = shown.step === "created" && shown.full_name !== null;
  return [
    ...(shown.stopped === null ? [] : [notice(sentence(shown.stopped))]),
    ...(made ? [text(`${clean(shown.full_name ?? "")} is on GitHub. Your files may not all be there yet.`)] : []),
    ...(shown.step === "creating" ? [text("The repository may already be on GitHub.", "muted")] : []),
    row(
      again,
      ...(unmade ? [press("Change", "change", project, "quiet")] : []),
      discard(project),
    ),
  ];
}

function finished(shown         )                  {
  const name = clean(shown.full_name ?? "");
  const gone = shown.stopped === "github_repo_not_found" || shown.stopped === "github_repo_changed";
  return [
    ...(gone ? [] : [notice(`This project is on GitHub as ${name}.`, "success")]),
    text(`https://github.com/${name}`, "muted"),
    ...(shown.stopped === null ? [] : [notice(sentence(shown.stopped), "warning")]),
  ];
}

function inProgress(project        , open      , shown         , desktop         )                  {
  if (shown.busy) {
    return [row(el({ kind: "status_chip", tone: "accent", text: "Working" }), text(BUSY[shown.step])),
      text("You can leave this page; it carries on.", "muted")];
  }
  if (shown.step === "done") return finished(shown);
  if (open.discarding) {
    return [text("Discard this publish?"),
      ...(shown.full_name === null ? [] : [text(`${clean(shown.full_name)} stays on GitHub.`, "muted")]),
      row(press("Discard", "discard-yes", project, "danger"), press("Keep it", "keep", project))];
  }
  if (shown.step === "lines" && shown.ready && shown.plan !== null) return approval(project, shown, shown.plan);
  if (shown.step === "blocked") return blocked(project, shown, desktop);
  return stopped(project, shown);
}

function leftBehind(stopped               , name        )         {
  if (stopped === "github_publish_left_pushed") return `Your files are on GitHub in ${name}. Delete it there if you don't want it.`;
  if (stopped === "github_publish_left_maybe_pushed") return `${name} may hold your files. Check on GitHub, and delete it if you don't want it.`;
  if (stopped === "github_publish_left_maybe") return `${name} may be on GitHub. Check there, and delete it if you don't want it.`;
  return `The empty repository ${name} is still on GitHub. Delete it there if you don't want it.`;
}

async function unpublished(host      , project        , shown         )                           {
  const left = shown.left === null ? [] : [notice(leftBehind(shown.stopped, clean(shown.left)), "warning")];
  const offer = await prompt(host, project);
  if (!offer.ok || !offer.value) return [...left, row(press("Publish to GitHub", "open", project, "quiet"))];
  return [
    ...left,
    text("This project is not on GitHub. Publish it?"),
    row(press("Publish", "open", project, "primary"), press("Not now", "later", project), press("Don't ask again", "never", project, "quiet")),
  ];
}

async function publishPage(host      , input             )                       {
  if (input.target.kind !== "project") return reply(stack(), KINDS);
  const project = input.target.id;
  const open = openOf(project);
  const read = await publish(host, project);
  open.shown = read.ok ? read.value : null;
  if (!read.ok) {
    return reply(card(heading("GitHub"), el({ kind: "load_error", text: "Couldn't load this project's publishing." })), KINDS);
  }
  const shown = read.value;
  const body = open.form !== null
    ? await formCard(host, project, open.form)
    : shown.step === "not_started" ? await unpublished(host, project, shown) : inProgress(project, open, shown, input.client === "desktop");
  return reply(card(heading("GitHub"), ...(open.note === "" ? [] : [notice(sentence(open.note))]), ...body), KINDS);
}

async function carry(host      , verb        , project        , at        , open      , inputs                                  )                                  {
  const shown = open.shown;
  if (verb === "later") return answerPrompt(host, project, "not_now");
  if (verb === "never") return answerPrompt(host, project, "never");
  if (verb === "recheck") return publishRecheck(host, project);
  if (verb === "continue") return publishContinue(host, project);
  if (verb === "discard-yes") return publishDiscard(host, project);
  if (verb === "start") {
    const plan = readPlan(inputs);
    const done = await publishStart(host, project, plan);
    open.form = done.ok ? null : plan;
    return done;
  }
  if (verb === "exclude") {
    const finding = shown?.findings[Number(at)];
    return finding === undefined ? null : publishExclude(host, project, finding.path);
  }
  if (verb !== "approve" || shown === null || shown.plan === null) return null;
  const plan = shown.plan;
  return publishApprove(host, project, shown.account ?? "", target(plan), plan.is_private, plan.description,
    plan.docs, shown.sends, shown.older, shown.older_count, inputs["lines"] ?? shown.lines);
}

async function publishAct(host      , id        , inputs                                  )                {
  const [name = "", project = "", at = ""] = id.split(":");
  const verb = name.slice("publish-".length);
  const open = openOf(project);
  open.note = "";
  open.discarding = verb === "discard";
  if (verb === "cancel") open.form = null;
  if (verb === "change") open.form = open.shown?.plan ?? "new";
  if (verb === "open" || verb === "change") {
    open.form ??= "new";
    await ownersLoad(host);
    return;
  }
  const done = await carry(host, verb, project, at, open, inputs);
  if (done !== null && !done.ok && codeOf(done.refusal) !== "owner_declined") open.note = codeOf(done.refusal);
}
return { publishPage, publishAct };
})();

const __m8 = (() => {
const { defaults, saveDefaults } = __m1;
const { button, el, heading, row, text } = __m2;
const { codeOf, notice, ruleLabel, sentence } = __m5;
const NOT_STANDARD = "signed_commits";

let note = "";

async function defaultsCard(host      )                           {
  const read = await defaults(host);
  if (read.ok && read.value.length === 0) return [];
  const kids                  = read.ok
    ? [
      text("A project you publish starts with these branch rules.", "muted"),
      ...read.value.map(({ rule, on }) => el({
        kind: "switch", id: `default.${rule}`, label: ruleLabel(rule), on,
        change: { id: `rules-default:${rule}`, inputs: [`default.${rule}`] },
      })),
      row(button("Use the standard setup", "rules-standard")),
    ]
    : [notice("Couldn't load the rules for new repositories.")];
  return [el({ kind: "card", action: null }, heading("New repositories"), ...(note === "" ? [] : [notice(sentence(note))]), ...kids)];
}

async function standard(host      )                                           {
  const read = await defaults(host);
  return read.ok ? read.value.map(({ rule }) => ({ rule, on: rule !== NOT_STANDARD })) : read.refusal;
}

async function defaultsAct(host      , id        , inputs                                  )                {
  note = "";
  const [verb, rule = ""] = id.split(":");
  const rules = verb === "rules-standard" ? await standard(host) : [{ rule, on: inputs[`default.${rule}`] === "true" }];
  if (!Array.isArray(rules)) {
    note = codeOf(rules           );
    return;
  }
  const done = await saveDefaults(host, rules                         );
  if (!done.ok) note = codeOf(done.refusal);
}
return { defaultsCard, defaultsAct };
})();

const __m9 = (() => {
const { actionable, button, row, stack, text } = __m2;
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

const __m10 = (() => {
const { rules, rulesLoad, setRule } = __m1;
const { button, clean, el, heading, reply, row, stack, text } = __m2;
const { underSections } = __m9;
const { codeOf, notice, prose, ruleLabel, sentence } = __m5;
const KINDS = ["github.GithubChanged"];
const FILES                    = ["dependabot_version_updates", "security_policy"];

const notes = new Map                ();

function words(one           , checks                   )                  {
  const message = one.message === null ? [] : prose(one.message, one.state === "refused" ? "danger" : "muted");
  const named = one.rule === "required_checks" && checks.length > 0
    ? [text(`Checks required: ${checks.map((each) => clean(each)).join(", ")}`, "muted")] : [];
  return [...message, ...named];
}

function ruleRow(project        , one           , checks                   )       {
  const label = ruleLabel(one.rule);
  if (FILES.includes(one.rule) || one.state === "not_applicable") {
    const reason = one.message === null ? [text("Written when the project is published.", "muted")] : words(one, checks);
    return stack(text(label), ...reason);
  }
  const toggle = el({
    kind: "switch", id: `rule.${one.rule}`, label, on: one.on === true,
    change: { id: `rules-set:${project}:${one.rule}`, inputs: [`rule.${one.rule}`] },
  });
  const said = words(one, checks);
  return said.length === 0 ? toggle : stack(toggle, ...said);
}

const load = (label        , project        , look                     )       =>
  row(button(label, `rules-load:${project}`, [], { look }));

function body(project        , report            )                  {
  if (report.full_name === null) {
    return [text("Publish this project from its Overview first. Its branch rules show here then."),
      row(button("Go to Overview", `go:project:overview:${project}`, [], { look: "primary" }))];
  }
  const head = text(`${clean(report.full_name)}, ${report.is_private ? "Private" : "Public"}. A switch changes the repository on GitHub, after you confirm it.`);
  const problem = report.problem === null ? [] : [notice(sentence(report.problem))];
  if (report.loading) {
    return [head, row(el({ kind: "status_chip", tone: "accent", text: "Working" }), text("Talking to GitHub. This can take a few minutes."))];
  }
  if (report.rules.length === 0) return [head, ...problem, load("Read the rules from GitHub", project, "primary")];
  return [head, ...problem, ...report.rules.map((one) => ruleRow(project, one, report.checks)), load("Read again", project, "quiet")];
}

async function rulesPage(host      , input             )                       {
  if (input.target.kind !== "project") return reply(stack(), KINDS);
  const project = input.target.id;
  const read = await rules(host, project);
  const note = notes.get(project);
  const kids = read.ok ? body(project, read.value) : [el({ kind: "load_error", text: "Couldn't load this project's branch rules." })];
  const drawn = el({ kind: "card", action: null }, heading("GitHub branch rules"), ...(note === undefined ? [] : [notice(sentence(note))]), ...kids);
  return reply(underSections(input, "settings-github", drawn), KINDS);
}

async function rulesAct(host      , id        , inputs                                  )                {
  const [verb, project = "", rule = ""] = id.split(":");
  notes.delete(project);
  const done = verb === "rules-set"
    ? await setRule(host, project, rule, inputs[`rule.${rule}`] === "true")
    : await rulesLoad(host, project);
  if (!done.ok && codeOf(done.refusal) !== "owner_declined") notes.set(project, codeOf(done.refusal));
}
return { rulesPage, rulesAct };
})();

const { cancelSignIn, reposLoad, saveToken, signIn, signOut, status } = __m1;
const { button, clean, el, heading, reply, row, stack, text } = __m2;
const { cloneAct, clonePage } = __m3;
const { publishAct, publishPage } = __m7;
const { defaultsAct, defaultsCard } = __m8;
const { rulesAct, rulesPage } = __m10;

const KINDS = ["github.GithubChanged"];
const USER_CODE = /^[A-Z0-9-]{4,16}$/u;
const ADDRESS = /^https:\/\/github\.com\/[A-Za-z0-9/_-]{0,128}$/u;

const SENTENCES                                      = {
  github_sign_in_expired: "The code expired. Sign in again to get a new one.",
  github_sign_in_denied: "The request was declined on GitHub. Sign in again and approve it.",
  github_sign_in_lost: "GitHub no longer knows that code. Sign in again to get a new one.",
  github_sign_in_pending: "GitHub is still waiting for your approval on its page.",
  github_sign_in_slow_down: "GitHub asked us to check less often. Keep this page open and it moves on.",
  github_device_flow_refused: "GitHub has code sign-in turned off for this app. Paste a token instead.",
  github_client_id_refused: "GitHub refused this app's sign-in. Paste a token instead.",
  github_reply_invalid: "GitHub's answer could not be read. Try again in a few minutes.",
  curl_missing: "CrazyAgent needs curl and this computer doesn't have it, so install curl and try again.",
  github_unreachable: "GitHub could not be reached. Check your connection and try again.",
  github_token_refused: "GitHub refused that token. Make a new one on GitHub and paste it.",
  github_token_unsaved: "The sign-in could not be saved. Unlock your keychain and sign in again.",
  github_token_not_deleted: "The old sign-in could not be removed. Unlock your keychain and keep the app open.",
  github_not_granted: "GitHub sign-in isn't allowed to run. Turn the GitHub plugin on and try again.",
  github_sign_in_busy: "The last sign-in is still being cleared. Wait a few seconds and press again.",
  github_already_signed_in: "You're already signed in. Sign out first to use another account.",
  secret_owner_entry_missing: "No token was pasted, so nothing was saved.",
};
const UNKNOWN = "The GitHub sign-in didn't work. Try again.";

const METHODS = {
  device: "Signed in with a code typed at GitHub.",
  cli: "Signed in with the GitHub CLI's account. Signing out here leaves the GitHub CLI signed in.",
  token: "Signed in with a pasted token.",
};

const sentence = (code        )         => (Object.hasOwn(SENTENCES, code) ? SENTENCES[code]           : UNKNOWN);
const refusalSentence = (refusal         )         => sentence("code" in refusal ? refusal.code : refusal.kind);
const notice = (words        , tone       = "danger")                  =>
  (words === "" ? [] : [el({ kind: "notice", text: words, tone })]);

let failed = "";
let copied = "";
let toClone = false;

function signedOut()                  {
  return [
    text("Signing in keeps your GitHub sign-in in your system's keychain. Agents never get it."),
    row(
      button("Sign in with GitHub", "sign-in", [], { look: "primary" }),
      button("Paste a token instead", "save-token", [], { look: "quiet" }),
    ),
  ];
}

const cancel = ()       => row(button("Cancel sign-in", "cancel-sign-in"));

function code(read        , client        )                  {
  const value = read.user_code ?? "";
  if (!USER_CODE.test(value)) return [text("Sign-in code:"), text(clean(value), "accent")];
  const shown = el({ kind: "markdown", text: `# ${value}` });
  if (client === "tui") return [shown];
  return [
    shown,
    row(button("Copy code", `copy:${value}`, [], { look: "primary" })),
    ...(copied === value ? [text("Code copied.", "success")] : []),
  ];
}

function waiting(read        , client        )                  {
  const address = read.url !== null && ADDRESS.test(read.url) ? [text(read.url)] : [];
  return [
    text("GitHub's page opens in your browser. Enter this code there and approve:"),
    ...code(read, client),
    ...(address.length === 0 ? [] : [text("If no page opened, go to this address:", "muted"), ...address]),
    text("Waiting for you to approve on GitHub. This page moves on by itself."),
    cancel(),
  ];
}

function step(read        , client        )                  {
  if (read.state === "signed_in") {
    return [
      text(`Signed in as ${clean(read.login ?? "")}`),
      text(read.method === null ? "" : METHODS[read.method], "muted"),
      row(button("Clone a repository", "clone-open", [], { look: "primary" }), button("Sign out of GitHub", "sign-out", [], { look: "danger" })),
    ];
  }
  if (read.state === "starting") return [text("Asking GitHub for a code..."), cancel()];
  if (read.state === "checking") return [text("Checking the sign-in with GitHub..."), cancel()];
  return read.state === "waiting" ? waiting(read, client) : signedOut();
}

function body(read        , client        )                  {
  if (read.problem === "github_sign_in_unavailable") {
    return notice("Signing in to GitHub is off on Linux in this version.", "warning");
  }
  return [
    ...notice(read.problem === null ? "" : sentence(read.problem)),
    el({ kind: "card", action: null }, heading("Your account"), ...step(read, client)),
  ];
}

async function render(host      , input             )                       {
  if (input.page === "clone") return clonePage(host);
  if (input.page === "publish") return publishPage(host, input);
  if (input.page === "rules") return rulesPage(host, input);
  const read = await status(host);
  if (!read.ok) {
    return reply(stack(heading("GitHub"), el({ kind: "load_error", text: "Couldn't load your GitHub sign-in." })), KINDS);
  }
  const tree = stack(heading("GitHub"), ...notice(failed), ...body(read.value, input.client), ...(read.value.state === "signed_in" ? await defaultsCard(host) : []));
  return reply(tree, KINDS, toClone ? { go: "go:clone" } : {});
}

async function act(host      , press                                                                             )                {
  if (press.id.startsWith("publish-")) return publishAct(host, press.id, press.inputs ?? {});
  const inputs = press.inputs ?? {};
  if (press.id.startsWith("rules-default:") || press.id === "rules-standard") return defaultsAct(host, press.id, inputs);
  if (press.id.startsWith("rules-")) return rulesAct(host, press.id, inputs);
  failed = "";
  toClone = press.id === "clone-open";
  if (toClone) await reposLoad(host, 1);
  await cloneAct(host, press.id, press.inputs ?? {});
  copied = press.id.startsWith("copy:") ? press.id.slice("copy:".length) : "";
  const calls = { "sign-in": signIn, "cancel-sign-in": cancelSignIn, "save-token": saveToken, "sign-out": signOut };
  if (!Object.hasOwn(calls, press.id)) return;
  const done = await calls[press.id                      ](host);
  if (!done.ok) failed = refusalSentence(done.refusal);
}

export { render, act };
