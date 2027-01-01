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
const { call, encodeU64 } = __m1;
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
const { call, decodeBytes, decodeU64, encodeBytes, encodeU64 } = __m1;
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

const __m4 = (() => {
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

const __m5 = (() => {
const { lossyUtf8 } = __m4;
const { last } = __m3;
const { clean, text } = __m0;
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

const __m6 = (() => {
const { choosePath, find, list, refused, versions } = __m2;
const { install, installMany, queued, settings, update } = __m3;
const { actionable, button, clean, el, heading, row, stack, text } = __m0;
const { job, jobLines, marker, refusalWords } = __m5;
const chip = (value        , tone                                           )       =>
  el({ kind: "status_chip", text: value, tone });

async function openLines(host      , one            )                  {
  if (one.path !== null) return [];
  const part = await refused(host, one.id);
  if (!part.ok || part.value === null) return [];
  return [text(clean(`${one.name} was found, but someone else who uses this computer could change ${part.value}, so CrazyAgent doesn't start it. Let only you and administrators change ${part.value}, or install ${one.name} again with its own installer, then select Check again.`), "warning")];
}

async function pathLines(host      , one            )                  {
  const found = await find(host, one.id);
  if (!found.ok) return [];
  const { candidates, chosen, path } = found.value;
  const forget = chosen ? [button("Forget the chosen file", `forget:${one.id}`)] : [];
  if (candidates.length < 2) return forget;
  const field = `path-${one.id}`;
  return [
    el({
      kind: "select", id: field, label: `Runs ${clean(one.name)}`,
      choices: candidates.map((candidate, at) => ({ value: String(at), label: clean(candidate) })),
      selected: Math.max(0, candidates.indexOf(path ?? "")),
    }),
    row(button("Use this file", `path:${one.id}`, [field]), ...forget),
  ];
}

async function card(host      , one            , waiting                   , rules                       )                {
  const version = await versions(host, one.id);
  const found = await job(host, one.id, waiting);
  const present = one.path !== null;
  const installed = version.ok ? version.value.installed : one.version;
  const buttons         = [];
  if (found.state === "idle" && rules !== null) {
    if (!present && rules.install === "on") buttons.push(button("Install", `install:${one.id}`));
    if (present && rules.mode === "check_and_update") buttons.push(button("Update", `update:${one.id}`));
  }
  return el(
    { kind: "card", action: null },
    row(heading(clean(one.name)), present ? chip("Installed", "success") : chip("Not installed", "muted"), ...buttons),
    ...(present
      ? [el({ kind: "kv", rows: [
        { key: "Version", value: installed === null ? "Unknown" : clean(installed), tone: "normal" },
        { key: "Latest", value: version.ok && version.value.latest !== null ? clean(version.value.latest) : "Not checked", tone: "normal" },
        { key: "Found at", value: clean(one.path ?? ""), tone: "normal" },
      ] })]
      : []),
    ...(one.chosen ? [text(one.gone ? "The file you chose is gone." : "You chose this file.", "muted")] : []),
    ...await openLines(host, one),
    ...jobLines(found),
    ...await pathLines(host, one),
  );
}

async function harnessSection(host      )                {
  const listed = await list(host);
  if (!listed.ok) return stack(text("Couldn't check harnesses.", "danger"));
  const rules = await settings(host);
  const waiting = await queued(host);
  const known = waiting.ok ? waiting.value : [];
  const usable = listed.value.filter((one) => actionable(one.id));
  const cards         = [];
  for (const one of usable) cards.push(await card(host, one, known, rules.ok && waiting.ok ? rules.value : null));
  const missing = usable.filter((one) => one.path === null && !known.includes(one.id));
  const many = rules.ok && rules.value.install === "on" && missing.length > 1
    ? [
      ...missing.map((one) => el({ kind: "switch", id: `pick-${one.id}`, label: clean(one.name), on: false })),
      button("Install picked harnesses", "install-many", missing.map((one) => `pick-${one.id}`)),
    ]
    : [];
  return stack(...cards, ...many);
}

async function harnessAct(host      , id        , inputs        )                  {
  const [verb, name = ""] = id.split(":");
  if (verb === "install" || verb === "update") {
    const keep = await marker(host, [name]);
    const done = await (verb === "install" ? install : update)(host, name);
    if (!done.ok) return refusalWords(done.refusal);
    keep();
  } else if (verb === "install-many") {
    const waiting = await queued(host);
    if (!waiting.ok) return refusalWords(waiting.refusal);
    const picked = Object.keys(inputs)
      .filter((key) => key.startsWith("pick-") && inputs[key] === "true")
      .map((key) => key.slice("pick-".length))
      .filter((one) => !waiting.value.includes(one));
    if (picked.length === 0) return "Pick a harness to install.";
    const keep = await marker(host, picked);
    const done = await installMany(host, picked);
    if (!done.ok) return refusalWords(done.refusal);
    keep();
  } else if (verb === "forget") {
    const done = await choosePath(host, name, null);
    if (!done.ok) return refusalWords(done.refusal);
  } else if (verb === "path") {
    const found = await find(host, name);
    if (!found.ok) return refusalWords(found.refusal);
    const path = found.value.candidates[Number(inputs[`path-${name}`])];
    if (path === undefined) return "That file is no longer there. Choose again.";
    const done = await choosePath(host, name, path);
    if (!done.ok) return refusalWords(done.refusal);
  }
  return "";
}
return { harnessSection, harnessAct };
})();

const __m7 = (() => {
const { call } = __m1;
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

const __m8 = (() => {
const { last, queued } = __m3;
const { remove, run, status } = __m7;
const { actionable, button, clean, el, heading, row, stack, text } = __m0;
const { codeWords, job, jobLines, refusalWords } = __m5;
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

const __m9 = (() => {
const { saveSettings, settings } = __m3;
const { el, heading, list, listRow, stack, text } = __m0;
const UNSAVED = "Couldn't save the setting because CrazyAgent couldn't write its settings.";

const FIELDS                                                                                           = [
  { id: "mode", label: "Harness updates", choices: [["check_and_update", "Check and update"], ["check_only", "Check only"], ["off", "Off"]] },
  { id: "when", label: "Check for harness updates", choices: [["on_button", "Only when I choose Check for updates"], ["on_open", "Each time this page opens"]] },
  { id: "online", label: "Newer versions of self-updating installs", choices: [["on", "Look them up on the vendor's site"], ["off", "Don't look them up"]] },
  { id: "install", label: "Install from the app", choices: [["on", "Offer Install for harnesses that are not installed"], ["off", "Don't offer Install"]] },
];

let problem = "";

async function updateSection(host      )                {
  const read = await settings(host);
  if (!read.ok) return stack(heading("Updates"), text("Couldn't read the update settings.", "danger"));
  return stack(
    heading("Updates"),
    list(...FIELDS.map(({ id, label, choices }) => listRow(null, el({
      kind: "segmented", id, label,
      choices: choices.map(([value, words]) => ({ value, label: words })),
      selected: Math.max(0, choices.findIndex(([value]) => value === read.value[id])),
      change: { id: `save:${id}`, inputs: FIELDS.map((field) => field.id) },
    })))),
    ...(problem === "" ? [] : [text(problem, "warning")]),
  );
}

async function save(host      , inputs                                     )                {
  if (!FIELDS.every(({ id, choices }) => choices.some(([value]) => value === inputs[id]))) {
    problem = UNSAVED;
    return;
  }
  const next = { mode: inputs.mode, when: inputs.when, online: inputs.online, install: inputs.install }                  ;
  const done = await saveSettings(host, next);
  problem = done.ok ? "" : UNSAVED;
}
return { updateSection, save };
})();

const { button, clean, heading, reply, row, stack, text } = __m0;
const { harnessAct, harnessSection } = __m6;
const { installTool, removeTool, toolSection } = __m8;
const { save, updateSection } = __m9;

const KINDS = [
  "harness.HarnessPathChosen",
  "installer.HarnessQueued",
  "installer.HarnessInstallEnded",
  "setup.SetupQueued",
  "installer.HarnessUpdateEnded",
  "installer.HarnessUpdateSettingsSaved",
];

let note = "";

async function render(host      , _input             )                       {
  return reply(stack(
    row(heading("Harnesses"), button("Check again", "check", [], { icon: "refresh-cw" })),
    ...(note === "" ? [] : [text(clean(note), "warning")]),
    await harnessSection(host),
    await toolSection(host, "", true),
    await updateSection(host),
  ), KINDS);
}

async function act(host      , action                                                                                )                {
  const inputs = action.inputs ?? {};
  if (action.id.startsWith("save:")) await save(host, inputs);
  else if (action.id.startsWith("tool:")) note = await installTool(host, action.id.slice("tool:".length));
  else if (action.id.startsWith("remove:")) note = await removeTool(host, action.id.slice("remove:".length));
  else note = await harnessAct(host, action.id, inputs);
}

export { render, act };
