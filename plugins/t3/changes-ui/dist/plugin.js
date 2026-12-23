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
  return call(host, START, { project, harness, task }, (value) => value         );
}

const LIST             = {
  name: "agent_desk.list",
  tier: "t2",
  needs: "agent_desk.read",
};

function list(host      , project        )                             {
  return call(host, LIST, { project }, (value) => value             );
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

const ACCEPT             = {
  name: "agent_desk.accept",
  tier: "t2",
  needs: "agent_desk.write",
};

function accept(host      , id        )                            {
  return call(host, ACCEPT, { id }, (value) => value            );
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

function finished(host      , project        )                             {
  return call(host, FINISHED, { project }, (value) => value             );
}

const REMOVE             = {
  name: "agent_desk.remove",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function remove(host      , id        )                        {
  return call(host, REMOVE, { id }, () => null);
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

function leftovers(host      , project        )                                {
  return call(host, LEFTOVERS, { project }, (value) => value                );
}

const REMOVE_LEFTOVER             = {
  name: "agent_desk.remove_leftover",
  tier: "t2",
  needs: "agent_desk.confirm",
};

function removeLeftover(host      , project        , name        )                        {
  return call(host, REMOVE_LEFTOVER, { project, name }, () => null);
}
return { encodeAgentOutput, decodeAgentOutput, START, start, LIST, list, OUTPUT, output, SEND, send, STOP, stop, INTERRUPT, interrupt, RESTART, restart, CHANGES, changes, ACCEPT, accept, DISCARD, discard, RESTORE, restore, UNDO, undo, UPDATE, update, BRANCHES, branches, COMMIT_OWNER_FILES, commitOwnerFiles, FINISHED, finished, REMOVE, remove, CLEANUP, cleanup, SAVE_CLEANUP, saveCleanup, LEFTOVERS, leftovers, REMOVE_LEFTOVER, removeLeftover };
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
const button = (label        , id        , inputs                    = [])       =>
  el({ kind: "button", label, action: { id, inputs } });

function clean(value        )         {
  const drawn = value.replace(UNDRAWABLE, " ");
  return [...drawn].length > TEXT_MAX ? `${[...drawn].slice(0, TEXT_MAX - 1).join("")}…` : drawn;
}

function actionable(value        )          {
  return ACTION_PART.test(value);
}

function reply(root      , kinds                    = [])              {
  const nodes         = [];
  const place = (tree      )         => {
    const at = nodes.length;
    nodes.push({ component: tree.component });
    const children = tree.kids.map(place);
    if (children.length > 0) nodes[at] = { component: tree.component, children };
    return at;
  };
  return { page: { root: place(root), nodes }, kinds };
}
return { el, stack, row, heading, text, button, clean, actionable, reply };
})();

const __m3 = (() => {
const { button, el, stack, text } = __m2;
const WORDS                                      = {
  agents_harness_unserved: "This build can't run that harness yet.",
  agents_running_full: "Too many agents are running. Stop one and try again.",
  agents_task_invalid: "Write what the agent should do, in 8 KB or less.",
  agents_message_invalid: "Write a message of 8 KB or less.",
  agents_commit_message_invalid: "Write a commit message of 8 KB or less.",
  agents_cleanup_days_invalid: "Enter a whole number of days from 1 to 365.",
  agents_program_unreadable: "The harness program couldn't be read. Check it in Settings, Harnesses.",
  agents_sandbox_refused: "The agent sandbox couldn't start, so the agent didn't.",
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
  agents_your_files_in_the_way: "Your uncommitted files are in the way. Commit them first.",
  agents_branch_moved: "Your branch moved since then, so nothing changed.",
  agents_changes_lost: "These changes can no longer be read.",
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

const __m4 = (() => {
const { actionable, clean, el, text } = __m2;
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
    { kind: "list_row", action: actionable(agent.id) ? { id: `pick:${agent.id}` } : null },
    text(`${agent.id === picked ? "▸ " : ""}${clean(agent.task)}`),
    chip(agent.state),
  )));
}
return { chip, sets };
})();

const __m5 = (() => {
const { changes } = __m1;
const { actionable, button, clean, el, heading, row, stack, text } = __m2;
const { failed } = __m3;
const { chip } = __m4;
const STATUS                                        = {
  added: "Added", deleted: "Deleted", modified: "Modified", renamed: "Renamed", copied: "Copied",
};

async function files(host      , id        , paging        )                                               {
  const read = await changes(host, id, paging.after);
  if (!read.ok) return { tree: failed("the changed files", read.refusal), next: null };
  const { files: found, total, cut } = read.value;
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
      })) },
    ), text(`${total} changed ${total === 1 ? "file" : "files"}`, "muted")];
  return {
    tree: stack(
      heading("Changed files"),
      ...list,
      ...(cut ? [text("Part of these changes is not listed: there is more than CrazyAgent reads at once.", "muted")] : []),
      ...(pager.length > 0 ? [row(...pager)] : []),
    ),
    next,
  };
}

function choices(agent       )         {
  const id = agent.id;
  if (!actionable(id)) return [];
  if (agent.state === "accepted") return [button("Undo accept", `undo:${id}`)];
  if (agent.state === "discarded") return [button("Restore", `restore:${id}`)];
  const update = agent.state === "running" ? [] : [button("Update from your branch", `update:${id}`)];
  return [button("Accept", `accept:${id}`), ...update, button("Discard", `discard:${id}`)];
}

async function detail(host      , agent       , paging        , commit                 )                {
  const { tree } = await files(host, agent.id, paging);
  return el(
    { kind: "card", action: null },
    heading(`Changes from ${clean(agent.task)}`),
    row(chip(agent.state), text(`${clean(agent.branch)} into ${clean(agent.target)}`, "muted")),
    ...(agent.state === "running" ? [text("Accepting or discarding stops the agent first.", "muted")] : []),
    row(...choices(agent)),
    ...commit,
    tree,
  );
}
return { detail };
})();

const { accept, commitOwnerFiles, discard, list, restore, undo, update } = __m1;
const { button, el, heading, reply, row, stack, text } = __m2;
const { failed, words } = __m3;
const { detail } = __m5;
const { sets } = __m4;

const page = {
  project: "",
  picked: "",
  note: "",
  problem: "",
  blocked: "",
  turn: 0,
  paging: { after: 0, earlier: [] }          ,
};

function pick(id        )       {
  page.picked = id;
  page.paging = { after: 0, earlier: [] };
}

function commitForm(id        )         {
  const field = `commit.${page.turn}`;
  return [
    text("Your uncommitted files are in the way of these changes. This commits every uncommitted file in your project folder that Git does not ignore, then accepts.", "muted"),
    el(
      { kind: "form", id: "commit", label: "Commit my files, then accept", submit: { id: `commit:${id}`, inputs: [field] } },
      el({ kind: "field", id: field, label: "Commit message for your files", value: "", multiline: false }),
    ),
  ];
}

async function changesPage(host      , project        )                {
  const all = await list(host, project);
  if (!all.ok) return failed("changes", all.refusal);
  const agents = all.value.items;
  const shown = agents.find((agent) => agent.id === page.picked) ?? agents[0];
  if (shown !== undefined && shown.id !== page.picked) pick(shown.id);
  return stack(
    heading("Changes"),
    row(button("Refresh", "refresh")),
    ...(page.problem === "" ? [] : [el({ kind: "notice", text: page.problem, tone: "danger" })]),
    ...(page.note === "" ? [] : [el({ kind: "notice", text: page.note, tone: "success" })]),
    ...(shown === undefined
      ? [
        el({ kind: "empty", text: "No changes yet" }),
        text("When an agent edits files, its changes wait here for you to review and accept.", "muted"),
      ]
      : [
        sets(agents, shown.id),
        await detail(host, shown, page.paging, page.blocked === shown.id ? commitForm(shown.id) : []),
      ]),
  );
}

async function render(host      , input             )                       {
  if (input.target.kind !== "project") return reply(el({ kind: "load_error", text: "No project is open." }));
  if (input.target.id !== page.project) {
    page.project = input.target.id;
    page.note = "";
    page.problem = "";
    page.blocked = "";
    pick("");
  }
  return reply(await changesPage(host, page.project));
}

function settled(result                 , note        )          {
  page.problem = result.ok ? "" : words(result.refusal);
  page.note = result.ok ? note : "";
  return result.ok;
}

async function acceptChanges(host      , id        )                {
  const accepted = await accept(host, id);
  page.blocked = !accepted.ok && "code" in accepted.refusal && accepted.refusal.code === "agents_your_files_in_the_way"
    ? id : "";
  if (settled(accepted, "") && accepted.ok) {
    page.note = `Accepted as commit ${accepted.value.commit.replace(/[^0-9a-f]/gu, "").slice(0, 8)}.`;
  }
}

async function act(
  host      , action                                                                              ,
)                {
  const [verb = "", ...parts] = action.id.split(":");
  const id = parts.join(":");
  if (verb === "pick") {
    pick(id);
    page.note = "";
    page.problem = "";
  } else if (verb === "next") {
    page.paging = { after: Number(id), earlier: [...page.paging.earlier, page.paging.after] };
  } else if (verb === "previous") {
    page.paging = { after: page.paging.earlier.at(-1) ?? 0, earlier: page.paging.earlier.slice(0, -1) };
  } else if (verb === "refresh") page.problem = "";
  else if (verb === "accept") await acceptChanges(host, id);
  else if (verb === "discard") settled(await discard(host, id), "Discarded. You can restore these changes.");
  else if (verb === "restore") settled(await restore(host, id), "Restored. The changes are ready to review again.");
  else if (verb === "undo") settled(await undo(host, id), "Taken off your branch. The changes are kept.");
  else if (verb === "update") settled(await update(host, id), "Your branch is merged into the agent's copy.");
  else if (verb === "commit") {
    const message = action.inputs?.[`commit.${page.turn}`] ?? "";
    if (message.trim() === "") {
      page.problem = "Write a commit message for your files.";
      return;
    }
    if (settled(await commitOwnerFiles(host, page.project, message), "")) {
      page.turn += 1;
      await acceptChanges(host, id);
    }
  }
}

export { render, act };
