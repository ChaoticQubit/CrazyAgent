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

const __m5 = (() => {
function lossyUtf8(bytes            )         {
  const out           = [];
  let at = 0;
  while (at < bytes.length) {
    const first = bytes[at];
    if (first < 0x80) {
      out.push(String.fromCharCode(first));
      at += 1;
      continue;
    }
    let need = 0;
    let point = 0;
    let lower = 0x80;
    let upper = 0xbf;
    if (first >= 0xc2 && first <= 0xdf) {
      need = 1;
      point = first & 0x1f;
    } else if (first >= 0xe0 && first <= 0xef) {
      need = 2;
      point = first & 0x0f;
      if (first === 0xe0) lower = 0xa0;
      if (first === 0xed) upper = 0x9f;
    } else if (first >= 0xf0 && first <= 0xf4) {
      need = 3;
      point = first & 0x07;
      if (first === 0xf0) lower = 0x90;
      if (first === 0xf4) upper = 0x8f;
    }
    let next = at + 1;
    let taken = 0;
    while (taken < need && next < bytes.length && bytes[next] >= lower && bytes[next] <= upper) {
      point = (point << 6) | (bytes[next] & 0x3f);
      lower = 0x80;
      upper = 0xbf;
      next += 1;
      taken += 1;
    }
    out.push(String.fromCodePoint(need > 0 && taken === need ? point : 0xfffd));
    at = next;
  }
  return out.join("");
}
return { lossyUtf8 };
})();

const __m6 = (() => {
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

const __m7 = (() => {
const BLANK = String.fromCodePoint(0x3164, 0x2800, 0x34f);
const HIDDEN = new RegExp(`[\\p{Cc}\\p{Cf}\\p{Cs}\\p{Zl}\\p{Zp}${BLANK}]`, "gu");

const visible = (value        )         => value.replaceAll("\t", "    ").replace(HIDDEN, "�");
return { visible };
})();

const __m8 = (() => {
const { unkept } = __m1;
const { button, el, heading, row, stack, text } = __m3;
const { visible } = __m7;
const NOTHING         = { id: "", files: [] };

async function lost(host      , id        )                  {
  const read = await unkept(host, id);
  return read.ok && read.value.files.length > 0 ? { id, files: read.value.files } : NOTHING;
}

function blocked(files                   )       {
  return stack(
    el({ kind: "notice", text: "Git can't read every file in the agent's copy, so its changes can't be shown or accepted.", tone: "danger" }),
    ...(files.length > 0 ? [text("If you discard the copy, this can't be kept:"), ...files.map((file) => text(visible(file), "muted"))] : []),
    text("Once the agent is stopped, you can discard the copy. You see everything that can't be kept before it is deleted.", "muted"),
  );
}

function without({ id, files }        )       {
  return el(
    { kind: "card", action: null },
    heading("Files that cannot be kept"),
    text("If you go on, everything listed here is deleted for good. Everything else can be restored, except ignored folders that tools make again, such as node_modules, target, dist and build."),
    ...files.map((file) => text(visible(file), "muted")),
    row(button("Discard without these files", `without:${id}`)),
  );
}
return { NOTHING, lost, blocked, without };
})();

const __m9 = (() => {
const { diff } = __m1;
const { button, el, heading, row, stack, text } = __m3;
const { lossyUtf8 } = __m5;
const { utf8Bytes } = __m6;
const { failed } = __m4;
const { blocked, lost } = __m8;
const { visible } = __m7;
const LINES_PER_BLOCK = 512;
const BYTES_PER_BLOCK = 98_304;
const LINE_BYTES_MAX = 8_192;
const PATH_CHARS_MAX = 1_024;
const KINDS                                        = {
  "@": "hunk", " ": "context", "+": "add", "-": "remove", "\\": "no_newline",
};
const STATUS                                        = {
  added: "Added", deleted: "Deleted", modified: "Modified", renamed: "Renamed", copied: "Copied",
};

const unseen = (id        )        => ({ id, part: 0, read: null, newer: false, turned: false, unread: false });

const reading = (refusal         )          => "code" in refusal && refusal.code === "agents_changes_reading";

const unreadable = (refusal         )          => "code" in refusal && refusal.code === "agents_copy_unread";

const locked = (refusal         )          => "code" in refusal && refusal.code === "agents_copy_locked";

const wait = ()       => el({ kind: "loading", text: "Reading the changes..." });

const path = (value                           )         => {
  const points = [...visible(value ?? "")];
  return points.length > PATH_CHARS_MAX ? `${points.slice(0, PATH_CHARS_MAX - 1).join("")}…` : points.join("");
};

function line(row        )           {
  const characters = [...visible(row.slice(2))];
  let clipped = row[1] === "!";
  while (utf8Bytes(characters.join("")) > LINE_BYTES_MAX) {
    characters.length = Math.floor(characters.length * 0.9);
    clipped = true;
  }
  return { kind: KINDS[row[0] ?? " "] ?? "context", text: characters.join(""), clipped };
}

function blocks(name        , data            )         {
  const lines = lossyUtf8(data).split("\n").filter((row) => row !== "").map(line);
  const built         = [];
  let held             = [];
  let bytes = 0;
  const close = ()       => {
    if (held.length > 0) built.push(el({ kind: "diff", path: name, lines: held }));
    held = [];
    bytes = 0;
  };
  for (const next of lines) {
    const size = utf8Bytes(next.text);
    if (held.length === LINES_PER_BLOCK || bytes + size > BYTES_PER_BLOCK) close();
    held.push(next);
    bytes += size;
  }
  close();
  return built;
}

function kind(mode                           )         {
  return mode === 0o120000 ? "Symbolic link" : mode === 0o160000 ? "Submodule" : "";
}

function named(file          )       {
  const now = file.new_mode ?? file.old_mode;
  const made = file.new_mode === 0o100755 && file.old_mode == null ? "Executable" : "";
  const moved = file.old_mode != null && file.new_mode != null && file.old_mode !== file.new_mode
    ? `Mode ${file.old_mode.toString(8)} to ${file.new_mode.toString(8)}` : "";
  const link = file.new_mode === 0o120000
    ? file.leads_to == null ? "Symbolic link, where it leads could not be read" : `Symbolic link to ${path(file.leads_to)}`
    : kind(now);
  const notes = [link, made, moved].filter((note) => note !== "");
  const suffix = notes.length > 0 ? ` (${notes.join(", ")})` : "";
  return text(`${STATUS[file.status] ?? visible(file.status)}: ${path(file.new_path ?? file.old_path)}${suffix}`);
}

function about(file          )         {
  const from = path(file.old_path);
  const to = path(file.new_path);
  const moved = file.status === "renamed" || file.status === "copied";
  const name = moved ? `${from} → ${to}` : to || from;
  const notes = [kind(file.new_mode ?? file.old_mode)];
  const modes = file.old_mode != null && file.new_mode != null && file.old_mode !== file.new_mode;
  if (modes) notes.push(`Mode ${file.old_mode?.toString(8)} to ${file.new_mode?.toString(8)}`);
  if (file.binary) notes.push("Binary file, its content is not shown");
  else if (file.hunks === 0) notes.push("No text lines changed");
  return [
    text(`${STATUS[file.status] ?? visible(file.status)}: ${name}`),
    ...notes.filter((note) => note !== "").map((note) => text(note, "muted")),
  ];
}

function firstLine(data            )         {
  const found = /^@.[^\n]*?\+([0-9]{1,9})/mu.exec(lossyUtf8(data));
  return found === null ? 0 : Number(found[1]);
}

function showable(file          )          {
  const name = file.new_path ?? "";
  const mode = file.new_mode ?? file.old_mode;
  return file.status !== "deleted" && name !== "" && path(name) === name && kind(mode) === "";
}

function opened(file          , agent        , line        )         {
  const [first, ...notes] = about(file);
  const moved = file.status === "renamed" || file.status === "copied";
  const status = STATUS[file.status] ?? visible(file.status);
  const said = moved ? `${status}: ${path(file.old_path)} →` : `${status}:`;
  return first === undefined ? [] : [
    row(text(said), text(file.new_path ?? ""), button("Open in editor", `editor:show:${agent}:${line}`, [], { look: "quiet" })),
    ...notes,
  ];
}

function body(read      , after        , lines        , agent               )         {
  const file = read.files[0];
  const count = `${read.total} changed ${read.total === 1 ? "file" : "files"}`;
  const pager = [
    ...(after > 0 ? [button("Previous part", `part:${after - 1}`)] : []),
    ...(after + 1 < read.pages ? [button("Next part", `part:${after + 1}`)] : []),
  ];
  const turns = pager.length > 0 ? [row(...pager)] : [];
  if (read.cut) {
    return [
      text("These changes are too large to show in full. Only the file names are shown. Read the files in the agent's folder first.", "warning"),
      text(count, "muted"),
      ...read.files.map(named),
      ...turns,
    ];
  }
  if (file === undefined) return [text("No changes to show.", "muted")];
  return [
    text(`Part ${after + 1} of ${read.pages}, ${count}`, "muted"),
    ...(agent !== null && showable(file) ? opened(file, agent, lines) : about(file)),
    ...blocks(path(file.new_path ?? file.old_path), read.lines),
    ...(read.continued ? [text("This file continues in the next part.", "muted")] : []),
    ...turns,
  ];
}

async function unchanged(host      , shown       )                                                                 {
  if (shown.read === null) return { same: true, reading: false };
  const latest = await diff(host, shown.id, 0);
  if (!latest.ok) return { same: false, reading: reading(latest.refusal) };
  shown.newer = latest.value.tree !== shown.read.tree;
  return { same: !shown.newer, reading: false };
}

async function turn(host      , shown       , part        )                          {
  const next = await diff(host, shown.id, part);
  if (!next.ok) return next.refusal;
  if (shown.read === null || next.value.tree === shown.read.tree) {
    shown.part = part;
    shown.read = next.value;
    shown.turned = true;
  } else shown.newer = true;
  return null;
}

async function review(host      , shown       , agent               )                   {
  let late = false;
  if (shown.read === null) {
    const first = await diff(host, shown.id, shown.part);
    if (!first.ok) {
      late = reading(first.refusal);
      const held = locked(first.refusal);
      shown.unread = late || held || unreadable(first.refusal);
      if (unreadable(first.refusal)) {
        const tree = blocked((await lost(host, shown.id)).files);
        return { tree, acceptable: false, unshown: true, reading: false };
      }
      return { tree: late ? wait() : failed("the diff", first.refusal), acceptable: false, unshown: held, reading: late || held };
    }
    shown.read = first.value;
    shown.newer = false;
    shown.unread = false;
  } else if (!shown.turned) late = (await unchanged(host, shown)).reading;
  shown.turned = false;
  return {
    tree: stack(heading("Diff"), ...body(shown.read, shown.part, firstLine(shown.read.lines), agent)),
    acceptable: !shown.newer && shown.read.tree !== "",
    unshown: shown.read.cut,
    reading: late,
  };
}
return { unseen, reading, unreadable, wait, unchanged, turn, review };
})();

const __m10 = (() => {
const { changes } = __m1;
const { actionable, clean, el, text } = __m3;
const { reading } = __m9;
const STATES                                                                               = {
  running: { word: "Agent is working", tone: "accent" },
  stopped: { word: "Ready to review", tone: "warning" },
  finished: { word: "Ready to review", tone: "warning" },
  accepted: { word: "Accepted", tone: "success" },
  discarded: { word: "Discarded", tone: "muted" },
};

function chip(state        )       {
  const known = STATES[state] ?? { word: clean(state), tone: "muted"          };
  return el({ kind: "status_chip", text: known.word, tone: known.tone });
}

function sets(agents                  , picked        )       {
  return el({ kind: "list", selectable: true }, ...agents.map((agent) => el(
    { kind: "list_row", action: actionable(agent.id) ? { id: `pick:${agent.id}` } : null, current: agent.id === picked },
    text(clean(agent.task)),
    chip(agent.state),
  )));
}

const known = new Map                                                                                    ();

function forget()       {
  known.clear();
}

async function changed(host      , agents                  , picked        )                {
  const read = new Map                    ();
  let late = false;
  const has = await Promise.all(agents.map(async (agent) => {
    const run = `${agent.state}:${agent.started_ms}`;
    const before = known.get(agent.id);
    if (agent.id === picked) return true;
    if (before?.run === run && before.stopped) return before.has;
    const files = await changes(host, agent.id, 0);
    if (!files.ok) {
      if (!reading(files.refusal)) return true;
      late = true;
      return before?.has ?? (agent.state === "stopped" || agent.state === "finished");
    }
    read.set(agent.id, files.value);
    known.set(agent.id, { run, has: files.value.total > 0, stopped: agent.state !== "running" });
    return files.value.total > 0;
  }));
  return { listed: agents.filter((_, at) => has[at]), read, reading: late };
}
return { chip, sets, forget, changed };
})();

const __m11 = (() => {
const { changes } = __m1;
const { actionable, button, clean, el, heading, row, stack, text } = __m3;
const { failed } = __m4;
const { reading, review, wait } = __m9;
const { chip } = __m10;
const STATUS                                        = {
  added: "Added", deleted: "Deleted", modified: "Modified", renamed: "Renamed", copied: "Copied",
};

function files(paging        , refusal                )       {
  if (paging.read === null) return refusal === null || reading(refusal) ? wait() : failed("the changed files", refusal);
  const { files: found, total, cut } = paging.read;
  const end = paging.after + found.length;
  const next = end < total && found.length > 0 ? end : null;
  const pager         = [];
  if (paging.earlier.length > 0) pager.push(button("Previous page", "previous"));
  if (next !== null) pager.push(button("Next page", `next:${next}`));
  const list = total === 0
    ? [text("No files changed yet.", "muted")]
    : [el(
      { kind: "table", columns: [{ label: "Change" }, { label: "File" }], rows: found.map((file) => ({
        cells: [STATUS[file.status] ?? clean(file.status), clean(file.path)],
        action: file.part == null ? null : { id: `file:${file.part}` },
      })) },
    ), text(`${total} changed ${total === 1 ? "file" : "files"}`, "muted")];
  return stack(
    heading("Changed files"),
    ...list,
    ...(cut ? [text("Part of these changes is not listed: there is more than CrazyAgent reads at once.", "muted")] : []),
    ...(pager.length > 0 ? [row(...pager)] : []),
  );
}

async function look(
  host      , id        , paging        , shown       , from               ,
)                                                                        {
  let refusal                 = null;
  const list = async ()                => {
    const read = await changes(host, id, paging.after);
    if (read.ok) paging.read = read.value;
    else refusal = read.refusal;
  };
  const first = shown.read === null;
  const [diff] = await Promise.all([review(host, shown, from), paging.read === null ? list() : null]);
  const unnamed = paging.read !== null && paging.read.total > 0 && paging.read.files.every((file) => file.part == null);
  if (first && shown.read !== null && !diff.unshown && unnamed) await list();
  return { diff, refusal };
}

function choices(agent       , shown       , listed         , { acceptable, unshown, reading: late }         )         {
  const id = agent.id;
  const newer         = shown.newer
    ? [el({ kind: "status_chip", text: "Newer changes are waiting", tone: "warning" }), button("Show new changes", "show")]
    : [];
  if (!actionable(id)) return newer;
  if (agent.state === "accepted") return [...newer, button("Undo accept", `undo:${id}`)];
  if (agent.state === "discarded") return [...newer, button("Restore", `restore:${id}`)];
  const update = agent.state === "running" || (late && shown.read === null) || shown.unread ? [] : [button("Update from your branch", `update:${id}`)];
  const take = acceptable ? [button(unshown ? "Accept without the full diff" : "Accept", `accept:${id}`)] : [];
  const readable = shown.read !== null || (shown.unread && !listed && agent.state !== "running");
  const drop = shown.newer || !readable ? [] : [button("Discard", `discard:${id}`)];
  return [...newer, ...take, ...update, ...drop];
}

async function detail(
  host      , agent       , paging        , shown       , asked                 , desktop         ,
)                                            {
  const kept = agent.state !== "accepted" && agent.state !== "discarded";
  const from = desktop && kept && actionable(agent.id) ? agent.id : null;
  const { diff, refusal } = await look(host, agent.id, paging, shown, from);
  const late = diff.reading || (refusal !== null && reading(refusal));
  const table = diff.unshown ? [] : [files(paging, refusal)];
  const tree = el(
    { kind: "card", action: null },
    heading(`Changes from ${clean(agent.task)}`),
    row(chip(agent.state), text(`${clean(agent.branch)} into ${clean(agent.target)}`, "muted")),
    ...(agent.state === "running" ? [text("Accepting or discarding stops the agent first.", "muted")] : []),
    row(...choices(agent, shown, paging.read !== null, diff)),
    ...asked,
    ...table,
    ...(paging.read === null && diff.reading && !diff.unshown ? [] : [diff.tree]),
  );
  return { tree, reading: late };
}
return { detail };
})();

const __m12 = (() => {
const { utf8Bytes } = __m6;
const { button, el, row, text } = __m3;
const MESSAGE_BYTES_MAX = 4_096;
const SUBJECT_BYTES_MAX = 72;
const FIELD_BYTES_MAX = 8_192;

const HIDDEN         = [
  [0x0, 0x8], [0xb, 0x1f], [0x7f, 0x9f], [0xad, 0xad], [0x34f, 0x34f], [0x61c, 0x61c], [0x115f, 0x1160],
  [0x17b4, 0x17b5], [0x180b, 0x180f], [0x200b, 0x200f], [0x2028, 0x202e], [0x2060, 0x206f], [0x3164, 0x3164],
  [0xfe00, 0xfe0f], [0xfeff, 0xfeff], [0xffa0, 0xffa0], [0xfff0, 0xfffb], [0x1bca0, 0x1bca3], [0x1d173, 0x1d17a],
  [0xe0000, 0xe0fff],
];
const EMOJI         = [
  [0xa9, 0xa9], [0xae, 0xae], [0x203c, 0x203c], [0x2049, 0x2049], [0x2122, 0x2122], [0x2139, 0x2139],
  [0x2194, 0x21aa], [0x231a, 0x23ff], [0x24c2, 0x24c2], [0x25aa, 0x27bf], [0x2934, 0x2935], [0x2b05, 0x2b55],
  [0x3030, 0x3030], [0x303d, 0x303d], [0x3297, 0x3297], [0x3299, 0x3299], [0x1f000, 0x1faff],
];
const SELECTORS         = [[0xfe00, 0xfe0f]];
const SELECTOR_TEXT = 0xfe0e;
const SELECTOR_EMOJI = 0xfe0f;
const JOINER = 0x200d;

const code = (point                    )         => point?.codePointAt(0) ?? -1;

const within = (point                    , ranges        )          =>
  ranges.some(([from, to]) => code(point) >= from && code(point) <= to);

const INVALID = "Write a commit message of up to 4096 bytes that has no hidden characters and does not start with a dash.";
const MOVED = "The agent's files changed since you read them, so nothing was accepted. Read the new changes, then accept.";

const none = (turn = 0)        => ({ id: "", open: false, turn, seed: "", typed: "", altered: false, problem: "", why: "" });

const fieldId = (draft       )         => `message.turn${draft.turn}`;

function hiddenAt(points                   , at        )          {
  if (!within(points[at], HIDDEN)) return false;
  const point = code(points[at]);
  const before = points[at - 1];
  const after = points[at + 1];
  if (point === SELECTOR_TEXT || point === SELECTOR_EMOJI) return !(within(before, EMOJI) && !within(after, SELECTORS));
  if (point !== JOINER) return true;
  const base = code(before) === SELECTOR_EMOJI ? points[at - 2] : before;
  return !(within(base, EMOJI) && within(after, EMOJI));
}

function drawable(value        , tab        , mark                           )         {
  const points = [...value];
  return points.map((point, at) => point === "\t" ? tab : hiddenAt(points, at) ? mark(point) : point).join("");
}

function mayCommit(message        )          {
  const points = [...message];
  return message.trim() !== "" && utf8Bytes(message) <= MESSAGE_BYTES_MAX && !message.startsWith("-")
    && !points.some((_, at) => hiddenAt(points, at));
}

function proposed(task        )                                     {
  const [first = ""] = task.trim().split(/\r?\n/u);
  let kept = "";
  for (const point of first) {
    if (utf8Bytes(kept + point) > SUBJECT_BYTES_MAX) break;
    kept += point;
  }
  const shown = drawable(kept, " ", () => "�");
  return { text: `agent: ${shown}`, altered: shown !== kept };
}

function held(typed        )         {
  let kept = "";
  let size = 0;
  for (const point of drawable(typed, "    ", (mark) => `[U+${code(mark).toString(16).toUpperCase()}]`)) {
    size += utf8Bytes(point);
    if (size > FIELD_BYTES_MAX) break;
    kept += point;
  }
  return kept;
}

function opened(draft       , id        , task        )        {
  const typed = draft.id === id ? draft.typed : "";
  const first = typed === "" ? proposed(task) : { text: held(typed), altered: false };
  return { id, open: true, turn: draft.turn + 1, seed: first.text, typed, altered: first.altered, problem: "", why: "" };
}

function dialog(draft       , newer         )       {
  const field = fieldId(draft);
  const problem = newer ? draft.why || MOVED : draft.problem;
  return el(
    { kind: "dialog", title: "Accept these changes?", close: `keep:${draft.id}` },
    ...(problem === "" ? [] : [el({ kind: "notice", text: problem, tone: "danger" })]),
    ...(draft.altered
      ? [text("The proposed message held characters you can't see. They are shown as �: check it before you accept.", "warning")]
      : []),
    el(
      { kind: "form", id: "accept", label: "Accept", submit: { id: `send:${draft.id}`, inputs: [field] } },
      el({ kind: "field", id: field, label: "Commit message", value: draft.seed, multiline: true, focus: true }),
    ),
    row(
      button("Keep reviewing", `keep:${draft.id}`, [field]),
      ...(newer ? [button("Show new changes", `review:${draft.id}`, [field])] : []),
    ),
  );
}
return { INVALID, MOVED, none, fieldId, mayCommit, opened, dialog };
})();

const { accept, acceptUnshown, commitOwnerFiles, discard, discardWithout, list, restore, undo, update } = __m1;
const { TICK } = __m2;
const { button, el, heading, reply, row, stack, text } = __m3;
const { failed, words } = __m4;
const { detail } = __m11;
const { INVALID, MOVED, dialog, fieldId, mayCommit, none, opened } = __m12;
const { turn, unchanged, unseen, wait } = __m9;
const { changed, forget, sets } = __m10;
const { NOTHING, lost, without } = __m8;

const KINDS = ["agent_desk.AgentsChanged"];

const page = {
  project: "",
  note: "",
  problem: "",
  blocked: { id: "", message: "" },
  unkept: NOTHING,
  turn: 0,
  older: 0,
  agent: null                ,
  draft: none()         ,
  shown: unseen("")         ,
  paging: { after: 0, earlier: [], read: null }          ,
};

function pick(id        )       {
  if (id !== page.shown.id) {
    page.agent = null;
    page.draft.open = false;
  }
  page.paging = { after: 0, earlier: [], read: null };
  page.shown = unseen(id);
  page.unkept = NOTHING;
}

function commitForm(id        )         {
  const field = `commit.turn${page.turn}`;
  return [
    text("Your uncommitted files are in the way of these changes. This commits every uncommitted file in your project folder that Git does not ignore, then accepts. Move a file Git ignores out of the folder yourself.", "muted"),
    el(
      { kind: "form", id: "commit", label: "Commit my files, then accept", submit: { id: `commit:${id}`, inputs: [field] } },
      el({ kind: "field", id: field, label: "Commit message for your files", value: "", multiline: false }),
    ),
  ];
}

async function changesPage(host      , project        , desktop         )                                            {
  const all = await list(host, project, page.older);
  if (!all.ok && page.agent === null) return { tree: failed("changes", all.refusal), waiting: false };
  const agents = all.ok ? all.value.items.filter(({ state }) => state !== "starting" && state !== "refused") : [];
  const { listed, read, reading } = await changed(host, agents, page.shown.id);
  if (page.shown.id === "" && listed[0] !== undefined) {
    pick(listed[0].id);
    page.paging.read = read.get(listed[0].id) ?? null;
  }
  page.agent = agents.find((agent) => agent.id === page.shown.id) ?? page.agent;
  const shown = page.agent;
  const older = [
    ...(page.older > 0 ? [button("Newer agents", "newer")] : []),
    ...(all.ok && all.value.more ? [button("Older agents", "older")] : []),
  ];
  const aside = [
    ...(page.problem === "" ? [] : [el({ kind: "notice", text: page.problem, tone: "danger" })]),
    ...(page.note === "" ? [] : [el({ kind: "notice", text: page.note, tone: "success" })]),
    ...(all.ok ? [] : [failed("changes", all.refusal)]),
    ...(listed.length === 0 ? [] : [sets(listed, page.shown.id)]),
    ...(older.length > 0 ? [row(...older)] : []),
  ];
  const card = shown === null
    ? null
    : await detail(host, shown, page.paging, page.shown, [
      ...(page.blocked.id === shown.id ? commitForm(shown.id) : []),
      ...(page.unkept.id === shown.id ? [without(page.unkept)] : []),
    ], desktop);
  const nothing = reading ? [wait()] : [
    el({ kind: "empty", text: "No changes yet" }),
    text("When an agent edits files, its changes wait here for you to review and accept.", "muted"),
  ];
  const body = card === null
    ? [...aside, ...nothing]
    : [el(
      { kind: "split", direction: "row", ratio: 28, fill: true },
      stack(...aside),
      card.tree,
    )];
  const accepting = shown !== null && page.draft.open && page.draft.id === shown.id
    && shown.state !== "accepted" && shown.state !== "discarded";
  if (accepting) body.push(dialog(page.draft, page.shown.newer));
  const works = shown === null
    ? agents.some((agent) => agent.state === "running")
    : shown.state === "running" && !page.shown.newer;
  const waiting = works || reading || card?.reading === true;
  return { tree: stack(heading("Changes"), ...body), waiting };
}

async function render(host      , input             )                       {
  if (input.target.kind !== "project") return reply(el({ kind: "load_error", text: "No project is open." }), KINDS);
  if (input.target.id !== page.project) {
    page.project = input.target.id;
    page.note = "";
    page.problem = "";
    page.blocked = { id: "", message: "" };
    page.older = 0;
    page.draft = none(page.draft.turn);
    pick("");
  }
  const { tree, waiting } = await changesPage(host, page.project, input.client === "desktop");
  return reply(tree, waiting ? [...KINDS, TICK] : KINDS);
}

function settled(result                 , note        )          {
  page.problem = result.ok ? "" : words(result.refusal);
  page.note = result.ok ? note : "";
  if (result.ok) forget();
  return result.ok;
}

function movedSince(id        , why = "The agent's files changed since you read them, so nothing was discarded. These are the new changes.")       {
  page.note = "";
  page.problem = why;
  pick(id);
}

async function discardChanges(host      , id        , read                          )                {
  const tree = page.shown.id === id ? page.shown.read?.tree ?? "" : "";
  if (tree === "" && !(page.shown.id === id && page.shown.unread)) {
    page.problem = "Read the changes, then discard them.";
  } else if (!(await unchanged(host, page.shown)).same && page.shown.newer) {
    movedSince(id);
  } else {
    const discarded = read === null ? await discard(host, id, tree) : await discardWithout(host, id, tree, read);
    const code = !discarded.ok && "code" in discarded.refusal ? discarded.refusal.code : "";
    page.unkept = code === "agents_ignored_files_not_kept" ? await lost(host, id) : NOTHING;
    if (code === "agents_changes_moved") {
      movedSince(id);
    } else if (!discarded.ok && (code === "agents_changes_moved_after_stop" || code === "agents_copy_unread")) {
      movedSince(id, words(discarded.refusal));
    } else if (settled(discarded, read === null
      ? "Discarded. You can restore these changes."
      : "Discarded without the files that were listed. You can restore the rest.")) {
      pick(id);
    } else if (page.unkept.id === id) {
      page.problem = read === null
        ? "Nothing was discarded: some files cannot be kept."
        : "Nothing was discarded: the files that cannot be kept are other ones now.";
    }
  }
}

async function wrote(result                 , id        , note        )                {
  if (settled(result, note) && page.shown.id === id) pick(id);
}

function unaccepted(sentence        )       {
  if (page.draft.open) page.draft.problem = sentence;
  else page.problem = sentence;
}

async function acceptChanges(host      , id        , message        )                {
  const tree = page.shown.id === id ? page.shown.read?.tree ?? "" : "";
  if (tree === "") {
    unaccepted("Read the changes, then accept them.");
    return;
  }
  const land = page.shown.read?.cut === true ? acceptUnshown : accept;
  const accepted = await land(host, id, tree, message);
  const code = !accepted.ok && "code" in accepted.refusal ? accepted.refusal.code : "";
  if (code === "agents_changes_moved" || code === "agents_changes_moved_after_stop") page.shown.newer = true;
  const inTheWay = code === "agents_your_files_in_the_way";
  page.blocked = inTheWay ? { id, message } : { id: "", message: "" };
  if (inTheWay) page.draft.open = false;
  if (accepted.ok) {
    page.draft = none(page.draft.turn);
    settled(accepted, "");
    pick(id);
    page.note = `Accepted as commit ${accepted.value.commit.replace(/[^0-9a-f]/gu, "").slice(0, 8)}.`;
    return;
  }
  page.note = "";
  if (!accepted.ok && (code === "agents_index_left_old" || code === "agents_copy_unread")) {
    page.draft = none(page.draft.turn);
    page.problem = words(accepted.refusal);
    forget();
    pick(id);
    return;
  }
  page.problem = !accepted.ok && code === "agents_changes_moved_after_stop" ? words(accepted.refusal) : "";
  page.draft.why = page.problem;
  if (page.problem === "") {
    unaccepted(code === "agents_commit_message_invalid" ? INVALID : code === "agents_changes_moved" ? MOVED : words(accepted.refusal));
  }
}

async function answered(host      , verb        , id        , typed        )                {
  if (page.draft.id !== id) return;
  page.draft.typed = typed;
  page.draft.problem = "";
  if (verb !== "send") {
    page.draft.open = false;
    if (verb === "review") pick(id);
  } else if (page.shown.newer) {
    page.draft.problem = MOVED;
  } else if (!mayCommit(typed)) {
    page.draft.problem = INVALID;
  } else await acceptChanges(host, id, typed);
}

async function act(
  host      , action                                                                              ,
)                {
  const [verb = "", ...parts] = action.id.split(":");
  const id = parts.join(":");
  if (verb === "pick" || verb === "show") {
    pick(verb === "show" ? page.shown.id : id);
    page.note = "";
    page.problem = "";
  } else if (verb === "part" || verb === "file") {
    const refusal = await turn(host, page.shown, Number(id));
    page.problem = refusal === null ? "" : words(refusal);
  } else if (verb === "older" || verb === "newer") {
    page.older = Math.max(0, page.older + (verb === "older" ? 64 : -64));
    pick("");
  } else if (verb === "next") {
    page.paging = { after: Number(id), earlier: [...page.paging.earlier, page.paging.after], read: null };
  } else if (verb === "previous") {
    page.paging = { after: page.paging.earlier.at(-1) ?? 0, earlier: page.paging.earlier.slice(0, -1), read: null };
  } else if (verb === "accept") {
    if ((page.shown.id === id ? page.shown.read?.tree ?? "" : "") === "") {
      page.problem = "Read the changes, then accept them.";
    } else {
      page.draft = opened(page.draft, id, page.agent?.task ?? "");
      page.note = "";
      page.problem = "";
    }
  } else if (verb === "send" || verb === "keep" || verb === "review") {
    await answered(host, verb, id, action.inputs?.[fieldId(page.draft)] ?? page.draft.typed);
  }
  else if (verb === "discard") await discardChanges(host, id, null);
  else if (verb === "without" && page.unkept.id === id) await discardChanges(host, id, page.unkept.files);
  else if (verb === "restore") await wrote(await restore(host, id), id, "Restored. The changes are ready to review again.");
  else if (verb === "undo") await wrote(await undo(host, id), id, "Taken off your branch. The changes are kept.");
  else if (verb === "update") await wrote(await update(host, id), id, "Your branch is merged into the agent's copy.");
  else if (verb === "commit" && page.blocked.id === id) {
    const kept = page.blocked.message;
    const message = action.inputs?.[`commit.turn${page.turn}`] ?? "";
    if (message.trim() === "") {
      page.problem = "Write a commit message for your files.";
      return;
    }
    if (settled(await commitOwnerFiles(host, page.project, message), "")) {
      page.turn += 1;
      await acceptChanges(host, id, kept);
    }
  }
}

export { render, act };
