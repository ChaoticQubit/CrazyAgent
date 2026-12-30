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
const { call } = __m1;
const NOTES             = {
  name: "memory.notes",
  tier: "t2",
  needs: "memory.read",
};

function notes(
  host      ,
  project               ,
  search               ,
  after               ,
)                            {
  return call(host, NOTES, { project, search, after }, (value) => value            );
}

const ADD             = {
  name: "memory.add",
  tier: "t2",
  needs: "memory.write",
};

function add(host      , project               , text        )                        {
  return call(host, ADD, { project, text }, () => null);
}

const APPROVE             = {
  name: "memory.approve",
  tier: "t2",
  needs: "memory.write",
};

function approve(
  host      ,
  id        ,
  shown        ,
  text               ,
)                        {
  return call(host, APPROVE, { id, shown, text }, () => null);
}

const REMOVE             = {
  name: "memory.remove",
  tier: "t2",
  needs: "memory.write",
};

function remove(host      , id        )                        {
  return call(host, REMOVE, { id }, () => null);
}

const PLACE             = {
  name: "memory.place",
  tier: "t2",
  needs: "memory.write",
};

function place(host      , id        , project               )                        {
  return call(host, PLACE, { id, project }, () => null);
}

const SETTINGS             = {
  name: "memory.settings",
  tier: "t2",
  needs: "memory.read",
};

function settings(host      )                                  {
  return call(host, SETTINGS, {}, (value) => value                  );
}

const SAVE_SETTINGS             = {
  name: "memory.save_settings",
  tier: "t2",
  needs: "memory.write",
};

function saveSettings(host      , settings                )                        {
  return call(host, SAVE_SETTINGS, { settings }, () => null);
}

const PROPOSE             = {
  name: "memory.propose",
  tier: "t2",
  needs: "memory.agent",
};

function propose(
  host      ,
  project        ,
  agent        ,
  everywhere         ,
  text        ,
)                            {
  return call(host, PROPOSE, { project, agent, everywhere, text }, (value) => value            );
}

const SAVE_UNCHECKED             = {
  name: "memory.save_unchecked",
  tier: "t2",
  needs: "memory.agent",
};

function saveUnchecked(host      , id        , shown        )                        {
  return call(host, SAVE_UNCHECKED, { id, shown }, () => null);
}

const RECALL             = {
  name: "memory.recall",
  tier: "t2",
  needs: "memory.agent",
};

function recall(host      , project        , query        )                            {
  return call(host, RECALL, { project, query }, (value) => value            );
}

const PREVIEW_FOLDER             = {
  name: "memory.preview_folder",
  tier: "t2",
  needs: "memory.read",
};

function previewFolder(
  host      ,
  project        ,
  folder        ,
)                            {
  return call(host, PREVIEW_FOLDER, { project, folder }, (value) => value            );
}

const DROP_FOLDER             = {
  name: "memory.drop_folder",
  tier: "t2",
  needs: "memory.write",
};

function dropFolder(host      , folder        )                        {
  return call(host, DROP_FOLDER, { folder }, () => null);
}

const IMPORT_FOLDER             = {
  name: "memory.import_folder",
  tier: "t2",
  needs: "memory.write",
};

function importFolder(
  host      ,
  project        ,
  folder        ,
)                            {
  return call(host, IMPORT_FOLDER, { project, folder }, (value) => value            );
}

const MEMORY_EVENT_KINDS = ["MemoryChanged"]         ;

function decodeMemoryEvent(kind        , body      )                     {
  switch (kind) {
    case "MemoryChanged":
      return { kind: "MemoryChanged", body: body                  };
    default:
      return null;
  }
}
return { NOTES, notes, ADD, add, APPROVE, approve, REMOVE, remove, PLACE, place, SETTINGS, settings, SAVE_SETTINGS, saveSettings, PROPOSE, propose, SAVE_UNCHECKED, saveUnchecked, RECALL, recall, PREVIEW_FOLDER, previewFolder, DROP_FOLDER, dropFolder, IMPORT_FOLDER, importFolder, MEMORY_EVENT_KINDS, decodeMemoryEvent };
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
const PART_BYTES_MAX = 8_192;

const TEXT_BYTES_MAX = 65_536;

function refused(point        )          {
  return (point < 0x20 && point !== 0x0a) || (point >= 0x7f && point <= 0x9f) || point === 0x061c
    || point === 0x200e || point === 0x200f || (point >= 0x202a && point <= 0x202e)
    || (point >= 0x2066 && point <= 0x2069);
}

function shown(value        )         {
  let out = "";
  for (const char of value.replace(/\r\n/gu, "\n").replace(/\t/gu, "    ")) {
    out += refused(char.codePointAt(0) ?? 0) ? " " : char;
  }
  return out;
}

function width(point        )         {
  if (point < 0x80) return 1;
  if (point < 0x800) return 2;
  return point < 0x10000 ? 3 : 4;
}

function bytes(value        )         {
  let count = 0;
  for (const char of value) count += width(char.codePointAt(0) ?? 0);
  return count;
}

function size(count        )         {
  return count < 1_024 ? `${count} bytes` : `${Math.round(count / 1_024)} KB`;
}

function parts(value        )           {
  const found           = [];
  let open = "";
  let size = 0;
  for (const line of value.split(/(?<=\n)/u)) {
    const length = bytes(line);
    if (size + length > PART_BYTES_MAX && open !== "") {
      found.push(open);
      open = "";
      size = 0;
    }
    if (length <= PART_BYTES_MAX) {
      open += line;
      size += length;
      continue;
    }
    for (const char of line) {
      const step = bytes(char);
      if (size + step > PART_BYTES_MAX) {
        found.push(open);
        open = "";
        size = 0;
      }
      open += char;
      size += step;
    }
  }
  if (open !== "") found.push(open);
  return found;
}

const WORDS                                   = {
  process_text_too_large: "This is too long. Instructions can be up to 64 KB.",
  process_text_invalid: "This text holds a character that cannot be saved.",
  context_item_id: "Use a name of at most 57 bytes with no slash.",
  context_item_missing: "It is no longer there.",
  context_items_full: "This project has as many context items as it can hold.",
  project_unknown: "This project is not in your projects folder.",
  project_folder_missing: "This project's folder is gone.",
  process_import_outside: "It links to a file outside the project.",
  process_import_unsafe: "It is not a plain file of yours.",
  process_import_unreadable: "It could not be read.",
};

function failure(tried        , refusal         )         {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return `${tried} ${words(code)}`;
}

function words(code        )         {
  return WORDS[code] ?? `The app answered ${code}.`;
}
return { PART_BYTES_MAX, TEXT_BYTES_MAX, shown, bytes, size, parts, failure, words };
})();

const __m5 = (() => {
const { actionable, button, row, stack, text } = __m0;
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

const __m6 = (() => {
const { button, clean, el, heading, row, stack, text } = __m0;
const CHOICES_MAX = 64;

function offered(here               , places        )                   {
  if (here !== null) return [["This project", here], ["Every project", null]];
  const each = [...places].map(([id, name])        => [name, id]);
  return [["Every project", null], ...each.slice(0, CHOICES_MAX - 1)];
}

function choice(project               )         {
  return project === null ? "every" : `p:${project}`;
}

const select = (places                  , picked        )       => {
  const choices = places.map(([name, project]) => ({ value: choice(project), label: clean(name) }));
  return el({ kind: "select", id: "place", label: "For", choices, selected: Math.max(0, choices.findIndex((each) => each.value === picked)) });
};

function fromTree(places                  , said                 )       {
  const projects = places.filter(([, project]) => project !== null);
  return el(
    { kind: "card" },
    stack(
      heading("Import a folder of notes"),
      el({ kind: "form", id: "from", label: "Choose folder", submit: { id: "bring-pick", inputs: ["place"] } }, select(projects, "")),
      ...said,
      text("Each markdown file becomes one note. You see the names before anything is saved.", "muted"),
      row(button("Cancel", "cancel", [], { look: "quiet" })),
    ),
  );
}

function formTree(form                                           , places                  , said                 )       {
  if (form.kind === "from") return fromTree(places, said);
  const cancel = row(button("Cancel", "cancel", [], { look: "quiet" }));
  if (form.kind === "move") {
    const projects = places.filter(([, project]) => project !== null);
    return el(
      { kind: "card" },
      stack(
        heading("Move to a project"),
        el({ kind: "form", id: "move", label: "Move", submit: { id: "moved", inputs: ["place"] } }, select(projects, "")),
        ...said,
        cancel,
      ),
    );
  }
  const adding = form.kind === "add";
  return el(
    { kind: "card" },
    stack(
      heading(adding ? "Add a note" : "Edit the note"),
      el(
        { kind: "form", id: "write", label: "Save", submit: { id: "save", inputs: adding ? ["note", "place"] : ["note"] } },
        el({ kind: "field", id: "note", multiline: true, label: "Note", value: form.typed }),
        ...(adding ? [select(places, form.picked)] : []),
      ),
      ...said,
      text("Agents get the words exactly as written.", "muted"),
      cancel,
    ),
  );
}
return { offered, choice, formTree };
})();

const __m7 = (() => {
const { button, clean, el, heading, row, stack, text } = __m0;
function shown(words        )         {
  return words.replace(/\t/gu, "    ");
}

function moves(note      , here               , places        )         {
  if (note.project !== null) return [button("Use in every project", `place:${note.id}:every`, [], { look: "quiet" })];
  if (here !== null) return [button("Keep to this project", `place:${note.id}:here`, [], { look: "quiet" })];
  return places.size === 0 ? [] : [button("Move to a project", `move:${note.id}`, [], { look: "quiet" })];
}

function card(note      , here               , places        )       {
  const waiting = note.state === "waiting";
  const place = note.project === null ? "Every project" : note.project === here ? "This project" : places.get(note.project) ?? "A project";
  const ways = waiting
    ? [
      button("Save", `approve:${note.id}`, [], { look: "primary" }),
      button("Edit first", `edit:${note.id}`),
      button("Dismiss", `remove:${note.id}`, [], { look: "quiet" }),
    ]
    : [
      button("Edit", `edit:${note.id}`, [], { look: "quiet" }),
      ...moves(note, here, places),
      button("Delete", `delete:${note.id}`, [], { look: "quiet" }),
    ];
  return el(
    { kind: "card" },
    stack(
      text(shown(note.text)),
      ...(waiting ? [text(clean(`For: ${place}`), "muted")] : []),
      ...(note.from === null ? [] : [text(clean(`From ${note.from}`), "muted")]),
      ...(note.left_out ? [text("Left out of what new agents start with: no room. A search still finds it.", "warning")] : []),
      row(...ways),
    ),
  );
}

function groups(notes                 , here               , places        )         {
  const drawn         = [];
  let last = "";
  for (const note of notes) {
    const scope = note.state === "waiting" ? "waiting" : `in ${JSON.stringify(note.project)}`;
    const title = note.state === "waiting" ? "Waiting for you"
      : note.project === null ? "Every project"
        : note.project === here ? "This project" : clean(places.get(note.project) ?? "A project");
    if (scope !== last) drawn.push(heading(title));
    last = scope;
    drawn.push(card(note, here, places));
  }
  return drawn;
}
return { shown, groups };
})();

const __m8 = (() => {
const { button, clean, el, heading, row, stack, text } = __m0;
const { shown } = __m7;
const PICK_SENTENCES                                   = {
  folders_link: "That folder holds a link, so none of it was read. Remove the link and pick it again.",
  folders_special: "That folder holds something that is not a file, so none of it was read.",
  folders_too_large: "That folder is too big: up to 64 files and 8 MB.",
  folders_changed: "That folder changed while it was read. Pick it again.",
  folders_not_folder: "Pick a folder.",
  folders_empty: "That folder has no files to keep.",
  folders_left_out: "Every file there is hidden, or it or its folder has a name that looks like a key.",
  memory_folder_files: "That folder has more than 64 files. Put your notes in a smaller one.",
  folders_unsupported: "Importing a folder doesn't work on this computer yet.",
  folders_unsafe: "That folder can't be picked. Pick one that holds only your notes.",
};

const WHY                                   = {
  too_long: "longer than 2,000 bytes",
  duplicate: "already a note here",
  blank: "empty",
  hidden: "has hidden characters",
  not_text: "not a text file",
  full: "no room left",
};

const cancel = (label        )       => button(label, "cancel", [], { look: "quiet" });

function uncopied(named         , count         )                    {
  const paths = Array.isArray(named) ? named.map(String) : [];
  const more = Number(count ?? 0) - paths.length;
  const lines = paths.filter((path) => !(path.split("/").at(-1) ?? "").startsWith("."))
    .map((path) => `${path}: its name looks like a key, so it was not read`);
  return more > 0 ? [...lines, `and ${more} more that are hidden or look like keys`] : lines;
}

function foundCard(found          , unread                   , said                 )       {
  const count = found.notes.length;
  const title = count === 0 ? "No new notes in that folder."
    : count === 1 ? "1 file becomes a note" : `${count} files become notes`;
  const left = [...found.left_out.map((one) => `${one.name}: ${WHY[one.why] ?? "not added"}`), ...unread]
    .map((line) => text(clean(line), "muted"));
  return el(
    { kind: "card" },
    stack(
      heading(title),
      ...found.notes.flatMap((one) => [text(clean(one.name), "muted"), text(shown(one.words))]),
      ...(left.length === 0 ? [] : [heading("Left out"), ...left]),
      ...said,
      count === 0 ? row(cancel("Close")) : row(button("Add the notes", "bring-go", [], { look: "primary" }), cancel("Cancel")),
    ),
  );
}
return { PICK_SENTENCES, uncopied, foundCard };
})();

const __m9 = (() => {
const { el, heading, stack, text } = __m0;
const INPUTS = ["ask_first", "this_project_only"];

function chooser(id        , label        , on         , words                           )       {
  const choices = [{ value: "on", label: words[0] }, { value: "off", label: words[1] }];
  return el({ kind: "segmented", id, label, choices, selected: on ? 0 : 1, change: { id: `keep:${id}`, inputs: INPUTS } });
}

function chosen(inputs                                  )                 {
  return { ask_first: inputs["ask_first"] !== "off", this_project_only: inputs["this_project_only"] !== "off" };
}

function settingsCard(kept                )       {
  const unseen = kept.this_project_only
    ? "A note an agent saves reaches later agents of its project before you read it."
    : "A note an agent saves can reach later agents of every project before you read it.";
  return el(
    { kind: "card" },
    stack(
      heading("Notes from your agents"),
      chooser("ask_first", "When an agent suggests a note", kept.ask_first, ["Ask me first", "Save directly"]),
      chooser("this_project_only", "Where its note can go", kept.this_project_only, ["This project only", "Agent chooses"]),
      ...(kept.ask_first ? [] : [text(unseen, "warning")]),
    ),
  );
}
return { chosen, settingsCard };
})();

const { button, el, heading, reply, row, stack, text } = __m0;
const { add, approve, dropFolder, importFolder, notes, place, previewFolder, remove, saveSettings, settings } = __m2;
const { list: projects } = __m3;
const { bytes } = __m4;
const { underSections } = __m5;
const { choice, formTree, offered } = __m6;
const { foundCard, PICK_SENTENCES, uncopied } = __m8;
const { groups, shown } = __m7;
const { chosen, settingsCard } = __m9;

const KINDS = ["memory.MemoryChanged"];
const NAME_PAGE = 32;
const NAME_PAGES = 16;
const SEARCH_BYTES_MAX = 100;
const SENTENCES                                   = {
  memory_note_blank: "Write the note first.",
  memory_note_too_long: "A note can be up to 2,000 bytes. Shorten it or split it.",
  memory_note_hidden: "Take out hidden characters. Agents get a note exactly as written.",
  memory_duplicate: "You already have this note there.",
  memory_full: "There is no room for more: 200 notes in one place, 2,000 in all. Delete some first.",
  memory_note_missing: "This note was deleted.",
  memory_note_changed: "This note changed since you saw it. Read it again.",
  plugin_off: "Memory is turned off under App plugins.",
  ...PICK_SENTENCES,
};

let here                = null;
let names                              = new Map();
let drawn                  = [];
let form              = null;
const left           = [];
let deleting                = null;
let search = "";
let after                = null;
let next                = null;
let problem = "";

const UNREAD = "Couldn't read your projects. Try again.";
const HEADINGS = new Set(["Waiting for you", "Every project", "This project"]);

async function projectNames(host      )                                              {
  const found = new Map                ();
  let from                = null;
  for (let page = 0; page < NAME_PAGES; page += 1) {
    const read = await projects(host, from, NAME_PAGE);
    if (!read.ok) return null;
    for (const each of read.value.items) found.set(each.id, HEADINGS.has(each.name) ? `Project: ${each.name}` : each.name);
    const last = read.value.items.at(-1);
    if (!read.value.more || last === undefined) break;
    from = last.id;
  }
  return found;
}

function deletion(id        )       {
  return el(
    { kind: "dialog", title: "Delete this note?", close: "delete-no" },
    text("Agents stop getting it from their next start."),
    row(button("Cancel", "delete-no"), button("Delete", `remove:${id}`, [], { look: "danger" })),
  );
}

const searching = ()       => stack(
  el(
    { kind: "form", id: "find", label: "Search", submit: { id: "search", inputs: ["q"] } },
    el({ kind: "field", id: "q", multiline: false, label: "Search notes", value: search }),
  ),
  ...(search === "" ? [] : [row(button("Show all", "all", [], { look: "quiet" }))]),
);

function listed(page          )         {
  if (page.notes.length > 0) return groups(page.notes, here, names);
  if (search !== "") return [el({ kind: "empty", text: "No note matches." })];
  return form === null ? [el({ kind: "empty", text: "A note is something you want your agents to know." })] : [];
}

function overflow(count        )         {
  if (count === 0) return [];
  const which = count === 1 ? "1 note doesn't" : `${count} notes don't`;
  return [el({ kind: "notice", text: `${which} fit. An agent gets at most 24 notes and 12 KB, project notes first.`, tone: "warning" })];
}

function turnTo(project               )       {
  if (project === here) return;
  if (form?.kind === "found") left.push(form.folder);
  here = project;
  form = null;
  deleting = null;
  search = "";
  after = null;
  problem = "";
}

async function render(host      , input             )                       {
  turnTo(input.target.kind === "project" ? input.target.id : null);
  const paged = (tree      )              => reply(underSections(input, "settings-memory", tree), KINDS);
  const read = await notes(host, here, search === "" ? null : search, after);
  const top = [heading("Memory"), text("New agents start with as many saved notes as fit, and can search the rest.", "muted")];
  if (!read.ok) {
    return paged(stack(...top, el({ kind: "load_error", text: "Couldn't load your notes." }), row(button("Try again", "retry"))));
  }
  const known = await projectNames(host);
  names = known ?? new Map();
  drawn = read.value.notes;
  if (known === null && (form?.kind === "move" || form?.kind === "from")) form = null;
  next = read.value.next;
  const wrong = problem !== "" ? problem : known === null ? UNREAD : "";
  const said = wrong === "" ? [] : [el({ kind: "notice", text: wrong, tone: "danger" })];
  if (form?.kind === "found") return paged(stack(...top, foundCard(form.found, form.unread, said)));
  const opening = form === null
    ? [...said, row(
      button("Add a note", "add", [], { icon: "plus" }),
      ...(here === null && names.size === 0 ? [] : [button("Import a folder", "bring", [], { look: "quiet" })]),
    )]
    : [formTree(form, offered(here, names), said)];
  const turning = [
    ...(after === null ? [] : [button("Back to the first", "first", [], { look: "quiet" })]),
    ...(next === null ? [] : [button("Show older", "older")]),
  ];
  const kept = here === null ? await settings(host) : null;
  return paged(stack(
    ...top,
    ...opening,
    ...(drawn.length > 0 || search !== "" ? [searching()] : []),
    ...overflow(read.value.left_out),
    ...listed(read.value),
    ...(turning.length === 0 ? [] : [row(...turning)]),
    ...(kept?.ok === true ? [settingsCard(kept.value)] : []),
    ...(deleting === null ? [] : [deletion(deleting)]),
  ));
}

function report(done              )          {
  if (!done.ok) problem = sentence(done.refusal);
  return done.ok;
}

function sentence(refusal         )         {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return SENTENCES[code] ?? "That did not work. Try again.";
}

async function placed(host      , sent        )                                     {
  const known = await projectNames(host);
  if (known === null) {
    problem = UNREAD;
    return undefined;
  }
  names = known;
  const found = offered(here, names).find(([, project]) => choice(project) === sent);
  if (found === undefined || (found[1] !== null && !names.has(found[1]))) {
    problem = "That project is gone. Pick another place.";
    return undefined;
  }
  return found[1];
}

async function picking(host      , project        )                {
  const answer = await host.call("owner.keep_folder", { for: "notes" });
  if (!("ok" in answer)) {
    const refusal = answer.refused;
    if (!("code" in refusal) || refusal.code !== "owner_declined") problem = sentence(refusal);
    return;
  }
  const { folder, left_out: named, left_out_count: count } = (answer.ok ?? {})                                     ;
  if (typeof folder !== "string") {
    problem = "That did not work. Try again.";
    return;
  }
  const seen = await previewFolder(host, project, folder);
  if (!seen.ok) {
    problem = sentence(seen.refusal);
    await dropFolder(host, folder);
  } else form = { kind: "found", project, folder, found: seen.value, unread: uncopied(named, count) };
}

async function importing(host      , id        , inputs                                  )                {
  if (id === "bring") {
    if (here === null) form = { kind: "from" };
    else await picking(host, here);
  }
  if (id === "bring-pick" && form?.kind === "from") {
    const project = await placed(host, inputs["place"] ?? "");
    if (typeof project === "string") await picking(host, project);
  }
  if (id === "bring-go" && form?.kind === "found" && report(await importFolder(host, form.project, form.folder))) form = null;
}

async function saving(host      , open      , inputs                                  )                {
  if (open.kind !== "add" && open.kind !== "edit") return;
  const words = inputs["note"] ?? "";
  if (open.kind === "edit") {
    form = { ...open, typed: words };
    if (report(await approve(host, open.id, open.stored, words))) form = null;
    return;
  }
  const picked = inputs["place"] ?? "";
  form = { ...open, typed: words, picked };
  const project = await placed(host, picked);
  if (project !== undefined && report(await add(host, project, words))) form = null;
}

function searchFor(words        )       {
  if (bytes(words) > SEARCH_BYTES_MAX) {
    problem = "Search with fewer words.";
    return;
  }
  search = words;
  after = null;
}

async function act(host      , press                                                                             )                {
  const inputs = press.inputs ?? {};
  const [verb, id = "", where = ""] = press.id.split(":");
  problem = "";
  for (const folder of left.splice(0)) await dropFolder(host, folder);
  if (verb === "add") form = { kind: "add", typed: "", picked: "" };
  if (verb === "cancel") {
    if (form?.kind === "found") await dropFolder(host, form.folder);
    form = null;
  }
  if (verb.startsWith("bring")) await importing(host, verb, inputs);
  if (verb === "move") form = { kind: "move", id };
  if (verb === "edit") {
    const note = drawn.find((each) => each.id === id);
    if (note !== undefined) form = { kind: "edit", id, stored: note.text, typed: shown(note.text) };
  }
  if (verb === "save" && form !== null) await saving(host, form, inputs);
  if (verb === "approve") {
    const note = drawn.find((each) => each.id === id);
    if (note !== undefined) report(await approve(host, id, note.text, null));
  }
  if (verb === "place") report(await place(host, id, where === "here" ? here : null));
  if (verb === "moved" && form?.kind === "move") {
    const project = await placed(host, inputs["place"] ?? "");
    if (project !== undefined && report(await place(host, form.id, project))) form = null;
  }
  if (verb === "keep") report(await saveSettings(host, chosen(inputs)));
  if (verb === "delete") deleting = id;
  if (verb === "delete-no") deleting = null;
  if (verb === "remove") {
    deleting = null;
    report(await remove(host, id));
  }
  if (verb === "search") searchFor((inputs["q"] ?? "").trim());
  if (verb === "all") {
    search = "";
    after = null;
  }
  if (verb === "older") after = next;
  if (verb === "first") after = null;
}

export { render, act };
