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
function encodeServer(value        )       {
  return {
    id: value.id,
    project: value.project,
    runs: value.runs,
    url: value.url,
    keys: value.keys,
    on: value.on,
    on_here: value.on_here,
    state: value.state,
    version: encodeU64(value.version),
    check: value.check,
  };
}

function decodeServer(value      )         {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_server");
  }
  const record = value                                    ;
  return {
    id: record.id          ,
    project: record.project                 ,
    runs: record.runs                            ,
    url: record.url                 ,
    keys: record.keys                        ,
    on: record.on           ,
    on_here: record.on_here           ,
    state: record.state               ,
    version: decodeU64(record.version),
    check: record.check                      ,
  };
}

const SERVERS             = {
  name: "mcp.servers",
  tier: "t2",
  needs: "mcp.read",
};

function servers(host      , project               )                                     {
  return call(host, SERVERS, { project }, (value) => (value                   ).map(decodeServer));
}

const ADD             = {
  name: "mcp.add",
  tier: "t2",
  needs: "mcp.write",
};

function add(
  host      ,
  id        ,
  project               ,
  draft       ,
)                        {
  return call(host, ADD, { id, project, draft }, () => null);
}

const CHANGE             = {
  name: "mcp.change",
  tier: "t2",
  needs: "mcp.write",
};

function change(
  host      ,
  id        ,
  draft       ,
  version        ,
)                        {
  return call(host, CHANGE, { id, draft, version: encodeU64(version) }, () => null);
}

const REMOVE             = {
  name: "mcp.remove",
  tier: "t2",
  needs: "mcp.write",
};

function remove(host      , id        )                        {
  return call(host, REMOVE, { id }, () => null);
}

const SET_ON             = {
  name: "mcp.set_on",
  tier: "t2",
  needs: "mcp.write",
};

function setOn(
  host      ,
  id        ,
  project               ,
  on         ,
)                        {
  return call(host, SET_ON, { id, project, on }, () => null);
}

const APPROVE             = {
  name: "mcp.approve",
  tier: "t2",
  needs: "mcp.confirm",
};

function approve(
  host      ,
  id        ,
  runs                          ,
  url               ,
  keys                   ,
  project               ,
  version        ,
)                        {
  return call(
    host,
    APPROVE,
    {
      id,
      runs,
      url,
      keys,
      project,
      version: encodeU64(version),
    },
    () => null,
  );
}

const SAVE_SECRET             = {
  name: "mcp.save_secret",
  tier: "t2",
  needs: "mcp.write",
};

function saveSecret(
  host      ,
  id        ,
  name        ,
  reaches        ,
)                        {
  return call(host, SAVE_SECRET, { id, name, reaches }, () => null);
}

const FORGET_SECRET             = {
  name: "mcp.forget_secret",
  tier: "t2",
  needs: "mcp.write",
};

function forgetSecret(host      , id        , name        )                        {
  return call(host, FORGET_SECRET, { id, name }, () => null);
}

const CHECK             = {
  name: "mcp.check",
  tier: "t2",
  needs: "mcp.write",
};

function check(host      , id        )                        {
  return call(host, CHECK, { id }, () => null);
}

const TOOLS             = {
  name: "mcp.tools",
  tier: "t2",
  needs: "mcp.read",
};

function tools(host      , project               )                                   {
  return call(host, TOOLS, { project }, (value) => value                   );
}

const SWITCH_TOOL             = {
  name: "mcp.switch_tool",
  tier: "t2",
  needs: "mcp.write",
};

function switchTool(
  host      ,
  server        ,
  project               ,
  tool        ,
  state           ,
)                        {
  return call(host, SWITCH_TOOL, { server, project, tool, state }, () => null);
}

const RESTORE_TOOLS             = {
  name: "mcp.restore_tools",
  tier: "t2",
  needs: "mcp.write",
};

function restoreTools(
  host      ,
  server        ,
  project               ,
)                        {
  return call(host, RESTORE_TOOLS, { server, project }, () => null);
}

const MCP_EVENT_KINDS = ["McpChanged"]         ;

function decodeMcpEvent(kind        , body      )                  {
  switch (kind) {
    case "McpChanged":
      return { kind: "McpChanged", body: body               };
    default:
      return null;
  }
}
return { encodeServer, decodeServer, SERVERS, servers, ADD, add, CHANGE, change, REMOVE, remove, SET_ON, setOn, APPROVE, approve, SAVE_SECRET, saveSecret, FORGET_SECRET, forgetSecret, CHECK, check, TOOLS, tools, SWITCH_TOOL, switchTool, RESTORE_TOOLS, restoreTools, MCP_EVENT_KINDS, decodeMcpEvent };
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

const __m5 = (() => {
const { button, el, heading, row, stack, text } = __m0;
const KINDS = [{ value: "command", label: "Command on this computer" }, { value: "url", label: "URL" }];

const field = (id        , label        , value        , multiline = false)       =>
  el({ kind: "field", id, label, value, multiline });

function drafted(inputs                                  )        {
  const lines = (id        )           => (inputs[id] ?? "").split("\n").map((line) => line.replace(/\r$/u, ""))
    .filter((line) => line.trim() !== "");
  const names = (id        )           => lines(id).map((name) => name.trim());
  if (inputs["kind"] === "url") return { runs: null, url: (inputs["url"] ?? "").trim(), keys: names("headers") };
  return { runs: [(inputs["command"] ?? "").trim(), ...lines("args")], url: null, keys: names("keys") };
}

function formTree({ server, kind, typed: kept }      , said                 )       {
  const runs = server?.runs ?? [];
  const ids = [...(server === null ? ["name"] : []), "kind", ...(kind === "url" ? ["url", "headers"] : ["command", "args", "keys"])];
  const keys = (server?.keys ?? []).map((key) => key.name).join("\n");
  const fields = kind === "url"
    ? [
      field("url", "URL", kept["url"] ?? server?.url ?? ""),
      text("An https address, or http://127.0.0.1 or http://[::1] for a server on this computer. localhost means 127.0.0.1.", "muted"),
      text("With Full access agents reach it whatever the project's network is. Without it, under None no agent gets it, under Port 443 only it needs port 443, and under Open any port works.", "muted"),
      text("A server on this computer, without Full access: Open works, on Linux only at port 1024 or higher, and on macOS also at port 443 under Port 443 only. On Windows, only with Full access.", "muted"),
      text("A server on a private network: with a key, write its number, as a name that leads there gets no key. Without a key, agents reach it only with Full access.", "muted"),
      field("headers", "Key headers", kept["headers"] ?? (server === null || server.url === null ? "" : keys), true),
      text("One header per line, such as Authorization or X-API-Key. You type each value after saving, at least 16 characters. CrazyAgent adds it to each request to this address, and agents never see it. A value for Authorization is sent as a bearer token, so leave out the word Bearer. On Windows no agent gets a server with key headers yet.", "muted"),
    ]
    : [
      field("command", "Command", kept["command"] ?? runs[0] ?? ""),
      text("The full path, such as /opt/homebrew/bin/npx. Sandboxed agents can then read the folder it is in. One placed straight in your home folder, in a folder with keys or behind a linked folder may not start for them.", "muted"),
      field("args", "Arguments", kept["args"] ?? runs.slice(1).join("\n"), true),
      text("One per line. Agents run it exactly as written, inside their sandbox, or with your own permissions in a project with Full access.", "muted"),
      field("keys", "Key names", kept["keys"] ?? (server === null || server.url !== null ? "" : keys), true),
      text("One per line, such as API_KEY. The server is run with each in its environment. You type each value after saving; agents that use this server can read it.", "muted"),
    ];
  const name = server !== null ? []
    : [field("name", "Name", kept["name"] ?? ""), text("Lowercase letters, digits, - or _, such as github.", "muted")];
  return el(
    { kind: "card" },
    stack(
      heading(server === null ? "Add MCP server" : `Change ${server.id}`),
      el(
        { kind: "form", id: "server", label: server === null ? "Add server" : "Save", submit: { id: "save", inputs: ids } },
        ...name,
        el({ kind: "segmented", id: "kind", label: "Type", choices: KINDS, selected: kind === "url" ? 1 : 0, change: { id: "kind", inputs: ids } }),
        ...fields,
      ),
      ...said,
      text(server === null ? "It waits for your approval before agents get it." : "A change means you approve it again.", "muted"),
      row(button("Cancel", "cancel", [], { look: "quiet" })),
    ),
  );
}
return { drafted, formTree };
})();

const __m6 = (() => {
const { actionable, button, clean, el, heading, icon, row, stack, text } = __m0;
const whole = (value        )         => (value.match(/.{1,200}/gsu) ?? []).map((part) => clean(part)).join("");

function facts(server        , here               , name                    )       {
  const runs = server.runs ?? [];
  const what                                         = server.url !== null ? [["Address", server.url]]
    : runs.map((word, at) => [at === 0 ? "Command" : "Argument", word]         );
  const place = server.project === null ? "Every project" : here === null ? name ?? "One project" : "This project";
  return el({
    kind: "kv",
    rows: [...what, ["For", place]         ].map(([key, value]) => ({ key, value: whole(value), tone: "normal"          })),
  });
}

const LOOPBACK = /^https?:\/\/(localhost|127(\.\d+){3}|\[::1\])([:/?#]|$)/iu;

const shortKeys = (server        )                    =>
  server.url === null ? [] : server.keys.filter((key) => key.short).map((key) => clean(key.name));

function status(server        , here               )       {
  if (shortKeys(server).length > 0) return el({ kind: "status_chip", text: "Key too short", tone: "warning" });
  const off = !server.on || (here !== null && !server.on_here);
  const [word, tone] = server.state === "needs_approval" ? ["Needs approval", "warning"]
    : off ? ["Turned off", "muted"]          : ["Approved", "success"]         ;
  return el({ kind: "status_chip", text: word, tone });
}

function toggle(server        , here               )                  {
  const own = here !== null && server.project === here;
  if (here !== null && !own && !server.on) return [text("Turned off for every project in Settings.", "muted")];
  const on = here === null ? server.on : server.on_here && (!own || server.on);
  const label = here !== null ? "On in this project" : server.project === null ? "On for every project" : "On";
  return [el({
    kind: "switch", id: `on.${server.id}`, label, on,
    change: { id: `toggle:${server.id}`, inputs: [`on.${server.id}`] },
  })];
}

function keys(server        , owned         )                  {
  if (server.keys.length === 0) return [];
  const what = server.url === null ? "command" : "address";
  const cleared = server.keys.filter((key) => key.cleared).map((key) => clean(key.name));
  const short = shortKeys(server);
  const chip = (key                        ) => short.includes(clean(key.name)) ? ["Too short", "warning"]
    : key.saved ? ["Key saved", "success"]          : ["Not saved", "warning"]         ;
  return [
    ...(short.length === 0 ? [] : [el({ kind: "notice", text: `Agents don't get this server: ${short.join(", ")} is shorter than 16 characters, so it could be guessed. Replace it with a longer key.`, tone: "danger" })]),
    ...(cleared.length === 0 ? [] : [el({ kind: "notice", text: `Type ${cleared.join(", ")} again. The ${what} changed, and a saved key is only given to the ${what} it was typed for.`, tone: "accent" })]),
    ...server.keys.map((key) => row(
      text(clean(key.name), "normal"),
      el({ kind: "status_chip", text: chip(key)[0], tone: chip(key)[1] }),
      ...(owned ? [button(key.saved ? "Replace key" : "Save key", `save-key:${server.id}:${key.name}`, [], { look: "quiet" })] : []),
      ...(owned && key.saved ? [button("Forget", `forget-key:${server.id}:${key.name}`, [], { look: "quiet" })] : []),
    )),
    ...(server.keys.every((key) => key.saved)
      ? [] : [text("Agents don't get this server until every key is saved.", "muted")]),
    ...(server.url === null ? [] : [text("Agents never see these keys. CrazyAgent adds them to each request to this address and to no other. If the server refuses a key, agents start without its tools or their calls to it fail. Replace the key, then start the agent again. On Windows no agent gets a server with key headers yet.", "muted")]),
  ];
}

function checked(server        , switched         )                  {
  const check = server.check;
  if (check === null) return [];
  if (check.running) return [text("Checking: starting the server.", "muted")];
  if (check.problem !== null) return [el({ kind: "notice", text: `Check failed: ${whole(check.problem)}.`, tone: "danger" })];
  const more = check.cut
    ? [el({ kind: "notice", text: `It has more tools than the first ${check.tools.length}, which are the ones listed here. The others can't be switched off.`, tone: "accent" })] : [];
  if (switched) return more;
  if (check.tools.length === 0 && !check.cut) return [text("It started and has no tools.", "muted")];
  return [text(`Tools (${check.tools.length}): ${whole(check.tools.join(", "))}`, "muted"), ...more];
}

function card(server        , here               , name         , tools                  = [])       {
  if (!actionable(server.id)) return text("A server with an unreadable name is stored.", "warning");
  const waiting = server.state === "needs_approval";
  const owned = here === null || server.project === here;
  const approve = waiting
    ? [button("Approve", `approve:${server.version}:${server.id}`, [], { look: "primary" })] : [];
  const check = owned && !waiting && server.url === null && server.check?.running !== true
    ? [button("Check", `check:${server.id}`, [], { look: "quiet" })] : [];
  const manage = owned ? [
    button("Change", `edit:${server.id}`, [], { look: "quiet" }),
    button("Remove", `remove:${server.id}`, [], { look: "quiet" }),
  ] : [];
  return el(
    { kind: "card" },
    stack(
      row(icon(server.url === null ? "plug" : "link"), heading(clean(server.id)), status(server, here)),
      facts(server, here, name),
      ...keys(server, owned),
      ...checked(server, tools.length > 0),
      ...tools,
      ...(LOOPBACK.test(server.url ?? "")
        ? [text(`On this computer: agents reach it with Full access, or when the project's network is Open, on Linux only at port 1024 or higher, and on macOS also at port 443 under Port 443 only.${server.keys.length === 0 ? " On Windows, only with Full access." : ""}`, "muted")] : []),
      ...(waiting ? [text("Agents don't get it until you approve exactly this.", "muted")] : []),
      row(...approve, ...check, ...toggle(server, here), ...manage),
    ),
  );
}
return { card };
})();

const __m7 = (() => {
const { actionable, button, clean, el, heading, row, stack, text } = __m0;
const BUILTIN = "crazyagent-team";

function toggle(tool      , project         )       {
  if (!actionable(tool.name)) return text(`${clean(tool.name)}: this name can't be switched.`, "muted");
  const own = project && tool.here !== null;
  return el({
    kind: "switch",
    id: `tool.${tool.server}.${tool.name}`,
    label: own ? `${clean(tool.name)} (set for this project)` : clean(tool.name),
    on: project ? tool.here ?? tool.on : tool.on,
    change: { id: `tool:${tool.server}:${tool.name}`, inputs: [`tool.${tool.server}.${tool.name}`] },
  });
}

function switches(tools                 , server        , project         )                  {
  const own = tools.filter((tool) => tool.server === server);
  if (own.length === 0) return [];
  const restore = row(button("Restore defaults", `restore:${server}`, [], { look: "quiet" }));
  if (own.some((tool) => tool.name === "")) {
    return [el({ kind: "notice", text: "Couldn't read which tools are switched off, so agents can't start. Restore defaults turns every tool of this server on again.", tone: "danger" }), restore];
  }
  const set = own.some((tool) => (project ? tool.here !== null : !tool.on));
  return [
    ...own.map((tool) => toggle(tool, project)),
    ...(set ? [restore] : []),
  ];
}

function builtin(tools                 , project         )                  {
  const rows = switches(tools, BUILTIN, project);
  if (rows.length === 0) return [];
  return [el({ kind: "card" }, stack(
    heading("Built-in tools"),
    text("ask lets an agent ask you a question. Off, it gets no way to ask and no rule about asking.", "muted"),
    ...rows,
  ))];
}
return { switches, builtin };
})();

const { button, clean, el, heading, reply, row, stack, text } = __m0;
const { add, approve, change, check, forgetSecret, remove, restoreTools, saveSecret, servers, setOn, switchTool, tools } = __m2;
const { list: projects } = __m3;
const { underSections } = __m4;
const { drafted, formTree } = __m5;
const { card } = __m6;
const { builtin, switches } = __m7;

const KINDS = ["mcp.McpChanged"];
const NAME_PAGE = 32;
const NAME_PAGES = 16;
const CHANGED = "This server changed. Check it again.";
const SENTENCES                                   = {
  mcp_name_invalid: "Use 1 to 64 lowercase letters, digits, - or _ for the name. The app keeps a few names for itself.",
  mcp_name_taken: "An MCP server with this name already exists.",
  mcp_server_limit: "You can add up to 50 MCP servers.",
  mcp_server_missing: "This MCP server was removed.",
  mcp_server_changed: CHANGED,
  mcp_command_invalid: "Enter the full path to the command, starting with /.",
  mcp_args_invalid: "Use up to 32 arguments of at most 1024 characters each, 4096 in all.",
  mcp_url_invalid: "Use an https address, or http://127.0.0.1 or http://[::1] for a server on this computer.",
  mcp_url_unkeyed: "No key is ever sent to that address. Write it with no # part and no dot after the name, a number as four plain parts, and no link-local or cloud service number.",
  mcp_port_reserved: "Agents are never given that port on this computer, or on a private network for a server with keys. Docker, debuggers, sign-ins, local models and CrazyAgent use it. Run the server on another port.",
  mcp_text_refused: "Take out hidden characters and ${...}. Agents run it exactly as written.",
  mcp_looks_like_key: "That looks like a key, so nothing was saved. Name it under Key names or Key headers, then save its value there.",
  mcp_key_name_invalid: "A key name starts with a letter or _ and has letters, digits, _ or -, such as API_KEY.",
  mcp_key_duplicate: "Each key needs its own name.",
  mcp_key_limit: "A server can have up to 16 keys.",
  mcp_key_header: "That header belongs to the request itself. Use the one the server asks for, such as Authorization or X-API-Key.",
  mcp_tool_limit: "You can switch up to 256 tools. Restore some defaults first.",
  mcp_tool_invalid: "That tool can't be switched.",
  mcp_switches_unreadable: "The saved tool switches of this server can't be read. Restore defaults first.",
  mcp_check_running: "This server is being checked.",
  mcp_check_command_only: "Only a server started by a command can be checked.",
  mcp_key_missing: "This key was removed.",
  mcp_key_short: "A key for a server reached by URL needs at least 16 characters: a shorter one can be guessed from what the server repeats back. Nothing was saved.",
  owner_key_invalid: "A key is 1 to 1024 characters with no spaces. Nothing was saved.",
  paste_refused: "A key is 1 to 1024 characters with no spaces. Nothing was saved.",
  plugin_off: "MCP servers are turned off under App plugins.",
};

let here                = null;
let form              = null;
let removing                = null;
let problem = "";

function sentence(refusal         )         {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return SENTENCES[code] ?? "That did not work. Try again.";
}

function removal(id        )       {
  return el(
    { kind: "dialog", title: "Remove this MCP server?", close: "remove-no" },
    text(`Agents stop getting ${clean(id)} from their next start.`),
    row(button("Cancel", "remove-no"), button("Remove", `remove-yes:${id}`, [], { look: "danger" })),
  );
}

async function projectNames(host      , all                   )                                       {
  const names = new Map                ();
  const wanted = new Set(all.flatMap((server) => server.project ?? []));
  let after                = null;
  for (let page = 0; page < NAME_PAGES && [...wanted].some((id) => !names.has(id)); page += 1) {
    const read = await projects(host, after, NAME_PAGE);
    if (!read.ok) break;
    for (const item of read.value.items) names.set(item.id, item.name);
    const last = read.value.items.at(-1);
    if (!read.value.more || last === undefined) break;
    after = last.id;
  }
  return names;
}

function listed(all                   , names                             , known                 )                  {
  if (all.length === 0) return form === null ? [el({ kind: "empty", text: "No MCP servers yet" })] : [];
  return all.map((server) => card(server, here, names.get(server.project ?? ""), switches(known, server.id, here !== null)));
}

async function render(host      , input             )                       {
  here = input.target.kind === "project" ? input.target.id : null;
  const paged = (tree      )              => reply(underSections(input, "settings-mcp", tree), KINDS);
  const read = await servers(host, here);
  const top = [
    heading("MCP servers"),
    text("Extra tools for agents. You approve each server before any agent gets it. Agents get a change from their next start.", "muted"),
  ];
  if (!read.ok) {
    return paged(stack(...top, el({ kind: "load_error", text: "Couldn't load your MCP servers." }), row(button("Try again", "retry"))));
  }
  const offered = await tools(host, here);
  const known = offered.ok ? offered.value : [];
  const refusal = problem === "" ? [] : [el({ kind: "notice", text: problem, tone: "danger" })];
  const opening = form === null ? [...refusal, row(button("Add MCP server", "add", [], { icon: "plus" }))] : [formTree(form, refusal)];
  return paged(stack(
    ...top,
    ...opening,
    ...listed(read.value, here === null ? await projectNames(host, read.value) : new Map(), known),
    ...builtin(known, here !== null),
    ...(removing === null ? [] : [removal(removing)]),
  ));
}

async function found(host      , id        )                              {
  const read = await servers(host, here);
  return read.ok ? read.value.find((server) => server.id === id) : undefined;
}

async function approving(host      , version        , id        )                {
  const server = await found(host, id);
  if (server === undefined || String(server.version) !== version) {
    problem = CHANGED;
    return;
  }
  report(await approve(host, server.id, server.runs, server.url, server.keys.map((key) => key.name), server.project, server.version));
}

async function saving(host      , open      , inputs                                  )                {
  const draft = drafted(inputs);
  const done = open.server === null
    ? await add(host, (inputs["name"] ?? "").trim(), here, draft)
    : await change(host, open.server.id, draft, open.server.version);
  if (report(done)) form = null;
}

async function savingKey(host      , id        , name        )                {
  const server = await found(host, id);
  const reaches = server?.runs?.join(" ") ?? server?.url ?? null;
  if (reaches === null) {
    problem = CHANGED;
    return;
  }
  report(await saveSecret(host, id, name, reaches));
}

function report(done              )          {
  if (!done.ok && !("code" in done.refusal && done.refusal.code === "owner_declined")) problem = sentence(done.refusal);
  return done.ok;
}

async function act(host      , press                                                                             )                {
  const inputs = press.inputs ?? {};
  const [verb, first = "", ...rest] = press.id.split(":");
  const second = rest.join(":");
  problem = "";
  if (verb === "add") form = { server: null, kind: "command", typed: {} };
  if (verb === "cancel") form = null;
  if ((verb === "kind" || verb === "save") && form !== null) form = { ...form, typed: { ...form.typed, ...inputs } };
  if (verb === "kind" && form !== null) form = { ...form, kind: inputs["kind"] === "url" ? "url" : "command" };
  if (verb === "edit") {
    const server = await found(host, first);
    form = server === undefined ? null : { server, kind: server.url === null ? "command" : "url", typed: {} };
  }
  if (verb === "save" && form !== null) await saving(host, form, inputs);
  if (verb === "approve") await approving(host, first, second);
  if (verb === "toggle") report(await setOn(host, first, here, inputs[`on.${first}`] === "true"));
  if (verb === "tool") {
    const state = inputs[`tool.${first}.${second}`] === "true" ? "on" : "off";
    report(await switchTool(host, first, here, second, state));
  }
  if (verb === "restore") report(await restoreTools(host, first, here));
  if (verb === "check") report(await check(host, first));
  if (verb === "save-key") await savingKey(host, first, second);
  if (verb === "forget-key") report(await forgetSecret(host, first, second));
  if (verb === "remove") removing = first;
  if (verb === "remove-no") removing = null;
  if (verb === "remove-yes") {
    removing = null;
    report(await remove(host, first));
  }
}

export { render, act };
