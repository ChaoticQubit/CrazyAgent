const __m0 = (() => {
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

const __m2 = (() => {
const { call } = __m1;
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
return { SAVE_QUIT, saveQuit, CHECK_UPDATE, checkUpdate, SET_CHANNEL, setChannel };
})();

const __m3 = (() => {
const { call } = __m1;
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

const SETTINGS_EVENT_KINDS = ["AgentQuitSaved"]         ;

function decodeSettingsEvent(kind        , body      )                       {
  switch (kind) {
    case "AgentQuitSaved":
      return { kind: "AgentQuitSaved", body: body                   };
    default:
      return null;
  }
}
return { SAVE_QUIT, saveQuit, QUIT, quit, SETTINGS_EVENT_KINDS, decodeSettingsEvent };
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
const { saveQuit } = __m2;
const { quit } = __m3;
const { button, el, stack, text } = __m0;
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
  if (!/^\d{1,3}$/u.test(typed.trim())) return null;
  const hours = Number(typed.trim());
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
    el({ kind: "segmented", id: "on_quit", label: "When CrazyAgent quits",
      choices: ON_QUIT.map(([value, label]) => ({ value, label })),
      selected: Math.max(0, ON_QUIT.findIndex(([value]) => value === on_quit)) }),
    ...ON_QUIT.map(([, label, help]) => text(`${label}: ${help}`, "muted")),
    el({ kind: "segmented", id: "left_running", label: "End agents left running",
      choices: [
        { value: "after_hours", label: after(hours) },
        { value: "never", label: "No limit, until CrazyAgent opens again" },
      ],
      selected: left_running === "never" ? 1 : 0 }),
    text(LEFT_NOTE, "muted"),
    el({ kind: "field", id: "hours", label: "Hours after CrazyAgent quits", value: String(hours), multiline: false }),
    ...noted(note),
    button("Save changes", "quit:save", ["on_quit", "left_running", "hours"]),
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

const { reply } = __m0;
const { draw: drawQuitting, forget: forgetQuitting, save: saveQuitting } = __m5;

async function render(host      , _input             )                       {
  return reply(await drawQuitting(host));
}

async function act(host      , action                                                                            )                {
  if (action.id === "quit:save") await saveQuitting(host, action.inputs);
  else if (action.id === "retry") forgetQuitting();
}

export { render, act };
