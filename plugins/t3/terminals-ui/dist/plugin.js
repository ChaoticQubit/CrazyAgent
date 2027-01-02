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
function encodeStoredPolicy(value              )       {
  return {
    policy: value.policy,
    read_paths: value.read_paths,
    hidden_paths: value.hidden_paths,
    version: encodeU64(value.version),
    hidden_unheld: value.hidden_unheld,
  };
}

function decodeStoredPolicy(value      )               {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_stored_policy");
  }
  const record = value                                    ;
  return {
    policy: record.policy                 ,
    read_paths: record.read_paths                     ,
    hidden_paths: record.hidden_paths                     ,
    version: decodeU64(record.version),
    hidden_unheld: record.hidden_unheld           ,
  };
}

function encodeReadme(value        )       {
  return {
    name: value.name,
    text: encodeBytes(value.text),
    cut: value.cut,
  };
}

function decodeReadme(value      )         {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TypeError("sdk_wire_readme");
  }
  const record = value                                    ;
  return {
    name: record.name          ,
    text: decodeBytes(record.text),
    cut: record.cut           ,
  };
}

const CHOICES             = {
  name: "project_policy.choices",
  tier: "kernel",
  needs: "project_policy.read",
};

function choices(host      , project        )                                 {
  return call(host, CHOICES, { project }, (value) => value                 );
}

const GET             = {
  name: "project_policy.get",
  tier: "kernel",
  needs: "project_policy.read",
};

function get(host      , project        )                                {
  return call(host, GET, { project }, decodeStoredPolicy);
}

const SAVE             = {
  name: "project_policy.save",
  tier: "kernel",
  needs: "project_policy.write",
};

function save(
  host      ,
  project        ,
  policy               ,
  read_paths                   ,
  hidden_paths                   ,
  version        ,
)                          {
  return call(
    host,
    SAVE,
    {
      project,
      policy,
      read_paths,
      hidden_paths,
      version: encodeU64(version),
    },
    decodeU64,
  );
}

const SAVE_FULL_ACCESS             = {
  name: "project_policy.save_full_access",
  tier: "kernel",
  needs: "project_policy.write",
};

function saveFullAccess(
  host      ,
  access_warning        ,
  project        ,
  policy        ,
  read_paths                   ,
  hidden_paths                   ,
  version        ,
)                          {
  return call(
    host,
    SAVE_FULL_ACCESS,
    {
      access_warning,
      project,
      policy,
      read_paths,
      hidden_paths,
      version: encodeU64(version),
    },
    decodeU64,
  );
}

const INSTRUCTION_FILE             = {
  name: "project_policy.instruction_file",
  tier: "kernel",
  needs: "project_policy.read",
};

function instructionFile(
  host      ,
  project        ,
  name        ,
)                                   {
  return call(host, INSTRUCTION_FILE, { project, name }, (value) => value                   );
}

const SHELL             = {
  name: "project_policy.shell",
  tier: "kernel",
  needs: "project_policy.read",
};

function shell(host      , project        )                                {
  return call(host, SHELL, { project }, (value) => value                );
}

const PLACED_OUTSIDE             = {
  name: "project_policy.placed_outside",
  tier: "kernel",
  needs: "project_policy.read",
};

function placedOutside(host      , project        )                           {
  return call(host, PLACED_OUTSIDE, { project }, (value) => value           );
}

const MOVE_STATE             = {
  name: "project_policy.move_state",
  tier: "kernel",
  needs: "project_policy.read",
};

function moveState(host      , project        )                                 {
  return call(host, MOVE_STATE, { project }, (value) => value                 );
}

const README             = {
  name: "project_policy.readme",
  tier: "kernel",
  needs: "project_policy.read",
};

function readme(host      , project        )                                 {
  return call(host, README, { project }, (value) => value === null ? null : decodeReadme(value));
}

const FILES             = {
  name: "project_policy.files",
  tier: "kernel",
  needs: "project_policy.read",
};

function files(host      , project        , query        )                            {
  return call(host, FILES, { project, query }, (value) => value            );
}

const FOLDER_HISTORY             = {
  name: "project_policy.folder_history",
  tier: "kernel",
  needs: "project_policy.read",
};

function folderHistory(
  host      ,
  project        ,
  folder        ,
)                                  {
  return call(host, FOLDER_HISTORY, { project, folder }, (value) => value                  );
}

const READ_FOLDERS             = {
  name: "project_policy.read_folders",
  tier: "kernel",
  needs: "project_policy.read",
};

function readFolders(host      , project        )                                         {
  return call(host, READ_FOLDERS, { project }, (value) => value                         );
}
return { encodeStoredPolicy, decodeStoredPolicy, encodeReadme, decodeReadme, CHOICES, choices, GET, get, SAVE, save, SAVE_FULL_ACCESS, saveFullAccess, INSTRUCTION_FILE, instructionFile, SHELL, shell, PLACED_OUTSIDE, placedOutside, MOVE_STATE, moveState, README, readme, FILES, files, FOLDER_HISTORY, folderHistory, READ_FOLDERS, readFolders };
})();

const __m2 = (() => {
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

const { shell } = __m1;
const { actionable, button, el, heading, reply, row, stack, text } = __m2;

const NO_TERMINALS = "Project terminals are not available on this system yet.";

const BESIDE_HIDDEN = "This project hides a folder, so a terminal can't make, rename or delete anything right beside that folder or directly in the folders above it. It can still change the files that were there when it opened, but not with a program that saves by replacing the file. To change files that came later, open a new shell.";

const GIT_READS = "Git can't stage, commit or switch branches in a terminal here.";

const GIT_WRITES = "Do that in the IDE tab, under Source Control, or in a terminal outside CrazyAgent.";

const GIT_WRITES_OUTSIDE = "Do that in a terminal outside CrazyAgent.";

async function render(host      , input             )                       {
  const target = input.target;
  const project = target.kind === "project" && actionable(target.id) ? target.id : null;
  const read = project === null ? null : await shell(host, project);
  const told = read !== null && read.ok ? read.value : null;
  if (told !== null && told.unserved !== null) {
    return reply(stack(heading("Terminals"), text(NO_TERMINALS, "muted")));
  }
  return reply(stack(
    project === null ? heading("Terminals")
      : row(heading("Terminals"), button("New shell", `term:shell:${project}`, [], { icon: "plus" })),
    text("A login shell confined to the project. It keeps running while you look elsewhere.", "muted"),
    ...(told?.git_reads_only ? [text(`${GIT_READS} ${told.editor_runs ? GIT_WRITES : GIT_WRITES_OUTSIDE}`, "muted")] : []),
    ...(told?.hidden_shuts_folder ? [text(BESIDE_HIDDEN, "muted")] : []),
    el({ kind: "desktop_only", feature: "terminal", title: "Terminal", handle: "shell" }),
  ));
}

async function act(_host      )                {}

export { render, act };
