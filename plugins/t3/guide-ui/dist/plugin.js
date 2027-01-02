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

const __m5 = (() => {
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

const __m6 = (() => {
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

const __m7 = (() => {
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

const __m8 = (() => {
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

const __m9 = (() => {
const { createRepository, repository } = __m5;
const { button, clean, heading, row, text } = __m4;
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

const __m10 = (() => {
const { accounts } = __m7;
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

const __m11 = (() => {
const { list } = __m1;
const { button, clean, el, heading, row, text } = __m4;
const NAME_PAGE = 32;
const NAME_PAGES = 16;
const HIDDEN = /(?![\n\t])[\p{Cc}\p{Cf}]/gu;

const PLATFORMS                                                                         = [
  { value: "website", label: "Website" },
  { value: "mobile_app", label: "Mobile app" },
  { value: "desktop_app", label: "Desktop app" },
  { value: "cli", label: "CLI" },
  { value: "api_backend", label: "API or backend" },
  { value: "other", label: "Other" },
];

const LEFT_RUNNING                                   = {
  projects_terminals_unended: "A program started in one of this project's terminals may still be running, so the project stays as it is. If CrazyAgent can tell which one, the project's Activity names it: quit it, then try again. If none is named, try again in a moment. If this stays, restart this computer.",
  projects_editor_unended: "This project's editor was stopped, but a program it started may still be running, so the project stays as it is. If CrazyAgent can tell which one, the project's Activity names it: quit it, then try again. If none is named, try again in a moment. If this stays, restart this computer.",
};

async function projectName(host      , project        )                         {
  let after                = null;
  for (let page = 0; page < NAME_PAGES; page += 1) {
    const listed = await list(host, after, NAME_PAGE);
    if (!listed.ok) return null;
    const found = listed.value.items.find((item) => item.id === project);
    if (found !== undefined) return found.name;
    const last = listed.value.items.at(-1);
    if (!listed.value.more || last === undefined) return null;
    after = last.id;
  }
  return null;
}

function prose(value        )         {
  return value.replace(/\r\n?/gu, "\n").replace(HIDDEN, " ");
}

const HIDDEN_SAVE_REFUSALS                                      = {
  hidden_path_profile_refused: "The sandbox couldn't load the rules for these hidden folders, so nothing was saved. Hide fewer folders, or ones with shorter paths.",
  hidden_path_profile_unchecked: "CrazyAgent couldn't try these hidden folders in the sandbox, so nothing was saved. Try again.",
};

function codeOf(refusal         )         {
  return refusal.kind === "rejected" || refusal.kind === "failed" ? refusal.code : refusal.kind;
}

function unread(what        , refusal         )         {
  return [el({ kind: "load_error", text: `Couldn't load ${what}. (${clean(codeOf(refusal))})` }), button("Try again", "retry")];
}

const titled = (name        , saved         )       =>
  (saved ? row(heading(name), text("Saved", "success")) : heading(name));

const option = (label        , means        , on         , id        )       =>
  el(
    { kind: "card", action: { id, inputs: [] } },
    row(text(label), ...(on ? [el({ kind: "status_chip", text: "Selected", tone: "normal" })] : [])),
    ...(means === "" ? [] : [text(means, "muted")]),
  );

const declined = (code        )          => code === "owner_declined";

function utf8(value        )             {
  const encoded = encodeURIComponent(value.replace(/\p{Surrogate}/gu, String.fromCharCode(0xfffd)));
  const bytes           = [];
  for (let at = 0; at < encoded.length; at += 1) {
    if (encoded[at] === "%") {
      bytes.push(Number.parseInt(encoded.slice(at + 1, at + 3), 16));
      at += 2;
    } else {
      bytes.push(encoded.charCodeAt(at));
    }
  }
  return Uint8Array.from(bytes);
}

function fromUtf8(bytes            )         {
  return decodeURIComponent(Array.from(bytes, (byte) => `%${byte.toString(16).padStart(2, "0")}`).join(""));
}
return { PLATFORMS, LEFT_RUNNING, projectName, prose, HIDDEN_SAVE_REFUSALS, codeOf, unread, titled, option, declined, utf8, fromUtf8 };
})();

const __m12 = (() => {
const { pools, savePool } = __m7;
const { actionable, button, clean, el, heading, stack, text } = __m4;
const { codeOf } = __m11;
const NONE = ":none";

async function poolSection(host      , project        )                {
  const listed = await pools(host);
  if (!listed.ok) {
    return stack(heading("Account pool"), el({ kind: "load_error", text: `Couldn't load your pools. (${clean(codeOf(listed.refusal))})` }), button("Try again", "retry"));
  }
  const offered = listed.value.pools.filter((pool) => actionable(pool.id));
  if (offered.length === 0) {
    return stack(
      heading("Account pool"),
      el({ kind: "empty", text: "No pools yet" }),
      text("Agents can't start without one.", "muted"),
      button("Open pools", "go:settings:pools"),
    );
  }
  const choices = [{ value: NONE, label: "No pool" }, ...offered.map((pool) => ({ value: pool.id, label: clean(pool.name) }))];
  const held = offered.find((pool) => pool.projects.includes(project));
  return stack(
    heading("Account pool"),
    ...(held === undefined ? [text("No pool. Agents in this project can't start until you pick one.", "muted")] : []),
    el({ kind: "select", id: "project-pool", label: "Pool", choices, selected: held === undefined ? 0 : offered.indexOf(held) + 1 }),
    button("Save pool", "save-pool", ["project-pool"]),
  );
}

async function assignPool(host      , project        , chosen               )                           {
  const listed = await pools(host);
  if (!listed.ok) return listed;
  const left = listed.value.pools.filter((pool) => pool.id !== chosen && pool.projects.includes(project));
  const joined = listed.value.pools.filter((pool) => pool.id === chosen && !pool.projects.includes(project));
  let last                  = listed;
  for (const pool of left) {
    last = await savePool(host, { ...pool, projects: pool.projects.filter((each) => each !== project) });
    if (!last.ok) return last;
  }
  for (const pool of joined) {
    last = await savePool(host, { ...pool, projects: [...pool.projects, project] });
    if (!last.ok) return last;
  }
  return last;
}

async function savePoolChoice(host      , project        , inputs                                    )                  {
  const chosen = inputs["project-pool"];
  if (chosen === undefined) return "";
  const saved = await assignPool(host, project, chosen === NONE ? null : chosen);
  return saved.ok ? "" : `The pool wasn't saved (${clean(codeOf(saved.refusal))}). Try again.`;
}
return { poolSection, assignPool, savePoolChoice };
})();

const __m13 = (() => {
const { finished, list: agentList, open, repository, start } = __m5;
const { list: harnessList } = __m6;
const { pools } = __m7;
const { adopt, saveSetup } = __m1;
const { list: questionList } = __m8;
const { guide } = __m2;
const { gitStep, makeCommit } = __m9;
const { actionable, button, clean, el, heading, list: rows, listRow, row, stack, text } = __m4;
const { firstAccounts } = __m10;
const { assignPool } = __m12;
const NAME = "CrazyAgent demo";

const GOAL = "You are in the project CrazyAgent made for its demo, a web page that says which plant on a windowsill needs water next. It has index.html, style.css, app.js and test/app.test.js. Give the page a second, dark set of colors and a button in its header that changes between the two. The page keeps the choice for the next visit. Write a test for it in the test folder and make sure node --test still passes. Stay with plain HTML, CSS and JavaScript, and install or download nothing. Ask me whether the page should open light or dark the first time, and build it to open light while you wait for my answer.";

const SETUP = {
  about: "A web page that says which plant on a windowsill needs water next, made for the CrazyAgent demo.",
  tech_stack: ["HTML", "CSS", "JavaScript"],
  platforms: ["website"         ],
  research: [],
};

const PROVIDER_HARNESS                                   = { claude: "claude-code", chatgpt: "codex" };
const HARNESSES = ["claude-code", "codex"];
const NONE = "none";

const SENTENCES                                   = {
  home_folder_exists: "Your projects folder already holds a project or folder named CrazyAgent demo. Rename or move it, then try again.",
  home_folder_failed: "CrazyAgent couldn't write the demo's files into your projects folder. Check that it can be written to, then try again.",
  projects_home_unset: "Choose your projects folder first, in Settings, Projects folder.",
  home_move_in_progress: "An earlier move of your projects folder stopped part way. Finish or undo it in Settings, Projects folder.",
  agents_project_no_pool: "The pool you picked wasn't given to the demo. Pick it again and create the demo.",
  agents_harness_unserved: "No harness on this computer can run the demo's agent. Add one in Settings, Harnesses.",
  agents_harness_unavailable: "No harness on this computer can run the demo's agent. Add one in Settings, Harnesses.",
};

const CLOSED       = { step: "closed", made: false, project: null, note: "" };

let flow       = CLOSED;

async function demoProject(host      )                         {
  const read = await guide(host);
  const found = read.ok ? read.value.demo : null;
  return found !== null && actionable(found) ? found : null;
}

const note = ()         => (flow.note === "" ? [] : [text(clean(flow.note), "warning")]);

function form(offered                        )       {
  const head = [
    heading("Try the demo"),
    text("The demo is a real run. Its agent spends the limits of the pool you pick, like any project, and any account in that pool may be used, since a pool moves to its next account when one runs out."),
    text("CrazyAgent makes a project named CrazyAgent demo in your projects folder. It has no remote, so nothing is pushed.", "muted"),
    ...note(),
  ];
  const cancel = button("Cancel", "demo:cancel", [], { look: "quiet" });
  if (offered === null) return stack(...head, text("Couldn't read your pools.", "warning"), row(cancel));
  if (offered.length === 0) {
    return stack(...head, text("You have no pool yet. Create one with an account that is ready for agents, then come back."),
      row(button("Create a pool", "go:settings:pools"), cancel));
  }
  return stack(
    ...head,
    el({ kind: "select", id: "demo-pool", label: "Pool the demo runs on",
      choices: [{ value: NONE, label: "Pick a pool" }, ...offered.map((pool) => ({ value: pool.id, label: clean(pool.name) }))], selected: 0 }),
    row(button("Create the demo", "demo:create", ["demo-pool"], { look: "primary" }), cancel),
  );
}

const card = (...kids                 )       => el({ kind: "card", action: null }, stack(...kids));

async function agentsOf(host      , project        )                                                                {
  const [live, ended] = [await agentList(host, project, 0), await finished(host, project, 0)];
  return {
    running: live.ok && live.value.items.some((agent) => agent.state === "running"),
    any: !live.ok || !ended.ok || live.value.items.length + ended.value.items.length > 0,
  };
}

async function offer(host      )                {
  if (flow.step === "form") {
    const read = await pools(host);
    return card(form(read.ok ? read.value.pools.filter((pool) => actionable(pool.id)) : null));
  }
  const project = await demoProject(host);
  const agents = project === null ? null : await agentsOf(host, project);
  if (project !== null && agents !== null && (flow.step === "started" || agents.any)) {
    const words = agents.running ? "The demo's agent is running." : "Your demo project is ready.";
    return card(heading("Try the demo"), text(`${words} Open it to follow the guide.`, "muted"),
      row(button("Open the demo", `go:project:agents:${project}`)));
  }
  return card(
    heading("Try the demo"),
    text("Watch the whole loop on a small web page: an agent works, asks you a question, and you accept its change set. It runs for real on a pool you pick.", "muted"),
    row(button("Try the demo", "demo:open")),
  );
}

function refused(refusal         , what        )         {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  if (code === "owner_declined") return "";
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code]  : `${what} (${code})`;
}

async function harnesses(host      , pool        )                             {
  const [listed, grouped, owned] = [await harnessList(host), await pools(host), await firstAccounts(host)];
  const installed = listed.ok ? listed.value.filter((one) => one.path !== null).map((one) => one.id) : [];
  const members = grouped.ok ? grouped.value.pools.find((each) => each.id === pool)?.members ?? [] : [];
  const served = (owned ?? []).filter((account) => members.includes(account.id)).map((account) => PROVIDER_HARNESS[account.provider]);
  const usable = HARNESSES.filter((harness) => installed.length === 0 || installed.includes(harness));
  return [...usable.filter((harness) => served.includes(harness)), ...usable.filter((harness) => !served.includes(harness))];
}

async function startAgent(host      , project        , pool        , desktop         )                                  {
  let last                         = null;
  for (const harness of await harnesses(host, pool)) {
    last = await (desktop ? open : start)(host, project, harness, GOAL);
    if (last.ok || !("code" in last.refusal) || !last.refusal.code.startsWith("agents_harness_")) return last;
  }
  return last;
}

async function create(host      , pool        , desktop         )                {
  let at       = { ...flow, note: "" };
  const stop = (why        )       => ({ ...at, step: "form", note: why });
  if (!at.made && await demoProject(host) === null) {
    const folder = await host.call("owner.new_demo_folder", {});
    if (!("ok" in folder)) return stop(refused(folder.refused, "Couldn't make the demo's folder."));
    at = { ...at, made: true };
  }
  const added = await adopt(host, NAME);
  if (!added.ok) return stop(refused(added.refusal, "Couldn't add the demo project."));
  const project = added.value.id;
  if (await demoProject(host) !== project) return stop(SENTENCES["home_folder_exists"] );
  at = { ...at, project };
  const pooled = await assignPool(host, project, pool);
  if (!pooled.ok) return stop(refused(pooled.refusal, "Couldn't give the demo its pool."));
  const saved = await saveSetup(host, project, { ...SETUP, pool });
  if (!saved.ok) return stop(refused(saved.refusal, "Couldn't save the demo's setup."));
  await gitStep(host, project, "demo:commit");
  const unmade = await makeCommit(host, project);
  if (unmade !== null) return stop(refused(unmade, "Couldn't make the demo's first commit."));
  const ready = await repository(host, project);
  if (!ready.ok) return stop(refused(ready.refusal, "Couldn't read the demo's repository."));
  if (ready.value.state !== "ready") return stop("The demo has no first commit yet. Create the demo again to make it.");
  const started = await startAgent(host, project, pool, desktop);
  if (started === null) return stop(SENTENCES["agents_harness_unavailable"] );
  if (!started.ok) return stop(refused(started.refusal, "Couldn't start the demo's agent."));
  return { ...at, step: "started" };
}

async function demoAct(host      , id        , inputs                                  , desktop         )                {
  if (id === "demo:open") flow = { ...CLOSED, step: "form" };
  else if (id === "demo:cancel") flow = CLOSED;
  else if (id === "demo:create" && flow.step === "form") {
    const pool = inputs["demo-pool"] ?? NONE;
    if (pool !== NONE) flow = await create(host, pool, desktop);
  }
}

async function ticks(host      , project        )                              {
  const [live, ended, asked] = [await agentList(host, project, 0), await finished(host, project, 0), await questionList(host, project, null)];
  const agents = [...(live.ok ? live.value.items : []), ...(ended.ok ? ended.value.items : [])];
  const answered = asked.ok && asked.value.items.some((one) => one.status === "answered" || one.status === "answered_in_terminal");
  return [agents.length > 0, answered, agents.some((agent) => agent.state === "accepted"), false];
}

async function guidePage(host      , project        )                {
  if (await demoProject(host) !== project) return stack();
  const done = await ticks(host, project);
  const steps = [
    { title: "Watch the agent work", body: "The agent works in its own copy of the project. Agents shows what it does.", action: null, to: "" },
    { title: "Answer the question", body: "The agent asks which theme the page starts in. Answer it on Questions.", action: "Open questions", to: "questions" },
    { title: "Accept the change set", body: "The agent's work lands as one change set. Review it on Changes and accept it.", action: "Open changes", to: "changes" },
    { title: "Delete the demo", body: "When you are done, open Remove project in Settings and move the folder to the Trash.", action: "Open Remove project", to: "settings-remove" },
  ];
  return card(
    heading("Demo guide"),
    rows(...steps.map((step, at) => listRow(
      done[at] === true ? "circle-check" : "circle-dashed",
      row(heading(step.title), ...(done[at] === true ? [el({ kind: "status_chip", text: "Done", tone: "success" })] : [])),
      text(step.body, "muted"),
      ...(step.action === null ? [] : [button(step.action, `go:project:${step.to}:${project}`)]),
    ))),
  );
}
return { NAME, GOAL, demoProject, offer, demoAct, guidePage };
})();

const __m14 = (() => {
const { actionable, button, el, heading, list, listRow, row, stack, text } = __m4;
const TICKED                    = [
  {
    tick: "project", icon: "folder-plus", title: "Create a project", tab: null, action: "",
    body: "A project is a folder the agents work in. Start a new one, add a folder or clone from GitHub.",
  },
  {
    tick: "agent", icon: "bot", title: "Start an agent", tab: "agents", action: "Open agents",
    body: "An agent works in its own copy of the project. A file there that is a hard link, as pnpm makes them, changes everywhere it is linked. The project's Agents page shows who works on what.",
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
    ...(open ? [button(step.action, step.tab === "metrics" ? "go:metrics" : `go:project:${step.tab}:${project}`)] : []),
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
const { demoAct, guidePage, offer } = __m13;
const { card, progress } = __m14;

const KINDS = ["projects.ProjectsChanged"];
const OFFER_KINDS = ["projects.ProjectsChanged", "model.ModelChanged", "agent_desk.AgentsChanged"];
const DEMO_KINDS = ["agent_desk.AgentsChanged", "questions.QuestionSettled"];

let note = "";
let desktop = true;

async function render(host      , input             )                       {
  desktop = input.client === "desktop";
  if (input.page === "offer") return reply(await offer(host), OFFER_KINDS);
  if (input.page === "demo") {
    return reply(input.target?.kind === "project" ? await guidePage(host, input.target.id) : stack(), DEMO_KINDS);
  }
  const read = await guide(host);
  if (!read.ok || read.value.hidden) return reply(stack(), KINDS);
  const { done, total } = progress(read.value);
  if (done === total) return reply(stack(), KINDS);
  const listed = await list(host, null, 1);
  const project = listed.ok ? listed.value.items[0]?.id ?? null : null;
  const drawn = card(read.value, project);
  return reply(note === "" ? drawn : stack(text(clean(note), "warning"), drawn), KINDS);
}

async function act(host      , action                                                                                )                {
  note = "";
  if (action.id.startsWith("demo:")) await demoAct(host, action.id, action.inputs ?? {}, desktop);
  if (action.id !== "guide:hide") return;
  const saved = await hideGuide(host, true);
  if (!saved.ok) note = "Couldn't hide the guide. Try again.";
}

export { render, act };
