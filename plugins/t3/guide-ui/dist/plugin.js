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
return { encodeOverviewTab, decodeOverviewTab, encodeOverview, decodeOverview, encodeRoadmapStatus, decodeRoadmapStatus, encodeRoadmap, decodeRoadmap, encodeCommandList, decodeCommandList, LIST, list, CARDS, cards, FOUND, found, HOME, home, SETUP, setup, SAVE_SETUP, saveSetup, ADOPT, adopt, REMOVE, remove, MOVE_PROJECT, moveProject, END_MOVE, endMove, MOVE_HOME, moveHome, ROADMAP, roadmap, ROADMAP_ACCEPT, roadmapAccept, ROADMAP_REJECT, roadmapReject, ROADMAP_STATUS, roadmapStatus, ROADMAP_STATUS_REFRESH, roadmapStatusRefresh, OVERVIEW_REFRESH, overviewRefresh, OVERVIEW, overview, COMMANDS, commands, OVERVIEW_SAVE, overviewSave, OVERVIEW_ACCEPT, overviewAccept, OVERVIEW_REJECT, overviewReject, SAVE_REFRESH, saveRefresh, PROJECTS_EVENT_KINDS, decodeProjectsEvent };
})();

const __m2 = (() => {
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

const __m3 = (() => {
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

const __m4 = (() => {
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
return { el, stack, row, list, listRow, icon, heading, text, button, clean, actionable, reply };
})();

const __m5 = (() => {
const { actionable, button, el, heading, list, listRow, row, stack, text } = __m4;
const TICKED                    = [
  {
    tick: "project", icon: "folder-plus", title: "Create a project", tab: null, action: "",
    body: "A project is a folder the agents work in. Start a new one, add a folder or clone from GitHub.",
  },
  {
    tick: "agent", icon: "bot", title: "Start an agent", tab: "agents", action: "Open agents",
    body: "An agent works in its own copy of the project. The project's Agents page shows who works on what.",
  },
  {
    tick: "question", icon: "inbox", title: "Answer a question", tab: "questions", action: "Open questions",
    body: "Agents ask when they need your call. Your answer goes back to the agent that asked.",
  },
  {
    tick: "accepted", icon: "git-branch", title: "Accept a change set", tab: "changes", action: "Open changes",
    body: "Finished work waits as a change set you review. Accept it to land the work on the project's branch.",
  },
];

const MORE                  = [
  {
    icon: "square-terminal", title: "Open a terminal", tab: "terminals", action: "Open terminals",
    body: "Each agent runs in a terminal you can open and watch live. Type in it when an agent waits for you.",
  },
  {
    icon: "folder-open", title: "Add context", tab: "context", action: "Open context",
    body: "Context is what you give a project's agents to read, such as notes, files and links.",
  },
  {
    icon: "trending-up", title: "Read your metrics", tab: "metrics", action: "Open metrics",
    body: "Metrics shows what your agents did with their time and accounts. Use it to see what works.",
  },
];

function line(step      , project               , done         )       {
  const open = !done && step.tab !== null && project !== null && actionable(project);
  return listRow(
    done ? "circle-check" : step.icon,
    row(heading(step.title), ...(done ? [el({ kind: "status_chip", text: "Done", tone: "success" })] : [])),
    text(step.body, "muted"),
    ...(open ? [button(step.action, `go:project:${step.tab}:${project}`)] : []),
  );
}

function progress(guide       )                                                    {
  return { done: TICKED.filter((step) => guide[step.tick]).length, total: TICKED.length };
}

function card(guide       , project               )       {
  const { done, total } = progress(guide);
  return stack(
    heading("Learn CrazyAgent"),
    text(`${done} of ${total} done`, "muted"),
    list(...TICKED.map((step) => line(step, project, guide[step.tick]))),
    heading("More to look at"),
    list(...MORE.map((step) => line(step, project, false))),
    row(button("Hide guide", "guide:hide")),
  );
}
return { progress, card };
})();

const { list } = __m1;
const { guide } = __m2;
const { hideGuide } = __m3;
const { clean, reply, stack, text } = __m4;
const { card, progress } = __m5;

const KINDS = ["projects.ProjectsChanged"];

let note = "";

async function render(host      , _input             )                       {
  const read = await guide(host);
  if (!read.ok || read.value.hidden) return reply(stack(), KINDS);
  const { done, total } = progress(read.value);
  if (done === total) return reply(stack(), KINDS);
  const listed = await list(host, null, 1);
  const project = listed.ok ? listed.value.items[0]?.id ?? null : null;
  const drawn = card(read.value, project);
  return reply(note === "" ? drawn : stack(text(clean(note), "warning"), drawn), KINDS);
}

async function act(host      , action                         )                {
  note = "";
  if (action.id !== "guide:hide") return;
  const saved = await hideGuide(host, true);
  if (!saved.ok) note = "Couldn't hide the guide. Try again.";
}

export { render, act };
