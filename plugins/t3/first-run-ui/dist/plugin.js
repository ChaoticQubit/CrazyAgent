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
const { call } = __m0;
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

const HARNESS_EVENT_KINDS = ["HarnessPathChosen"]         ;

function decodeHarnessEvent(kind        , body      )                      {
  switch (kind) {
    case "HarnessPathChosen":
      return { kind: "HarnessPathChosen", body: body                      };
    default:
      return null;
  }
}
return { LIST, list, VERSIONS, versions, FIND, find, CHOOSE_PATH, choosePath, HARNESS_EVENT_KINDS, decodeHarnessEvent };
})();

const __m2 = (() => {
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
return { encodeOverviewTab, decodeOverviewTab, encodeOverview, decodeOverview, encodeRoadmap, decodeRoadmap, LIST, list, CARDS, cards, FOUND, found, HOME, home, SETUP, setup, SAVE_SETUP, saveSetup, ADOPT, adopt, REMOVE, remove, MOVE_PROJECT, moveProject, MOVE_HOME, moveHome, ROADMAP, roadmap, ROADMAP_ACCEPT, roadmapAccept, ROADMAP_REJECT, roadmapReject, OVERVIEW_REFRESH, overviewRefresh, OVERVIEW, overview, OVERVIEW_SAVE, overviewSave, OVERVIEW_ACCEPT, overviewAccept, OVERVIEW_REJECT, overviewReject, SAVE_REFRESH, saveRefresh, PROJECTS_EVENT_KINDS, decodeProjectsEvent };
})();

const __m3 = (() => {
const { call } = __m0;
const STATUS             = {
  name: "setup.status",
  tier: "t2",
  needs: "setup.read",
};

function status(host      )                                   {
  return call(host, STATUS, {}, (value) => value                   );
}

const RUN             = {
  name: "setup.run",
  tier: "t3",
  needs: "setup.write",
};

function run(host      , id        )                        {
  return call(host, RUN, { id }, () => null);
}

const SKIPPED             = {
  name: "setup.skipped",
  tier: "t2",
  needs: "setup.read",
};

function skipped(host      )                                     {
  return call(host, SKIPPED, {}, (value) => value                     );
}

const SKIP             = {
  name: "setup.skip",
  tier: "t3",
  needs: "setup.write",
};

function skip(host      , step        )                        {
  return call(host, SKIP, { step }, () => null);
}

const SETUP_EVENT_KINDS = ["SetupQueued", "SetupSkipped"]         ;

function decodeSetupEvent(kind        , body      )                    {
  switch (kind) {
    case "SetupQueued":
      return { kind: "SetupQueued", body: body                };
    case "SetupSkipped":
      return { kind: "SetupSkipped", body: body                 };
    default:
      return null;
  }
}
return { STATUS, status, RUN, run, SKIPPED, skipped, SKIP, skip, SETUP_EVENT_KINDS, decodeSetupEvent };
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

const __m5 = (() => {
const { call, decodeBytes, decodeU64, encodeBytes, encodeU64 } = __m0;
function encodeEnded(value       )       {
  return {
    id: value.id,
    ok: value.ok,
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
    id: record.id          ,
    ok: record.ok           ,
    code: record.code                 ,
    output: decodeBytes(record.output),
    ended_ms: decodeU64(record.ended_ms),
  };
}

const SETTINGS             = {
  name: "installer.settings",
  tier: "t2",
  needs: "installer.read",
};

function settings(host      )                                  {
  return call(host, SETTINGS, {}, (value) => value                  );
}

const SAVE_SETTINGS             = {
  name: "installer.save_settings",
  tier: "t3",
  needs: "installer.settings_write",
};

function saveSettings(host      , settings                )                        {
  return call(host, SAVE_SETTINGS, { settings }, () => null);
}

const INSTALL             = {
  name: "installer.install",
  tier: "t3",
  needs: "installer.write",
};

function install(host      , id        )                        {
  return call(host, INSTALL, { id }, () => null);
}

const UPDATE             = {
  name: "installer.update",
  tier: "t3",
  needs: "installer.write",
};

function update(host      , id        )                        {
  return call(host, UPDATE, { id }, () => null);
}

const INSTALL_MANY             = {
  name: "installer.install_many",
  tier: "t3",
  needs: "installer.write",
};

function installMany(host      , ids                   )                        {
  return call(host, INSTALL_MANY, { ids }, () => null);
}

const QUEUED             = {
  name: "installer.queued",
  tier: "t2",
  needs: "installer.read",
};

function queued(host      )                                     {
  return call(host, QUEUED, {}, (value) => value                     );
}

const LAST             = {
  name: "installer.last",
  tier: "t2",
  needs: "installer.read",
};

function last(host      , id        )                                {
  return call(host, LAST, { id }, (value) => value === null ? null : decodeEnded(value));
}

const TAKE             = {
  name: "installer.take",
  tier: "t2",
  needs: "installer.drain",
};

function take(host      )                                  {
  return call(host, TAKE, {}, (value) => value                  );
}

const RUN             = {
  name: "installer.run",
  tier: "t2",
  needs: "installer.drain",
};

function run(host      )                         {
  return call(host, RUN, {}, decodeEnded);
}

const FINISH             = {
  name: "installer.finish",
  tier: "t2",
  needs: "installer.drain",
};

function finish(host      , ended       )                        {
  return call(host, FINISH, { ended: encodeEnded(ended) }, () => null);
}

function decodeHarnessInstallEnded(value      )                      {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_harness_install_ended");
  }
  const record = value                                    ;
  return {
    ended: decodeEnded(record.ended),
  };
}

function decodeHarnessUpdateEnded(value      )                     {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_harness_update_ended");
  }
  const record = value                                    ;
  return {
    ended: decodeEnded(record.ended),
  };
}

const INSTALLER_EVENT_KINDS = [
  "HarnessUpdateSettingsSaved",
  "HarnessQueued",
  "HarnessInstallEnded",
  "HarnessUpdateEnded",
]         ;

function decodeInstallerEvent(kind        , body      )                        {
  switch (kind) {
    case "HarnessUpdateSettingsSaved":
      return { kind: "HarnessUpdateSettingsSaved", body: body                               };
    case "HarnessQueued":
      return { kind: "HarnessQueued", body: body                  };
    case "HarnessInstallEnded":
      return { kind: "HarnessInstallEnded", body: decodeHarnessInstallEnded(body) };
    case "HarnessUpdateEnded":
      return { kind: "HarnessUpdateEnded", body: decodeHarnessUpdateEnded(body) };
    default:
      return null;
  }
}
return { encodeEnded, decodeEnded, SETTINGS, settings, SAVE_SETTINGS, saveSettings, INSTALL, install, UPDATE, update, INSTALL_MANY, installMany, QUEUED, queued, LAST, last, TAKE, take, RUN, run, FINISH, finish, decodeHarnessInstallEnded, decodeHarnessUpdateEnded, INSTALLER_EVENT_KINDS, decodeInstallerEvent };
})();

const __m6 = (() => {
const { last } = __m5;
const { clean, text } = __m4;
const OUTPUT_SHOWN = 240;

const WORDS                              = new Map([
  ["installer_queued", "An install of this one is already waiting or running."],
  ["installer_install_off", "Install from the app is off in settings."],
  ["installer_update_off", "Updates are set to Check only or Off."],
  ["installer_unavailable", "CrazyAgent can't install this one on this computer."],
  ["install_installer_missing", "CrazyAgent has nothing to install this one with yet. Install Node.js first."],
  ["setup_no_installer", "Install this one yourself."],
]);

const started = new Map                       ();

function codeWords(code        )         {
  return WORDS.get(code) ?? clean(`The request didn't finish (${code}).`);
}

function refusalWords(refusal         )         {
  return codeWords("code" in refusal ? refusal.code : refusal.kind);
}

async function marker(host      , ids                   )                      {
  const before                                       = [];
  for (const id of ids) {
    const ended = await last(host, id);
    before.push([id, ended.ok ? ended.value?.ended_ms ?? null : null]);
  }
  return () => before.forEach(([id, at]) => started.set(id, at));
}

async function job(host      , id        , queued                   )               {
  const read = await last(host, id);
  const ended = read.ok ? read.value : null;
  if (queued.includes(id)) return { state: "waiting", ended };
  if (!started.has(id)) return { state: "idle", ended };
  if (started.get(id) === (ended?.ended_ms ?? null)) return { state: "installing", ended };
  started.delete(id);
  return { state: "idle", ended };
}

function jobLines(found     )         {
  if (found.state === "waiting") return [text("Waiting to install.", "muted")];
  if (found.state === "installing") return [text("Installing now.", "muted")];
  const ended = found.ended;
  if (ended === null) return [];
  if (ended.ok) return [text("The last install finished.", "success")];
  const output = new TextDecoder().decode(ended.output).trim();
  return [
    text(codeWords(ended.code ?? "install_failed"), "danger"),
    ...(output === "" ? [] : [text(clean(output.slice(-OUTPUT_SHOWN)), "muted")]),
  ];
}
return { codeWords, refusalWords, marker, job, jobLines };
})();

const __m7 = (() => {
const { queued } = __m5;
const { run, status } = __m3;
const { actionable, button, clean, el, heading, row, stack, text } = __m4;
const { job, jobLines, marker, refusalWords } = __m6;
const NAMES                              = new Map([["uv", "uv"], ["node", "Node.js"], ["git", "git"]]);
const STATUS_ONLY = "git";

const toolName = (id        )         => NAMES.get(id) ?? clean(id);

async function card(host      , one      , waiting                          )                {
  const found = one.id === STATUS_ONLY ? null : await job(host, one.id, waiting ?? []);
  const present = one.path !== null;
  const offer = !present && one.installable && one.id !== STATUS_ONLY && waiting !== null && found?.state === "idle";
  return el(
    { kind: "card", action: null },
    row(heading(toolName(one.id)), el({
      kind: "status_chip", text: present ? "Installed" : "Not installed", tone: present ? "success" : "muted",
    })),
    ...(present
      ? [
        text(one.version === null ? "Version unknown." : clean(`Version ${one.version}.`)),
        text(clean(`Found at ${one.path}`), "muted"),
      ]
      : []),
    ...(!present && one.id === STATUS_ONLY ? [text("Install git yourself.", "muted")] : []),
    ...(found === null ? [] : jobLines(found)),
    ...(offer ? [button(`Install ${toolName(one.id)}`, `tool:${one.id}`)] : []),
  );
}

async function toolSection(host      )                {
  const read = await status(host);
  if (!read.ok) return stack(heading("Tools"), text("Couldn't check tools.", "danger"));
  const waiting = await queued(host);
  const cards         = [];
  for (const one of read.value.filter((tool) => actionable(tool.id))) {
    cards.push(await card(host, one, waiting.ok ? waiting.value : null));
  }
  return stack(heading("Tools"), ...cards);
}

async function installTool(host      , id        )                  {
  const keep = await marker(host, [id]);
  const done = await run(host, id);
  if (!done.ok) return refusalWords(done.refusal);
  keep();
  return "";
}
return { toolName, toolSection, installTool };
})();

const __m8 = (() => {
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

const __m9 = (() => {
const { home } = __m2;
const { button, stack, text } = __m4;
const { codeOf, failed, noted, top, unread } = __m8;
const SENTENCES                                   = {
  projects_home_set: "Your projects folder is already set. Use Move projects folder to change it.",
  projects_home_unset: "Choose your projects folder first.",
  projects_home_missing: "That folder doesn't exist. Choose another one.",
  projects_home_not_folder: "Choose a folder, not a file or a link.",
  projects_home_unsafe: "Choose a separate folder for your projects, not your home folder or a system folder.",
  home_move_same: "This is already your projects folder.",
  home_move_nested: "Choose a projects folder that isn't inside the current one.",
  home_destination_exists: "The new folder already has a folder with one of your project names. Rename one of them first.",
  home_move_unreadable: "Your projects folder can't be read. Check its permissions.",
  home_move_too_many: "Your projects folder holds more than 512 folders, more than CrazyAgent moves at once. Move some out, then try again. Nothing was moved.",
  home_move_in_progress: "An earlier move stopped part way. Quit CrazyAgent and open it again to finish it, then try again.",
  move_project_in_progress: "A project is being moved. Try again when it is done.",
  home_move_partial: "Some projects were moved and couldn't be moved back. Check both folders.",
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
  const { set, readable } = status.value;
  return stack(
    head,
    ...noted(note),
    text(!set ? "No projects folder yet. Choose one to start." : readable ? "Your projects folder is set up."
      : "Your projects folder can't be read. Check its permissions.", set && !readable ? "warning" : "normal"),
    set ? button("Move projects folder", "home:move") : button("Choose folder", "home:set"),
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

function forget()       {
  note = null;
}
return { chooseFolder, draw, change, forget };
})();

const __m10 = (() => {
const { install, installMany, queued, settings } = __m5;
const { actionable, button, clean, el, heading, row, text } = __m4;
const { job, jobLines, marker, refusalWords } = __m6;
async function harnessStep(host      , listed                       )                  {
  const rules = await settings(host);
  const waiting = await queued(host);
  const offered = rules.ok && waiting.ok && rules.value.install === "on";
  const picks           = [];
  const cards         = [];
  for (const one of listed.filter((each) => actionable(each.id))) {
    const present = one.path !== null;
    const found = await job(host, one.id, waiting.ok ? waiting.value : []);
    const offer = offered && !present && found.state === "idle";
    const failed = found.ended !== null && !found.ended.ok;
    if (offer && !failed) picks.push(one.id);
    cards.push(el(
      { kind: "card", action: null },
      row(heading(clean(one.name)), el({
        kind: "status_chip", text: present ? "Installed" : "Not installed", tone: present ? "success" : "muted",
      })),
      ...(present ? [] : jobLines(found)),
      ...(offer && failed ? [button(`Try again: ${clean(one.name)}`, `install:${one.id}`)] : []),
      ...(offer && !failed ? [el({ kind: "switch", id: `pick-${one.id}`, label: `Install ${clean(one.name)}`, on: true })] : []),
    ));
  }
  return [
    ...cards,
    ...(offered ? [] : [text("Installing from the app isn't available. Install them yourself, then choose Check again.", "muted")]),
    ...(picks.length === 0 ? [] : [button("Install picked harnesses", "install-picked", picks.map((id) => `pick-${id}`))]),
  ];
}

async function installHarnesses(host      , id        , inputs                                     )                  {
  const picked = id === "install-picked"
    ? Object.keys(inputs).filter((key) => key.startsWith("pick-") && inputs[key] === "true").map((key) => key.slice("pick-".length))
    : [id.slice("install:".length)];
  if (picked.length === 0) return "Pick a harness to install.";
  const keep = await marker(host, picked);
  const done = picked.length === 1 ? await install(host, picked[0] ) : await installMany(host, picked);
  if (!done.ok) return refusalWords(done.refusal);
  keep();
  return "";
}
return { harnessStep, installHarnesses };
})();

const __m11 = (() => {
const { call, decodeU64, encodeU64 } = __m0;
function encodeAccount(value         )       {
  return {
    id: encodeU64(value.id),
    provider: value.provider,
    label: value.label,
    limited: value.limited,
    signed_in: value.signed_in,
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

const MODEL_EVENT_KINDS = ["ModelChanged"]         ;

function decodeModelEvent(kind        , body      )                    {
  switch (kind) {
    case "ModelChanged":
      return { kind: "ModelChanged", body: body                 };
    default:
      return null;
  }
}
return { encodeAccount, decodeAccount, encodeAccountPage, decodeAccountPage, encodePick, decodePick, encodeUsage, decodeUsage, encodeAccountProfile, decodeAccountProfile, encodePool, decodePool, encodePoolList, decodePoolList, encodeAccountPlan, decodeAccountPlan, encodeScheduleView, decodeScheduleView, encodeHeld, decodeHeld, encodePoolRanking, decodePoolRanking, encodeRankings, decodeRankings, encodeModelUsage, decodeModelUsage, encodeUsageTable, decodeUsageTable, ACCOUNTS, accounts, PICK, pick, USAGE, usage, CATALOG, catalog, PROFILE, profile, ADD, add, RENAME, rename, REMOVE, remove, CHECK, check, LOCAL_MODELS, localModels, POOLS, pools, SAVE_POOL, savePool, REMOVE_POOL, removePool, SCHEDULE, schedule, SET_STRATEGY, setStrategy, SET_LIVE_MASTER, setLiveMaster, SET_PLAN, setPlan, RANKING, ranking, PROVIDER_RETRY, providerRetry, SET_PROVIDER_RETRY, setProviderRetry, MONEY, money, SET_MONEY, setMoney, USAGE_TABLE, usageTable, SET_RESET, setReset, MODEL_EVENT_KINDS, decodeModelEvent };
})();

const __m12 = (() => {
const { accounts } = __m11;
const ACCOUNTS_PAGE = 32;
const ACCOUNT_PAGES = 2;

async function firstAccounts(host      )                                     {
  const found            = [];
  let after                       = null;
  for (let page = 0; page < ACCOUNT_PAGES; page += 1) {
    const read = await accounts(host, after, ACCOUNTS_PAGE);
    if (!read.ok) return null;
    found.push(...read.value.items);
    const last                      = read.value.items.at(-1);
    if (!read.value.more || last === undefined) break;
    after = last.id;
  }
  return found;
}

function firstRun(
  harnesses                              ,
  owned                           ,
  tools                        ,
  skipped                   ,
)           {
  const signedIn = owned === null ? null : owned.some((account) => account.signed_in);
  const done                                 = {
    tools: tools === null ? null : !tools.some((one) => one.installable && one.path === null),
    harnesses: harnesses === null ? null : harnesses.every((one) => one.path !== null),
    accounts: signedIn,
  };
  const over = harnesses === null || (signedIn !== false && harnesses.some((one) => one.path !== null));
  const order                    = ["tools", "harnesses", "accounts"];
  const current = over ? undefined : order.find((step) => done[step] === false && !skipped.includes(step));
  return { done, current: current ?? null };
}
return { firstAccounts, firstRun };
})();

const { list } = __m1;
const { home } = __m2;
const { skip, skipped, status } = __m3;
const { button, clean, heading, reply, row, stack, text } = __m4;
const { installTool, toolSection } = __m7;
const { chooseFolder } = __m9;
const { harnessStep, installHarnesses } = __m10;
const { firstAccounts, firstRun } = __m12;

const KINDS = [
  "harness.HarnessPathChosen",
  "installer.HarnessQueued",
  "installer.HarnessInstallEnded",
  "setup.SetupQueued",
  "setup.SetupSkipped",
  "model.ModelChanged",
];

const STEPS                                                                         = [
  {
    id: "tools", label: "Tools", title: "Set up tools",
    intro: "CrazyAgent installs uv and Node.js when they're missing, at pinned versions it checks before running.",
  },
  {
    id: "harnesses", label: "Harnesses", title: "Choose your harnesses",
    intro: "A harness is the coding agent a master or agent runs in. Pick any to install now, or add them later in Settings, Harnesses.",
  },
  {
    id: "accounts", label: "Accounts", title: "Add an account",
    intro: "Agents need a model account to work. Sign in with ChatGPT or Claude, or add an API key or a local model.",
  },
];

let note = "";

async function render(host      , _input             )                       {
  const folder = await home(host);
  if (folder.ok && !folder.value.set) {
    return reply(stack(
      heading("Choose your projects folder"),
      text("Start here. CrazyAgent keeps each project in its own folder inside the one you choose.", "muted"),
      ...(note === "" ? [] : [text(clean(note), "warning")]),
      button("Choose folder", "folder"),
    ), KINDS);
  }
  const listed = await list(host);
  const owned = await firstAccounts(host);
  const tools = await status(host);
  const left = await skipped(host);
  if (!listed.ok) return reply(stack(), KINDS);
  const { done, current: at } = firstRun(
    listed.value,
    owned,
    tools.ok ? tools.value : null,
    left.ok ? left.value : [],
  );
  const shown = STEPS.filter((step) => done[step.id] !== null);
  const current = shown.find((step) => step.id === at);
  if (current === undefined) return reply(stack(), KINDS);
  const body         = current.id === "tools"
    ? [await toolSection(host)]
    : current.id === "harnesses"
      ? await harnessStep(host, listed.value)
      : [button("Add account", "go:settings:accounts")];
  return reply(stack(
    row(...shown.map((step) => text(
      `${step.label}${done[step.id] === true ? ": done" : ""}`,
      step.id === current.id ? "accent" : "muted",
    ))),
    heading(current.title),
    text(current.intro, "muted"),
    ...(note === "" ? [] : [text(clean(note), "warning")]),
    ...body,
    row(
      ...(current.id === "accounts" ? [] : [button("Check again", "check")]),
      button("Skip for now", `skip:${current.id}`),
    ),
  ), KINDS);
}

async function act(host      , action                                                                                )                {
  note = "";
  if (action.id.startsWith("skip:")) {
    const step = STEPS.find((each) => `skip:${each.id}` === action.id);
    if (step !== undefined) {
      const kept = await skip(host, step.id);
      if (!kept.ok) note = "Couldn't skip this step. Try again.";
    }
  } else if (action.id === "folder") note = (await chooseFolder(host))?.text ?? "";
  else if (action.id.startsWith("tool:")) note = await installTool(host, action.id.slice("tool:".length));
  else if (action.id.startsWith("install")) note = await installHarnesses(host, action.id, action.inputs ?? {});
}

export { render, act };
