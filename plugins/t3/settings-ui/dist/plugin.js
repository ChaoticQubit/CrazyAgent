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
const { call } = __m1;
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
const { button, clean, el, heading, stack, text } = __m0;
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

const __m5 = (() => {
const { plugins } = __m2;
const { switchPlugin } = __m3;
const { actionable, button, clean, el, heading, list, listRow, row, stack, text } = __m0;
const { codeOf, failed, noted, top, unread } = __m4;
const UNANSWERED                    = ["owner_declined", "confirm_refused"];
const REFUSALS = { app_plugin_essential: "The app needs this one, so it stays on." };

let note       = null;

const named = (one           )         => clean(one.name);

const allowed = (one           )         => [
  ...(one.used_by.length > 0 ? [text(clean(`Used by ${one.used_by.join(", ")}.`), "muted")] : []),
  ...(one.permissions.length > 0
    ? [el({ kind: "fold", title: "What it may do", open: false },
        stack(...one.permissions.map((each) => text(clean(each.words), "muted"))))]
    : []),
];

function switchable(one           )       {
  const on = one.state === "on";
  const press = `plugins:${on ? "off" : "on"}:${one.id}`;
  return listRow(null,
    row(text(named(one)), el({ kind: "status_chip", text: on ? "On" : "Off", tone: on ? "success" : "muted" })),
    ...(actionable(one.id) ? [button(on ? "Turn off" : "Turn on", press)] : []),
    ...allowed(one));
}

const needed = (one           )       => listRow(null, text(named(one)), ...allowed(one));

const card = (title        , line        , rows                 )         =>
  rows.length === 0 ? []
    : [el({ kind: "card", action: null }, stack(heading(title), text(line, "muted"), list(...rows)))];

async function draw(host      )                {
  const title = top("App plugins", "The parts CrazyAgent is made of.");
  const read = await plugins(host, null);
  if (!read.ok) return stack(title, unread("Couldn't load the app's plugins."));
  const all = [...read.value.plugins].sort((left, right) => left.name.localeCompare(right.name));
  return stack(
    title,
    ...noted(note),
    ...card("Yours to switch", "Off, its page or work stops until you turn it on again.",
      all.filter((one) => !one.essential).map(switchable)),
    ...card("Always on", "These stay on.", all.filter((one) => one.essential).map(needed)),
  );
}

async function change(host      , id        )                {
  const [, way, plugin] = id.split(":");
  const read = await plugins(host, null);
  const found = read.ok ? read.value.plugins.find((one) => one.id === plugin) : undefined;
  if (found === undefined || (way !== "on" && way !== "off")) return;
  const saved = await switchPlugin(host, found.id, way === "on", false);
  if (saved.ok) note = { tone: "success", text: `${named(found)} is ${way}.` };
  else if (!UNANSWERED.includes(codeOf(saved.refusal))) {
    note = failed(`Couldn't turn ${named(found)} ${way}.`, saved.refusal, REFUSALS);
  }
}

function forget()       {
  note = null;
}
return { draw, change, forget };
})();

const __m6 = (() => {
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

const __m7 = (() => {
const { home } = __m6;
const { button, clean, list, listRow, row, stack, text } = __m0;
const { codeOf, failed, noted, top, unread } = __m4;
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

const __m8 = (() => {
const { notify } = __m2;
const { saveNotify } = __m3;
const { el, list, listRow, stack, text } = __m0;
const { noted, top, unread } = __m4;
const CHOICES = [
  { value: "on", label: "On" },
  { value: "off", label: "Off" },
];

let note       = null;

const choice = (id        , label        , on         )       =>
  el({
    kind: "segmented", id, label, choices: CHOICES, selected: on ? 0 : 1,
    change: { id: `notify:save:${id}`, inputs: ["questions", "finished"] },
  });

async function draw(host      )                {
  const title = top("Notifications", "System notifications the app sends while its window is in the background.");
  const read = await notify(host);
  if (!read.ok) return stack(title, unread("Couldn't load the notification settings."));
  return stack(
    title,
    list(
      listRow(null, choice("questions", "A question is waiting", read.value.questions)),
      listRow(null, choice("finished", "An agent finished", read.value.finished)),
    ),
    text("A notification names the project and nothing else.", "muted"),
    ...noted(note),
  );
}

async function save(host      , inputs                                  )                {
  const { questions, finished } = inputs;
  if ((questions !== "on" && questions !== "off") || (finished !== "on" && finished !== "off")) return;
  const saved = await saveNotify(host, { questions: questions === "on", finished: finished === "on" });
  note = saved.ok
    ? { tone: "success", text: "Notification settings saved." }
    : { tone: "danger", text: "Couldn't save the notification settings because CrazyAgent couldn't write them." };
}

function forget()       {
  note = null;
}
return { draw, save, forget };
})();

const __m9 = (() => {
const { profile } = __m2;
const { hideGuide, saveProfile } = __m3;
const { button, el, heading, stack, text } = __m0;
const { failed, noted, top, unread } = __m4;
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

const __m10 = (() => {
const { saveQuit } = __m3;
const { quit } = __m2;
const { button, el, list, listRow, stack, text } = __m0;
const { failed, noted, top, unread } = __m4;
const HOURS_MIN = 1;
const HOURS_MAX = 168;
const HOURS_REFUSED = `Enter a whole number of hours from ${HOURS_MIN} to ${HOURS_MAX}.`;
const ON_QUIT                                                 = [
  ["keep_running", "Keep team agents running",
    "They go on with their work, and CrazyAgent takes them over when it opens again. An agent under network None is frozen instead, until CrazyAgent opens again."],
  ["stop", "Stop team agents", "Each agent stops as Stop would, and its task goes back to the queue."],
];
const LEFT_NOTE = "An agent still running when the time is up ends with its terminal. Opening CrazyAgent before then takes it over. The limit also covers agents left behind when CrazyAgent did not quit cleanly.";

let note       = null;

function typedHours(typed        )                {
  const digits = typed.trim();
  const hours = /^\d{1,3}$/u.test(digits) ? Number(digits) : Number.NaN;
  return hours >= HOURS_MIN && hours <= HOURS_MAX ? hours : null;
}

const after = (hours        )         => `${hours} ${hours === 1 ? "hour" : "hours"} after CrazyAgent quits`;

async function draw(host      )                {
  const title = top("Quitting", "What happens to team agents when CrazyAgent quits.");
  const read = await quit(host);
  if (!read.ok) return stack(title, unread("Couldn't load the quitting setting."));
  const { on_quit, left_running, hours } = read.value;
  return stack(
    title,
    list(listRow(null, el({ kind: "segmented", id: "on_quit", label: "When CrazyAgent quits",
      choices: ON_QUIT.map(([value, label]) => ({ value, label })),
      selected: Math.max(0, ON_QUIT.findIndex(([value]) => value === on_quit)) }),
    el({ kind: "kv", rows: ON_QUIT.map(([, key, value]) => ({ key, value, tone: "normal"          })) })),
    listRow(null, el({ kind: "segmented", id: "left_running", label: "End agents left running",
      choices: [
        { value: "after_hours", label: after(hours) },
        { value: "never", label: "No limit, until CrazyAgent opens again" },
      ],
      selected: left_running === "never" ? 1 : 0 }),
    text(LEFT_NOTE, "muted")),
    listRow(null, el({ kind: "field", id: "hours", label: "Hours after CrazyAgent quits", value: String(hours), multiline: false }))),
    ...noted(note),
    button("Save changes", "quit:save", ["on_quit", "left_running", "hours"], { look: "primary" }),
  );
}

async function save(host      , inputs                                  )                {
  const onQuit = ON_QUIT.find(([value]) => value === inputs.on_quit)?.[0];
  const left                          = (["after_hours", "never"]         ).find((value) => value === inputs.left_running);
  if (onQuit === undefined || left === undefined) return;
  let hours = typedHours(inputs.hours ?? "");
  if (hours === null && left === "never") {
    const read = await quit(host);
    hours = read.ok ? read.value.hours : null;
  }
  if (hours === null) {
    note = { tone: "danger", text: HOURS_REFUSED };
    return;
  }
  const saved = await saveQuit(host, { on_quit: onQuit, left_running: left, hours });
  note = saved.ok
    ? { tone: "success", text: "Quitting setting saved." }
    : failed("Couldn't save the quitting setting.", saved.refusal);
}

function forget()       {
  note = null;
}
return { draw, save, forget };
})();

const __m11 = (() => {
const { call, decodeU64, encodeU64 } = __m1;
function encodeStoredSandboxSettings(value                       )       {
  return {
    settings: value.settings,
    version: encodeU64(value.version),
  };
}

function decodeStoredSandboxSettings(value      )                        {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_stored_sandbox_settings");
  }
  const record = value                                    ;
  return {
    settings: record.settings                   ,
    version: decodeU64(record.version),
  };
}

const SAVE_SETTINGS             = {
  name: "sandbox.save_settings",
  tier: "kernel",
  needs: "sandbox.settings_write",
};

function saveSettings(
  host      ,
  settings                 ,
  version        ,
)                        {
  return call(host, SAVE_SETTINGS, { settings, version: encodeU64(version) }, () => null);
}

const SETTINGS             = {
  name: "sandbox.settings",
  tier: "kernel",
  needs: "sandbox.settings_read",
};

function settings(host      )                                         {
  return call(host, SETTINGS, {}, decodeStoredSandboxSettings);
}

const SANDBOX_EVENT_KINDS = ["SandboxSettingsSaved"]         ;

function decodeSandboxEvent(kind        , body      )                      {
  switch (kind) {
    case "SandboxSettingsSaved":
      return { kind: "SandboxSettingsSaved", body: body                         };
    default:
      return null;
  }
}
return { encodeStoredSandboxSettings, decodeStoredSandboxSettings, SAVE_SETTINGS, saveSettings, SETTINGS, settings, SANDBOX_EVENT_KINDS, decodeSandboxEvent };
})();

const __m12 = (() => {
const { saveSettings, settings: readSandbox } = __m11;
const { button, el, list, listRow, stack, text } = __m0;
const { failed, noted, top, unread } = __m4;
const SOCKETS                        = [
  ["tcp_only", "TCP only, names looked up over TCP (recommended)",
    "Only TCP to the model's ports; names are looked up over TCP. A harness whose resolver ignores RES_OPTIONS, such as a musl build, cannot look names up, so it does not start. Wrappers are judged by their first file, a script by its interpreter, so one that starts a musl program still starts, then cannot look names up."],
  ["refuse", "Do not start limited-network agents",
    "No agent limited to its model starts on Linux, so the master is unavailable there."],
  ["tcp_ports", "TCP ports only",
    "Only the model's TCP ports are limited. Hosts and UDP are not limited: UDP, ping and other sockets reach any host."],
];
const SUPERVISOR                           = [
  ["on", "On (recommended)",
    "CrazyAgent checks some calls agents make and makes them for them, so ports on this computer, git repositories and signals stay within what you allow. Run as root, it starts none."],
  ["off", "Off",
    "Agents start as before: a port they may reach on this computer is open to them on every host, and they can make a git repository or, on older Linux, signal your programs."],
];
const STRICT                       = [
  ["off", "Off",
    "Agents start with what this Linux holds, and the lines under Agent access say what it cannot hold for them."],
  ["on", "On",
    "An agent on Linux starts only with a process space of its own, the call supervisor running and its network limits held. Otherwise the master, a plugin check or a context-mode check does not start, and says why."],
];

let shown                               = null;
let note       = null;

function choice                      (id        , label        , help        , options                , now       )       {
  return listRow(null,
    el({ kind: "segmented", id, label, choices: options.map(([value, title]) => ({ value, label: title })),
      selected: Math.max(0, options.findIndex(([value]) => value === now)) }),
    text(help, "muted"),
    el({ kind: "kv", rows: options.map(([, key, value]) => ({ key, value, tone: "normal"          })) }),
  );
}

const picked =                       (options                , value                    )                    =>
  options.find(([known]) => known === value)?.[0];

async function draw(host      )                {
  const title = top("Sandbox", "What agents can reach while they work.");
  const read = await readSandbox(host);
  shown = read.ok ? read.value : null;
  if (!read.ok) return stack(title, unread("Couldn't load the sandbox settings."));
  const now = read.value.settings;
  return stack(
    title,
    list(choice("linux_sockets", "Linux limited-network sockets",
      "How an agent limited to its model reaches the network when CrazyAgent runs on Linux. Landlock limits TCP by port only.", SOCKETS, now.linux_sockets),
    choice("linux_supervisor", "Linux call supervisor",
      "Whether CrazyAgent checks the calls Landlock can't limit by itself when agents make them, when CrazyAgent runs on Linux.", SUPERVISOR, now.linux_supervisor),
    choice("linux_strict", "Refuse agents without the full Linux sandbox",
      "Whether CrazyAgent starts an agent on Linux when this computer cannot hold everything its sandbox can, when CrazyAgent runs on Linux.", STRICT, now.linux_strict)),
    ...noted(note),
    button("Save changes", "sandbox:save", ["linux_sockets", "linux_supervisor", "linux_strict"], { look: "primary" }),
  );
}

async function save(host      , inputs                                  )                {
  const linux_sockets = picked(SOCKETS, inputs.linux_sockets);
  const linux_supervisor = picked(SUPERVISOR, inputs.linux_supervisor);
  const linux_strict = picked(STRICT, inputs.linux_strict);
  if (shown === null || linux_sockets === undefined || linux_supervisor === undefined || linux_strict === undefined) return;
  const now = shown.settings;
  if (now.linux_sockets === linux_sockets && now.linux_supervisor === linux_supervisor && now.linux_strict === linux_strict) return;
  const saved = await saveSettings(host, { linux_sockets, linux_supervisor, linux_strict }, shown.version);
  note = saved.ok
    ? { tone: "success", text: "Sandbox setting saved." }
    : failed("Couldn't save the sandbox settings.", saved.refusal,
      { stale_revision: "The sandbox settings changed elsewhere. Check them and save again." });
}

function forget()       {
  note = null;
}
return { draw, save, forget };
})();

const __m13 = (() => {
const { call } = __m1;
const STATUS             = {
  name: "service.status",
  tier: "kernel",
  needs: "service.read",
};

function status(host      )                                {
  return call(host, STATUS, {}, (value) => value                );
}

const REPAIR             = {
  name: "service.repair",
  tier: "kernel",
  needs: "service.write",
};

function repair(host      )                        {
  return call(host, REPAIR, {}, () => null);
}

const INSTALL             = {
  name: "service.install",
  tier: "kernel",
  needs: "service.write",
};

function install(host      )                        {
  return call(host, INSTALL, {}, () => null);
}

const UNINSTALL             = {
  name: "service.uninstall",
  tier: "kernel",
  needs: "service.write",
};

function uninstall(host      )                        {
  return call(host, UNINSTALL, {}, () => null);
}
return { STATUS, status, REPAIR, repair, INSTALL, install, UNINSTALL, uninstall };
})();

const __m14 = (() => {
const { repair, status } = __m13;
const { button, el, stack } = __m0;
const { failed, noted, top, unread } = __m4;
const SENTENCES                                   = {
  host_app_not_installed: "CrazyAgent isn't installed on this computer, so the service can't be repaired.",
  host_newer_than_app: "The engine is newer than this app. Update CrazyAgent first.",
  service_runs_this_host: "The service is running this engine, so it can't replace itself.",
};

let note       = null;

const yes = (value         )         => (value ? "Yes" : "No");

async function draw(host      )                {
  const title = top("Service", "The login service that starts the engine when you log in.");
  const read = await status(host);
  if (!read.ok) return stack(title, unread("Couldn't load the service state."));
  const { installed, running, current } = read.value;
  return stack(
    title,
    el({ kind: "card" }, el({ kind: "kv", rows: [
      { key: "Set up", value: yes(installed), tone: "normal" },
      { key: "Running", value: yes(running), tone: "normal" },
      { key: "Up to date", value: yes(current), tone: "normal" },
    ] }), button("Repair service", "service:repair", [], { icon: "wrench" })),
    ...noted(note),
  );
}

async function fix(host      )                {
  const done = await repair(host);
  note = done.ok
    ? { tone: "success", text: "The service was repaired." }
    : failed("Couldn't repair the service.", done.refusal, SENTENCES);
}

function forget()       {
  note = null;
}
return { draw, fix, forget };
})();

const __m15 = (() => {
const { call, decodeU64, encodeU64 } = __m1;
function encodeUpdateProgress(value                )       {
  return {
    stage: value.stage,
    version: value.version,
    downloaded: encodeU64(value.downloaded),
    total: value.total === null ? null : encodeU64(value.total),
    failure: value.failure,
  };
}

function decodeUpdateProgress(value      )                 {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_update_progress");
  }
  const record = value                                    ;
  return {
    stage: record.stage               ,
    version: record.version                 ,
    downloaded: decodeU64(record.downloaded),
    total: record.total === null ? null : decodeU64(record.total),
    failure: record.failure                 ,
  };
}

const SETTINGS             = {
  name: "update.settings",
  tier: "kernel",
  needs: "update.read",
};

function settings(host      )                                  {
  return call(host, SETTINGS, {}, (value) => value                  );
}

const CHECK             = {
  name: "update.check",
  tier: "kernel",
  needs: "update.write",
};

function check(host      )                                          {
  return call(host, CHECK, {}, (value) => value                          );
}

const SET_CHANNEL             = {
  name: "update.set_channel",
  tier: "kernel",
  needs: "update.write",
};

function setChannel(host      , channel               )                        {
  return call(host, SET_CHANNEL, { channel }, () => null);
}

const PROGRESS             = {
  name: "update.progress",
  tier: "kernel",
  needs: "update.read",
};

function progress(host      )                                  {
  return call(host, PROGRESS, {}, decodeUpdateProgress);
}

const INSTALL             = {
  name: "update.install",
  tier: "kernel",
  needs: "update.apply",
};

function install(host      , version        )                        {
  return call(host, INSTALL, { version }, () => null);
}

const RESTART             = {
  name: "update.restart",
  tier: "kernel",
  needs: "update.apply",
};

function restart(host      )                        {
  return call(host, RESTART, {}, () => null);
}

const LINK_CLI             = {
  name: "update.link_cli",
  tier: "kernel",
  needs: "update.apply",
};

function linkCli(host      )                          {
  return call(host, LINK_CLI, {}, (value) => value          );
}

const RESTART_ENGINE             = {
  name: "update.restart_engine",
  tier: "kernel",
  needs: "update.apply",
};

function restartEngine(host      )                        {
  return call(host, RESTART_ENGINE, {}, () => null);
}
return { encodeUpdateProgress, decodeUpdateProgress, SETTINGS, settings, CHECK, check, SET_CHANNEL, setChannel, PROGRESS, progress, INSTALL, install, RESTART, restart, LINK_CLI, linkCli, RESTART_ENGINE, restartEngine };
})();

const __m16 = (() => {
const { checkUpdate, setChannel } = __m3;
const { install: installVersion, linkCli, progress: readProgress, restart: restartApp, restartEngine: restartEngineCall, settings: readUpdates } = __m15;
const { button, clean, el, heading, list, listRow, row, stack, text } = __m0;
const { codeOf, failed, noted, top, unread } = __m4;
const CHANNELS                                                = [["stable", "Stable"], ["dev", "Dev"]];
const SENTENCES                                   = {
  update_check_failed: "Couldn't reach the update server. Check your connection and try again.",
  update_stable_not_published: "No stable release is published yet.",
  update_dev_not_published: "No dev release is published yet.",
  update_channel_invalid: "The saved update channel isn't valid. Choose Stable or Dev again.",
  update_io: "CrazyAgent couldn't save the update setting. Check that its data folder can be written.",
  update_no_data_root: "CrazyAgent can't find its data folder on this computer.",
  update_key_missing: "This build has no release signing key, so it can't update itself. Install it from the release page.",
  update_not_newer: "That version is no longer newer than the one you have. Check again.",
  update_version_changed: "A different version was published since the check. Check again.",
  curl_missing: "CrazyAgent needs curl and this computer doesn't have it, so install curl and try again.",
  tar_missing: "CrazyAgent needs tar and this computer doesn't have it, so install tar and try again.",
  update_download_failed: "The download didn't finish. Nothing changed. Try again.",
  update_too_large: "The download was larger than any CrazyAgent release, so it was stopped. Nothing changed.",
  update_signature_invalid: "The download didn't match CrazyAgent's release signature, so nothing was installed.",
  update_signed_version_mismatch: "The download was signed for a different version, so nothing was installed.",
  update_signature_unversioned: "The release signature names no version, so nothing was installed.",
  update_install_failed: "The update couldn't be installed. CrazyAgent is still on its current version.",
  update_restart_pending: "An update is already installed. Restart to finish it.",
  update_not_installed: "No installed update is waiting for a restart.",
  update_link_cli_failed: "Couldn't install the command line tool. Try again.",
  update_link_cli_unserved: "The command line tool can't be installed from this copy of CrazyAgent.",
  agents_stop_unconfirmed: "The engine ended its agents but couldn't confirm that everything it runs has ended, so it wasn't restarted. Try again in a moment.",
  engine_not_answering: "The engine didn't answer when it was asked to stop, so it wasn't restarted. Try again in a moment.",
  engine_key_unreadable: "CrazyAgent couldn't read the key it shares with the engine, so the engine wasn't restarted. Check that its data folder can be read.",
  engine_restarting: "The engine is already restarting. Wait for it to finish.",
  busy: "Another update step is still running. Wait for it to finish.",
};
const STALE                    = ["update_not_newer", "update_version_changed"];
const UNANSWERED                    = ["owner_declined", "confirm_refused"];
const UNAVAILABLE                 = { stage: "unavailable", version: null, downloaded: 0n, total: null, failure: null };
const MEGABYTE = 1024 * 1024;

let checked                                                = null;
let note       = null;
let terminal       = null;

async function progressOf(host      )                          {
  const read = await readProgress(host);
  return read.ok ? read.value : UNAVAILABLE;
}

function refusedNote(before      , what        , refusal         )       {
  return UNANSWERED.includes(codeOf(refusal)) ? before : failed(what, refusal, SENTENCES);
}

const why = (code        )         =>
  Object.hasOwn(SENTENCES, code) ? SENTENCES[code]  : clean(`Something went wrong with the update. (${code})`);

const megabytes = (bytes        )         => `${(Number(bytes) / MEGABYTE).toFixed(1)} MB`;

function downloadLine({ downloaded, total }                )         {
  if (total === null || total === 0n) return `Downloading ${megabytes(downloaded)}`;
  const percent = Math.min(100, Number((downloaded * 100n) / total));
  return `Downloading ${megabytes(downloaded)} of ${megabytes(total)} (${percent}%)`;
}

function found(installs         )         {
  if (checked === null) return [button("Check now", "updates:check")];
  if (checked.found === null) return [text("CrazyAgent is up to date."), button("Check now", "updates:check")];
  const { version, current_version, notes } = checked.found;
  return [
    text(clean(`CrazyAgent ${version} is available. You have ${current_version}.`)),
    ...(notes === null ? [] : [text(clean(notes), "muted")]),
    ...(installs ? [
      text("CrazyAgent keeps running while it installs. Finish what is running before you restart, since a restart can stop it.", "muted"),
    ] : []),
    row(
      ...(installs ? [button("Download and install", "updates:install", [], { look: "primary" })] : []),
      button("Check again", "updates:check"),
    ),
  ];
}

function failedInstall({ failure }                )         {
  const code = failure ?? "unknown";
  const reason = el({ kind: "notice", text: why(code), tone: "danger" });
  if (!STALE.includes(code)) return [reason, button("Try again", "updates:install")];
  if (checked?.found != null) return found(true);
  const current = checked !== null && checked.found === null ? [text("CrazyAgent is up to date.")] : [];
  return [reason, ...current, button("Try again", "updates:check")];
}

function status(progress                )         {
  const named = clean(`CrazyAgent ${progress.version ?? ""}`);
  switch (progress.stage) {
    case "unavailable": return found(false);
    case "idle": return found(true);
    case "downloading": return [text(`Installing ${named}.`), text(downloadLine(progress), "muted")];
    case "installing": return [text(`Installing ${named}.`), text("Installing...", "muted")];
    case "installed": return [
      text(`${named} is installed. Restart to finish.`),
      text("Finish what is running first, since a restart can stop it.", "muted"),
      button("Restart now", "updates:restart"),
    ];
    case "failed": return failedInstall(progress);
  }
}

const busy = (progress                )          =>
  progress.stage === "downloading" || progress.stage === "installing" || progress.stage === "installed";

function engine(progress                )         {
  if (progress.stage === "unavailable" || busy(progress)) return [];
  const kept = progress.stage === "idle" ? progress.failure : null;
  return [
    heading("Engine"),
    ...(kept === null ? [] : [el({ kind: "notice", tone: "danger",
      text: Object.hasOwn(SENTENCES, kept) ? SENTENCES[kept]  : clean(`The engine wasn't restarted. (${kept})`) })]),
    list(listRow("terminal",
      text("The engine runs your agents and terminals in the background."),
      button("Restart the engine", "updates:restart_engine"),
    )),
  ];
}

function versionCard(name        , said                 )       {
  const [only] = said;
  return said.length === 1 && only?.component.kind === "button"
    ? el({ kind: "card" }, row(heading(name), only))
    : el({ kind: "card" }, heading(name), ...said);
}

async function draw(host      )                {
  const title = top("Updates", "Which CrazyAgent you run and how it gets new versions.");
  const read = await readUpdates(host);
  if (!read.ok) return stack(title, unread("Couldn't load the update settings."));
  const { current_version, channel } = read.value;
  const progress = await progressOf(host);
  const switcher = busy(progress)
    ? [text(`Channel: ${channel === "dev" ? "Dev" : "Stable"}`)]
    : [
      el({ kind: "segmented", id: "channel", label: "Update channel",
        choices: CHANNELS.map(([value, label]) => ({ value, label })),
        selected: channel === "dev" ? 1 : 0, change: { id: "updates:channel", inputs: ["channel"] } }),
      text("Stable gets tested releases. Dev gets every change as soon as it's merged.", "muted"),
    ];
  return stack(
    title,
    versionCard(clean(`CrazyAgent ${current_version}`), status(progress)),
    ...noted(note),
    list(listRow(null, ...switcher)),
    ...engine(progress),
    heading("Command line tool"),
    list(listRow("terminal",
      text("Use crazyagent in Terminal to open this app's terminal screens."),
      button("Install command line tool", "updates:cli"),
    )),
    ...noted(terminal),
  );
}

async function check(host      )                {
  note = null;
  const answer = await checkUpdate(host);
  checked = answer.ok ? { found: answer.value } : null;
  if (!answer.ok) note = failed("Couldn't check for updates.", answer.refusal, SENTENCES);
}

async function install(host      )                {
  const version = checked?.found?.version ?? (await progressOf(host)).version;
  if (version === null) return;
  const done = await installVersion(host, version);
  if (done.ok) checked = null;
  note = done.ok ? null : refusedNote(note, "Couldn't install the update.", done.refusal);
}

async function restart(host      )                {
  const done = await restartApp(host);
  note = done.ok ? null : refusedNote(note, "Couldn't restart.", done.refusal);
}

async function restartEngine(host      )                {
  const done = await restartEngineCall(host);
  note = done.ok ? null : refusedNote(note, "Couldn't restart the engine.", done.refusal);
}

async function linkTerminal(host      )                {
  const done = await linkCli(host);
  terminal = done.ok
    ? { tone: "success", text: "The command line tool is installed. Open a new Terminal window to use it." }
    : refusedNote(terminal, "Couldn't install the command line tool.", done.refusal);
}

async function change(host      , inputs                                  )                {
  const channel = CHANNELS.find(([value]) => value === inputs.channel)?.[0];
  const read = await readUpdates(host);
  if (channel === undefined || !read.ok || read.value.channel === channel) return;
  const saved = await setChannel(host, channel);
  if (saved.ok) checked = null;
  note = saved.ok
    ? { tone: "success", text: "Update channel changed." }
    : refusedNote(note, "Couldn't change the update channel.", saved.refusal);
}

function forget()       {
  note = null;
  terminal = null;
}
return { draw, check, install, restart, restartEngine, linkTerminal, change, forget };
})();

const { reply } = __m0;
const { change: switchPlugins, draw: drawPlugins, forget: forgetPlugins } = __m5;
const { change: changeHome, draw: drawHome, end: endMove, forget: forgetHome } = __m7;
const { draw: drawNotify, forget: forgetNotify, save: saveNotifications } = __m8;
const { draw: drawProfile, forget: forgetProfile, save: saveProfile, showGuide } = __m9;
const { draw: drawQuitting, forget: forgetQuitting, save: saveQuitting } = __m10;
const { draw: drawSandbox, forget: forgetSandbox, save: saveSandbox } = __m12;
const { draw: drawService, fix: repairService, forget: forgetService } = __m14;
const { change: changeChannel, check: checkUpdates, draw: drawUpdates, forget: forgetUpdates, install: installUpdate, linkTerminal, restart: restartApp, restartEngine } = __m16;

const PAGES = { notify: drawNotify, quit: drawQuitting, sandbox: drawSandbox, updates: drawUpdates, service: drawService, home: drawHome, profile: drawProfile, plugins: drawPlugins }         ;

async function render(host      , input             )                       {
  const page = Object.hasOwn(PAGES, input.page) ? PAGES[input.page                      ] : drawQuitting;
  return reply(await page(host), page === drawUpdates ? ["update.progress"] : []);
}

async function act(host      , action                                                                            )                {
  if (action.id === "quit:save") await saveQuitting(host, action.inputs);
  if (action.id.startsWith("notify:save:")) await saveNotifications(host, action.inputs);
  else if (action.id === "profile:save") await saveProfile(host, action.inputs);
  else if (action.id.startsWith("plugins:")) await switchPlugins(host, action.id);
  else if (action.id === "sandbox:save") await saveSandbox(host, action.inputs);
  else if (action.id === "profile:guide") await showGuide(host);
  else if (action.id === "updates:check") await checkUpdates(host);
  else if (action.id === "updates:channel") await changeChannel(host, action.inputs);
  else if (action.id === "updates:install") await installUpdate(host);
  else if (action.id === "updates:restart") await restartApp(host);
  else if (action.id === "updates:restart_engine") await restartEngine(host);
  else if (action.id === "updates:cli") await linkTerminal(host);
  else if (action.id === "service:repair") await repairService(host);
  else if (action.id === "home:set") await changeHome(host, false);
  else if (action.id === "home:move") await changeHome(host, true);
  else if (action.id === "home:finish") await endMove(host, true);
  else if (action.id === "home:undo") await endMove(host, false);
  else if (action.id === "retry") [forgetNotify, forgetQuitting, forgetSandbox, forgetService, forgetUpdates, forgetHome, forgetProfile, forgetPlugins].forEach((forget) => forget());
}

export { render, act };
