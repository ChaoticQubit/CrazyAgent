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
  needs: "github.write",
};

function owners(host      )                             {
  return call(host, OWNERS, {}, (value) => value             );
}

const PUBLISH_START             = {
  name: "github.publish_start",
  tier: "t2",
  needs: "github.write",
};

function publishStart(host      , project        , plan      )                        {
  return call(host, PUBLISH_START, { project, plan }, () => null);
}

const PUBLISH             = {
  name: "github.publish",
  tier: "t2",
  needs: "github.read",
};

function publish(host      , project        )                           {
  return call(host, PUBLISH, { project }, (value) => value           );
}

const PUBLISH_APPROVE             = {
  name: "github.publish_approve",
  tier: "t2",
  needs: "github.write",
};

function publishApprove(
  host      ,
  project        ,
  full_name        ,
  is_private         ,
  lines        ,
)                        {
  return call(host, PUBLISH_APPROVE, { project, full_name, is_private, lines }, () => null);
}

const PUBLISH_EXCLUDE             = {
  name: "github.publish_exclude",
  tier: "t2",
  needs: "github.write",
};

function publishExclude(host      , project        , path        )                        {
  return call(host, PUBLISH_EXCLUDE, { project, path }, () => null);
}

const PUBLISH_RECHECK             = {
  name: "github.publish_recheck",
  tier: "t2",
  needs: "github.write",
};

function publishRecheck(host      , project        )                        {
  return call(host, PUBLISH_RECHECK, { project }, () => null);
}

const PUBLISH_CONTINUE             = {
  name: "github.publish_continue",
  tier: "t2",
  needs: "github.write",
};

function publishContinue(host      , project        )                        {
  return call(host, PUBLISH_CONTINUE, { project }, () => null);
}

const PUBLISH_DISCARD             = {
  name: "github.publish_discard",
  tier: "t2",
  needs: "github.write",
};

function publishDiscard(host      , project        )                        {
  return call(host, PUBLISH_DISCARD, { project }, () => null);
}

const PROMPT             = {
  name: "github.prompt",
  tier: "t2",
  needs: "github.read",
};

function prompt(host      , project        )                           {
  return call(host, PROMPT, { project }, (value) => value           );
}

const ANSWER_PROMPT             = {
  name: "github.answer_prompt",
  tier: "t2",
  needs: "github.write",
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
  needs: "github.write",
};

function saveDefaults(host      , rules                       )                        {
  return call(host, SAVE_DEFAULTS, { rules }, () => null);
}

const RULES             = {
  name: "github.rules",
  tier: "t2",
  needs: "github.write",
};

function rules(host      , project        )                              {
  return call(host, RULES, { project }, (value) => value              );
}

const SET_RULE             = {
  name: "github.set_rule",
  tier: "t2",
  needs: "github.write",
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
return { encodeStatus, decodeStatus, encodeRepoPage, decodeRepoPage, encodeEnded, decodeEnded, STATUS, status, SIGN_IN, signIn, CANCEL_SIGN_IN, cancelSignIn, USE_CLI, useCli, SAVE_TOKEN, saveToken, SIGN_OUT, signOut, REPOS, repos, REPOS_LOAD, reposLoad, CLONE, clone, CLONE_STATUS, cloneStatus, OWNERS, owners, PUBLISH_START, publishStart, PUBLISH, publish, PUBLISH_APPROVE, publishApprove, PUBLISH_EXCLUDE, publishExclude, PUBLISH_RECHECK, publishRecheck, PUBLISH_CONTINUE, publishContinue, PUBLISH_DISCARD, publishDiscard, PROMPT, prompt, ANSWER_PROMPT, answerPrompt, DEFAULTS, defaults, SAVE_DEFAULTS, saveDefaults, RULES, rules, SET_RULE, setRule, TAKE, take, RUN, run, FINISH, finish, GITHUB_EVENT_KINDS, decodeGithubEvent };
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
const button = (
  label        , id        , inputs                    = [],
  drawn                                                   = {},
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
return { el, stack, row, heading, text, button, clean, actionable, reply };
})();

const { cancelSignIn, saveToken, signIn, signOut, status } = __m1;
const { button, clean, el, heading, reply, row, stack, text } = __m2;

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

function body(read        , client        )                  {
  if (read.problem === "github_sign_in_unavailable") {
    return notice("Signing in to GitHub is off on Linux in this version.", "warning");
  }
  const problem = notice(read.problem === null ? "" : sentence(read.problem));
  if (read.state === "signed_in") {
    return [
      text(`Signed in as ${clean(read.login ?? "")}`),
      text(read.method === null ? "" : METHODS[read.method], "muted"),
      row(button("Sign out of GitHub", "sign-out", [], { look: "danger" })),
    ];
  }
  if (read.state === "starting") return [...problem, text("Asking GitHub for a code..."), cancel()];
  if (read.state === "checking") return [...problem, text("Checking the sign-in with GitHub..."), cancel()];
  if (read.state === "waiting") return [...problem, ...waiting(read, client)];
  return [...problem, ...signedOut()];
}

async function render(host      , input             )                       {
  const read = await status(host);
  if (!read.ok) {
    return reply(stack(heading("GitHub"), el({ kind: "load_error", text: "Couldn't load your GitHub sign-in." })), KINDS);
  }
  return reply(stack(heading("GitHub"), ...notice(failed), ...body(read.value, input.client)), KINDS);
}

async function act(host      , press                         )                {
  failed = "";
  copied = press.id.startsWith("copy:") ? press.id.slice("copy:".length) : "";
  const calls = { "sign-in": signIn, "cancel-sign-in": cancelSignIn, "save-token": saveToken, "sign-out": signOut };
  if (!Object.hasOwn(calls, press.id)) return;
  const done = await calls[press.id                      ](host);
  if (!done.ok) failed = refusalSentence(done.refusal);
}

export { render, act };
