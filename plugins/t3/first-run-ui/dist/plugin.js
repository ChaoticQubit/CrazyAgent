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
const { call, decodeU64, encodeU64 } = __m0;
function encodeReviewFile(value            )       {
  return {
    path: value.path,
    bytes: encodeU64(value.bytes),
    sha256: value.sha256,
    change: value.change,
  };
}

function decodeReviewFile(value      )             {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_review_file");
  }
  const record = value                                    ;
  return {
    path: record.path          ,
    bytes: decodeU64(record.bytes),
    sha256: record.sha256          ,
    change: record.change              ,
  };
}

function encodeReview(value        )       {
  return {
    id: value.id,
    name: value.name,
    kind: value.kind,
    tier: value.tier,
    version: encodeU64(value.version),
    source: value.source,
    sha256: value.sha256,
    replaces: value.replaces,
    files: value.files.map(encodeReviewFile),
    removed_files: value.removed_files,
    permissions: value.permissions,
  };
}

function decodeReview(value      )         {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_review");
  }
  const record = value                                    ;
  return {
    id: record.id          ,
    name: record.name          ,
    kind: record.kind          ,
    tier: record.tier          ,
    version: decodeU64(record.version),
    source: record.source          ,
    sha256: record.sha256          ,
    replaces: record.replaces           ,
    files: (record.files                   ).map(decodeReviewFile),
    removed_files: record.removed_files                     ,
    permissions: record.permissions                               ,
  };
}

const SAVE_NOTIFY             = {
  name: "settings.save_notify",
  tier: "kernel",
  needs: "settings.write",
};

function saveNotify(host      , settings                )                        {
  return call(host, SAVE_NOTIFY, { settings }, () => null);
}

const NOTIFY             = {
  name: "settings.notify",
  tier: "kernel",
  needs: "settings.read",
};

function notify(host      )                                  {
  return call(host, NOTIFY, {}, (value) => value                  );
}

const SAVE_QUIT             = {
  name: "settings.save_quit",
  tier: "kernel",
  needs: "settings.write",
};

function saveQuit(host      , settings              )                        {
  return call(host, SAVE_QUIT, { settings }, () => null);
}

const QUIT             = {
  name: "settings.quit",
  tier: "kernel",
  needs: "settings.read",
};

function quit(host      )                                {
  return call(host, QUIT, {}, (value) => value                );
}

const PROFILE             = {
  name: "settings.profile",
  tier: "kernel",
  needs: "settings.read",
};

function profile(host      )                           {
  return call(host, PROFILE, {}, (value) => value           );
}

const SAVE_PROFILE             = {
  name: "settings.save_profile",
  tier: "kernel",
  needs: "settings.write",
};

function saveProfile(host      , profile         )                        {
  return call(host, SAVE_PROFILE, { profile }, () => null);
}

const GUIDE             = {
  name: "settings.guide",
  tier: "kernel",
  needs: "settings.read",
};

function guide(host      )                         {
  return call(host, GUIDE, {}, (value) => value         );
}

const HIDE_GUIDE             = {
  name: "settings.hide_guide",
  tier: "kernel",
  needs: "settings.write",
};

function hideGuide(host      , hide         )                        {
  return call(host, HIDE_GUIDE, { hide }, () => null);
}

const PLUGINS             = {
  name: "settings.plugins",
  tier: "kernel",
  needs: "settings.read",
};

function plugins(host      , after               )                              {
  return call(host, PLUGINS, { after }, (value) => value              );
}

const SWITCH_PLUGIN             = {
  name: "settings.switch_plugin",
  tier: "kernel",
  needs: "settings.write",
};

function switchPlugin(
  host      ,
  id        ,
  on         ,
  stop_runs         ,
)                        {
  return call(host, SWITCH_PLUGIN, { id, on, stop_runs }, () => null);
}

const SAVE_WHEN_OFF             = {
  name: "settings.save_when_off",
  tier: "kernel",
  needs: "settings.write",
};

function saveWhenOff(host      , when_off         )                        {
  return call(host, SAVE_WHEN_OFF, { when_off }, () => null);
}

const PLUGIN_REVIEW             = {
  name: "settings.plugin_review",
  tier: "kernel",
  needs: "settings.read",
};

function pluginReview(host      )                                 {
  return call(host, PLUGIN_REVIEW, {}, (value) => value === null ? null : decodeReview(value));
}

const TRUST_PLUGIN             = {
  name: "settings.trust_plugin",
  tier: "kernel",
  needs: "settings.write",
};

function trustPlugin(host      , id        , sha256        )                        {
  return call(host, TRUST_PLUGIN, { id, sha256 }, () => null);
}

const REMOVE_PLUGIN             = {
  name: "settings.remove_plugin",
  tier: "kernel",
  needs: "settings.write",
};

function removePlugin(host      , id        )                        {
  return call(host, REMOVE_PLUGIN, { id }, () => null);
}

const LOCK_ADVANCED             = {
  name: "settings.lock_advanced",
  tier: "kernel",
  needs: "settings.write",
};

function lockAdvanced(host      )                        {
  return call(host, LOCK_ADVANCED, {}, () => null);
}

const UNLOCK_ESSENTIAL             = {
  name: "settings.unlock_essential",
  tier: "kernel",
  needs: "settings.write",
};

function unlockEssential(host      , on         )                        {
  return call(host, UNLOCK_ESSENTIAL, { on }, () => null);
}

const SETTINGS_EVENT_KINDS = ["AgentQuitSaved"]         ;

function decodeSettingsEvent(kind        , body      )                       {
  switch (kind) {
    case "AgentQuitSaved":
      return { kind: "AgentQuitSaved", body: body                   };
    default:
      return null;
  }
}
return { encodeReviewFile, decodeReviewFile, encodeReview, decodeReview, SAVE_NOTIFY, saveNotify, NOTIFY, notify, SAVE_QUIT, saveQuit, QUIT, quit, PROFILE, profile, SAVE_PROFILE, saveProfile, GUIDE, guide, HIDE_GUIDE, hideGuide, PLUGINS, plugins, SWITCH_PLUGIN, switchPlugin, SAVE_WHEN_OFF, saveWhenOff, PLUGIN_REVIEW, pluginReview, TRUST_PLUGIN, trustPlugin, REMOVE_PLUGIN, removePlugin, LOCK_ADVANCED, lockAdvanced, UNLOCK_ESSENTIAL, unlockEssential, SETTINGS_EVENT_KINDS, decodeSettingsEvent };
})();

const __m2 = (() => {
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

const __m3 = (() => {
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

const __m4 = (() => {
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

const REMOVE             = {
  name: "setup.remove",
  tier: "t3",
  needs: "setup.write",
};

function remove(host      , id        )                        {
  return call(host, REMOVE, { id }, () => null);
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
return { STATUS, status, RUN, run, REMOVE, remove, SKIPPED, skipped, SKIP, skip, SETUP_EVENT_KINDS, decodeSetupEvent };
})();

const __m5 = (() => {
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

const __m6 = (() => {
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

const __m7 = (() => {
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

const __m8 = (() => {
const { lossyUtf8 } = __m7;
const { last } = __m6;
const { clean, text } = __m5;
const OUTPUT_SHOWN = 240;

const WORDS                              = new Map([
  ["curl_missing", "CrazyAgent needs curl and this computer doesn't have it, so install curl and try again."],
  ["tar_missing", "CrazyAgent needs tar and this computer doesn't have it, so install tar and try again."],
  ["installer_queued", "An install of this one is already waiting or running."],
  ["installer_install_off", "Install from the app is off in settings."],
  ["installer_update_off", "Updates are set to Check only or Off."],
  ["installer_unavailable", "CrazyAgent can't install this one on this computer."],
  ["install_installer_missing", "CrazyAgent has nothing to install this one with yet. Install Node.js first."],
  ["setup_no_installer", "Install this one yourself."],
  ["install_uv_missing", "Install uv from this page first."],
  ["install_node_missing", "Install Node.js from this page first."],
  ["install_in_use", "It's in use right now, so CrazyAgent kept the one you have. Close it and try again."],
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
  const output = lossyUtf8(ended.output).trim();
  return [
    text(codeWords(ended.code ?? "install_failed"), "danger"),
    ...(output === "" ? [] : [text(clean(output.slice(-OUTPUT_SHOWN)), "muted")]),
  ];
}
return { codeWords, refusalWords, marker, job, jobLines };
})();

const __m9 = (() => {
const { last, queued } = __m6;
const { remove, run, status } = __m4;
const { actionable, button, clean, el, heading, row, stack, text } = __m5;
const { codeWords, job, jobLines, refusalWords } = __m8;
const NAMES                              = new Map([["uv", "uv"], ["node", "Node.js"], ["graphify", "graphify"], ["headroom", "headroom"], ["context-mode", "context-mode"], ["git", "git"], ["powershell", "PowerShell 7"]]);
const STATUS_ONLY = "git";
const POWERSHELL = "powershell";
const REMOVABLE                      = new Set(["graphify", "headroom", "context-mode", "powershell"]);

const toolName = (id        )         => NAMES.get(id) ?? clean(id);

const STALL_MS = 20 * 60 * 1000;
const ALREADY_UNDER_WAY = "installer_queued";
const IN_USE = ["install_in_use", " because it's in use"]         ;
const CAUSES                              = new Map([
  IN_USE,
  ["install_uv_missing", " because uv isn't installed"],
  ["install_installer_missing", " because Node.js isn't installed"],
  ["install_node_missing", " because Node.js isn't installed"],
  ["install_tarball_mismatch", " because the download isn't the release CrazyAgent checked"],
  ["install_program_mismatch", " because the download isn't the release CrazyAgent checked"],
]);

const POWERSHELL_CAUSES                              = new Map([
  IN_USE,
  ["install_download_failed", " because the download didn't finish"],
  ["install_checksum_mismatch", " because the download isn't the release CrazyAgent checked"],
  ["install_unpack_failed", " because the download couldn't be unpacked"],
  ["install_version_mismatch", " because it didn't start"],
  ["install_store_unavailable", " because CrazyAgent couldn't change its folder"],
]);

const asked = new Map                ();
const leaving = new Map                ();
let recalled = false;
let progressed = Date.now();
let drawing = false;

const endedAt = (ended                                      )         => String(ended?.ended_ms ?? "");

function recall(kept                    )       {
  if (recalled) return;
  recalled = true;
  progressed = Date.now();
  let rows         ;
  try {
    rows = JSON.parse(kept ?? "[]");
  } catch {
    return;
  }
  if (!Array.isArray(rows)) return;
  for (const one of rows) {
    if (Array.isArray(one) && typeof one[0] === "string" && typeof one[1] === "string") asked.set(one[0], one[1]);
  }
}

function held()         {
  return asked.size === 0 ? "" : JSON.stringify([...asked]);
}

function forgetInstalls()       {
  drawing = false;
}

function keepDrawing()       {
  drawing = true;
}

const installing = ()          => drawing;

async function ask(host      , ids                   )                                {
  const before = new Map                ();
  for (const id of ids) {
    const read = await last(host, id);
    before.set(id, endedAt(read.ok ? read.value : null));
  }
  return (id) => {
    asked.set(id, before.get(id) ?? "");
    progressed = Date.now();
  };
}

function follow(id        , found     , present         )      {
  const before = asked.get(id);
  if (before === undefined) return found;
  if (present || endedAt(found.ended) !== before) {
    asked.delete(id);
    progressed = Date.now();
    return found;
  }
  return found.state === "idle" ? { state: "installing", ended: found.ended } : found;
}

function failedWords(name        , code               )         {
  const causes = name === toolName(POWERSHELL) ? POWERSHELL_CAUSES : CAUSES;
  return `Couldn't install ${name}${causes.get(code ?? "") ?? ""}.`;
}

function stallLines(names                   , onward        )         {
  const first = names[0];
  if (first === undefined) progressed = Date.now();
  if (first === undefined || Date.now() - progressed <= STALL_MS) return [];
  return [text(`${first} is taking longer than usual${onward}.`, "warning")];
}

function removalLine(id        , found     )                {
  if (found.state === "waiting") return "Waiting to be removed.";
  if (leaving.get(id) === endedAt(found.ended)) return "Removing now.";
  leaving.delete(id);
  return null;
}

function removal(id        , found     )         {
  const line = removalLine(id, found);
  if (line !== null) {
    keepDrawing();
    return [text(line, "muted")];
  }
  return [
    ...(found.ended?.ok === false
      ? [text(`Couldn't remove ${toolName(id)}${found.ended.code === IN_USE[0] ? IN_USE[1] : ""}.`, "danger")]
      : []),
    row(button("Remove", `remove:${id}`)),
  ];
}

function powershellLines(one      )         {
  const lines = ["Agents use it to run commands."];
  if (one.path === null) lines.push("The download is about 110 MB.");
  else if (!one.installable) lines.push("It was already on this computer, so CrazyAgent uses that one.");
  return lines.map((line) => text(line, "muted"));
}

async function card(host      , one      , waiting                          , each         )                 {
  const present = one.path !== null;
  const found = one.id === STATUS_ONLY ? null : follow(one.id, await job(host, one.id, waiting ?? []), present);
  const busy = !present && found !== null && found.state !== "idle";
  const missing = !present && one.installable && one.id !== STATUS_ONLY;
  const failed = missing && !busy && found?.ended?.ok === false;
  const tree = el(
    { kind: "card", action: null },
    row(heading(toolName(one.id)), el({
      kind: "status_chip", text: present ? "Installed" : "Not installed", tone: present ? "success" : "muted",
    })),
    ...(one.id === POWERSHELL ? powershellLines(one) : []),
    ...(present
      ? [el({ kind: "kv", rows: [
        { key: "Version", value: one.version === null ? "Unknown" : clean(one.version), tone: "normal" },
        { key: "Found at", value: clean(one.path ?? ""), tone: "normal" },
      ] })]
      : []),
    ...(present && each && found !== null && REMOVABLE.has(one.id) && (one.installable || one.id !== POWERSHELL) ? removal(one.id, found) : []),
    ...(!present && one.other !== null
      ? [
        text(`Yours was found at ${clean(one.other)}. CrazyAgent doesn't use it.`, "muted"),
        text("It uses only its own copy, at a version it was tested with. Installing that leaves yours as it is.", "muted"),
      ]
      : []),
    ...(!present && one.id === STATUS_ONLY ? [text("Install git yourself.", "muted")] : []),
    ...(!present && !one.installable && one.id !== STATUS_ONLY ? [text(codeWords("installer_unavailable"), "muted")] : []),
    ...(busy ? jobLines(found) : []),
    ...(failed ? [text(failedWords(toolName(one.id), found?.ended?.code ?? null), "danger")] : []),
    ...(missing && each && waiting !== null && !busy ? [row(button("Install", `tool:${one.id}`))] : []),
  );
  return { tree, busy: busy ? toolName(one.id) : null, missing, failed };
}

async function toolSection(host      , onward = "", each = false)                {
  const read = await status(host);
  if (!read.ok) return stack(heading("Tools"), text("Couldn't check tools.", "danger"));
  const waiting = await queued(host);
  const cards          = [];
  for (const one of read.value.filter((tool) => actionable(tool.id))) {
    cards.push(await card(host, one, waiting.ok ? waiting.value : null, each));
  }
  const busy = cards.flatMap((one) => (one.busy === null ? [] : [one.busy]));
  if (busy.length > 0) keepDrawing();
  const offer = waiting.ok && busy.length === 0 && cards.some((one) => one.missing);
  return stack(
    row(heading("Tools"), ...(offer ? [button(cards.some((one) => one.failed) ? "Try again" : "Set up tools", "tool:all")] : [])),
    ...stallLines(busy, onward),
    ...cards.map((one) => one.tree),
  );
}

async function installTool(host      , id        )                  {
  const read = await status(host);
  if (!read.ok) return "Couldn't check tools.";
  const ids = read.value
    .filter((one) => (id === "all" || one.id === id) && one.installable && one.path === null && one.id !== STATUS_ONLY && actionable(one.id))
    .map((one) => one.id);
  const accepted = await ask(host, ids);
  let note = "";
  for (const each of ids) {
    const done = await run(host, each);
    if (done.ok || ("code" in done.refusal && done.refusal.code === ALREADY_UNDER_WAY)) accepted(each);
    else note ||= refusalWords(done.refusal);
  }
  return note;
}

async function removeTool(host      , id        )                  {
  if (!REMOVABLE.has(id)) return "";
  const read = await last(host, id);
  const done = await remove(host, id);
  if (!done.ok) return refusalWords(done.refusal);
  leaving.set(id, endedAt(read.ok ? read.value : null));
  return "";
}
return { toolName, recall, held, forgetInstalls, keepDrawing, installing, ask, follow, failedWords, stallLines, toolSection, installTool, removeTool };
})();

const __m10 = (() => {
const { call } = __m0;
const SAVE_NOTIFY             = {
  name: "app_settings.save_notify",
  tier: "t2",
  needs: "app_settings.write",
};

function saveNotify(host      , settings              )                        {
  return call(host, SAVE_NOTIFY, { settings }, () => null);
}

const SAVE_QUIT             = {
  name: "app_settings.save_quit",
  tier: "t2",
  needs: "app_settings.write",
};

function saveQuit(host      , settings            )                        {
  return call(host, SAVE_QUIT, { settings }, () => null);
}

const CHECK_UPDATE             = {
  name: "app_settings.check_update",
  tier: "t2",
  needs: "app_settings.write",
};

function checkUpdate(host      )                                      {
  return call(host, CHECK_UPDATE, {}, (value) => value                      );
}

const SET_CHANNEL             = {
  name: "app_settings.set_channel",
  tier: "t2",
  needs: "app_settings.write",
};

function setChannel(host      , channel               )                        {
  return call(host, SET_CHANNEL, { channel }, () => null);
}

const SAVE_PROFILE             = {
  name: "app_settings.save_profile",
  tier: "t2",
  needs: "app_settings.write",
};

function saveProfile(host      , profile         )                        {
  return call(host, SAVE_PROFILE, { profile }, () => null);
}

const HIDE_GUIDE             = {
  name: "app_settings.hide_guide",
  tier: "t2",
  needs: "app_settings.write",
};

function hideGuide(host      , hide         )                        {
  return call(host, HIDE_GUIDE, { hide }, () => null);
}

const SWITCH_PLUGIN             = {
  name: "app_settings.switch_plugin",
  tier: "t2",
  needs: "app_settings.write",
};

function switchPlugin(
  host      ,
  id        ,
  on         ,
  stop_runs         ,
)                        {
  return call(host, SWITCH_PLUGIN, { id, on, stop_runs }, () => null);
}

const SAVE_WHEN_OFF             = {
  name: "app_settings.save_when_off",
  tier: "t2",
  needs: "app_settings.write",
};

function saveWhenOff(host      , when_off         )                        {
  return call(host, SAVE_WHEN_OFF, { when_off }, () => null);
}

const TRUST_PLUGIN             = {
  name: "app_settings.trust_plugin",
  tier: "t2",
  needs: "app_settings.write",
};

function trustPlugin(host      , id        , sha256        )                        {
  return call(host, TRUST_PLUGIN, { id, sha256 }, () => null);
}

const REMOVE_PLUGIN             = {
  name: "app_settings.remove_plugin",
  tier: "t2",
  needs: "app_settings.write",
};

function removePlugin(host      , id        )                        {
  return call(host, REMOVE_PLUGIN, { id }, () => null);
}

const LOCK_ADVANCED             = {
  name: "app_settings.lock_advanced",
  tier: "t2",
  needs: "app_settings.write",
};

function lockAdvanced(host      )                        {
  return call(host, LOCK_ADVANCED, {}, () => null);
}

const UNLOCK_ESSENTIAL             = {
  name: "app_settings.unlock_essential",
  tier: "t2",
  needs: "app_settings.write",
};

function unlockEssential(host      , on         )                        {
  return call(host, UNLOCK_ESSENTIAL, { on }, () => null);
}
return { SAVE_NOTIFY, saveNotify, SAVE_QUIT, saveQuit, CHECK_UPDATE, checkUpdate, SET_CHANNEL, setChannel, SAVE_PROFILE, saveProfile, HIDE_GUIDE, hideGuide, SWITCH_PLUGIN, switchPlugin, SAVE_WHEN_OFF, saveWhenOff, TRUST_PLUGIN, trustPlugin, REMOVE_PLUGIN, removePlugin, LOCK_ADVANCED, lockAdvanced, UNLOCK_ESSENTIAL, unlockEssential };
})();

const __m11 = (() => {
const { button, clean, el, heading, stack, text } = __m5;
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

const __m12 = (() => {
const { profile } = __m1;
const { hideGuide, saveProfile } = __m10;
const { button, el, heading, stack, text } = __m5;
const { failed, noted, top, unread } = __m11;
const DETAILS                                               = [["terse", "Short"], ["detailed", "Detailed"]];
const INITIATIVES                                             = [["ask_first", "Ask first"], ["act_first", "Act first"]];
const FIELDS = ["name", "role", "bio", "stack", "detail", "initiative"]         ;
const REFUSALS = {
  owner_profile_name: "Enter your name on one line, up to 100 bytes, with no hidden characters.",
  owner_profile_role: "Keep your role on one line, up to 100 bytes, with no hidden characters.",
  owner_profile_bio: "Keep your bio to 1000 bytes, with no tabs, special or hidden characters.",
  owner_profile_stack: "List up to 12 technologies, each up to 40 bytes, with no hidden characters.",
};

let draft               = null;
let note       = null;
let guideNote       = null;

const field = (id        , label        , value        , multiline = false)       =>
  el({ kind: "field", id, label, value, multiline });

const choice = (id        , label        , choices                                        , picked        )       =>
  el({ kind: "segmented", id, label,
    choices: choices.map(([value, words]) => ({ value, label: words })),
    selected: Math.max(0, choices.findIndex(([value]) => value === picked)) });

const card = (title        , ...kids                 )       =>
  el({ kind: "card", action: null }, stack(heading(title), ...kids));

async function shown(host      )                        {
  if (draft !== null) return draft;
  const read = await profile(host);
  if (!read.ok) return null;
  const { preferred_stack, ...stored } = read.value;
  return { ...stored, stack: preferred_stack.join(", ") };
}

async function form(host      , submit        )                                  {
  const now = await shown(host);
  if (now === null) return null;
  return [
    card("You",
      field("name", "Name", now.name),
      field("role", "Role", now.role),
      field("bio", "Short bio", now.bio, true),
      field("stack", "Preferred stack", now.stack),
      text("Separate technologies with commas.", "muted")),
    card("How you like to work",
      choice("detail", "Replies", DETAILS, now.detail),
      choice("initiative", "Before acting", INITIATIVES, now.initiative)),
    text("Agents don't read this. Keep passwords and keys out of it.", "muted"),
    ...noted(note),
    button(submit, "profile:save", FIELDS, { look: "primary" }),
  ];
}

async function draw(host      )                {
  const title = top("Profile", "About you. Kept on this computer.");
  const parts = await form(host, "Save changes");
  if (parts === null) return stack(title, unread("Couldn't load your profile."));
  return stack(
    title,
    ...parts,
    card("Learn CrazyAgent",
      text("Bring back the guide on Home.", "muted"),
      ...noted(guideNote),
      button("Show the learning guide again", "profile:guide")),
  );
}

async function save(host      , inputs                                  )                {
  const detail = DETAILS.find(([value]) => value === inputs.detail)?.[0];
  const initiative = INITIATIVES.find(([value]) => value === inputs.initiative)?.[0];
  if (detail === undefined || initiative === undefined) return;
  const { name = "", role = "", bio = "", stack: typed = "" } = inputs;
  const items = typed.split(",").map((item) => item.trim()).filter((item) => item !== "");
  const saved = await saveProfile(host, {
    name: name.trim(), role: role.trim(), bio: bio.trim(),
    preferred_stack: [...new Set(items)], detail, initiative,
  });
  draft = saved.ok ? null : { name, role, bio, stack: typed, detail, initiative };
  note = saved.ok
    ? { tone: "success", text: "Profile saved." }
    : failed("Couldn't save your profile.", saved.refusal, REFUSALS);
}

async function showGuide(host      )                {
  const saved = await hideGuide(host, false);
  guideNote = saved.ok
    ? { tone: "success", text: "The guide is back on Home." }
    : failed("Couldn't show the guide.", saved.refusal, {});
}

function forget()       {
  draft = null;
  note = null;
  guideNote = null;
}
return { form, draw, save, showGuide, forget };
})();

const __m13 = (() => {
const { home } = __m3;
const { button, clean, list, listRow, row, stack, text } = __m5;
const { codeOf, failed, noted, top, unread } = __m11;
const SENTENCES                                   = {
  projects_home_set: "Your projects folder is already set. Use Move projects folder to change it.",
  projects_home_unset: "Choose your projects folder first.",
  projects_home_missing: "That folder doesn't exist. Choose another one.",
  projects_home_not_folder: "Choose a folder, not a file or a link.",
  projects_home_unsafe: "Choose a separate folder for your projects, not your home folder or a system folder.",
  home_move_agents_open: "Some agents have work that isn't accepted or discarded yet. Accept or discard it in each project, then move the folder.",
  home_move_terminals_open: "Some projects have open terminals. Close them, those in the editor too, then move the folder.",
  projects_terminals_unended: "A program started in a project's terminal may still be running, so nothing was moved. If CrazyAgent can tell which one, that project's Activity names it: quit it, then try again. If none is named, try again in a moment. If this stays, restart this computer.",
  projects_editor_unended: "The editors were stopped, but a program one of them started may still be running, so nothing was moved. If CrazyAgent can tell which one, that project's Activity names it: quit it, then try again. If none is named, try again in a moment. If this stays, restart this computer.",
  home_move_agents_unknown: "CrazyAgent can't check your agents, so it won't move the folder. Restart CrazyAgent, then try again.",
  home_clone_running: "A repository is being cloned into your projects folder. Try again when it is done.",
  home_move_same: "This is already your projects folder.",
  home_move_nested: "Choose a projects folder that isn't inside the current one.",
  home_destination_exists: "The new folder already has a folder with one of your project names. Rename one of them first.",
  home_move_unreadable: "Your projects folder can't be read. Check its permissions.",
  home_move_too_many: "Your projects folder holds more than 512 folders, more than CrazyAgent moves at once. Move some out, then try again. Nothing was moved.",
  home_move_in_progress: "An earlier move stopped part way. Finish or undo it in Settings, under Projects folder.",
  move_project_in_progress: "A project is being moved. Try again when it is done.",
  home_move_partial: "Some projects were moved and couldn't be moved back. Finish or undo the move in Settings, under Projects folder.",
  home_move_folder_missing: "A project folder is in neither place. Put it back into one of the two folders, then try again.",
  home_copy_unverified: "Two copies of a project differ. Keep the one you want, then try again. Nothing was removed.",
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
  const { set, readable, unfinished, path } = status.value;
  if (unfinished) {
    return stack(
      head,
      ...noted(note),
      text("A move of your projects folder stopped part way, so projects may be in both folders.", "warning"),
      row(button("Finish moving", "home:finish", [], { look: "primary" }), button("Undo the move", "home:undo")),
    );
  }
  return stack(
    head,
    ...noted(note),
    list(listRow("folder", row(text(!set ? "No projects folder yet. Choose one to start." : readable ? "Your projects folder is set up."
      : "Your projects folder can't be read. Check its permissions.", set && !readable ? "warning" : "normal"),
    set ? button("Move projects folder", "home:move") : button("Choose folder", "home:set")))),
    ...(path === null || path === undefined ? [] : [text(clean(path), "muted")]),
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

async function end(host      , finish         )                {
  const answer = await host.call("projects.end_move", { finish });
  note = "ok" in answer
    ? { tone: "success", text: finish ? "Your projects moved to the new folder." : "The move was undone." }
    : problem(finish ? "Couldn't finish the move." : "Couldn't undo the move.", answer.refused);
}

function forget()       {
  note = null;
}
return { chooseFolder, draw, change, end, forget };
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
const ELSEWHERE = "This changed elsewhere, so your pick wasn't saved. What's saved now is shown.";

const UNWRITTEN = "Your pick wasn't saved because CrazyAgent couldn't write it.";

function picks() {
  const saved = new Map                ();
  return {
    drawn(key        , stored        )       {
      if (saved.get(key) !== stored) saved.delete(key);
    },
    older(key        , seen                    , stored        )          {
      return seen !== stored && saved.get(key) !== stored;
    },
    wrote(key        , value        )       {
      saved.set(key, value);
    },
  };
}
return { ELSEWHERE, UNWRITTEN, picks };
})();

const __m16 = (() => {
const { accounts } = __m14;
const { button, clean, el, stack, text } = __m5;
const { UNWRITTEN } = __m15;
const PAGE_SIZE = 32;
const PAGES_MAX = 2;

const WORDS                                      = {
  account_name_invalid: "Use an account name of up to 60 characters on one line.",
  account_url_invalid: "Enter a full URL that starts with https://, or http://127.0.0.1 for this computer.",
  account_url_required: "Enter a full URL that starts with https://, or http://127.0.0.1 for this computer.",
  account_url_port_refused: "Use the server's https port, such as 443. Ports 80, 988 and 32526 on another machine are refused, since cloud metadata services answer there.",
  account_local_url_required: "Enter a URL on this computer, such as http://127.0.0.1:11434.",
  account_model_required: "Choose a model.",
  account_model_invalid: "Use a model name without spaces.",
  account_models_unavailable: "Couldn't list models at this URL. Type the model name instead.",
  account_check_unsupported: "This account can't be checked.",
  account_key_missing: "This account has no saved key.",
  account_not_found: "This account is gone.",
  account_busy: "This account is already being saved.",
  account_key_unsaved: "Couldn't save the key in the keychain, so no account was added.",
  account_key_kept: "The keychain didn't remove its key, so the account is kept.",
  account_plan_invalid: "That rank or reserve isn't valid.",
  pool_members_invalid: "A pool can hold up to 15 accounts. Remove one to add another.",
  pool_not_found: "This pool is gone.",
  agents_sign_ins_full: "Too many sign-ins are open. Finish or cancel one first.",
  agents_sign_in_failed: "Sign-in didn't finish.",
  agents_sign_in_keychain: "Couldn't prepare the keychain this account signs in to.",
  agents_sign_in_code_invalid: "Paste the code exactly as Claude shows it.",
  agents_sign_in_not_waiting: "This sign-in isn't waiting for a code.",
  agents_sign_out_unconfirmed: "Signed out here, but the program didn't confirm it.",
  agents_no_account: "This account is gone.",
  exec_program_missing: "Its program isn't installed. Install it in Settings, Harnesses.",
  exec_program_replaceable:
    "Someone else who uses this computer could replace its program, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  exec_program_second_name:
    "Its program has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. If you installed it with pnpm, install it again with npm. Otherwise install it again with its own installer. Then try again.",
  capability_needs_owner: "Not confirmed, so nothing changed.",
  owner_declined: "Not confirmed, so nothing changed.",
};

function why(refusal         )         {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return Object.hasOwn(WORDS, code) ? WORDS[code]           : `It didn't work (${clean(code)}).`;
}

function pickRefused(refusal         )         {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return Object.hasOwn(WORDS, code) ? `Your pick wasn't saved. ${WORDS[code]          }` : UNWRITTEN;
}

async function allAccounts(
  host                                ,
  after               ,
)                                                                                  {
  const items            = [];
  let from = after;
  for (let page = 0; page < PAGES_MAX; page += 1) {
    const read = await accounts(host, from, PAGE_SIZE);
    if (!read.ok) return read;
    items.push(...read.value.items);
    const last = read.value.items.at(-1);
    if (!read.value.more || last === undefined) return { ok: true, value: { items, more: false } };
    from = last.id;
  }
  return { ok: true, value: { items, more: true } };
}

const andList = (names                   )         =>
  names.length <= 1 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;

const note = (value        , tone       = "muted")                  =>
  value === "" ? [] : [el({ kind: "notice", text: clean(value), tone })];

const failed = (message        )       =>
  stack(el({ kind: "load_error", text: message }), button("Try again", "retry"));

const field = (id        , label        , value        )       =>
  el({ kind: "field", id, label, value: value.replace(/[\p{Cc}\p{Cf}]/gu, " "), multiline: false });

const hint = (value        )       => text(value, "muted");

function picker(
  kind                        ,
  id        ,
  label        ,
  offered                   ,
  value        ,
  change         ,
)       {
  const choices = offered.map((choice) => ({ value: choice.value, label: choice.label }));
  const selected = Math.max(0, choices.findIndex((choice) => choice.value === value));
  return el({ kind, id, label, choices, selected, ...(change === undefined ? {} : { change: { id: change, inputs: [id] } }) });
}

const form = (id        , label        , action        , inputs                   , ...kids                 )       =>
  el({ kind: "form", id, label, submit: { id: action, inputs } }, ...kids);
return { why, pickRefused, allAccounts, andList, note, failed, field, hint, picker, form };
})();

const __m17 = (() => {
const { signIn, signInCancel, signInCode, signInStatus } = __m2;
const { button, clean, el, heading, row, stack, text } = __m5;
const { field, form, hint, note, why } = __m16;
const MAKERS                                                                                        = {
  chatgpt: { harness: "codex", maker: "ChatGPT" },
  claude: { harness: "claude-code", maker: "Claude" },
};

const UNDRAWABLE = /[\p{Cc}\p{Cf}]/gu;
const LINK_CHARS_MAX = 8192;

const subscriptionProvider = (provider        )          => Object.hasOwn(MAKERS, provider);

const harnessOf = (provider        )         => MAKERS[provider]?.harness ?? "";

const openPanel = (account        , provider        )        =>
  ({ account, provider, started: false, codeSent: false, cancelled: false, problem: "" });

let pending = false;

const waitsOnSignIn = ()          => pending;

const forgetWait = ()       => {
  pending = false;
};

const cancelButton = (label        )       => button(label, "signin-cancel");

function starts(provider        , inputs                    = [])       {
  if (provider === "chatgpt") {
    return row(
      button("Get sign-in code", "signin-start", inputs),
      button("Sign in in this browser instead", "signin-browser", inputs),
    );
  }
  return row(button("Open Claude sign-in", "signin-start", inputs));
}

const address = (url        )         => url.replace(UNDRAWABLE, " ").slice(0, LINK_CHARS_MAX);

function codeForm()       {
  return stack(
    form("signin-code-form", "Send code", "signin-send", ["signin-code"],
      field("signin-code", "Paste the code from the Claude page", "")),
    hint("Only if Claude shows you a code. It's sent once and not kept."),
  );
}

function waiting(panel       , read        )                  {
  const kids         = [];
  if (read.code !== "") {
    kids.push(text("Enter this code on the sign-in page:"), text(clean(read.code), "accent"), hint("Sign-in page"));
  } else kids.push(hint("Open this page in your browser to sign in"));
  if (read.url !== "") kids.push(text(address(read.url)));
  if (read.wants_code && !panel.codeSent) kids.push(codeForm());
  kids.push(
    text(panel.codeSent ? "Code sent. Waiting for Claude to finish signing in..." : "Waiting for you to finish signing in..."),
    row(cancelButton("Cancel sign-in")),
  );
  return kids;
}

function body(panel       , read        )                  {
  if (read.state === "starting") {
    return [text("Starting sign-in..."), row(cancelButton("Cancel sign-in"))];
  }
  if (read.state === "waiting") return waiting(panel, read);
  if (read.state === "failed") {
    return [text("Sign-in didn't finish.", "danger"), starts(panel.provider)];
  }
  return [starts(panel.provider)];
}

async function readSignIn(host      , panel       )                                 {
  return panel.started ? signInStatus(host, harnessOf(panel.provider), panel.account) : null;
}

function signInPanel(panel       , read                       , unfinished                  = [])       {
  const maker = MAKERS[panel.provider]?.maker ?? "";
  const head = [heading(`Sign in with ${maker}`), ...note(panel.problem, "danger")];
  if (read === null) {
    const cancelled = panel.cancelled ? [text("Sign-in cancelled.", "danger")] : [];
    return stack(...head, ...cancelled, starts(panel.provider), ...unfinished);
  }
  if (!read.ok) {
    pending = true;
    const refused = el({ kind: "notice", text: why(read.refusal), tone: "danger" });
    return stack(...head, refused, row(cancelButton("Cancel sign-in")), ...unfinished);
  }
  pending = read.value.state === "starting" || read.value.state === "waiting";
  return stack(...head, ...body(panel, read.value), ...unfinished);
}

async function signInAct(
  host      ,
  panel       ,
  id        ,
  inputs                                   ,
)                 {
  const harness = harnessOf(panel.provider);
  if (id === "signin-start" || id === "signin-browser") {
    const device = panel.provider === "chatgpt" && id === "signin-start";
    const begun = await signIn(host, harness, panel.account, device);
    if (!begun.ok) return { ...panel, problem: why(begun.refusal) };
    return { ...panel, started: true, codeSent: false, cancelled: false, problem: "" };
  }
  if (id === "signin-send") {
    const code = (inputs["signin-code"] ?? "").trim();
    if (code === "") return { ...panel, problem: "Paste the code first." };
    const sent = await signInCode(host, harness, panel.account, code);
    return sent.ok ? { ...panel, codeSent: true, problem: "" } : { ...panel, problem: why(sent.refusal) };
  }
  if (id === "signin-cancel") {
    const stopped = await signInCancel(host, harness, panel.account);
    return stopped.ok ? { ...panel, started: false, cancelled: true, problem: "" } : { ...panel, problem: why(stopped.refusal) };
  }
  return { ...panel, problem: "" };
}
return { subscriptionProvider, harnessOf, openPanel, waitsOnSignIn, forgetWait, starts, readSignIn, signInPanel, signInAct };
})();

const __m18 = (() => {
const { add, catalog, check, localModels, pools, remove, savePool } = __m14;
const { button, clean, el, heading, row, stack, text } = __m5;
const { signInStatus } = __m2;
const { allAccounts, failed, field, form, hint, note, picker, why } = __m16;
const { harnessOf, openPanel, readSignIn, signInAct, signInPanel, starts, subscriptionProvider } = __m17;
const MODELS_MAX = 64;
const MEMBERS_MAX = 15;

const TILES                                                                                    = {
  chatgpt: { name: "ChatGPT", line: "Sign in with your ChatGPT subscription." },
  claude: { name: "Claude", line: "Sign in with your Claude subscription." },
  openai_api: { name: "OpenAI", line: "Use an OpenAI API key." },
  anthropic_api: { name: "Anthropic", line: "Use an Anthropic API key." },
  gemini: { name: "Gemini", line: "Pay-as-you-go Google Gemini API key." },
  openrouter: { name: "OpenRouter", line: "One key for many models." },
  openai_compatible: { name: "OpenAI-compatible URL", line: "Any server that speaks the OpenAI API." },
  local: { name: "Local models (Ollama)", line: "Ollama, LM Studio or a server on this computer." },
};

let step       = { kind: "closed" };

const adding = ()          => step.kind !== "closed";

async function offers(host      )                                   {
  const read = await catalog(host);
  if (!read.ok) return null;
  return read.value.providers
    .flatMap((provider) => {
      const own = subscriptionProvider(provider.provider);
      const entry = provider.methods.find((method) => (method.method === "subscription") === own);
      return entry === undefined ? [] : [{ provider, entry }];
    });
}

const tileOf = (provider               )                                                   =>
  Object.hasOwn(TILES, provider.provider)
    ? TILES[provider.provider]
    : { name: clean(provider.name), line: "" };

async function defaultName(host      , provider               )                  {
  const read = await allAccounts(host, null);
  const taken = new Set(read.ok ? read.value.items.map((account) => account.label) : []);
  const short = (provider.name.split(" / ")[0]          ).replace(/ \(.*\)$/u, "");
  let index = 1;
  while (taken.has(`${short} ${index}`)) index += 1;
  return `${short} ${index}`;
}

function tiles(list                  )       {
  return stack(
    heading("Add an account"),
    ...list.map(({ provider }) => el(
      { kind: "card", action: { id: `add-pick:${provider.provider}` } },
      heading(tileOf(provider).name),
      hint(tileOf(provider).line),
    )),
    button("Cancel", "add-close"),
  );
}

async function entryForm(host      , offer       , at                                 )                {
  const { entry, provider } = offer;
  const local = provider.provider === "local";
  const draft = at.draft ?? {
    name: await defaultName(host, provider),
    url: entry.url_preset ?? "",
    model: "",
    keyed: false,
  };
  const inputs = ["account-name"];
  const kids         = [field("account-name", "Account name", draft.name)];
  if (entry.url !== "hidden") {
    inputs.push("account-url");
    kids.push(
      field("account-url", "Base URL", draft.url),
      hint(local ? "Ollama listens on http://127.0.0.1:11434/v1 by default." : "For example https://api.together.xyz/v1"),
    );
  }
  if (entry.key === "optional") {
    inputs.push("account-keyed");
    kids.push(el({ kind: "switch", id: "account-keyed", label: "This server needs an API key", on: draft.keyed }));
  }
  if (entry.key !== "hidden") {
    kids.push(hint("CrazyAgent asks you for the key after you choose Save. You won't see it again."));
  }
  if (entry.model !== "hidden") {
    inputs.push("account-model");
    const label = local || entry.method === "url" ? "Model" : "Default model";
    kids.push(at.found.length > 0
      ? picker("select", "account-model", label, at.found.map((model, index) => ({ value: `m${index}`, label: model })), `m${at.found.indexOf(draft.model)}`)
      : field("account-model", label, draft.model));
  }
  if (local) kids.push(row(button("Find models", "add-find", ["account-name", "account-url", "account-model"])));
  return stack(
    heading(clean(entry.label)),
    ...(entry.method === "subscription"
      ? [...kids, starts(provider.provider, inputs)]
      : [form("add-account", "Add account", "add-save", inputs, ...kids)]),
    ...note(at.error, "danger"),
    row(button("Back", "add-open"), button("Cancel", "add-close")),
  );
}

const doneWith = (account        , name        , line        )       =>
  ({ kind: "done", account, name, line, pool: { kind: "offer" } });

async function pooled(host      , at                                 )                           {
  if (at.pool.kind === "added") return [text(`Added to ${clean(at.pool.name)}.`, "success")];
  const read = await pools(host);
  if (at.pool.kind === "offer") {
    const held = read.ok ? read.value.pools.find((pool) => pool.members.includes(at.account)) : undefined;
    return held === undefined ? [row(button("Add to a pool", "add-pool-open"))]
      : [text(`Added to ${clean(held.name)}.`, "success")];
  }
  if (!read.ok) return [el({ kind: "notice", text: "Couldn't load pools.", tone: "danger" })];
  const open = read.value.pools
    .filter((pool) => pool.members.length < MEMBERS_MAX && !pool.members.includes(at.account));
  if (open.length === 0) return [hint("No pool can take this account."), row(button("New pool", "go:settings:pools"))];
  const offered = open.map((pool, index) => ({ value: `p${index}`, label: clean(pool.name) }));
  return [
    picker("select", "add-pool-choice", "Pool", offered, "p0"),
    row(button("Add to pool", "add-pool", ["add-pool-choice"])),
    ...note(at.pool.error, "danger"),
  ];
}

async function addPage(host      )                {
  if (step.kind === "signin") {
    const read = await readSignIn(host, step.panel);
    if (read?.ok === true && read.value.state === "signed_in") {
      step = doneWith(step.panel.account, step.name, "Signed in.");
    } else {
      return signInPanel(step.panel, read, [
        hint("Leaving before it's signed in removes this account."),
        row(button("Stop signing in", "add-close")),
      ]);
    }
  }
  const at = step;
  if (at.kind === "done") {
    return stack(
      heading("Account added"),
      text(clean(at.name)),
      text(at.line),
      ...await pooled(host, at),
      row(button("Done", "add-close"), button("Add another account", "add-open")),
    );
  }
  const list = await offers(host);
  if (list === null) return stack(failed("Couldn't load the kinds of account."), button("Cancel", "add-close"));
  if (at.kind === "form") {
    const offer = list.find((each) => each.provider.provider === at.provider);
    if (offer !== undefined) return entryForm(host, offer, at);
  }
  return tiles(list);
}

async function addedLine(host      , account        , method        )                  {
  if (method === "api_key") return "Key saved. CrazyAgent will check it the first time an agent uses it.";
  const checked = await check(host, account);
  if (!checked.ok) {
    const unsupported = "code" in checked.refusal && checked.refusal.code === "account_check_unsupported";
    return unsupported ? "Saved." : `Saved. ${why(checked.refusal)}`;
  }
  if (!checked.value.reachable) return "Saved. Can't reach this URL. Check the address and that the server is running.";
  if (!checked.value.accepted) return "Saved. This URL didn't accept the key. Check it and try again.";
  const count = checked.value.models.length;
  return `Connected. ${count} ${count === 1 ? "model" : "models"} found.`;
}

async function find(host      , url        )                                                                         {
  const read = await localModels(host, url);
  if (!read.ok) return { found: [], error: why(read.refusal) };
  const found = [...new Set(read.value.models.filter((model) => clean(model) === model && model !== ""))]
    .slice(0, MODELS_MAX);
  const error = found.length > 0 ? ""
    : `No models found. Pull one on the local server at ${url}, then try again.`;
  return { found, error };
}

function typedModel(at                                 , inputs        )         {
  const value = (inputs["account-model"] ?? "").trim();
  return at.found.length > 0 ? at.found[Number(value.slice(1))] ?? "" : value;
}

async function save(
  host      ,
  at                                 ,
  inputs        ,
  press        ,
)                {
  const offer = (await offers(host))?.find((each) => each.provider.provider === at.provider);
  if (offer === undefined) return;
  const { entry, provider } = offer;
  const name = (inputs["account-name"] ?? "").trim();
  const url = (inputs["account-url"] ?? "").trim();
  const model = typedModel(at, inputs);
  const keyed = entry.key === "required" || (entry.key === "optional" && inputs["account-keyed"] === "true");
  const draft = { name, url, model, keyed };
  const refuse = (error        )       => {
    step = { ...at, draft, error };
  };
  if (name === "" || [...name].length > 60 || /\p{Cc}/u.test(name)) {
    return refuse("Use an account name of up to 60 characters on one line.");
  }
  if (entry.url === "required" && url === "") {
    return refuse("Enter a full URL that starts with https://, or http://127.0.0.1 for this computer.");
  }
  if (entry.model === "required" && model === "") return refuse("Choose a model.");
  if (/\s/u.test(model)) return refuse("Use a model name without spaces.");
  const added = await add(host, {
    provider: provider.provider,
    method: entry.method,
    name,
    url: entry.url === "hidden" || url === "" ? null : url,
    model: entry.model === "hidden" || model === "" ? null : model,
    with_key: keyed,
  });
  if (!added.ok) return refuse(why(added.refusal));
  if (entry.method === "subscription") {
    const panel = await signInAct(host, openPanel(added.value, provider.provider), press, inputs);
    step = { kind: "signin", name, panel };
    return;
  }
  step = doneWith(added.value, name, await addedLine(host, added.value, entry.method));
}

async function abandon(host      , panel       )                  {
  const harness = harnessOf(panel.provider);
  if (panel.started) {
    const read = await signInStatus(host, harness, panel.account);
    if (read.ok && read.value.state === "signed_in") return "";
    await signInAct(host, panel, "signin-cancel", {});
  }
  const removed = await remove(host, panel.account);
  return removed.ok ? "" : why(removed.refusal);
}

async function onSignIn(host      , at                                   , id        , inputs        )                {
  step = { ...at, panel: await signInAct(host, at.panel, id, inputs) };
}

async function toPool(host      , at                                 , inputs        )                {
  const refuse = (error        )       => {
    step = { ...at, pool: { kind: "picking", error } };
  };
  const read = await pools(host);
  if (!read.ok) return refuse(why(read.refusal));
  const open = read.value.pools
    .filter((pool) => pool.members.length < MEMBERS_MAX && !pool.members.includes(at.account));
  const picked = open[Number((inputs["add-pool-choice"] ?? "").slice(1))];
  if (picked === undefined) return refuse("Choose a pool.");
  const saved = await savePool(host, { ...picked, members: [...picked.members, at.account] });
  if (!saved.ok) return refuse(why(saved.refusal));
  step = { ...at, pool: { kind: "added", name: picked.name } };
}

async function addAct(host      , id        , inputs        )                {
  const at = step;
  if (at.kind === "signin") {
    if (id === "add-close") {
      await abandon(host, at.panel);
      step = { kind: "closed" };
    } else await onSignIn(host, at, id, inputs);
    return;
  }
  if (id === "add-open") step = { kind: "tiles" };
  else if (id === "add-close") step = { kind: "closed" };
  else if (id.startsWith("add-pick:")) {
    step = { kind: "form", provider: id.slice("add-pick:".length), draft: null, found: [], error: "" };
  } else if (at.kind === "done") {
    if (id === "add-pool-open") step = { ...at, pool: { kind: "picking", error: "" } };
    else if (id === "add-pool") await toPool(host, at, inputs);
  } else if (at.kind !== "form") return;
  else if (["add-save", "signin-start", "signin-browser"].includes(id)) await save(host, at, inputs, id);
  else if (id === "add-find") {
    const url = (inputs["account-url"] ?? "").trim();
    const draft = {
      name: inputs["account-name"] ?? "", url, model: typedModel(at, inputs), keyed: false,
    };
    step = { ...at, draft, ...await find(host, url) };
  }
}
return { adding, addPage, addAct };
})();

const __m19 = (() => {
const TICK = "clock.Tick";
return { TICK };
})();

const __m20 = (() => {
const { install, installMany, queued, settings } = __m6;
const { actionable, button, clean, el, heading, row, text } = __m5;
const { job, jobLines, refusalWords } = __m8;
const { ask, failedWords, follow, keepDrawing, stallLines } = __m9;
async function harnessesDone(host      , listed                       )                   {
  const waiting = await queued(host);
  let landed = false;
  let unsettled = false;
  for (const one of listed.filter((each) => actionable(each.id))) {
    const present = one.path !== null;
    const found = follow(one.id, await job(host, one.id, waiting.ok ? waiting.value : []), present);
    if (present) landed ||= found.ended?.ok === true;
    else unsettled ||= found.state !== "idle" || found.ended?.ok === false;
  }
  return landed && !unsettled;
}

async function harnessStep(host      , listed                       )                  {
  const rules = await settings(host);
  const waiting = await queued(host);
  const offered = rules.ok && waiting.ok && rules.value.install === "on";
  const picks           = [];
  const cards         = [];
  const busy           = [];
  for (const one of listed.filter((each) => actionable(each.id))) {
    const present = one.path !== null;
    const found = follow(one.id, await job(host, one.id, waiting.ok ? waiting.value : []), present);
    const offer = offered && !present && found.state === "idle";
    const failed = !present && found.state === "idle" && found.ended?.ok === false;
    if (!present && found.state !== "idle") {
      keepDrawing();
      busy.push(clean(one.name));
    }
    if (offer && !failed) picks.push(one.id);
    cards.push(el(
      { kind: "card", action: null },
      row(heading(clean(one.name)), el({
        kind: "status_chip", text: present ? "Installed" : "Not installed", tone: present ? "success" : "muted",
      })),
      ...(!present && found.state !== "idle" ? jobLines(found) : []),
      ...(failed ? [text(failedWords(clean(one.name), found.ended?.code ?? null), "danger")] : []),
      ...(offer && failed ? [button(`Try again: ${clean(one.name)}`, `install:${one.id}`)] : []),
      ...(offer && !failed ? [el({ kind: "switch", id: `pick-${one.id}`, label: `Install ${clean(one.name)}`, on: true })] : []),
    ));
  }
  if (!offered) keepDrawing();
  return [
    ...stallLines(busy, ", and it carries on if you skip this step"),
    ...cards,
    ...(offered ? [] : [text("Install one yourself. This step moves on when CrazyAgent finds it.", "muted")]),
    ...(picks.length === 0 ? [] : [button("Install picked harnesses", "install-picked", picks.map((id) => `pick-${id}`))]),
  ];
}

async function installHarnesses(host      , id        , inputs                                     )                  {
  const picked = id === "install-picked"
    ? Object.keys(inputs).filter((key) => key.startsWith("pick-") && inputs[key] === "true").map((key) => key.slice("pick-".length))
    : [id.slice("install:".length)];
  if (picked.length === 0) return "Pick a harness to install.";
  const accepted = await ask(host, picked);
  const done = picked.length === 1 ? await install(host, picked[0] ) : await installMany(host, picked);
  if (!done.ok) return refusalWords(done.refusal);
  picked.forEach(accepted);
  return "";
}
return { harnessesDone, harnessStep, installHarnesses };
})();

const __m21 = (() => {
const { accounts } = __m14;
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
  picked = false,
  profiled                 = null,
)           {
  const signedIn = owned === null ? null : owned.some((account) => account.signed_in);
  const done                                 = {
    profile: profiled,
    tools: tools === null ? null : !tools.some((one) => one.installable && one.path === null),
    harnesses: harnesses === null
      ? null
      : harnesses.every((one) => one.path !== null) || picked,
    accounts: signedIn,
  };
  const over = harnesses === null || (signedIn !== false && harnesses.some((one) => one.path !== null));
  const order                    = ["profile", "tools", "harnesses", "accounts"];
  const current = over ? undefined : order.find((step) => done[step] === false && !skipped.includes(step));
  return { done, current: current ?? null };
}
return { firstAccounts, firstRun };
})();

const { profile } = __m1;
const { list } = __m2;
const { home } = __m3;
const { skip, skipped, status } = __m4;
const { button, clean, el, heading, reply, row, stack, text } = __m5;
const { forgetInstalls, held, installing, installTool, recall, toolSection } = __m9;
const { form, save: saveProfile } = __m12;
const { chooseFolder } = __m13;
const { addAct, adding, addPage } = __m18;
const { forgetWait, waitsOnSignIn } = __m17;
const { TICK } = __m19;
const { harnessesDone, harnessStep, installHarnesses } = __m20;
const { firstAccounts, firstRun } = __m21;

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
    id: "profile", label: "Profile", title: "Tell CrazyAgent about you",
    intro: "You can change it later in Settings, Profile.",
  },
  {
    id: "tools", label: "Tools", title: "Set up tools",
    intro: "CrazyAgent installs uv, Node.js, graphify, headroom and context-mode when they're missing, at pinned versions it checks before running.",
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

function folderStep()              {
  return reply(stack(
    heading("Choose your projects folder"),
    text("Start here. CrazyAgent keeps each project in its own folder inside the one you choose.", "muted"),
    ...(note === "" ? [] : [text(clean(note), "warning")]),
    button("Choose folder", "folder"),
  ), KINDS);
}

async function render(host      , input             )                       {
  recall(input.keep);
  forgetInstalls();
  const folder = await home(host);
  const listed = await list(host);
  const owned = await firstAccounts(host);
  const tools = await status(host);
  const left = await skipped(host);
  const about = await profile(host);
  const choosing = folder.ok && !folder.value.set ? folderStep() : null;
  if (!listed.ok) return choosing ?? reply(stack(), KINDS);
  const present = listed.value.filter((one) => one.path !== null).length;
  const { done, current: at } = firstRun(
    listed.value,
    owned,
    tools.ok ? tools.value : null,
    left.ok ? left.value : [],
    present > 0 && present < listed.value.length && await harnessesDone(host, listed.value),
    about.ok ? about.value.name !== "" : null,
  );
  if (choosing !== null && at !== "profile") return choosing;
  const shown = STEPS.filter((step) => done[step.id] !== null);
  const current = shown.find((step) => step.id === at);
  if (current === undefined) return reply(stack(), KINDS, { keep: "" });
  forgetWait();
  const body                  = current.id === "profile"
    ? await form(host, "Save and continue") ?? []
    : current.id === "tools"
    ? [await toolSection(host, ", and it carries on if you skip this step")]
    : current.id === "harnesses"
      ? await harnessStep(host, listed.value)
      : adding() ? [await addPage(host)] : [];
  if (current.id === "accounts" && adding() && !waitsOnSignIn()) {
    const after = await firstAccounts(host);
    if (after?.some((account) => account.signed_in) === true) return reply(stack(), KINDS, { keep: "" });
  }
  const offer = current.id === "accounts" && !adding() ? [button("Add account", "add-open", [], { look: "primary", icon: "plus" })] : [];
  return reply(stack(
    row(...shown.map((step) => el({
      kind: "status_chip",
      text: `${step.label}${done[step.id] === true ? ": done" : ""}`,
      tone: step.id === current.id ? "accent" : done[step.id] === true ? "success" : "normal",
    })), text(`Step ${shown.indexOf(current) + 1} of ${shown.length}`, "muted")),
    heading(current.title),
    text(current.intro, "muted"),
    ...(note === "" ? [] : [text(clean(note), "warning")]),
    ...body,
    row(...offer, button("Skip for now", `skip:${current.id}`, [], { look: "quiet" })),
  ), waitsOnSignIn() || installing() ? [...KINDS, TICK] : KINDS, { keep: held() });
}

async function act(host      , action                                                                                )                {
  note = "";
  if (action.id.startsWith("add-") || action.id.startsWith("signin-")) {
    await addAct(host, action.id, action.inputs ?? {});
  } else if (action.id.startsWith("skip:")) {
    if (adding()) await addAct(host, "add-close", {});
    const step = STEPS.find((each) => `skip:${each.id}` === action.id);
    if (step !== undefined) {
      const kept = await skip(host, step.id);
      if (!kept.ok) note = "Couldn't skip this step. Try again.";
    }
  } else if (action.id === "profile:save") await saveProfile(host, action.inputs ?? {});
  else if (action.id === "folder") note = (await chooseFolder(host))?.text ?? "";
  else if (action.id.startsWith("tool:")) note = await installTool(host, action.id.slice("tool:".length));
  else if (action.id.startsWith("install")) note = await installHarnesses(host, action.id, action.inputs ?? {});
}

export { render, act };
