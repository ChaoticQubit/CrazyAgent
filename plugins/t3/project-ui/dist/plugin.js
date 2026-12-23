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
return { encodeOverviewTab, decodeOverviewTab, encodeOverview, decodeOverview, LIST, list, CARDS, cards, FOUND, found, HOME, home, SETUP, setup, SAVE_SETUP, saveSetup, ADOPT, adopt, REMOVE, remove, MOVE_PROJECT, moveProject, MOVE_HOME, moveHome, OVERVIEW, overview, OVERVIEW_SAVE, overviewSave, OVERVIEW_ACCEPT, overviewAccept, OVERVIEW_REJECT, overviewReject, SAVE_REFRESH, saveRefresh };
})();

const __m3 = (() => {
const { list } = __m2;
const NAME_PAGE = 64;
const NAME_PAGES = 8;
const HIDDEN = /(?![\n\t])[\p{Cc}\p{Cf}]/gu;

const PLATFORMS                                                                         = [
  { value: "website", label: "Website" },
  { value: "mobile_app", label: "Mobile app" },
  { value: "desktop_app", label: "Desktop app" },
  { value: "cli", label: "CLI" },
  { value: "api_backend", label: "API or backend" },
  { value: "other", label: "Other" },
];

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

function codeOf(refusal         )         {
  return refusal.kind === "rejected" || refusal.kind === "failed" ? refusal.code : refusal.kind;
}

function utf8(value        )             {
  const encoded = encodeURIComponent(value.replace(/\p{Surrogate}/gu, "\uFFFD"));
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
return { PLATFORMS, projectName, prose, codeOf, utf8, fromUtf8 };
})();

const __m4 = (() => {
const { overview, overviewAccept, overviewReject, overviewSave, setup } = __m2;
const { button, clean, el, heading, row, stack, text } = __m0;
const { PLATFORMS, codeOf, fromUtf8, projectName, prose, utf8 } = __m3;
const TABS                                                                    = [
  { id: "quick_info", label: "Quick info" },
  { id: "features", label: "Features" },
  { id: "competitors", label: "Competitors" },
  { id: "install_and_use", label: "Install & use" },
];

const FAILURES                                      = {
  overview_tab_changed: "Someone changed this tab since you opened it. Your text is kept below; compare and save again.",
  overview_tab_too_large: "This text is too long for a tab. Shorten it and save again.",
  overview_tab_empty: "A tab can't be saved empty. Write something, or choose Cancel.",
  overview_no_proposal: "There is no proposal for this tab any more.",
  overview_proposal_changed: "A newer proposal replaced the one you opened. Look it over and choose again.",
};

let project                = null;
let selected                = "quick_info";
let shown                     = null;
let editing                 = null;
let reviewing = false;
let note = "";

const failure = (code        )         => FAILURES[code] ?? `That didn't work (${clean(code)}). Try again.`;

function body(value        )       {
  return el({ kind: "markdown", text: prose(value) });
}

function facts(fields             )       {
  const platforms = PLATFORMS.filter((each) => fields.platforms.includes(each.value)).map((each) => each.label);
  return el({
    kind: "kv",
    rows: [
      { key: "Tech stack", value: clean(fields.tech_stack.join(", ")) || "None", tone: "normal" },
      { key: "Platforms", value: platforms.join(", ") || "None", tone: "normal" },
    ],
  });
}

function editor(tab             , draft               )       {
  const label = TABS.find((each) => each.id === tab.tab)?.label ?? "Overview";
  const field = `body-${tab.tab}`;
  return stack(
    el({ kind: "field", id: field, label, value: draft ?? prose(fromUtf8(tab.text)), multiline: true }),
    text("Markdown.", "muted"),
    row(button("Save", "save", [field]), button("Cancel", "cancel")),
    ...(draft === null || tab.text.length === 0 ? [] : [text("The tab as it is now:", "muted"), body(fromUtf8(tab.text))]),
  );
}

function proposed(tab             , proposal            )       {
  if (!reviewing) return row(text("A refresh proposes changes to this tab."), button("Review", "review"));
  return stack(
    heading("Proposed changes"),
    ...(tab.edited
      ? [el({ kind: "notice", text: "You edited this tab. Accept replaces your text with the proposal; Reject keeps yours.", tone: "warning" })]
      : []),
    text("The tab now", "muted"),
    body(fromUtf8(tab.text)),
    text("Proposed", "muted"),
    body(fromUtf8(proposal)),
    row(button("Accept", "accept"), button("Reject", "reject"), button("Close", "close")),
  );
}

function panel(read          , about        )       {
  const tab = read.tabs.find((each) => each.tab === selected) ?? null;
  shown = tab;
  if (tab === null) return el({ kind: "load_error", text: "Couldn't load this tab." });
  if (editing !== null) {
    if (editing.version === null) editing = { ...editing, version: tab.version };
    return editor(tab, editing.draft);
  }
  const own = selected === "quick_info" && about.trim() !== "" ? [heading("About"), body(about)] : [];
  const written = tab.text.length > 0
    ? [body(fromUtf8(tab.text))]
    : [text(read.refresh.overview === "off" ? "Overview tabs are off in Project settings." : "Not written yet.", "muted")];
  return stack(
    ...own,
    ...(tab.proposal === null ? [] : [proposed(tab, tab.proposal)]),
    ...(tab.proposal !== null && reviewing ? [] : written),
    row(button("Edit", "edit")),
  );
}

function refused(what        , result                 )       {
  const code = result.ok ? "" : ` (${clean(codeOf(result.refusal))})`;
  return el({ kind: "load_error", text: `Couldn't load ${what}.${code}` });
}

async function overviewPage(host      , id        )                {
  if (id !== project) {
    project = id;
    selected = "quick_info";
    editing = null;
    reviewing = false;
    note = "";
  }
  const name = await projectName(host, id);
  const read = await overview(host, id);
  const fields = await setup(host, id);
  const tabs = TABS.map((each) => button(each.id === selected ? `[${each.label}]` : each.label, `tab:${each.id}`));
  return stack(
    heading(name === null ? "Project" : clean(name)),
    row(...tabs),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    read.ok ? panel(read.value, fields.ok ? fields.value.about : "") : refused("the Overview tabs", read),
    fields.ok ? facts(fields.value) : refused("project details", fields),
    ...(read.ok && fields.ok ? [] : [button("Try again", "retry")]),
  );
}

async function settle(result                          )                         {
  const done = await result;
  if (done.ok) return null;
  const code = codeOf(done.refusal);
  note = failure(code);
  return code;
}

async function overviewAct(host      , id        , inputs                                    )                {
  note = "";
  if (id.startsWith("tab:")) {
    selected = TABS.find((each) => each.id === id.slice("tab:".length))?.id ?? selected;
    editing = null;
    reviewing = false;
    return;
  }
  if (id === "cancel") editing = null;
  if (id === "review") reviewing = true;
  if (id === "close") reviewing = false;
  if (project === null || shown === null) return;
  const tab = shown;
  if (id === "edit") editing = { tab: tab.tab, version: tab.version, draft: null };
  if (id === "save" && editing !== null && editing.version !== null) {
    const typed = inputs[`body-${editing.tab}`] ?? "";
    const code = await settle(overviewSave(host, project, editing.tab, utf8(typed), editing.version));
    if (code === null) editing = null;
    else editing = { tab: editing.tab, version: code === "overview_tab_changed" ? null : editing.version, draft: typed };
  }
  if (id === "accept" && tab.proposal !== null) {
    if (await settle(overviewAccept(host, project, tab.tab, tab.version, tab.proposal_version)) === null) reviewing = false;
  }
  if (id === "reject" && tab.proposal !== null) {
    if (await settle(overviewReject(host, project, tab.tab)) === null) reviewing = false;
  }
}
return { overviewPage, overviewAct };
})();

const { el, reply } = __m0;
const { overviewAct, overviewPage } = __m4;

async function render(host      , input             )                       {
  if (input.target.kind !== "project") return reply(el({ kind: "empty", text: "Pick a project on Home." }));
  return reply(await overviewPage(host, input.target.id));
}

async function act(host      , action                                                                              )                {
  await overviewAct(host, action.id, action.inputs ?? {});
}

export { render, act };
