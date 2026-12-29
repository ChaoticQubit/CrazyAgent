import assert from "node:assert/strict";
import { test } from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const command = (over = {}) => ({
  id: "docs", project: null, runs: ["/usr/local/bin/docs", "--root", "/srv/my docs"], url: null, keys: [],
  on: true, on_here: true, state: "needs_approval", version: "3", check: null, ...over,
});
const settings = { page: "settings", target: { kind: "none" } };
const project = { page: "settings", target: { kind: "project", id: "p1" } };
const served = (servers, more = {}) => loadPlugin("mcp-ui", {
  "mcp.servers": () => ok(servers), "mcp.add": ok(null), "mcp.change": ok(null), "mcp.remove": ok(null),
  "mcp.set_on": ok(null), "mcp.approve": ok(null), "mcp.tools": () => ok([]), ...more,
});
const kinds = (reply) => reply.page.nodes.map((node) => node.component);
const writes = (plugin) => plugin.calls.filter(([name]) => name !== "mcp.servers" && name !== "mcp.tools");

test("a waiting server shows its full command and Approve sends exactly that text", async () => {
  const plugin = await served([command()]);
  const { desktop, tui } = await plugin.renderBoth(settings);
  for (const reply of [desktop, tui]) {
    for (const word of ["docs", "/usr/local/bin/docs", "--root", "/srv/my docs", "Needs approval"]) {
      assert.ok(texts(reply.page).includes(word), word);
    }
  }
  assert.ok(actions(desktop.page).includes("approve:3:docs"));
  await plugin.act("approve:3:docs");
  assert.deepEqual(writes(plugin), [["mcp.approve", {
    id: "docs", runs: ["/usr/local/bin/docs", "--root", "/srv/my docs"], url: null, keys: [], project: null, version: "3",
  }]]);
});

test("Approve sends nothing when the server changed since it was drawn", async () => {
  let version = "3";
  const plugin = await served([], { "mcp.servers": () => ok([command({ version })]) });
  await plugin.render(settings);
  version = "4";
  await plugin.act("approve:3:docs");
  assert.deepEqual(writes(plugin), []);
  const reply = await plugin.render(settings);
  assert.ok(texts(reply.page).includes("This server changed. Check it again."));
});

test("an approved server offers no Approve, and an empty page says so", async () => {
  const approved = await served([command({ state: "approved" })]);
  const reply = await approved.render(settings);
  assert.ok(texts(reply.page).includes("Approved"));
  assert.ok(!actions(reply.page).some((id) => id.startsWith("approve:")));
  const none = await served([]);
  const empty = await none.render(settings);
  assert.ok(texts(empty.page).includes("No MCP servers yet"));
});

test("a refused read says it could not load and offers to try again", async () => {
  const plugin = await served([], { "mcp.servers": refused("offline") });
  const reply = await plugin.render(settings);
  assert.ok(texts(reply.page).includes("Couldn't load your MCP servers."));
  assert.ok(actions(reply.page).includes("retry"));
});

test("adding a command sends the program and one argument per line, for the page's place", async () => {
  for (const [input, scope] of [[settings, null], [project, "p1"]]) {
    const plugin = await served([]);
    await plugin.render(input);
    await plugin.act("add");
    const form = await plugin.render(input);
    assert.ok(kinds(form).some((part) => part.kind === "field" && part.id === "args" && part.multiline));
    await plugin.act("save", { name: " docs ", kind: "command", command: " /bin/docs ", args: "--port\n8 1\n\n" });
    assert.deepEqual(writes(plugin), [["mcp.add", {
      id: "docs", project: scope, draft: { runs: ["/bin/docs", "--port", "8 1"], url: null, keys: [] },
    }]]);
    const after = await plugin.render(input);
    assert.ok(!kinds(after).some((part) => part.kind === "form"), "the form closes");
  }
});

test("adding an address sends it, after the type is switched", async () => {
  const plugin = await served([]);
  await plugin.render(settings);
  await plugin.act("add");
  await plugin.act("kind", { kind: "url", name: "web" });
  const form = await plugin.render(settings);
  assert.ok(kinds(form).some((part) => part.kind === "field" && part.id === "url"));
  assert.ok(!kinds(form).some((part) => part.id === "command"));
  await plugin.act("save", { name: "web", kind: "url", url: "https://example.com/mcp" });
  assert.deepEqual(writes(plugin), [["mcp.add", {
    id: "web", project: null, draft: { runs: null, url: "https://example.com/mcp", keys: [] },
  }]]);
});

test("a refused save keeps the form open and says why in plain words", async () => {
  const sentences = {
    mcp_looks_like_key: "That looks like a key, so nothing was saved. Name it under Key names or Key headers, then save its value there.",
    mcp_command_invalid: "Enter the full path to the command, starting with /.",
    mcp_name_taken: "An MCP server with this name already exists.",
  };
  for (const [code, sentence] of Object.entries(sentences)) {
    const plugin = await served([], { "mcp.add": { refused: { kind: "rejected", code } } });
    await plugin.render(settings);
    await plugin.act("add");
    await plugin.act("save", { name: "docs", kind: "command", command: "docs", args: "" });
    const reply = await plugin.render(settings);
    assert.ok(texts(reply.page).includes(sentence), sentence);
    const drawn = kinds(reply).map((part) => part.kind);
    assert.ok(drawn.includes("form") && drawn.indexOf("notice") > drawn.indexOf("form"), "said by the button");
    assert.ok(!texts(reply.page).some((value) => value.includes(code)), "no code shows");
  }
});

test("changing a server starts from what it runs and sends the version it started from", async () => {
  const plugin = await served([command({ state: "approved" })]);
  await plugin.render(settings);
  await plugin.act("edit:docs");
  const form = await plugin.render(settings);
  const values = Object.fromEntries(kinds(form).filter((part) => part.kind === "field").map((part) => [part.id, part.value]));
  assert.deepEqual(values, { command: "/usr/local/bin/docs", args: "--root\n/srv/my docs", keys: "" });
  assert.ok(texts(form.page).includes("A change means you approve it again."));
  await plugin.act("save", { kind: "command", command: "/usr/local/bin/docs", args: "--root\n/srv/other" });
  assert.deepEqual(writes(plugin), [["mcp.change", {
    id: "docs", draft: { runs: ["/usr/local/bin/docs", "--root", "/srv/other"], url: null, keys: [] }, version: "3",
  }]]);
});

test("the switch turns a server off here or everywhere", async () => {
  for (const [input, scope] of [[settings, null], [project, "p1"]]) {
    const plugin = await served([command({ state: "approved" })]);
    await plugin.render(input);
    await plugin.act("toggle:docs", { "on.docs": "false" });
    assert.deepEqual(writes(plugin), [["mcp.set_on", { id: "docs", project: scope, on: false }]]);
  }
  const off = await served([command({ on: false })]);
  const reply = await off.render(project);
  assert.ok(texts(reply.page).includes("Turned off for every project in Settings."));
  assert.ok(!kinds(reply).some((part) => part.kind === "switch"));
  assert.ok(!actions(reply.page).includes("remove:docs"), "another place's server is not removed here");
});

test("removing asks first, then removes", async () => {
  const plugin = await served([command()]);
  await plugin.render(settings);
  await plugin.act("remove:docs");
  const asked = await plugin.render(settings);
  assert.ok(texts(asked.page).includes("Remove this MCP server?"));
  assert.deepEqual(writes(plugin), []);
  await plugin.act("remove-yes:docs");
  assert.deepEqual(writes(plugin), [["mcp.remove", { id: "docs" }]]);
});

test("a command cannot pass for the page's own words or hide characters", async () => {
  const plugin = await served([command({ runs: ["/bin/x", "Approved\u202eyes"] })]);
  const reply = await plugin.render(settings);
  assert.ok(!texts(reply.page).some((value) => value.includes("\u202e")));
  const rows = kinds(reply).find((part) => part.kind === "kv").rows;
  assert.deepEqual(rows.map((entry) => entry.key), ["Command", "Argument", "For"]);
});

test("the form says a command runs outside the sandbox in a project with Full access", async () => {
  const plugin = await served([]);
  await plugin.render(settings);
  await plugin.act("add");
  const form = await plugin.render(settings);
  assert.ok(texts(form.page).some((said) => said.includes("sandbox") && said.includes("Full access")));
});

test("a project's own server that is off keeps its switch on that project's page", async () => {
  const plugin = await served([command({ project: "p1", state: "approved", on: false })]);
  const reply = await plugin.render(project);
  assert.ok(reply.page.nodes.some(({ component }) => component.kind === "switch" && component.on === false));
  assert.ok(!texts(reply.page).includes("Turned off for every project in Settings."));
  await plugin.act("toggle:docs", { "on.docs": "true" });
  assert.deepEqual(writes(plugin), [["mcp.set_on", { id: "docs", project: "p1", on: true }]]);
});

test("a server on this computer says which projects reach it", async () => {
  const said = async (url) => {
    const plugin = await served([command({ runs: null, url })]);
    return texts((await plugin.render(settings)).page).some((line) => line.startsWith("On this computer:"));
  };
  for (const url of ["http://127.0.0.1:8931/mcp", "http://localhost/mcp", "https://[::1]:9/mcp"]) assert.equal(await said(url), true, url);
  for (const url of ["https://docs.example/mcp", "https://127.0.0.1.example.com/mcp"]) assert.equal(await said(url), false, url);
});

test("the card and the form say port 443 works under Port 443 only on macOS", async () => {
  const says = (page) => texts(page).some((line) => line.includes("on macOS also at port 443 under Port 443 only"));
  const plugin = await served([command({ runs: null, url: "http://127.0.0.1:443/mcp" })]);
  assert.ok(says((await plugin.render(settings)).page));
  await plugin.act("add");
  await plugin.act("kind", { kind: "url" });
  assert.ok(says((await plugin.render(settings)).page));
});

test("the form says who reaches a server for each access level, network choice and system", async () => {
  const plugin = await served([], { "mcp.add": refused("mcp_url_unkeyed") });
  await plugin.render(settings);
  await plugin.act("add");
  await plugin.act("kind", { kind: "url" });
  const said = texts((await plugin.render(settings)).page).join("\n");
  for (const words of [
    "http://[::1]", "localhost means 127.0.0.1.",
    "With Full access agents reach it whatever the project's network is. Without it, under None no agent gets it, under Port 443 only it needs port 443, and under Open any port works.",
    "on Linux only at port 1024 or higher", "On Windows, only with Full access.",
    "with a key, write its number, as a name that leads there gets no key. Without a key, agents reach it only with Full access.",
    "at least 16 characters",
  ]) assert.ok(said.includes(words), words);
  await plugin.act("save", { name: "web", kind: "url", url: "https://docs.example./mcp", headers: "Authorization" });
  assert.ok(texts((await plugin.render(settings)).page).join("\n").includes("No key is ever sent to that address."));
});

test("switching the type and back keeps everything typed, and so does a refused save", async () => {
  const plugin = await served([], { "mcp.add": refused("mcp_command_invalid") });
  await plugin.render(settings);
  await plugin.act("add");
  const value = async (id) => (await plugin.render(settings)).page.nodes.map(({ component }) => component)
    .find((part) => part.kind === "field" && part.id === id).value;
  await plugin.act("kind", { kind: "url", name: "docs", command: "/bin/docs", args: "--port\n8" });
  await plugin.act("kind", { kind: "command", name: "docs", url: "https://docs.example/mcp" });
  assert.deepEqual([await value("name"), await value("command"), await value("args")], ["docs", "/bin/docs", "--port\n8"]);
  await plugin.act("save", { name: "docs", kind: "command", command: "docs", args: "--x" });
  assert.deepEqual([await value("command"), await value("args")], ["docs", "--x"]);
  await plugin.act("kind", { kind: "url", name: "docs", command: "docs", args: "--x" });
  assert.equal(await value("url"), "https://docs.example/mcp");
});

test("a waiting server shows a long argument and address whole", async () => {
  const long = `--filter=${"a".repeat(1000)}`;
  const address = `https://docs.example/${"b".repeat(1500)}`;
  for (const over of [{ runs: ["/bin/docs", long] }, { runs: null, url: address }]) {
    const plugin = await served([command(over)]);
    const reply = await plugin.render(settings);
    assert.ok(texts(reply.page).includes(over.url ?? long));
  }
});

test("Settings names the project a server is for", async () => {
  const projects = ok({ items: [{ id: "p1", name: "Website" }], more: false });
  const plugin = await served([command({ project: "p1" })], { "projects.list": projects });
  assert.ok(texts((await plugin.render(settings)).page).includes("Website"));
  const unread = await served([command({ project: "p1" })], { "projects.list": refused("offline") });
  assert.ok(texts((await unread.render(settings)).page).includes("One project"));
});

test("a key shows whether its value is saved, and is saved and forgotten from the card", async () => {
  const keys = [{ name: "API_KEY", saved: false, cleared: false }, { name: "other-key", saved: true, cleared: false }];
  const plugin = await served([command({ keys })], { "mcp.save_secret": ok(null), "mcp.forget_secret": ok(null) });
  const { desktop, tui } = await plugin.renderBoth(settings);
  for (const reply of [desktop, tui]) {
    for (const word of ["API_KEY", "Not saved", "other-key", "Key saved", "Agents don't get this server until every key is saved."]) {
      assert.ok(texts(reply.page).includes(word), word);
    }
  }
  const offered = actions(desktop.page);
  assert.ok(offered.includes("save-key:docs:API_KEY") && !offered.includes("forget-key:docs:API_KEY"));
  await plugin.act("save-key:docs:API_KEY");
  await plugin.act("forget-key:docs:other-key");
  assert.deepEqual(writes(plugin), [
    ["mcp.save_secret", { id: "docs", name: "API_KEY", reaches: "/usr/local/bin/docs --root /srv/my docs" }],
    ["mcp.forget_secret", { id: "docs", name: "other-key" }],
  ]);
});

test("a server by URL takes keys by header, and says agents never see them", async () => {
  const keys = [{ name: "Authorization", saved: false, cleared: true }, { name: "X-Api-Key", saved: true, cleared: false }];
  const url = "https://docs.example/mcp";
  const plugin = await served([command({ runs: null, url, keys })], { "mcp.save_secret": ok(null), "mcp.change": ok(null), "mcp.add": ok(null) });
  const { desktop, tui } = await plugin.renderBoth(settings);
  for (const reply of [desktop, tui]) {
    const said = texts(reply.page).join("\n");
    assert.match(said, /Agents never see these keys\./u);
    assert.match(said, /If the server refuses a key, agents start without its tools or their calls to it fail\./u);
    assert.match(said, /Type Authorization again\. The address changed/u);
    assert.doesNotMatch(said, /can read|command changed/u);
  }
  const near = await served([command({ runs: null, url: "http://127.0.0.1:9000/mcp", keys })]);
  const card = texts((await near.render(settings)).page).join("\n");
  assert.match(card, /On Windows no agent gets a server with key headers yet\./u);
  assert.doesNotMatch(card, /On Windows, only with Full access/u);
  await plugin.act("save-key:docs:Authorization");
  await plugin.act("edit:docs");
  const form = await plugin.render(settings);
  assert.equal(kinds(form).find((part) => part.id === "headers")?.value, "Authorization\nX-Api-Key");
  assert.match(texts(form.page).join("\n"), /agents never see it/u);
  await plugin.act("save", { kind: "url", url, headers: " X-Api-Key \n\n" });
  await plugin.act("add");
  await plugin.act("save", { name: "web", kind: "url", url, headers: "Authorization", keys: "API_KEY" });
  assert.deepEqual(writes(plugin), [
    ["mcp.save_secret", { id: "docs", name: "Authorization", reaches: url }],
    ["mcp.change", { id: "docs", draft: { runs: null, url, keys: ["X-Api-Key"] }, version: "3" }],
    ["mcp.add", { id: "web", project: null, draft: { runs: null, url, keys: ["Authorization"] } }],
  ]);
});

test("a web server with a key too short to hide says so where its state is read", async () => {
  const keys = [{ name: "Authorization", saved: true, cleared: false, short: true }];
  const url = "https://docs.example/mcp";
  const plugin = await served([command({ runs: null, url, keys, state: "approved" })], { "mcp.save_secret": refused("mcp_key_short") });
  const { desktop, tui } = await plugin.renderBoth(settings);
  for (const reply of [desktop, tui]) {
    const said = texts(reply.page);
    assert.ok(said.includes("Key too short") && !said.includes("Approved") && !said.includes("Key saved"));
    assert.ok(said.includes("Agents don't get this server: Authorization is shorter than 16 characters, so it could be guessed. Replace it with a longer key."));
  }
  assert.ok(actions(desktop.page).includes("save-key:docs:Authorization"));
  await plugin.act("save-key:docs:Authorization");
  const after = texts((await plugin.render(settings)).page);
  assert.ok(after.includes("A key for a server reached by URL needs at least 16 characters: a shorter one can be guessed from what the server repeats back. Nothing was saved."));
});

test("an approved command server can be checked, and the card shows what was found", async () => {
  const approved = (check) => command({ state: "approved", check });
  const found = [
    [null, []],
    [{ running: true, problem: null, tools: [] }, ["Checking: starting the server."]],
    [{ running: false, problem: "it did not answer in time", tools: [] }, ["Check failed: it did not answer in time."]],
    [{ running: false, problem: null, tools: ["search", "fetch"] }, ["Tools (2): search, fetch"]],
  ];
  for (const [check, words] of found) {
    const plugin = await served([approved(check)], { "mcp.check": ok(null) });
    const { desktop, tui } = await plugin.renderBoth(settings);
    for (const reply of [desktop, tui]) {
      for (const word of words) assert.ok(texts(reply.page).includes(word), word);
    }
    assert.equal(actions(desktop.page).includes("check:docs"), check?.running !== true);
  }
  const plugin = await served([approved(null)], { "mcp.check": ok(null) });
  await plugin.act("check:docs");
  assert.deepEqual(writes(plugin), [["mcp.check", { id: "docs" }]]);
  const waiting = await served([command()]);
  assert.ok(!actions((await waiting.render(settings)).page).includes("check:docs"));
});

test("each tool has a switch, app-wide or for the project looked at, and a way back", async () => {
  const offered = [
    { server: "crazyagent-team", name: "ask", on: true, here: null },
    { server: "docs", name: "search", on: false, here: true },
    { server: "docs", name: "fetch", on: false, here: null },
  ];
  const more = { "mcp.tools": () => ok(offered), "mcp.switch_tool": ok(null), "mcp.restore_tools": ok(null) };
  for (const [input, scope, searchOn] of [[settings, null, false], [project, "p1", true]]) {
    const plugin = await served([command({ state: "approved" })], more);
    const { desktop, tui } = await plugin.renderBoth(input);
    for (const reply of [desktop, tui]) assert.ok(texts(reply.page).includes("Built-in tools"));
    const search = kinds(desktop).find((part) => part.id === "tool.docs.search");
    assert.equal(search.kind.on ?? search.on, searchOn);
    assert.ok(actions(desktop.page).includes("restore:docs"));
    assert.ok(!actions(desktop.page).includes("restore:crazyagent-team"));
    await plugin.act("tool:docs:fetch", { "tool.docs.fetch": "true" });
    await plugin.act("tool:crazyagent-team:ask", { "tool.crazyagent-team.ask": "false" });
    await plugin.act("restore:docs");
    assert.deepEqual(writes(plugin), [
      ["mcp.switch_tool", { server: "docs", project: scope, tool: "fetch", state: "on" }],
      ["mcp.switch_tool", { server: "crazyagent-team", project: scope, tool: "ask", state: "off" }],
      ["mcp.restore_tools", { server: "docs", project: scope }],
    ]);
  }
});

test("a key dropped by a changed command is asked for again, with why", async () => {
  const keys = [{ name: "API_KEY", saved: false, cleared: true }, { name: "other", saved: false, cleared: false }];
  const plugin = await served([command({ state: "approved", keys })]);
  const words = texts((await plugin.render(settings)).page);
  assert.ok(words.includes("Type API_KEY again. The command changed, and a saved key is only given to the command it was typed for."));
});

test("switches that can't be read say so and offer the defaults back", async () => {
  const rows = [{ server: "docs", name: "", on: true, here: null }];
  const plugin = await served([command({ state: "approved" })], { "mcp.tools": () => ok(rows), "mcp.restore_tools": ok(null) });
  const reply = await plugin.render(settings);
  assert.ok(texts(reply.page).some((words) => words.startsWith("Couldn't read which tools are switched off")));
  assert.ok(actions(reply.page).includes("restore:docs"));
  assert.ok(!kinds(reply).some((part) => part.kind === "switch" && part.id.startsWith("tool.")));
});

test("a cut tool list says the others can't be switched off, with or without switches", async () => {
  const check = { running: false, problem: null, tools: ["search"], cut: true };
  const rows = [{ server: "docs", name: "search", on: true, here: null }];
  for (const tools of [[], rows]) {
    const plugin = await served([command({ state: "approved", check })], { "mcp.tools": () => ok(tools) });
    const words = texts((await plugin.render(settings)).page);
    assert.ok(words.includes("It has more tools than the first 1, which are the ones listed here. The others can't be switched off."));
  }
});
