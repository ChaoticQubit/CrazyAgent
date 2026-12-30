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
function encodeSkillFile(value           )       {
  return {
    path: value.path,
    bytes: encodeU64(value.bytes),
  };
}

function decodeSkillFile(value      )            {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_skill_file");
  }
  const record = value                                    ;
  return {
    path: record.path          ,
    bytes: decodeU64(record.bytes),
  };
}

function encodeSkillDetail(value             )       {
  return {
    name: value.name,
    description: value.description,
    header: value.header,
    text: value.text,
    next: value.next === null ? null : encodeU64(value.next),
    files: value.files.map(encodeSkillFile),
  };
}

function decodeSkillDetail(value      )              {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_skill_detail");
  }
  const record = value                                    ;
  return {
    name: record.name          ,
    description: record.description          ,
    header: record.header                     ,
    text: record.text          ,
    next: record.next === null ? null : decodeU64(record.next),
    files: (record.files                   ).map(decodeSkillFile),
  };
}

const SKILLS             = {
  name: "packs.skills",
  tier: "t2",
  needs: "packs.read",
};

function skills(host      , project               )                                    {
  return call(host, SKILLS, { project }, (value) => value                    );
}

const SKILL             = {
  name: "packs.skill",
  tier: "t2",
  needs: "packs.read",
};

function skill(host      , name        , from        )                               {
  return call(host, SKILL, { name, from: encodeU64(from) }, decodeSkillDetail);
}

const ADD_SKILL             = {
  name: "packs.add_skill",
  tier: "t2",
  needs: "packs.write",
};

function addSkill(
  host      ,
  project               ,
  folder        ,
)                          {
  return call(host, ADD_SKILL, { project, folder }, (value) => value          );
}

const FIND_SKILLS             = {
  name: "packs.find_skills",
  tier: "t2",
  needs: "packs.write",
};

function findSkills(host      )                               {
  return call(host, FIND_SKILLS, {}, (value) => value               );
}

const LOOK_SKILLS             = {
  name: "packs.look_skills",
  tier: "t2",
  needs: "packs.write",
};

function lookSkills(
  host      ,
  skills                        ,
)                                          {
  return call(host, LOOK_SKILLS, { skills }, (value) => value                          );
}

const IMPORT_SKILLS             = {
  name: "packs.import_skills",
  tier: "t2",
  needs: "packs.confirm",
};

function importSkills(
  host      ,
  project               ,
  skills                        ,
)                                            {
  return call(
    host,
    IMPORT_SKILLS,
    {
      project,
      skills,
    },
    (value) => value                            ,
  );
}

const SWITCH_SKILL             = {
  name: "packs.switch_skill",
  tier: "t2",
  needs: "packs.write",
};

function switchSkill(
  host      ,
  name        ,
  project               ,
  on         ,
)                        {
  return call(host, SWITCH_SKILL, { name, project, on }, () => null);
}

const REMOVE_SKILL             = {
  name: "packs.remove_skill",
  tier: "t2",
  needs: "packs.write",
};

function removeSkill(host      , name        )                        {
  return call(host, REMOVE_SKILL, { name }, () => null);
}

const HOOKS             = {
  name: "packs.hooks",
  tier: "t2",
  needs: "packs.read",
};

function hooks(host      , project               )                                        {
  return call(host, HOOKS, { project }, (value) => value                        );
}

const HOOKS_IN             = {
  name: "packs.hooks_in",
  tier: "t2",
  needs: "packs.read",
};

function hooksIn(host      , folder        )                              {
  return call(host, HOOKS_IN, { folder }, (value) => value              );
}

const ADD_HOOKS             = {
  name: "packs.add_hooks",
  tier: "t2",
  needs: "packs.confirm",
};

function addHooks(
  host      ,
  project               ,
  folder        ,
  name        ,
  hooks                 ,
)                        {
  return call(host, ADD_HOOKS, { project, folder, name, hooks }, () => null);
}

const SWITCH_HOOK             = {
  name: "packs.switch_hook",
  tier: "t2",
  needs: "packs.write",
};

function switchHook(
  host      ,
  name        ,
  at               ,
  project               ,
  on         ,
)                        {
  return call(host, SWITCH_HOOK, { name, at, project, on }, () => null);
}

const REMOVE_HOOKS             = {
  name: "packs.remove_hooks",
  tier: "t2",
  needs: "packs.write",
};

function removeHooks(host      , name        )                        {
  return call(host, REMOVE_HOOKS, { name }, () => null);
}

const LEAVE_FOLDER             = {
  name: "packs.leave_folder",
  tier: "t2",
  needs: "packs.write",
};

function leaveFolder(host      , folder        )                        {
  return call(host, LEAVE_FOLDER, { folder }, () => null);
}

const PACKS_EVENT_KINDS = ["PacksChanged"]         ;

function decodePacksEvent(kind        , body      )                    {
  switch (kind) {
    case "PacksChanged":
      return { kind: "PacksChanged", body: body                 };
    default:
      return null;
  }
}
return { encodeSkillFile, decodeSkillFile, encodeSkillDetail, decodeSkillDetail, SKILLS, skills, SKILL, skill, ADD_SKILL, addSkill, FIND_SKILLS, findSkills, LOOK_SKILLS, lookSkills, IMPORT_SKILLS, importSkills, SWITCH_SKILL, switchSkill, REMOVE_SKILL, removeSkill, HOOKS, hooks, HOOKS_IN, hooksIn, ADD_HOOKS, addHooks, SWITCH_HOOK, switchHook, REMOVE_HOOKS, removeHooks, LEAVE_FOLDER, leaveFolder, PACKS_EVENT_KINDS, decodePacksEvent };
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
function written(value        )         {
  return value.replace(/\r/gu, "").replace(/[^\P{Cc}\n]|\p{Cf}/gu, " ");
}

function reading(skill             , later         )       {
  return el(
    { kind: "card" },
    stack(
      heading(written(skill.name)),
      ...skill.header.map((line) => text(written(line), "muted")),
      text("Of these lines, agents get the name, the description and disable-model-invocation. The others are not used.", "muted"),
      text(written(skill.text)),
      row(
        ...(later ? [button("From the start", "more:0", [], { look: "quiet" })] : []),
        ...(skill.next === null ? [] : [button("Read more", `more:${skill.next}`)]),
        button("Close", "close", [], { look: "quiet" }),
      ),
      heading("Files"),
      ...skill.files.map((file) => text(`${written(file.path)} (${file.bytes} bytes)`, "muted")),
    ),
  );
}
return { written, reading };
})();

const __m6 = (() => {
const { actionable, button, clean, el, heading, icon, row, stack, text } = __m0;
const NO_MATCHER = ["Interrupt"];
const BRIEF = ["Interrupt", "SessionEnd"];

const whole = (value        )         => (value.match(/.{1,200}/gsu) ?? []).map((part) => clean(part)).join("");

const PROBLEMS                                                     = {
  event: (name) => `There is no event called ${name}.`,
  field: (name) => `The field ${name} is not supported.`,
  type: (name) => name === "none" ? "A hook has no type." : `A hook has the type ${name}. Only commands can run.`,
  timeout: (name) => `A hook on ${name} needs a timeout of 1 to 600 whole seconds.`,
  no_command: (name) => `A hook on ${name} has no command.`,
  long: (name) => `A hook on ${name} is too long. A command can have 4096 bytes and a matcher 256.`,
  hidden: (name) => `A hook on ${name} has a line break, a hidden or right-to-left character, a blank that is not a plain space, or too many marks on one letter.`,
  matcher: (name) => `A hook on ${name} has a matcher. Claude Code ignores a matcher there, so remove it.`,
  variable: (name) => `A command uses ${name}, which would change it after you approve it.`,
  file: (name) => `${name} is named but is not in the app's copy.`,
  inline: () => "plugin.json holds hooks itself. Move them to hooks/hooks.json.",
  more: (name) => `And ${name} more.`,
};

function refusedLine(problem             )         {
  const name = whole(problem.name);
  return PROBLEMS[problem.what]?.(name) ?? `${name} is not supported.`;
}

function facts(hook                   )                  {
  return [
    text(`When: ${whole(hook.event)}`),
    ...(hook.matcher === null ? [] : [text(`Matching: ${whole(hook.matcher)}`)]),
    text(`Runs: ${whole(hook.command)}`),
    ...(hook.timeout === null ? [] : [text(`Stopped after ${hook.timeout} s`, "muted")]),
  ];
}

function codexLines(hooks                                , claudeOnly                   )                  {
  const events = (test                                      )         =>
    [...new Set(hooks.filter(test).map((hook) => hook.event))].join(", ");
  const unmatched = events((hook) => hook.matcher !== null && NO_MATCHER.includes(hook.event));
  const brief = events((hook) => BRIEF.includes(hook.event));
  return [
    ...(claudeOnly.length === 0 ? [] : [`Only Claude Code runs hooks on ${claudeOnly.join(", ")}. Codex does not have ${claudeOnly.length === 1 ? "that event" : "those events"}.`]),
    ...(unmatched === "" ? [] : [`Codex ignores the matcher on ${unmatched}.`]),
    ...(brief === "" ? [] : [`Codex stops a hook on ${brief} after 3 seconds at most, or 1 second when it has no timeout.`]),
  ].map((line) => text(line, "muted"));
}

function preview(found            , out                   )       {
  const taken = found.refused.length === 0;
  return el(
    { kind: "card" },
    stack(
      row(icon("plug"), heading(whole(found.name)), el({
        kind: "status_chip", text: taken ? "Needs approval" : "Can't be added", tone: taken ? "warning" : "danger",
      })),
      ...(found.description === "" ? [] : [text(whole(found.description), "muted")]),
      ...found.hooks.map((hook) => stack(...facts(hook))),
      ...codexLines(found.hooks, found.claude_only),
      ...(taken ? [] : [
        text("Nothing was added. These parts can't be used:"),
        ...found.refused.map((problem) => text(refusedLine(problem), "warning")),
      ]),
      ...(out.length === 0 ? [] : [text("Left out of the app's copy:", "muted"), ...out.map((line) => text(line, "muted"))]),
      row(
        ...(taken ? [button("Approve", "approve")] : []),
        button(taken ? "Cancel" : "Close", "leave", [], { look: "quiet" }),
      ),
    ),
  );
}

function toggle(group           , at        , said        , state                                                     , here               )       {
  if (here !== null && !state.on) return text("Turned off for every project in Settings.", "muted");
  const id = `hook.${at}.${group.name}`;
  return el({
    kind: "switch", id, label: here === null ? said : `${said} in this project`, on: here === null ? state.on : state.on_here,
    change: { id: `hook:${group.name}:${at}`, inputs: [id] },
  });
}

function groupCard(group           , here               , name         )       {
  if (!actionable(group.name)) return text("Hooks with an unreadable name are stored.", "warning");
  const remove = row(button("Remove", `hooks-remove:${group.name}`, [], { look: "quiet" }));
  if (group.hooks.length === 0) {
    return el({ kind: "card" }, stack(
      row(icon("plug"), heading(group.name), el({ kind: "status_chip", text: "Can't be read", tone: "danger" })),
      text(`What was saved of these hooks can't be read, so none of them runs. Remove them${here === null ? "" : " in Settings"} and add them again.`, "warning"),
      ...(here === null ? [remove] : []),
    ));
  }
  const runs = (state                                                     )          => state.on && state.on_here;
  const running = runs(group) ? group.hooks.filter((hook) => runs(hook) && hook.problem === null).length : 0;
  const [word, tone] = running === 0 ? ["Turned off", "muted"]
    : running < group.hooks.length ? ["Partly on", "warning"]          : ["On", "success"]         ;
  const place = group.project === null ? "Every project" : here === null ? name ?? "One project" : "This project";
  return el(
    { kind: "card" },
    stack(
      row(icon("plug"), heading(group.name), el({ kind: "status_chip", text: word, tone })),
      el({ kind: "kv", rows: [{ key: "For", value: clean(place), tone: "normal" }] }),
      toggle(group, "all", "All on", group, here),
      ...group.hooks.map((hook, at) => stack(...facts(hook), hook.problem === null
        ? toggle(group, String(at), "On", hook, here)
        : text(`This hook does not run. ${refusedLine(hook.problem)} Remove these hooks and add them again.`, "warning"))),
      ...codexLines(group.hooks, group.claude_only),
      ...(here === null || group.project === here
        ? [remove] : []),
    ),
  );
}
return { preview, groupCard };
})();

const __m7 = (() => {
const { button, clean, el, heading, list, listRow, row, stack, text } = __m0;
const { written } = __m5;
const TOOLS                                   = { claude: "Claude Code", codex: "Codex" };
const UNREAD = "it can't be read";
const WHY                                   = {
  folders_failed: UNREAD,
  folders_gone: "it leads to a folder that is not there",
  folders_hidden: "SKILL.md has hidden or right-to-left characters",
  folders_link: "SKILL.md is a link",
  folders_name: "the folder's name has hidden characters",
  folders_special: "SKILL.md is not a file",
  folders_unsafe: "it leads to your home folder, the app's data or a place with your keys or sign-ins",
  packs_skill_description: "SKILL.md has no description, or one that can't be used",
  packs_skill_header: "SKILL.md has no header between two --- lines at its top",
  packs_skill_hidden: "SKILL.md has hidden or right-to-left characters, or too many marks on one letter",
  packs_skill_name: "the name in SKILL.md can't be used",
  packs_skill_taken: "already added",
  packs_skill_twice: "another skill above has the same name",
};
const WHOLE                                   = {
  folders_too_many: "holds more than 1024 things, so it was not read.",
  folders_unsafe: "leads to your home folder, the app's data or a place with your keys or sign-ins, so it was not read.",
};

const NOT_IMPORTED                                   = {
  folders_unknown: "The app can't use it.",
  folders_unsafe: "It leads to your home folder, the app's data or a place with your keys or sign-ins.",
  packs_skill_failed: "The app can't use it.",
};

const named = (tool        )         => TOOLS[tool] ?? clean(tool);
const pick = (at        )         => `pick-${at}`;

function leftLine({ tool, folder, why }           )         {
  if (folder === "") return `Your ${named(tool)} skills folder ${WHOLE[why] ?? "can't be read."}`;
  return `${clean(folder)} (${named(tool)}): ${WHY[why] ?? UNREAD}`;
}

function offer(skill            , at        , on         )       {
  const label = `${clean(skill.name)} (${skill.tools.map(named).join(" and ")})`;
  return listRow(null, stack(el({ kind: "switch", id: pick(at), label, on }), text(clean(skill.description), "muted")));
}

function finding({ project, found, picks }         )                  {
  const { skills, more, left, left_more: leftMore } = found;
  const none = left.length === 0
    ? "No skills found. Claude Code keeps yours in .claude/skills and Codex in .codex/skills, in your home folder."
    : "None of your own skills can be imported.";
  const place = project === null ? "every project" : "this project";
  return [
    heading("Import my skills"),
    ...(skills.length === 0 ? [text(none)] : [
      text(`Pick the skills agents in ${place} should get. The app keeps its own copy, so later changes to yours change nothing here.`),
      list(...skills.map((skill, at) => offer(skill, at, picks.has(at)))),
      ...(more === 0 ? [] : [text(`${more} more are not shown. Import some of these first, then look again.`, "muted")]),
      text("A skill that is a link is copied from the folder it leads to. Files and folders with names that look like keys are left out, except Markdown files named for keys or tokens, such as api-keys.md. Hidden files are left out too, except the .claude-plugin and .codex-plugin folders at the top.", "muted"),
    ]),
    row(
      ...(skills.length === 0 ? [] : [button("Import", "bring-go", skills.map((_, at) => pick(at)), { look: "primary" })]),
      button(skills.length === 0 ? "Close" : "Cancel", "bring-leave", [], { look: "quiet" }),
    ),
    ...(left.length === 0 ? [] : [
      heading("Can't be imported"),
      ...left.map((one) => text(leftLine(one), "muted")),
      ...(leftMore === 0 ? [] : [text(`and ${leftMore} more`, "muted")]),
    ]),
  ];
}

function picked(found             , inputs                                  )                      {
  return new Set(found.skills.flatMap((_, at) => inputs[pick(at)] === "true" ? [at] : []));
}

function wanted({ found, picks }         )           {
  return found.skills.flatMap(({ tools, folder, name, description }, at) =>
    picks.has(at) ? [{ tool: tools[0] ?? "", folder, name, description }] : []);
}

function outcome(results                          , sentence                          )

  {
  const good = results.filter(({ problem }) => problem === null);
  return {
    done: good.length === 0 ? "" : `Imported ${good.map(({ name }) => clean(name)).join(", ")}.`,
    failed: results.flatMap(({ name, problem }) => problem === null ? [] : [`${clean(name)} was not imported. ${NOT_IMPORTED[problem] ?? sentence(problem)}`]),
    out: good.flatMap(({ name, left_out: out, left_out_count: count }) => [
      ...out.map((path) => `${clean(name)}: ${written(path)}`),
      ...(count > out.length ? [`${clean(name)}: and ${count - out.length} more`] : []),
    ]),
  };
}
return { finding, picked, wanted, outcome };
})();

const __m8 = (() => {
const { actionable, button, clean, el, heading, icon, row, stack, text } = __m0;
function toggle(skill       , here               )       {
  const own = here !== null && skill.project === here;
  if (here !== null && !own && !skill.on) return text("Turned off for every project in Settings.", "muted");
  const on = here === null ? skill.on : skill.on_here && (!own || skill.on);
  const label = here !== null ? "On in this project" : skill.project === null ? "On for every project" : "On";
  return el({
    kind: "switch", id: `on.${skill.name}`, label, on,
    change: { id: `toggle:${skill.name}`, inputs: [`on.${skill.name}`] },
  });
}

function card(skill       , here               , name         )       {
  if (!actionable(skill.name)) return text("A skill with an unreadable name is stored.", "warning");
  const off = !skill.on || (here !== null && !skill.on_here);
  const place = skill.project === null ? "Every project" : here === null ? name ?? "One project" : "This project";
  const owned = here === null || skill.project === here;
  return el(
    { kind: "card" },
    stack(
      row(
        icon("plug"),
        heading(skill.name),
        el({ kind: "status_chip", text: off ? "Turned off" : "On", tone: off ? "muted" : "success" }),
      ),
      text(clean(skill.description)),
      el({ kind: "kv", rows: [{ key: "For", value: clean(place), tone: "normal" }] }),
      row(
        toggle(skill, here),
        button("Read", `read:${skill.name}`, [], { look: "quiet" }),
        ...(owned ? [button("Remove", `remove:${skill.name}`, [], { look: "quiet" })] : []),
      ),
    ),
  );
}
return { card };
})();

const { button, el, heading, reply, row, stack, text } = __m0;
const { addHooks, addSkill, findSkills, hooks, hooksIn, importSkills, leaveFolder, removeHooks, removeSkill, skill, skills, switchHook, switchSkill } = __m2;
const { list: projects } = __m3;
const { underSections } = __m4;
const { reading, written } = __m5;
const { groupCard, preview } = __m6;
const { finding, outcome, picked: pickedOf, wanted } = __m7;
const { card } = __m8;

const KINDS = ["packs.PacksChanged"];
const NAME_PAGE = 32;
const NAME_PAGES = 16;
const WHAT = "A skill is a folder with a SKILL.md file that teaches agents how to do one thing.";
const HOOKS = "Hooks are commands that agents run on their own at set moments. Add them from a Claude Code plugin folder.";
const SENTENCES                                   = {
  folders_changed: "A file changed while it was read. Nothing was added.",
  folders_empty: "That folder has no files to keep.",
  folders_left_out: "Every file there is hidden, or it or its folder has a name that looks like a key.",
  folders_failed: "The folder couldn't be copied.",
  folders_gone: "It is no longer there.",
  folders_later: "There was no time left for this one. Import it again.",
  folders_link: "That folder holds a link or a second name of a file, so nothing was added.",
  folders_name: "A file name in that folder hides characters, so nothing was added.",
  folders_not_folder: "That is not a folder.",
  folders_special: "That folder holds something that is not a plain file, so nothing was added.",
  folders_too_large: "A folder can be up to 200 files, 8 MB and 8 folders deep.",
  folders_unsafe: "Pick the skill's or plugin's own folder, not your home folder, the app's data or a place with your keys or sign-ins.",
  folders_unsupported: "Skills and hooks can't be added on Windows yet.",
  packs_hooks_differ: "These are not the hooks you were shown, so nothing was added. Add the folder again.",
  packs_hooks_file_too_large: "hooks.json and plugin.json can be up to 128 KB each.",
  packs_hooks_files: "A plugin folder can have up to 64 files.",
  packs_hooks_group_limit: "One plugin can have up to 64 hooks.",
  packs_hooks_limit: "All your hooks together are more than one agent can be started with. You can have up to 100. Remove some first.",
  packs_hooks_missing: "These hooks were removed.",
  packs_hooks_name: "The name in .claude-plugin/plugin.json must start with a letter or digit and have at most 64 letters, digits, dots, - or _.",
  packs_hooks_no_manifest: "That folder has no .claude-plugin/plugin.json file.",
  packs_hooks_none: "That plugin has no hooks.",
  packs_hooks_off_limit: "These hooks are turned off in too many places.",
  packs_hooks_refused: "Some of these hooks can't be used, so nothing was added.",
  packs_hooks_repeated: "A file in that plugin names a field twice, so nothing was added.",
  packs_hooks_shape: "hooks.json is not written the way Claude Code reads it.",
  packs_hooks_taken: "Hooks from a plugin with this name are already added. Remove them first.",
  packs_hooks_too_long: "The commands of one plugin's hooks can be up to 12 KB together.",
  packs_hooks_unreadable: "hooks.json or plugin.json can't be read as JSON.",
  packs_project_gone: "This project was removed, so nothing was imported.",
  packs_skill_description: "SKILL.md needs a description of at most 1024 bytes, without ---.",
  packs_skill_differs: "It is not the skill you were shown any more, so it was not added. Look again.",
  packs_skill_file_too_large: "SKILL.md can be up to 128 KB.",
  packs_skill_files: "A skill can have up to 64 files.",
  packs_skill_header: "SKILL.md needs a header between two --- lines at its top.",
  packs_skill_hidden: "SKILL.md has hidden or right-to-left characters, or too many marks on one letter, so nothing was added.",
  packs_skill_limit: "You can add up to 64 skills.",
  packs_skill_missing: "This skill was removed.",
  packs_skill_name: "The name in SKILL.md must be 1 to 64 lowercase letters, digits or -, with no - at either end and no ---.",
  packs_skill_no_file: "That folder has no SKILL.md file.",
  packs_skill_off_limit: "This skill is turned off in too many projects.",
  packs_skill_two_files: "That folder has two files named like SKILL.md. Keep one and add it again.",
  packs_skill_taken: "A skill with this name is already added. Remove it first.",
  packs_skill_unlooked: "The app had not looked at its files before you confirmed. Import it again.",
  plugin_off: "Skills and hooks are turned off under App plugins.",
  packs_skills_too_large: "All your skills and hooks together can be up to 32 MB and 1800 files and folders. Remove one first.",
};

let here                = null;
let open                                                          = null;
let removing                                                            = null;
let picked                                                                                                                                   = null;
let importing                 = null;
let problem = "";
let failed                    = [];
let imported = "";
let leftOut                    = [];

const worded = (code        )         => SENTENCES[code] ?? "That did not work. Try again.";
const sentence = (refusal         )         => worded("code" in refusal ? refusal.code : refusal.kind);
const notice = (said        )       => el({ kind: "notice", text: said, tone: "danger" });

function removal({ name, hooks: group }                                                    )       {
  return el(
    { kind: "dialog", title: group ? "Remove these hooks?" : "Remove this skill?", close: "remove-no" },
    text(group ? `Agents stop running the hooks of ${name} from their next start. The app's copy is deleted.`
      : `Agents stop getting ${name} from their next start. The app's copy is deleted.`),
    row(button("Cancel", "remove-no"), button("Remove", "remove-yes", [], { look: "danger" })),
  );
}

async function projectNames(host      , all                                                )                                       {
  const names = new Map                ();
  const wanted = new Set(all.flatMap((each) => each.project ?? []));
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

async function opened(host      )                           {
  if (open === null) return [];
  const read = await skill(host, open.name, BigInt(open.from));
  if (read.ok) return [reading(read.value, open.from !== "0")];
  return [
    notice(sentence(read.refusal)),
    row(button("Close", "close", [], { look: "quiet" })),
  ];
}

async function render(host      , input             )                       {
  here = input.target.kind === "project" ? input.target.id : null;
  const paged = (tree      )              => reply(underSections(input, "settings-skills", tree), KINDS);
  const top = [heading("Skills"), text("Agents get this from their next start.", "muted")];
  const read = await skills(host, here);
  const groups = await hooks(host, here);
  if (!read.ok || !groups.ok) {
    const refusal = !read.ok ? read.refusal : (groups                                 ).refusal;
    const off = "code" in refusal ? refusal.code === "plugin_off" : refusal.kind === "plugin_off";
    const said = off ? sentence(refusal) : "Couldn't load your skills and hooks.";
    return paged(stack(...top, el({ kind: "load_error", text: said }), row(button("Try again", "retry"))));
  }
  if (open !== null) return paged(stack(...top, ...await opened(host)));
  const problems = [...(problem === "" ? [] : [problem]), ...failed].map(notice);
  if (importing !== null && importing.project === here) return paged(stack(...top, ...problems, ...finding(importing)));
  const names = here === null ? await projectNames(host, [...read.value, ...groups.value]) : new Map                ();
  return paged(stack(
    ...top,
    ...problems,
    ...(imported === "" ? [] : [text(imported)]),
    ...(leftOut.length === 0 ? [] : [heading("Left out of the app's copy"), ...leftOut.map((line) => text(line, "muted"))]),
    ...(read.value.length === 0 ? [text(WHAT)] : []),
    row(button("Add a skill", "add", [], { icon: "plus" }), button("Import my skills", "bring", [], { look: "quiet" })),
    text("The app keeps its own copy and runs nothing in it. Files and folders with names that look like keys are left out, except Markdown files named for keys or tokens, such as api-keys.md. Hidden files are left out too, except the .claude-plugin and .codex-plugin folders at the top.", "muted"),
    text("Claude Code running on an API key gets no skills.", "muted"),
    ...read.value.map((each) => card(each, here, names.get(each.project ?? ""))),
    heading("Hooks"),
    ...(groups.value.length === 0 ? [text(HOOKS)] : []),
    ...(picked !== null && picked.project === here ? [preview(picked.found, picked.out)]
      : [row(button("Add hooks", "add-hooks", [], { icon: "plus" }))]),
    text("Agents run hooks inside their sandbox. In a project with Full access there is no sandbox, so hooks run with your own permissions. Hooks never run in your own terminal.", "muted"),
    text("Claude Code running on an API key runs no hooks.", "muted"),
    text("If Codex does not take a hook, the agent's page says so. In a terminal, Codex asks you there.", "muted"),
    text("An agent can start another Claude Code or Codex of its own, and that one runs without these hooks. The app can't prevent that.", "muted"),
    text("Only the hooks of a plugin are used, not its skills, commands, agents or servers.", "muted"),
    ...groups.value.map((each) => groupCard(each, here, names.get(each.project ?? ""))),
    ...(removing === null ? [] : [removal(removing)]),
  ));
}

function report(answer                 )       {
  if (!answer.ok && !("code" in answer.refusal && answer.refusal.code === "owner_declined")) problem = sentence(answer.refusal);
}

async function kept(host      , purpose                   )                                                                               {
  const answer = await host.call("owner.keep_folder", { for: purpose });
  if (!("ok" in answer)) {
    report({ ok: false, refusal: answer.refused });
    return null;
  }
  const { folder, left_out: named, left_out_count: count } = (answer.ok ?? {})                                     ;
  if (typeof folder !== "string") {
    problem = sentence({ kind: "failed", code: "sdk_reply_invalid" });
    return null;
  }
  const paths = Array.isArray(named) ? named.map((path) => written(String(path))) : [];
  const more = Number(count ?? 0) - paths.length;
  return { folder, out: more > 0 ? [...paths, `and ${more} more`] : paths };
}

async function adding(host      )                {
  const copy = await kept(host, "skill");
  if (copy === null) return;
  const done = await addSkill(host, here, copy.folder);
  report(done);
  if (done.ok) leftOut = copy.out;
}

async function looking(host      )                {
  const read = await findSkills(host);
  report(read);
  if (read.ok) importing = { project: here, found: read.value, picks: new Set() };
}

async function bringing(host      , inputs                                  )                {
  if (importing === null) return;
  importing = { ...importing, picks: pickedOf(importing.found, inputs) };
  if (importing.picks.size === 0) {
    problem = "Pick at least one skill.";
    return;
  }
  const read = await importSkills(host, importing.project, wanted(importing)                          );
  report(read);
  if (!read.ok) return;
  importing = null;
  ({ done: imported, failed, out: leftOut } = outcome(read.value, worded));
}

async function picking(host      )                {
  const copy = await kept(host, "hooks");
  if (copy === null) return;
  const read = await hooksIn(host, copy.folder);
  if (read.ok) {
    if (picked !== null && picked.folder !== copy.folder) await leaveFolder(host, picked.folder);
    picked = { folder: copy.folder, project: here, found: read.value, out: copy.out };
    return;
  }
  report(read);
  await leaveFolder(host, copy.folder);
}

async function approving(host      )                {
  if (picked === null) return;
  const { folder, project, found } = picked;
  const done = await addHooks(host, project, folder, found.name, found.hooks);
  report(done);
  if (!done.ok && problem === "") return;
  picked = null;
  if (!done.ok) await leaveFolder(host, folder);
}

async function act(host      , press                                                                             )                {
  const [verb, first = "", at = "all"] = press.id.split(":");
  problem = "";
  leftOut = [];
  failed = [];
  imported = "";
  if (verb === "bring") await looking(host);
  if (verb === "bring-go") await bringing(host, press.inputs ?? {});
  if (verb === "bring-leave") importing = null;
  if (verb === "add") await adding(host);
  if (verb === "add-hooks") await picking(host);
  if (verb === "approve") await approving(host);
  if (verb === "leave" && picked !== null) {
    const { folder } = picked;
    picked = null;
    report(await leaveFolder(host, folder));
  }
  if (verb === "hook") {
    const on = press.inputs?.[`hook.${at}.${first}`] === "true";
    report(await switchHook(host, first, at === "all" ? null : Number(at), here, on));
  }
  if (verb === "toggle") report(await switchSkill(host, first, here, press.inputs?.[`on.${first}`] === "true"));
  if (verb === "read") open = { name: first, from: "0" };
  if (verb === "more" && open !== null) open = { ...open, from: first };
  if (verb === "close") open = null;
  if (verb === "remove") removing = { name: first, hooks: false };
  if (verb === "hooks-remove") removing = { name: first, hooks: true };
  if (verb === "remove-no") removing = null;
  if (verb === "remove-yes" && removing !== null) {
    const { name, hooks: group } = removing;
    removing = null;
    report(group ? await removeHooks(host, name) : await removeSkill(host, name));
  }
}

export { render, act };
