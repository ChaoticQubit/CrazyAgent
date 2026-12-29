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

function accept(host      , id        , tree        )                            {
  return call(host, ACCEPT, { id, tree }, (value) => value            );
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

const AGENT_DESK_EVENT_KINDS = ["AgentsChanged"]         ;

function decodeAgentDeskEvent(kind        , body      )                        {
  switch (kind) {
    case "AgentsChanged":
      return { kind: "AgentsChanged", body: body                  };
    default:
      return null;
  }
}
return { encodeAgent, decodeAgent, encodeAgentList, decodeAgentList, encodeAgentOutput, decodeAgentOutput, encodeDiff, decodeDiff, START, start, OPEN, open, COUNTS, counts, LIST, list, GIVEN, given, OUTPUT, output, SEND, send, STOP, stop, INTERRUPT, interrupt, RESTART, restart, CHANGES, changes, DIFF, diff, ACCEPT, accept, DISCARD, discard, RESTORE, restore, UNDO, undo, UPDATE, update, BRANCHES, branches, REPOSITORY, repository, CREATE_REPOSITORY, createRepository, COMMIT_OWNER_FILES, commitOwnerFiles, FINISHED, finished, REMOVE, remove, LANDING, landing, SAVE_LANDING, saveLanding, CLEANUP, cleanup, SAVE_CLEANUP, saveCleanup, LEFTOVERS, leftovers, REMOVE_LEFTOVER, removeLeftover, AGENT_DESK_EVENT_KINDS, decodeAgentDeskEvent };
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

const __m3 = (() => {
const { createRepository, repository } = __m1;
const { button, clean, heading, row, text } = __m2;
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

const __m4 = (() => {
const { button, el, stack, text } = __m2;
const WORDS                                      = {
  agents_project_not_a_repo: "This project isn't a git repository yet, so agents have nothing to work on.",
  agents_project_no_commit: "This project has no commit yet, so agents have nothing to work on.",
  agent_access_lowered: "This agent has its own branch, and the project is now Sandboxed. Raise the access level or start a new agent.",
  agent_access_unavailable: "The saved access level can't run on this computer. Pick another in Project settings.",
  agent_policy_invalid: "The project's saved access can't be read. Save it again in Project settings.",
  agents_landing_branch_invalid: "Choose a branch your project has, not an agent's own.",
  agents_landing_branch_gone: "The branch set under Land on is no longer there. Choose another in the project's Settings.",
  agents_merge_needs_shared_history: "A merge commit would bring in commits that branch doesn't have. Choose Squash in the project's Settings.",
  agents_target_checked_out_elsewhere: "That branch is checked out in another folder, so it wasn't moved.",
  agents_own_branch_failed: "The agent's own branch couldn't be set up.",
  agents_proxy_unavailable: "The agent's network couldn't be set up, so it didn't start.",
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
  agents_terminal_unserved: "This build can't start an agent in a terminal yet.",
  agents_task_invalid: "Write what the agent should do, in 8 KB or less.",
  agents_message_invalid: "Write a message of 8 KB or less.",
  agents_commit_message_invalid: "Write a commit message of 8 KB or less.",
  agents_cleanup_days_invalid: "Enter a whole number of days from 1 to 365.",
  agents_program_unreadable: "The harness program couldn't be read. Check it in Settings, Harnesses.",
  sandbox_full_unavailable_windows: "Full access isn't available on Windows in this version.",
  agents_sandbox_refused: "The agent sandbox couldn't start, so the agent didn't.",
  shared_folders_missing: "A folder chosen for agents is no longer in the project folder under that name, so nothing started. Choose the shared folders again.",
  shared_folders_link: "A folder chosen for agents is now a link, so nothing started. Make it a real folder or choose the shared folders again.",
  shared_folders_unlisted: "Git couldn't list the project's local folders, so nothing started. Check the repository, or share all folders read-only.",
  shared_folders_too_many: "This project has too many local files and folders to keep apart, so nothing started. Share all folders read-only, or tidy the project folder.",
  shared_folders_refused: "The sandbox couldn't apply the shared folders choice, so nothing started.",
  shared_folders_need_macos: "Only all folders, read-only, can start on this system. Change the shared folders choice.",
  agents_project_missing: "The project folder is missing.",
  agents_project_unknown: "This project is no longer listed.",
  agents_head_detached: "Your project is not on a branch. Check one out and try again.",
  agents_unknown: "That agent is no longer listed.",
  agents_not_running: "That agent is not running.",
  agents_already_closed: "Those changes were already accepted or discarded.",
  agents_still_open: "Accept or discard this agent's changes first.",
  agents_leftover_unknown: "That copy is no longer there.",
  agents_nothing_to_accept: "This agent changed nothing.",
  agents_still_running: "Stop the agent first.",
  agents_nothing_to_commit: "You have no uncommitted files.",
  agents_nothing_to_restore: "There is nothing to restore.",
  agents_nothing_to_undo: "There is nothing to undo.",
  agents_accept_conflict: "These changes conflict with your branch. Update from your branch first.",
  agents_update_conflict: "Your branch and the agent's changes conflict. The agent's copy is unchanged.",
  agents_target_not_checked_out: "Check out the branch these changes go to, then try again.",
  agents_landing_unreadable: "CrazyAgent can't read where you chose to put accepted work, so nothing was changed. Move the file named landing out of the agent-records folder in CrazyAgent's data folder, then choose again.",
  agents_your_files_in_the_way: "Your files are in the way. Commit them, or move the ones Git ignores out of the folder, then try again.",
  agents_branch_moved: "Your branch moved since then, so nothing changed.",
  agents_changes_lost: "These changes can no longer be read.",
  agents_changes_moved: "The agent's files changed since you read them. Read the new diff, then accept.",
  agents_changes_too_large: "These changes are too large to show in full, so they can't be accepted here.",
  agents_after_invalid: "That part of the diff is no longer there.",
  cap_input_too_large: "That text is too long. Use 8 KB or less.",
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

const __m5 = (() => {
const { cleanup, saveCleanup } = __m1;
const { el, heading, stack, text } = __m2;
const { failed, words } = __m4;
const DAYS_MIN = 1;
const DAYS_MAX = 365;
const MODES                         = ["after_days", "once_landed", "manual"];

const said = { problem: "", note: "" };

const isMode = (value        )                       => (MODES                     ).includes(value);

function title(mode             , days        )         {
  if (mode === "after_days") return `${days} ${days === 1 ? "day" : "days"} after the agent finishes`;
  return mode === "once_landed" ? "Once its work lands" : "Only when I click Remove copy";
}

async function settingsPage(host      )                {
  const read = await cleanup(host);
  const top = [heading("Finished agents"), text("What CrazyAgent removes once an agent finishes.", "muted")];
  if (!read.ok) return stack(...top, failed("the finished agents setting", read.refusal));
  const { mode, days } = read.value;
  return stack(
    ...top,
    ...(said.problem === "" ? [] : [el({ kind: "notice", text: said.problem, tone: "danger" })]),
    ...(said.note === "" ? [] : [el({ kind: "notice", text: said.note, tone: "success" })]),
    el(
      { kind: "form", id: "cleanup", label: "Save changes", submit: { id: "cleanup", inputs: ["mode", "days"] } },
      el({
        kind: "select", id: "mode", label: "Remove finished agents' copies",
        choices: MODES.map((value) => ({ value, label: title(value, days) })),
        selected: Math.max(0, MODES.indexOf(mode)),
      }),
      el({ kind: "field", id: "days", label: "Days after the agent finishes", value: String(days), multiline: false }),
    ),
    text("Only the agent's copy of your project goes: the code checkout and its build files. An agent whose work has not landed stays.", "muted"),
  );
}

async function save(host      , inputs                                   )                {
  said.note = "";
  const mode = inputs["mode"] ?? "";
  const typed = (inputs["days"] ?? "").trim();
  const days = /^\d{1,3}$/u.test(typed) ? Number(typed) : 0;
  if (!isMode(mode) || days < DAYS_MIN || days > DAYS_MAX) {
    said.problem = words({ kind: "rejected", code: "agents_cleanup_days_invalid" });
    return;
  }
  const saved = await saveCleanup(host, { mode, days });
  said.problem = saved.ok ? "" : words(saved.refusal);
  said.note = saved.ok ? "Finished agents setting saved." : "";
}
return { settingsPage, save };
})();

const __m6 = (() => {
const { given, output } = __m1;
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

const UNDRAWABLE = /(?!\n)[\p{Cc}\p{Cf}\p{Cs}]/gu;

const drawn = (value        )         => {
  const plain = value.replace(UNDRAWABLE, " ");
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

async function instructions(host      , id        )                {
  const read = await given(host, id);
  if (!read.ok) return text("The instructions could not be read.", "warning");
  const { chunks, more } = read.value;
  if (chunks.length === 0) return text("No instructions were recorded for this agent.", "muted");
  return stack(
    ...chunks.map((chunk) => el({ kind: "message", author: "Instructions", tone: "muted", text: chunk.replace(UNDRAWABLE, " ") })),
    ...(more ? [text("The rest is not shown.", "muted")] : []),
  );
}
return { transcript, entries, follow, shown, instructions };
})();

const { finished, interrupt, leftovers, list, remove, removeLeftover, restart, send, start, stop } = __m1;
const { gitStep, makeCommit } = __m3;
const { actionable, button, clean, el, heading, reply, row, stack, text } = __m2;
const { save, settingsPage } = __m5;
const { follow, instructions, shown, transcript } = __m6;
const { failed, words } = __m4;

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
  given: null                 ,
  problem: "",
  poolless: false,
  turn: 0,
  skip: { open: 0, done: 0, left: 0 },
  unserved: new Set        (),
  harnesses: new Map                (),
  read: new Map                    (),
  desktop: false,
};

const harnessName = (id        )         => HARNESSES.find((known) => known.value === id)?.label ?? clean(id);

function sessions(project        )         {
  const offered = HARNESSES.filter((harness) => !page.unserved.has(harness.value));
  if (!page.desktop || !actionable(project) || offered.length === 0) return [];
  return [row(...offered.map((harness) => button(`Open ${harness.label} terminal`, `term:session:${harness.value}:${project}`)))];
}

function terminal(id        )         {
  return page.desktop ? [button("Open terminal", `term:agent:${id}`)] : [];
}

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
  page.harnesses.set(id, agent.harness);
  const open = page.open === id;
  const output = button(open ? "Hide output" : "Show output", open ? "hide" : `show:${id}`);
  const given = page.given === id
    ? button("Hide instructions", "hide-given") : button("Show instructions", `given:${id}`);
  if (agent.state === "running") return [output, given, button("Interrupt", `interrupt:${id}`), button("Stop", `stop:${id}`)];
  const kept = page.read.has(id) ? [output, given] : [given];
  if (agent.state === "accepted") return [...kept, button("Remove copy", `remove:${id}`)];
  if (agent.state === "discarded" || page.unserved.has(agent.harness)) return kept;
  return [...kept, button("Start again", `restart:${id}`), ...terminal(id)];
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
  if (page.given === agent.id) below.push(await instructions(host, agent.id));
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

const LIST_PAGE = 64;

function pager(which        , more         )         {
  const at = page.skip[which];
  const buttons = [
    ...(at > 0 ? [button("Newer", `page:${which}:${Math.max(0, at - LIST_PAGE)}`)] : []),
    ...(more ? [button("Older", `page:${which}:${at + LIST_PAGE}`)] : []),
  ];
  return buttons.length > 0 ? [row(...buttons)] : [];
}

async function agentsPage(host      , project        )                {
  const all = await list(host, project, page.skip.open);
  if (!all.ok) return failed("agents", all.refusal);
  const done = await finished(host, project, page.skip.done);
  const left = await leftovers(host, project, page.skip.left);
  const open = all.value.items.filter((agent) => agent.state === "running" || agent.state === "stopped");
  const closed = done.ok ? done.value.items : [];
  const empty = open.length + closed.length === 0;
  const git = await gitStep(host, project, "git");
  return stack(
    heading("Agents"),
    row(button("Refresh", "refresh"),
      ...(actionable(project) ? [button("Review changes", `go:project:changes:${project}`)] : [])),
    ...(page.problem === "" ? [] : [el({ kind: "notice", text: page.problem, tone: "danger" })]),
    ...(page.problem === "" || !page.poolless ? [] : [row(button("Open pools", "go:settings:pools"),
      ...(actionable(project) ? [button("Open project settings", `go:project:settings:${project}`)] : []))]),
    ...(git.length > 0 ? git : [startForm(), ...sessions(project)]),
    ...(page.desktop ? [el({ kind: "desktop_only", feature: "terminal", title: "Terminal" })] : []),
    ...(empty ? [el({ kind: "empty", text: "No agents yet" })] : []),
    ...await section(host, "Agents", open),
    ...pager("open", all.value.more && open.length === LIST_PAGE),
    ...(done.ok ? await section(host, "Finished", closed) : [failed("finished agents", done.refusal)]),
    ...(done.ok ? pager("done", done.value.more) : []),
    ...(left.ok ? [...copies(left.value.items), ...pager("left", left.value.more)] : [failed("left over copies", left.refusal)]),
  );
}

async function render(host      , input             )                       {
  page.desktop = input.client === "desktop";
  if (input.page === "cleanup") return reply(await settingsPage(host));
  if (input.target.kind !== "project") return reply(el({ kind: "load_error", text: "No project is open." }));
  if (input.target.id !== page.project) {
    page.project = input.target.id;
    page.open = null;
    page.problem = "";
    page.read.clear();
    page.skip = { open: 0, done: 0, left: 0 };
  }
  return reply(await agentsPage(host, page.project));
}

function settled(result                 , harness = "")          {
  const declined = !result.ok && "code" in result.refusal && result.refusal.code === "owner_declined";
  page.problem = result.ok || declined ? "" : words(result.refusal);
  page.poolless = !result.ok && "code" in result.refusal && result.refusal.code === "agents_project_no_pool";
  if (!result.ok && "code" in result.refusal && result.refusal.code === "agents_harness_unserved") {
    page.unserved.add(harness);
  }
  return result.ok;
}

async function commitFirst(host      )                {
  const refusal = await makeCommit(host, page.project);
  const declined = refusal !== null && "code" in refusal && refusal.code === "owner_declined";
  page.problem = refusal === null || declined ? "" : words(refusal);
  page.poolless = false;
}

async function startAgent(host      , inputs                                   )                {
  const harness = inputs["harness"] ?? "";
  const task = inputs[`task.${page.turn}`] ?? "";
  if (task.trim() === "") {
    page.poolless = false;
    page.problem = "Write what the agent should do.";
    return;
  }
  const started = await start(host, page.project, harness, task);
  if (settled(started, harness) && started.ok) {
    page.turn += 1;
    page.open = started.value.id;
  }
}

async function act(
  host      , action                                                                              ,
)                {
  const [verb = "", ...parts] = action.id.split(":");
  const id = parts.join(":");
  if (verb === "page") {
    const [which = "", at = ""] = parts;
    if (which === "open" || which === "done" || which === "left") page.skip[which] = Number(at) || 0;
  } else if (verb === "show") page.open = id;
  else if (verb === "hide") page.open = null;
  else if (verb === "given") page.given = id;
  else if (verb === "hide-given") page.given = null;
  else if (verb === "refresh") page.problem = "";
  else if (verb === "cleanup") await save(host, action.inputs ?? {});
  else if (verb === "start") await startAgent(host, action.inputs ?? {});
  else if (verb === "git") await commitFirst(host);
  else if (verb === "send") {
    const message = action.inputs?.[`message.${page.turn}`] ?? "";
    if (message.trim() !== "" && settled(await send(host, id, message))) page.turn += 1;
  } else if (verb === "stop") settled(await stop(host, id));
  else if (verb === "interrupt") settled(await interrupt(host, id));
  else if (verb === "restart") {
    const harness = page.harnesses.get(id) ?? "";
    if (settled(await restart(host, id), harness)) page.read.delete(id);
  } else if (verb === "remove") settled(await remove(host, id));
  else if (verb === "leftover") settled(await removeLeftover(host, page.project, id));
}

export { render, act };
