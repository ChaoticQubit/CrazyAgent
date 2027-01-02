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

const __m2 = (() => {
const TICK = "clock.Tick";
return { TICK };
})();

const __m3 = (() => {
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

const __m4 = (() => {
const { createRepository, repository } = __m1;
const { button, clean, heading, row, text } = __m3;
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

const __m5 = (() => {
const { button, el, stack, text } = __m3;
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

const __m6 = (() => {
const { cleanup, saveCleanup } = __m1;
const { el, heading, stack, text } = __m3;
const { failed, words } = __m5;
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
    text("Only the agent's copy of your project goes: the code checkout and its build files. An agent whose work has not landed stays.", "muted"),
    el({ kind: "card" }, el(
      { kind: "form", id: "cleanup", label: "Save changes", submit: { id: "cleanup", inputs: ["mode", "days"] } },
      el({
        kind: "select", id: "mode", label: "Remove finished agents' copies",
        choices: MODES.map((value) => ({ value, label: title(value, days) })),
        selected: Math.max(0, MODES.indexOf(mode)),
      }),
      el({ kind: "field", id: "days", label: "Days after the agent finishes", value: String(days), multiline: false }),
    )),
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

const __m7 = (() => {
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

const __m8 = (() => {
const { files } = __m7;
const { actionable, button, el, row, text } = __m3;
const { leftOutWords, words } = __m5;
const SHOWN = 20;

const found = {
  asked: false,
  query: "",
  paths: []                     ,
  cut: false,
  problem: "",
  turn: 0,
};

function forgetFiles()       {
  Object.assign(found, { asked: false, query: "", paths: [], cut: false, problem: "", turn: found.turn + 1 });
}

async function find(host      , project        , query        )                {
  const read = await files(host, project, query);
  const paths = read.ok ? read.value.paths : [];
  Object.assign(found, {
    asked: true,
    query,
    paths: paths.slice(0, SHOWN),
    cut: read.ok && (read.value.more || paths.length > SHOWN),
    leftOut: read.ok ? read.value.left_out : 0,
    problem: read.ok ? "" : words(read.refusal),
    turn: found.turn + 1,
  });
}

const pathOf = (turn        , at        )                     =>
  turn === String(found.turn) ? found.paths[Number(at)] : undefined;

const isPath = (path        )          => /^(?:(?! )[^\p{Cc}\p{Cf}\p{Cs}\p{Z}\s"]| ){1,512}$/u.test(path);

const tagged = (typed        , path        )         =>
  `${typed}${typed === "" || /\s$/u.test(typed) ? "" : " "}${path.includes(" ") ? `@"${path}"` : `@${path}`} `;

function result(path        , at        , task               , message                )       {
  const to         = [];
  const press = `${found.turn}:${at}`;
  if (message !== null && message.terminal) to.push(button("Add to message", `tag:terminal:${press}`, [], { look: "quiet" }));
  else if (message !== null && actionable(message.agent)) {
    to.push(button("Add to message", `tag:message:${press}:${message.agent}`, [message.field], { look: "quiet" }));
  }
  if (task !== null) to.push(button("Add to task", `tag:task:${press}`, [task], { look: "quiet" }));
  return row(text(path), ...to);
}

const leftOutLine = (count        )         => (count === 0 ? [] : [text(leftOutWords(count), "muted")]);

function results(task               , message                )         {
  if (!found.asked) return [];
  if (found.problem !== "") return [el({ kind: "notice", text: found.problem, tone: "warning" })];
  if (found.paths.length === 0) {
    const none = found.cut ? "The search was cut short. Type more of the name." : "No file matches.";
    return [text(none, "muted"), ...leftOutLine(found.leftOut)];
  }
  return [
    ...found.paths.map((path, at) => result(path, at, task, message)),
    ...(found.cut ? [text("More files match. Type more of the name.", "muted")] : []),
    ...leftOutLine(found.leftOut),
  ];
}

function finder(task               , message                )         {
  if (task === null && message === null) return [];
  const form = el(
    { kind: "form", id: "find", label: "Find", submit: { id: "find", inputs: ["find.query"] } },
    el({ kind: "field", id: "find.query", label: "Find a file", value: found.query, multiline: false }),
  );
  return [el({ kind: "fold", title: "Tag a file", open: found.asked }, form, ...results(task, message))];
}
return { forgetFiles, find, pathOf, isPath, tagged, finder };
})();

const __m9 = (() => {
const { actionable, button, clean, el, row, text } = __m3;
const { refusedWords } = __m5;
const SESSION_TASK = "Interactive session";
const HARNESSES = [
  { value: "claude-code", label: "Claude Code" },
  { value: "codex", label: "Codex" },
]         ;
const STATES                                                                                                                     = {
  starting: { word: "Starting", tone: "accent" },
  running: { word: "Running", tone: "accent" },
  refused: { word: "Did not start", tone: "warning" },
  stopped: { word: "Stopped", tone: "warning" },
  finished: { word: "Finished", tone: "muted" },
  accepted: { word: "Accepted", tone: "success" },
  discarded: { word: "Discarded", tone: "muted" },
};
const CAN_RUN                    = ["running", "stopped", "finished"];
const NAME_CHARS_MAX = 60;
const TASK_CHARS_READ = 400;
const LONE = /\p{Cs}/gu;

const harnessName = (id        )         => HARNESSES.find((known) => known.value === id)?.label ?? clean(id);

function named(task        )         {
  const [line = ""] = task.trimStart().slice(0, TASK_CHARS_READ).split("\n", 1);
  const points = [...clean(line.replace(LONE, " ")).trim()];
  if (points.length === 0) return "Agent with no task";
  return points.length > NAME_CHARS_MAX ? `${points.slice(0, NAME_CHARS_MAX - 1).join("").trimEnd()}…` : points.join("");
}

const two = (value        )         => String(value).padStart(2, "0");

function ranWith(agent       , now        )         {
  if (agent.started_ms === 0n) return harnessName(agent.harness);
  const at = new Date(Number(agent.started_ms));
  const day = at.toDateString() === new Date(now).toDateString() ? "" : `${two(at.getMonth() + 1)}-${two(at.getDate())} `;
  return `${harnessName(agent.harness)}, since ${day}${two(at.getHours())}:${two(at.getMinutes())}`;
}

function chip(agent       )       {
  const { word, tone } = STATES[agent.state] ?? { word: clean(agent.state), tone: "muted"          };
  return el({ kind: "status_chip", text: word, tone });
}

const again = (agent       , drawn       )          =>
  !(drawn.desktop && agent.terminal) && !agent.session && !drawn.unserved.has(agent.harness);

function choices(agent       , drawn       )         {
  const { id, state } = agent;
  const shown = drawn.shown === id;
  const instructions = button("Instructions", `given:${id}`);
  if (state === "starting") return shown ? [] : [button("Stop", `stop:${id}`)];
  if (state === "refused") return shown ? [] : [button("Dismiss", `stop:${id}`)];
  if (state === "running") {
    const interrupt = agent.terminal ? [] : [button("Interrupt", `interrupt:${id}`)];
    return [...(shown || drawn.full ? [] : [button("Stop", `stop:${id}`)]), ...interrupt, instructions];
  }
  if (state === "accepted" || (state === "discarded" && agent.copy_left)) return [instructions, button("Remove copy", `remove:${id}`)];
  const restart = state !== "discarded" && !shown && again(agent, drawn);
  return [...(restart ? [button("Start again", `restart:${id}`)] : []), instructions];
}

const face = (press               , shown         , ...kids                 )       => el(
  { kind: "list", selectable: false },
  el({ kind: "list_row", ...(press === null ? {} : { action: { id: press } }), ...(shown ? { icon: "chevron-right" } : {}) }, ...kids),
);

function agentRow(agent       , drawn       , now        )       {
  const usable = actionable(agent.id);
  const name = named(agent.task);
  const shows = face(usable ? `pick:${agent.id}` : null, drawn.shown === agent.id,
    text(name), row(chip(agent), text(ranWith(agent, now), "muted")),
    ...(agent.state === "refused" ? [text(refusedWords(agent.refused ?? ""), "warning")] : []));
  if (!usable) return shows;
  const stop = drawn.full && agent.state === "running" ? [button("Stop", `stop:${agent.id}`)] : [];
  const menu = choices(agent, drawn);
  if (menu.length === 0) return row(shows, ...stop);
  return row(shows, ...stop, el({ kind: "menu", label: `Actions for ${name}` }, ...menu));
}

const otherRow = (agent       , now        )       => row(
  face(null, false, text(named(agent.task)), row(chip(agent), text(ranWith(agent, now), "muted"))),
  ...(actionable(agent.id) ? [button("Stop", `stop:${agent.id}`)] : []),
);

const NO_POOL = "agents_project_no_pool";

const poolHelp = (project        )       => row(button("Open pools", "go:settings:pools"),
  ...(actionable(project) ? [button("Open project settings", `go:project:settings-pool:${project}`)] : []));

const sessionRow = (shown         )       => row(face("pick:", shown, text(SESSION_TASK)));

const listOf = (rows                 )         =>
  (rows.length === 0 ? [] : [el({ kind: "stack", direction: "column", gap: 1 }, ...rows)]);

function sessionOf(agents                  )                    {
  const sessions = agents.filter((agent) => agent.session && CAN_RUN.includes(agent.state));
  return sessions.find((agent) => agent.state === "running")
    ?? sessions.reduce                   ((last, agent) => (last === undefined || agent.started_ms > last.started_ms ? agent : last), undefined);
}

function sorted(agents                  )          {
  const running = (agent       )         => Number(agent.state === "running" || agent.state === "starting");
  return [...agents].sort((a, b) => running(b) - running(a) || Number(b.started_ms - a.started_ms));
}

const copyRow = (name        )       =>
  row(text(clean(name)), ...(actionable(name) ? [button("Remove", `leftover:${name}`)] : []));
return { SESSION_TASK, HARNESSES, harnessName, named, ranWith, chip, agentRow, otherRow, NO_POOL, poolHelp, sessionRow, listOf, sessionOf, sorted, copyRow };
})();

const __m10 = (() => {
const { call, decodeU64, encodeU64 } = __m0;
const { OUTPUT } = __m1;
const ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const LOST = String.fromCharCode(0xfffd);

function bytes(value                  )           {
  if (typeof value !== "string" || value.length % 4 !== 0 || !/^[A-Za-z0-9+/]*={0,2}$/u.test(value)) {
    throw new TypeError("sdk_wire_bytes");
  }
  const out           = [];
  let held = 0;
  let bits = 0;
  for (const char of value.replace(/=+$/u, "")) {
    held = ((held << 6) | ALPHABET.indexOf(char)) & 0xffff;
    bits += 6;
    if (bits < 8) continue;
    bits -= 8;
    out.push((held >> bits) & 255);
  }
  return out;
}

function utf8(from                   )                                                              {
  const parts           = [];
  let at = 0;
  while (at < from.length) {
    const lead = from[at] ;
    const size = lead < 0x80 ? 1 : lead >= 0xc2 && lead < 0xe0 ? 2 : lead >= 0xe0 && lead < 0xf0 ? 3 : lead >= 0xf0 && lead < 0xf5 ? 4 : 0;
    const tail = from.slice(at + 1, at + size);
    const stray = tail.findIndex((byte) => (byte & 0xc0) !== 0x80);
    if (size > 1 && stray === -1 && at + size > from.length) return { text: parts.join(""), rest: from.slice(at) };
    const point = size < 2 ? lead : tail.reduce((held, byte) => (held << 6) | (byte & 0x3f), lead & (0x7f >> size));
    const least = [0, 0, 0x80, 0x800, 0x10000][size] ;
    const whole = size > 0 && stray === -1 && point >= least && point <= 0x10ffff && (point < 0xd800 || point > 0xdfff);
    parts.push(whole ? String.fromCodePoint(point) : LOST);
    at += whole ? size : 1;
  }
  return { text: parts.join(""), rest: [] };
}

function printed(host      , id        , from        )                           {
  return call(host, OUTPUT, { id, from: encodeU64(from) }, (value) => {
    if (typeof value !== "object" || value === null || Array.isArray(value)) throw new TypeError("sdk_wire_agent_output");
    const { data, next, ended, dropped } = value                                    ;
    return { bytes: bytes(data), next: decodeU64(next ), ended: ended === true, dropped: decodeU64(dropped ) };
  });
}
return { utf8, printed };
})();

const __m11 = (() => {
const { given } = __m1;
const { el, stack, text } = __m3;
const { printed, utf8 } = __m10;
const ENTRIES_MAX = 40;
const ENTRY_CHARS_MAX = 2_000;
const LINE_CHARS_MAX = 262_144;
const READS_PER_DRAW = 16;

function transcript()             {
  return { next: 0n, rest: "", entries: [], cut: false, ended: false, partial: [] };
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
    const read = await printed(host, id, held.next);
    if (!read.ok) return;
    const { bytes, next, ended, dropped } = read.value;
    const { text: said, rest } = utf8(dropped > 0n ? bytes : [...held.partial, ...bytes]);
    held.partial = rest;
    take(held, said, dropped > 0n);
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

async function instructions(host      , id        , task        )                {
  const asked = el({ kind: "message", author: "Task", tone: "normal", text: drawn(task.slice(0, 2 * ENTRY_CHARS_MAX)) });
  const read = await given(host, id);
  if (!read.ok) return stack(asked, text("The instructions could not be read.", "warning"));
  const { chunks, more } = read.value;
  if (chunks.length === 0) return stack(asked, text("No instructions were recorded for this agent.", "muted"));
  return stack(
    asked,
    ...chunks.map((chunk) => el({ kind: "message", author: "Instructions", tone: "muted", text: chunk.replace(UNDRAWABLE, " ") })),
    ...(more ? [text("The rest is not shown.", "muted")] : []),
  );
}
return { transcript, entries, follow, shown, instructions };
})();

const __m12 = (() => {
const { given } = __m1;
const { actionable, button, el, heading, row, stack, text } = __m3;
const { SESSION_TASK, chip, named, ranWith } = __m9;
const { follow, shown, transcript } = __m11;
const { STARTING_WORDS, refusedWords } = __m5;
const CLOSED                                       = {
  accepted: "Its changes were accepted.",
  discarded: "Its changes were discarded.",
  starting: STARTING_WORDS,
};

function closedWords(agent       )                     {
  return agent.state === "refused" ? refusedWords(agent.refused ?? "") : CLOSED[agent.state];
}
const UNDRAWABLE = /(?!\n)[\p{Cc}\p{Cf}\p{Cs}]/gu;

const box = (handle        , title        )       =>
  el({ kind: "desktop_only", feature: "terminal", title, handle });

const blank = ()       => text("");

function head(agent                   , full         , now        )       {
  if (agent === undefined) return row(heading(SESSION_TASK), blank(), blank(), blank());
  const over = agent.state === "stopped" || agent.state === "finished";
  const unrun = agent.state === "starting" ? "Stop" : agent.state === "refused" ? "Dismiss" : null;
  const offered = unrun !== null && actionable(agent.id) ? button(unrun, `stop:${agent.id}`)
    : agent.state === "running" && actionable(agent.id) && !full ? button("Stop", `stop:${agent.id}`)
    : over && !agent.session && actionable(agent.project)
      ? button("Review changes", `go:project:changes:${agent.project}`) : blank();
  return row(heading(named(agent.task)), chip(agent), text(ranWith(agent, now), "muted"), offered);
}

const messageField = (id        , turn        )         => `message.${id}.turn${turn}`;

function messageTo(place       )                 {
  const { agent } = place;
  if (agent !== undefined && closedWords(agent) !== undefined) return null;
  if (agent !== undefined && !agent.terminal) {
    return agent.state === "running" && actionable(agent.id)
      ? { terminal: false, agent: agent.id, field: messageField(agent.id, place.turn) } : null;
  }
  return !place.desktop || (agent?.state !== "running" && place.block !== null) ? null : { terminal: true };
}

async function printed(host      , agent       , place       , read                         )                  {
  const held = read.get(agent.id) ?? transcript();
  if (agent.state !== "running") {
    const start = place.unserved.has(agent.harness) || !actionable(agent.id) ? [] : [row(button("Start again", `restart:${agent.id}`))];
    return [...start, ...(held.entries.length === 0 ? [] : [shown(held)])];
  }
  read.set(agent.id, held);
  await follow(host, agent.id, held);
  if (!actionable(agent.id)) return [shown(held)];
  const field = messageField(agent.id, place.turn);
  return [shown(held), el(
    { kind: "form", id: "send", label: "Send", submit: { id: `send:${agent.id}`, inputs: [field] } },
    el({ kind: "field", id: field, label: "Message to the agent", value: place.draft, multiline: true }),
  )];
}

async function placeOf(host      , place       , read                         , now        )                {
  const { agent, session, block, desktop } = place;
  const top = head(agent, place.full, now);
  const closed = agent === undefined ? undefined : closedWords(agent);
  if (closed !== undefined) return stack(top, text(closed, "muted"));
  if (agent !== undefined && !agent.terminal) return stack(top, ...await printed(host, agent, place, read));
  if (!desktop) return stack(top, text("This agent works in a terminal. Open the desktop app to see it.", "muted"));
  if (agent?.state !== "running" && block !== null) return stack(top, block);
  const handle = session || agent === undefined ? "session" : agent.id;
  return stack(top, box(handle, agent === undefined ? SESSION_TASK : named(agent.task)));
}

const GIVEN = "# Project context from CrazyAgent";

async function told(host      , agent                   , typed         )                         {
  if (agent === undefined || agent.session || closedWords(agent) !== undefined || !actionable(agent.id)) return [];
  if (agent.terminal && agent.state !== "running") return [];
  const read = await given(host, agent.id);
  if (!read.ok) return null;
  const first = read.value.chunks[0] ?? "";
  const lines = first.slice(0, Math.max(0, first.indexOf(GIVEN))).split("\n").filter((line) => line.trim() !== "");
  const notes = lines.map((line) => el({ kind: "notice", text: line.replace(UNDRAWABLE, " "), tone: "warning" }));
  if (!agent.terminal || typed || !read.value.unsent) return notes;
  return [...notes, stack(
    el({ kind: "notice", text: "The task may not have been sent. If it is in the terminal's input box, press Enter there, else copy it in.", tone: "warning" }),
    el({ kind: "field", id: `untyped.${agent.id}`, label: "Task to copy", value: agent.task.replace(UNDRAWABLE, " "), multiline: true }),
    row(button("Done", `typed:${agent.id}`)),
  )];
}
return { messageTo, placeOf, told };
})();

const __m13 = (() => {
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

const __m14 = (() => {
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

const __m15 = (() => {
const { find, list } = __m13;
const { accounts, pick, pools } = __m14;
const { actionable, button, row, stack, text } = __m3;
const { words } = __m5;
const ACCOUNTS_PAGE = 32;
const NO_POOL = "model_rows_pool";
const NO_ACCOUNT = "model_pick_none";

const blocked = (sentence        , ...fix                 )       =>
  stack(text(sentence, "warning"), ...(fix.length === 0 ? [] : [row(...fix)]));
const refused = (code        )         => words({ kind: "rejected", code });
const signIn = ()       =>
  blocked("Sign in to an account to start agents.", button("Open Accounts", "go:settings:accounts"));

let installed                    = [];
let lost                  = [];
const searched = new Map                 ();

async function refusals(host      , harnesses                   , project        )                              {
  const codes = new Set        ();
  for (const harness of harnesses) {
    const picked = await pick(host, harness, null, project, "");
    if (picked.ok || !("code" in picked.refusal)) return null;
    if (picked.refusal.code !== NO_POOL && picked.refusal.code !== NO_ACCOUNT) return null;
    codes.add(picked.refusal.code);
  }
  return codes;
}

async function missing(host      , project        , codes                     )                       {
  const held = await accounts(host, null, ACCOUNTS_PAGE);
  if (!held.ok) return null;
  if (codes.has(NO_ACCOUNT)) {
    if (!held.value.items.some((account) => account.signed_in)) return signIn();
    return blocked(refused("agents_no_account"), button("Open Pools", "go:settings:pools"));
  }
  if (held.value.items.length === 0) return signIn();
  const made = await pools(host);
  if (!made.ok) return null;
  return blocked("No pool. Pick a pool to start.", made.value.pools.length === 0 || !actionable(project)
    ? button("Open Pools", "go:settings:pools")
    : button("Open project settings", `go:project:settings-pool:${project}`));
}

const installedNow = ()                    => installed;

const lostNow = ()                  => lost;

function forget()       {
  installed = [];
  lost = [];
  searched.clear();
}

const toHarnesses = ()       => button("Open Harnesses", "go:settings:harnesses");

async function otherCopy(host      , id        )                          {
  const known = searched.get(id);
  if (known !== undefined) return known;
  const other = await find(host, id);
  if (!other.ok) return null;
  searched.set(id, other.value.candidates.length > 0);
  return other.value.candidates.length > 0;
}

async function readHarnesses(host      )                                                                                  {
  const listed = await list(host);
  if (!listed.ok) return null;
  const usable           = [];
  const warnings         = [];
  const gone           = [];
  let unknown = false;
  for (const harness of listed.value) {
    if (harness.path !== null || !harness.chosen) {
      searched.delete(harness.id);
      if (harness.path !== null) usable.push(harness.id);
      continue;
    }
    const other = await otherCopy(host, harness.id);
    if (other === null) unknown = true;
    else if (!other) gone.push(`The ${harness.name} file you chose is gone.`);
    else {
      usable.push(harness.id);
      warnings.push(blocked(`The file you chose for ${harness.name} is gone, so agents run another copy.`, toHarnesses()));
    }
  }
  installed = usable;
  lost = usable.length === 0 ? warnings : [...warnings, ...gone.map((sentence) => blocked(sentence, toHarnesses()))];
  return { unknown, gone };
}

async function blocker(host      , project        )                       {
  if (installed.length > 0 && lost.length === 0 && await refusals(host, installed, project) === null) return null;
  const read = await readHarnesses(host);
  if (read === null) return null;
  if (installed.length === 0) {
    if (read.unknown) return null;
    return blocked(read.gone[0] ?? "Install Claude Code or Codex to start agents.", toHarnesses());
  }
  const codes = await refusals(host, installed, project);
  return codes === null ? null : missing(host, project, codes);
}
return { installedNow, lostNow, forget, blocker };
})();

const __m16 = (() => {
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

const __m17 = (() => {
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

const __m18 = (() => {
const { clean } = __m3;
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

const __m19 = (() => {
const { list } = __m16;
const { actionable, button, clean, el, heading, reply, row, stack, text } = __m3;
const { WAITS, ago, askerTitle, codeOf, prose, refusalLine, statusChip } = __m18;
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

const __m20 = (() => {
const { answer, dismiss, dismissMany } = __m16;
const { utf8Bytes } = __m17;
const { view } = __m19;
const { EMPTY_LINE, LONE_ANSWER_BYTES_MAX, PICK_COMMENT_BYTES_MAX, STALE_LINE, bulkDismissedLine, codeOf, refusalLine, settledNote } = __m18;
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

const __m21 = (() => {
const { list } = __m16;
const { actionable, button, el, row, text } = __m3;
const { press } = __m20;
const { card, enter, fromTerminal, KINDS, remember, view } = __m19;
const QUESTION_KINDS = KINDS;

const VERBS = new Set(["answer", "dismiss", "suggest", "comment"]);

async function waitingQuestion(host      , project        )                  {
  enter(project);
  const read = await list(host, project, null);
  const note = view.note === "" ? [] : [el({ kind: "notice", text: view.note, tone: "accent" })];
  if (!read.ok) return note;
  const waiting = read.value.items.filter((item) => item.status === "pending" && !fromTerminal(item));
  const oldest = waiting[0];
  if (oldest === undefined) return note;
  remember([oldest]);
  const more = waiting.length - 1;
  return [
    ...note,
    card(oldest, Date.now()),
    ...(more > 0 && actionable(project)
      ? [row(text(`${more} more ${more === 1 ? "question waits" : "questions wait"}.`, "muted"),
        button("See all", `go:project:questions:${project}`, [], { look: "quiet" }))]
      : []),
  ];
}

async function pressQuestion(
  host      , action                                                                             ,
)                   {
  if (!VERBS.has(action.id.split(":")[0] )) {
    view.note = "";
    return false;
  }
  await press(host, action.id, action.inputs ?? {});
  return true;
}
return { QUESTION_KINDS, waitingQuestion, pressQuestion };
})();

const __m22 = (() => {
const { counts, list } = __m1;
const { el, heading, text } = __m3;
const { HARNESSES, listOf, otherRow } = __m9;
const RUNNING_MAX = 8;

function startForm(unserved                     , installed                   , agents                  , turn        , typed        )       {
  const offered = HARNESSES.filter(({ value }) => !unserved.has(value) && (installed.length === 0 || installed.includes(value)));
  if (offered.length === 0) return el({ kind: "notice", text: "No harness can run agents in this build.", tone: "warning" });
  const last = agents.reduce                   ((newest, agent) => (newest === undefined || agent.started_ms > newest.started_ms ? agent : newest), undefined);
  const task = `task.turn${turn}`;
  return el(
    { kind: "form", id: "start", label: "Start agent", submit: { id: "start", inputs: ["harness", task] } },
    el({ kind: "select", id: "harness", label: "Harness", choices: [...offered],
      selected: Math.max(0, offered.findIndex(({ value }) => value === last?.harness)) }),
    el({ kind: "field", id: task, label: "Task", value: typed, multiline: true }),
  );
}

async function busy(host      )                                 {
  const read = await counts(host);
  return read.ok ? read.value.places : [];
}

const isFull = (running                       )          =>
  running.reduce((total, { running: count }) => total + count, 0) >= RUNNING_MAX;

async function elsewhere(host      , project        , running                       , now        )                  {
  const rows         = [];
  for (const other of running.filter((count) => count.project !== project)) {
    const read = await list(host, other.project, 0);
    if (!read.ok) continue;
    rows.push(...read.value.items.filter((agent) => agent.state === "running").map((agent) => otherRow(agent, now)));
  }
  return rows.length === 0 ? [] : [heading("In other projects"), ...listOf(rows)];
}

const limitNote = ()       =>
  el({ kind: "notice", text: `${RUNNING_MAX} agents are running, the most at once. Stop one to start another.`, tone: "warning" });

const limitPlace = ()       => text("Stop an agent to open this project's terminal.", "warning");
return { RUNNING_MAX, startForm, busy, isFull, elsewhere, limitNote, limitPlace };
})();

const __m23 = (() => {
const { money, projectUsage } = __m14;
const { el, heading, stack, text } = __m3;
const DAY_MS = 86_400_000;
const DAYS_BEFORE = 6;
const UNITS                                         = [[1_000_000_000n, "B"], [1_000_000n, "M"], [1_000n, "K"]];

function short(count        )         {
  const [size, unit] = UNITS.find(([least]) => count >= least) ?? [1n, ""];
  const tenths = (count * 10n) / size;
  return `${tenths / 10n}${tenths < 1_000n && tenths % 10n > 0n ? `.${tenths % 10n}` : ""}${unit}`;
}

function spent(rows                       , priced         )         {
  const tokens = rows.reduce((total, each) => total + each.input_tokens + each.output_tokens, 0n);
  const cents = rows.reduce((total, each) => total + each.cents, 0n);
  const least = rows.some((each) => each.unpriced_tokens > 0n) ? "at least " : "";
  return `${short(tokens)} tokens${priced && cents > 0n ? `, ${least}$${cents / 100n}.${String(cents % 100n).padStart(2, "0")}` : ""}`;
}

async function usageCard(host      , project        , now        )                  {
  const midnight = new Date(now).setHours(0, 0, 0, 0);
  const week = await projectUsage(host, project, BigInt(midnight - DAYS_BEFORE * DAY_MS));
  if (!week.ok || week.value.rows.length === 0) return [];
  const today = await projectUsage(host, project, BigInt(midnight));
  const choices = await money(host);
  if (!today.ok || !choices.ok) return [];
  const priced = choices.value.prices !== "off";
  const partial = today.value.more || week.value.more;
  return [stack(
    heading("Usage"),
    el({ kind: "kv", rows: [
      { key: "Today", value: spent(today.value.rows, priced), tone: "normal" },
      { key: "Last 7 days", value: spent(week.value.rows, priced), tone: "normal" },
    ] }),
    ...(partial ? [text("Only part of it could be counted.", "muted")] : []),
  )];
}
return { usageCard };
})();

const { finished, interrupt, leftovers, list, open, remove, removeLeftover, restart, send, start, stop } = __m1;
const { TICK } = __m2;
const { gitStep, makeCommit } = __m4;
const { button, el, heading, reply, row, stack, text } = __m3;
const { save, settingsPage } = __m6;
const { find, finder, forgetFiles, isPath, pathOf, tagged } = __m8;
const { NO_POOL, agentRow, copyRow, listOf, poolHelp, sessionOf, sessionRow, sorted } = __m9;
const { instructions } = __m11;
const { messageTo, placeOf, told } = __m12;
const { blocker, forget, installedNow, lostNow } = __m15;
const { pressQuestion, QUESTION_KINDS, waitingQuestion } = __m21;
const { busy, elsewhere, isFull, limitNote, limitPlace, startForm } = __m22;
const { usageCard } = __m23;
const { failed, words } = __m5;

const KINDS = ["agent_desk.AgentsChanged", "model.ModelChanged", ...QUESTION_KINDS];
const LIST_PAGE = 64;
const ROWS_ABOVE_QUESTION = 4;
const AT_WORK                    = ["starting", "running", "stopped", "refused"];
const TYPED_KEPT = 8;
const TERMINAL_SHARE = 66;

const page = {
  project: "",
  picked: "",
  fresh: true,
  started: "",
  agent: undefined                     ,
  given: null                 ,
  problem: "",
  turn: 0,
  sent: new Map                (),
  task: "",
  drafts: new Map                (),
  skip: { open: 0, done: 0, left: 0 },
  unserved: new Set        (),
  typed: []            ,
  read: new Map                    (),
  last: null                    ,
  desktop: false,
  poolless: false,
};

function pager(which        , more         )         {
  const at = page.skip[which];
  const buttons = [
    ...(at > 0 ? [button("Newer", `page:${which}:${Math.max(0, at - LIST_PAGE)}`)] : []),
    ...(more ? [button("Older", `page:${which}:${at + LIST_PAGE}`)] : []),
  ];
  return buttons.length > 0 ? [row(...buttons)] : [];
}

function recall(kept                           )       {
  page.picked = "";
  page.typed = [];
  try {
    const held          = JSON.parse(kept ?? "[]");
    if (!Array.isArray(held) || !held.every((each) => typeof each === "string")) return;
    [page.picked = "", ...page.typed] = held            ;
  } catch {
    return;
  }
}

function follow(agents                  , session                   , partial         )       {
  const found = agents.find((agent) => agent.id === page.picked);
  const seen = found ?? (page.agent?.id === page.picked && (partial || page.started === page.picked) ? page.agent : undefined);
  const atWork = seen?.state === "running" || seen?.state === "starting";
  const kept = seen !== undefined && seen.id !== session?.id && !(page.fresh && !atWork);
  page.fresh = false;
  if (found !== undefined) page.started = "";
  page.agent = kept ? seen : undefined;
  if (!kept) page.picked = "";
}

async function folds(closed                                      , left                                       , drawn       , session                   , now        )                  {
  const over = closed.ok ? closed.value.items.filter((agent) => agent.id !== session?.id) : [];
  const names = left.ok ? left.value.items : [];
  return [
    ...(closed.ok ? [] : [failed("finished agents", closed.refusal)]),
    ...(closed.ok && over.length + page.skip.done > 0 ? [el({ kind: "fold", title: "Finished", open: false },
      ...listOf(over.map((agent) => agentRow(agent, drawn, now))), ...pager("done", closed.value.more))] : []),
    ...(left.ok ? [] : [failed("left over copies", left.refusal)]),
    ...(left.ok && names.length + page.skip.left > 0 ? [el({ kind: "fold", title: "Left over copies", open: false },
      text("Agent copies of your project that no agent owns any more.", "muted"),
      ...listOf(names.map(copyRow)), ...pager("left", left.value.more))] : []),
  ];
}

async function drawer(host      , agents                  )                  {
  const agent = agents.find((each) => each.id === page.given);
  if (agent === undefined) return [];
  return [el({ kind: "drawer", title: "Instructions", close: "hide-given" },
    await instructions(host, agent.id, agent.task), button("Close", "hide-given"))];
}

async function agentsPage(host      , project        )                       {
  const now = Date.now();
  const read = await list(host, project, page.skip.open);
  if (!read.ok && page.last === null) return reply(failed("agents", read.refusal), KINDS);
  const all = read.ok ? read.value : page.last             ;
  page.last = all;
  const closed = await finished(host, project, page.skip.done);
  const left = await leftovers(host, project, page.skip.left);
  const ended = closed.ok ? closed.value.items : [];
  const session = sessionOf([...all.items, ...ended]);
  follow([...all.items, ...ended], session, all.more || page.skip.open > 0 || (closed.ok && closed.value.more) || page.skip.done > 0);

  const git = await gitStep(host, project, "git");
  const running = await busy(host);
  const full = isFull(running);
  const block = git.length > 0 ? stack(...git) : await blocker(host, project);
  if (page.poolless && block !== null) page.problem = "";
  const stopped = new Set([...all.items, ...ended].filter((agent) => agent.state !== "running").map((agent) => agent.id));
  page.typed = page.typed.filter((id) => !stopped.has(id));
  const shown = page.agent ?? (page.desktop ? session : undefined);
  const drawn        = { shown: shown?.id ?? null, desktop: page.desktop, full, unserved: page.unserved };
  const own = page.agent === undefined;
  const stops = block ?? (full && session?.state !== "running" ? limitPlace() : null);
  const inPlace = page.desktop && shown?.state !== "running" && (own || shown?.terminal === true);
  const seen = shown === undefined && !page.desktop ? null : {
    agent: shown, session: own, block: own ? stops : block, desktop: page.desktop, full, unserved: page.unserved,
    turn: page.sent.get(shown?.id ?? "") ?? 0, draft: page.drafts.get(shown?.id ?? "") ?? "",
  };
  const place = seen === null ? [] : [await placeOf(host, seen, page.read, now)];
  const form = block === null ? startForm(page.unserved, installedNow(), [...all.items, ...ended], page.turn, page.task) : null;

  const work = sorted(all.items.filter((agent) => agent.id !== session?.id && AT_WORK.includes(agent.state)));
  const inTime = page.problem !== "" && page.poolless;
  const late = inTime || block !== null ? -1 : work.findIndex((agent) => agent.refused === NO_POOL);
  const rows = [
    ...(session === undefined ? (page.desktop ? [sessionRow(own)] : []) : [agentRow(session, drawn, now)]),
    ...work.flatMap((agent, at) => [agentRow(agent, drawn, now), ...(at === late ? [poolHelp(project)] : [])]),
  ];
  const ready = form?.component.kind === "form";
  const begin = [...(form === null ? [] : [form]), ...finder(ready ? `task.turn${page.turn}` : null, seen === null ? null : messageTo(seen))];
  const note = await told(host, shown, shown !== undefined && page.typed.includes(shown.id));
  const question = await waitingQuestion(host, project);
  const beside = stack(
    ...(page.problem === "" ? [] : [el({ kind: "notice", text: page.problem, tone: "danger" })]),
    ...(inTime ? [poolHelp(project)] : []),
    ...(read.ok ? [] : [el({ kind: "notice", text: `The list is not up to date. ${words(read.refusal)}`, tone: "warning" })]),
    ...(note ?? []),
    ...(full ? [limitNote()] : []),
    ...lostNow(),
    ...(form !== null || inPlace ? [] : [block ]),
    ...(page.desktop && ready ? [] : begin),
    ...(question.length > 0 && rows.length > ROWS_ABOVE_QUESTION ? [text("A question waits for you below.", "accent")] : []),
    heading("Agents"),
    ...(rows.length === 0 ? [text("No agents yet", "muted")] : listOf(rows)),
    ...pager("open", all.more && work.length + 1 >= LIST_PAGE),
    ...question,
    ...(full ? await elsewhere(host, project, running, now) : []),
    ...await folds(closed, left, drawn, session, now),
    ...await usageCard(host, project, now),
    ...(page.desktop && ready ? [stack(...begin)] : []),
  );
  const growing = shown?.state === "running" && !shown.terminal;
  const waits = git.length === 0 && block !== null;
  const starting = all.items.some((agent) => agent.state === "starting");
  const over = await drawer(host, [...all.items, ...ended]);
  const body = page.desktop
    ? el({ kind: "split", direction: "row", ratio: TERMINAL_SHARE, fill: true }, ...place, beside)
    : stack(...place, beside);
  return reply(stack(body, ...over), growing || starting || waits || note === null ? [...KINDS, TICK] : KINDS,
    { keep: JSON.stringify([page.picked, ...page.typed]) });
}

async function render(host      , input             )                       {
  page.desktop = input.client === "desktop";
  if (input.page === "cleanup") return reply(await settingsPage(host));
  if (input.target.kind !== "project") return reply(el({ kind: "load_error", text: "No project is open." }));
  if (input.target.id !== page.project) {
    page.project = input.target.id;
    page.fresh = true;
    page.agent = undefined;
    page.given = null;
    page.problem = "";
    page.last = null;
    page.read.clear();
    page.task = "";
    page.drafts.clear();
    forgetFiles();
    page.skip = { open: 0, done: 0, left: 0 };
    recall(input.keep);
    forget();
  }
  return agentsPage(host, page.project);
}

function settled(result                 , harness = "")          {
  const code = !result.ok && "code" in result.refusal ? result.refusal.code : "";
  page.problem = result.ok || code === "owner_declined" ? "" : words(result.refusal);
  page.poolless = code === NO_POOL;
  if (code === "agents_harness_unserved") page.unserved.add(harness);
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
  const task = inputs[`task.turn${page.turn}`] ?? "";
  if (task.trim() === "") {
    page.problem = "Write what the agent should do.";
    page.poolless = false;
    return;
  }
  const started = await (page.desktop ? open : start)(host, page.project, harness, task);
  forget();
  if (!settled(started, harness) || !started.ok) return;
  page.turn += 1;
  page.task = "";
  page.picked = started.value.id;
  page.started = started.value.id;
  page.agent = started.value;
}

function tag(parts                   , inputs                                   )       {
  const [to = "", turn = "", at = "", ...rest] = parts;
  if (to === "given") {
    const given = inputs["path"] ?? "";
    if (!isPath(given)) return;
    page.task = tagged(inputs["typed"] ?? "", given);
    page.turn += 1;
    return;
  }
  const path = pathOf(turn, at);
  if (path === undefined) return;
  if (to === "task") {
    page.task = tagged(inputs[`task.turn${page.turn}`] ?? "", path);
    page.turn += 1;
  } else if (to === "message") {
    const id = rest.join(":");
    const sent = page.sent.get(id) ?? 0;
    page.drafts.set(id, tagged(inputs[`message.${id}.turn${sent}`] ?? "", path));
    page.sent.set(id, sent + 1);
  }
}

async function act(
  host      , action                                                                              ,
)                {
  if (await pressQuestion(host, action)) return;
  const [verb = "", ...parts] = action.id.split(":");
  const id = parts.join(":");
  if (verb === "page") {
    const [which = "", at = ""] = parts;
    if (which === "open" || which === "done" || which === "left") page.skip[which] = Number(at) || 0;
  } else if (verb === "pick") {
    page.picked = id;
    page.problem = "";
  } else if (verb === "given") page.given = id;
  else if (verb === "hide-given") page.given = null;
  else if (verb === "typed") page.typed = [id, ...page.typed].slice(0, TYPED_KEPT);
  else if (verb === "cleanup") await save(host, action.inputs ?? {});
  else if (verb === "start") await startAgent(host, action.inputs ?? {});
  else if (verb === "find") await find(host, page.project, action.inputs?.["find.query"] ?? "");
  else if (verb === "tag") tag(parts, action.inputs ?? {});
  else if (verb === "git") await commitFirst(host);
  else if (verb === "send") {
    const turn = page.sent.get(id) ?? 0;
    const message = action.inputs?.[`message.${id}.turn${turn}`] ?? "";
    if (message.trim() !== "" && settled(await send(host, id, message))) {
      page.drafts.delete(id);
      page.sent.set(id, turn + 1);
    }
  } else if (verb === "stop") {
    if (settled(await stop(host, id)) && page.started === id) page.started = page.picked = "";
  }
  else if (verb === "interrupt") settled(await interrupt(host, id));
  else if (verb === "restart") {
    const harness = page.last?.items.find((agent) => agent.id === id)?.harness ?? "";
    if (settled(await restart(host, id), harness)) page.read.delete(id);
  } else if (verb === "remove") settled(await remove(host, id));
  else if (verb === "leftover") settled(await removeLeftover(host, page.project, id));
}

export { render, act };
