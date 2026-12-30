import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";
import { PLACES } from "../frontend/places.js";

const PROJECT = "shop-1";
const TARGET = { kind: "project", id: PROJECT };
const HEAD = "1".repeat(40);
const RULES = ["squash_only", "no_force_push", "security_policy"];
const SENDS = `All 3 commits of the branch main up to ${HEAD.slice(0, 12)}, with 2 files, and one commit more if the ignore lines, SECURITY.md or .github/dependabot.yml change. Then 3 of the 25 standard rules are turned on for the repository, where GitHub allows them`;
const PLAN = { owner: "acme", name: "shop", description: "A shop", is_private: true, docs: false };

const status = (state = "signed_in") => ok({
  state, login: state === "signed_in" ? "octo" : null, method: state === "signed_in" ? "device" : null,
  user_code: null, url: null, expires_ms: null, problem: null,
});
const empty = {
  plan: null, step: "not_started", busy: false, ready: false, account: null, full_name: null, lines: "",
  sends: "", files: [], file_count: null, older: [], older_count: 0, findings: [], more: false, stopped: null,
  left: null, rules: [],
};
const held = (over = {}) => ok({
  ...empty, plan: PLAN, step: "lines", ready: true, account: "octo", lines: ".env*\ntarget/\n", sends: SENDS,
  files: ["app.txt", "README.md"], file_count: 2, rules: RULES, ...over,
});

const base = {
  "github.status": status(),
  "github.publish": ok(empty),
  "github.prompt": ok(false),
  "github.owners": ok({ logins: ["octo", "acme"], more: false, read_ms: "5", loading: false, problem: null }),
  "github.owners_load": ok(null),
  "github.publish_start": ok(null),
  "github.publish_approve": ok(null),
  "github.publish_exclude": ok(null),
  "github.publish_recheck": ok(null),
  "github.publish_continue": ok(null),
  "github.publish_discard": ok(null),
  "github.answer_prompt": ok(null),
  "projects.list": ok({ items: [{ id: PROJECT, name: "My Shop", repository_count: 1 }], more: false }),
};

const open = async (fixtures = {}) => {
  const plugin = await loadPlugin("github-ui", { ...base, ...fixtures });
  const drawn = () => plugin.render({ page: "publish", target: TARGET });
  return { plugin, drawn, ...await plugin.renderBoth({ page: "publish", target: TARGET }) };
};
const words = (reply) => texts(reply.page).join("\n");
const ids = (reply) => actions(reply.page);
const nodes = (reply, kind) => reply.page.nodes.map((node) => node.component).filter((one) => one.kind === kind);
const labelled = (reply, label) => nodes(reply, "button").find((one) => one.label === label);
const sent = (plugin, name) => plugin.calls.filter(([capability]) => capability === name).map(([, input]) => input);

test("the Overview of a project places the publish card", () => {
  const rows = PLACES.filter((row) => row.route === "project/overview" && row.slot === "main");
  const row = rows.find((one) => one.plugin === "github-ui");
  assert.deepEqual([row.page, row.target], ["publish", "id"]);
  assert.equal(rows.at(-1), row);
});

test("a project that was looked at and is not on GitHub is offered, with both ways out", async () => {
  const { plugin, desktop, tui, drawn } = await open({ "github.prompt": ok(true) });
  for (const reply of [desktop, tui]) {
    assert.match(words(reply), /This project is not on GitHub\. Publish it\?/u);
    assert.deepEqual(ids(reply), [`publish-open:${PROJECT}`, `publish-later:${PROJECT}`, `publish-never:${PROJECT}`]);
  }
  await plugin.act(`publish-later:${PROJECT}`);
  await plugin.act(`publish-never:${PROJECT}`);
  assert.deepEqual(sent(plugin, "github.answer_prompt"), [
    { project: PROJECT, answer: "not_now" }, { project: PROJECT, answer: "never" },
  ]);
  await drawn();
});

test("a project with no offer keeps one quiet way to publish", async () => {
  const { desktop } = await open();
  assert.deepEqual(ids(desktop), [`publish-open:${PROJECT}`]);
  assert.equal(labelled(desktop, "Publish to GitHub").look, "quiet");
});

test("the form starts private, under the signed-in account, named for the project", async () => {
  const { plugin, drawn } = await open();
  await plugin.act(`publish-open:${PROJECT}`);
  assert.equal(sent(plugin, "github.owners_load").length, 1);
  const form = await drawn();
  const [owner] = nodes(form, "select");
  assert.deepEqual([owner.choices.map((one) => one.value), owner.selected], [["octo", "acme"], 0]);
  assert.deepEqual(nodes(form, "field").map((one) => [one.id, one.value]), [["name", "My-Shop"], ["description", ""]]);
  const [seen] = nodes(form, "segmented");
  assert.equal(seen.choices[seen.selected].value, "private");
  assert.deepEqual(nodes(form, "switch").map((one) => [one.id, one.on]), [["docs", false]]);
  await plugin.act(`publish-start:${PROJECT}`, {
    owner: "acme", name: " shop ", description: "A shop", visibility: "public", docs: "true",
  });
  assert.deepEqual(sent(plugin, "github.publish_start"), [{
    project: PROJECT, plan: { owner: "acme", name: "shop", description: "A shop", is_private: false, docs: true },
  }]);
});

test("a refused start keeps what was typed and says why", async () => {
  const { plugin, drawn } = await open({ "github.publish_start": refused("github_repo_name_invalid") });
  await plugin.act(`publish-open:${PROJECT}`);
  await plugin.act(`publish-start:${PROJECT}`, {
    owner: "acme", name: "a b", description: "d", visibility: "public", docs: "false",
  });
  const form = await drawn();
  assert.match(words(form), /letters, digits, dots, dashes and underscores/u);
  assert.equal(nodes(form, "field")[0].value, "a b");
  assert.equal(nodes(form, "select")[0].selected, 1);
  assert.equal(nodes(form, "segmented")[0].selected, 1);
});

test("signed out, the form leads to the sign-in and cannot start", async () => {
  const { plugin, drawn } = await open({ "github.status": status("signed_out") });
  await plugin.act(`publish-open:${PROJECT}`);
  const form = await drawn();
  assert.match(words(form), /Sign in to GitHub first/u);
  assert.deepEqual(ids(form), ["go:settings:github", `publish-cancel:${PROJECT}`]);
});

test("before approval the card shows everything the sheet is about", async () => {
  const older = [".crazyagent/notes.md"];
  const { desktop, tui } = await open({ "github.publish": held({ older, older_count: 4 }) });
  for (const reply of [desktop, tui]) {
    const drawn = words(reply);
    for (const part of [
      /acme\/shop/u, /Private/u, /Signed in as octo/u, /A shop/u, /Docs folder: left out/u,
      /All 3 commits of the branch main/u, /app\.txt/u, /README\.md/u, /4 older files/u,
      /\.crazyagent\/notes\.md/u, /and 3 more/u, /Squash merge only/u, /No force pushes to main/u,
      /Security policy \(SECURITY\.md\)/u, /Rules not listed here are turned off/u,
    ]) assert.match(drawn, part);
  }
  const [lines] = nodes(desktop, "field");
  assert.deepEqual([lines.id, lines.value, lines.multiline], ["lines", ".env*\ntarget/\n", true]);
});

test("approve sends exactly the plan shown, with only the lines changed", async () => {
  const older = [".crazyagent/notes.md"];
  const long = `Every file ${"x".repeat(300)}`;
  const { plugin } = await open({ "github.publish": held({ older, older_count: 1, sends: long }) });
  await plugin.act(`publish-approve:${PROJECT}`, { lines: ".env*\nsecret/\n" });
  assert.deepEqual(sent(plugin, "github.publish_approve"), [{
    project: PROJECT, account: "octo", full_name: "acme/shop", is_private: true, description: "A shop",
    docs: false, sends: long, older, older_count: 1, lines: ".env*\nsecret/\n",
  }]);
});

test("a declined sheet is not an error, and another refusal is told in a sentence", async () => {
  const declined = await open({ "github.publish": held(), "github.publish_approve": refused("owner_declined") });
  await declined.plugin.act(`publish-approve:${PROJECT}`, { lines: "a\n" });
  assert.doesNotMatch(words(await declined.drawn()), /declined|didn't work/u);
  const differs = await open({
    "github.publish": held(), "github.publish_approve": refused("github_publish_approval_differs"),
  });
  await differs.plugin.act(`publish-approve:${PROJECT}`, { lines: "a\n" });
  assert.match(words(await differs.drawn()), /changed since it was shown/u);
});

test("a file with a secret can be left out, and one already committed cannot", async () => {
  const findings = [{ path: "config/key.pem", line: 3, kind: "private_key" }];
  const files = "Every file the ignore lines do not leave out, as one commit on the branch main";
  const fresh = await open({
    "github.publish": held({ step: "blocked", ready: false, findings, more: true, sends: files, stopped: "github_publish_secret_found" }),
  });
  assert.match(words(fresh.desktop), /config\/key\.pem[\s\S]*Line 3: looks like a private key/u);
  assert.match(words(fresh.tui), /config\/key\.pem, line 3: looks like a private key/u);
  assert.ok(ids(fresh.desktop).includes("editor:show:-:3"), ids(fresh.desktop).join(" "));
  assert.ok(!ids(fresh.tui).some((id) => id.startsWith("editor:")));
  assert.match(words(fresh.desktop), /There are more/u);
  await fresh.plugin.act(`publish-exclude:${PROJECT}:0`);
  assert.deepEqual(sent(fresh.plugin, "github.publish_exclude"), [{ project: PROJECT, path: "config/key.pem" }]);
  const committed = await open({
    "github.publish": held({ step: "blocked", ready: false, findings, stopped: "github_publish_secret_found" }),
  });
  assert.ok(!ids(committed.desktop).some((id) => id.startsWith("publish-exclude:")));
  assert.match(words(committed.desktop), /already in a commit/u);
});

test("every step draws, with only the buttons that can work", async () => {
  const at = async (over) => (await open({ "github.publish": held({ ready: false, ...over }) })).desktop;
  const go = [`publish-continue:${PROJECT}`, `publish-discard:${PROJECT}`];
  for (const step of ["lines", "blocked", "checking", "committed", "creating", "created", "pushed"]) {
    const busy = await at({ step, busy: true });
    assert.deepEqual(ids(busy), [], `${step} is busy`);
    assert.ok(words(busy).length > 0);
  }
  assert.deepEqual(ids(await at({ step: "lines", stopped: "github_publish_timed_out" })),
    [`publish-recheck:${PROJECT}`, `publish-change:${PROJECT}`, `publish-discard:${PROJECT}`]);
  assert.deepEqual(ids(await at({ step: "checking", stopped: "github_publish_stopped" })), go);
  assert.deepEqual(ids(await at({ step: "committed", stopped: "github_repo_name_taken" })),
    [`publish-continue:${PROJECT}`, `publish-change:${PROJECT}`, `publish-discard:${PROJECT}`]);
  assert.deepEqual(ids(await at({ step: "creating", stopped: "github_unreachable" })), go);
  const created = await at({ step: "created", full_name: "acme/shop", stopped: "github_push_failed" });
  assert.deepEqual(ids(created), go);
  assert.match(words(created), /acme\/shop is on GitHub\. Your files may not all be there yet/u);
  assert.deepEqual(ids(await at({ step: "pushed", full_name: "acme/shop", stopped: "github_unreachable" })), go);
  const done = await at({ step: "done", full_name: "acme/shop", stopped: "github_publish_origin_kept" });
  assert.deepEqual(ids(done), []);
  assert.match(words(done), /https:\/\/github\.com\/acme\/shop/u);
  assert.match(words(done), /already had a remote/u);
  for (const stopped of ["github_repo_not_found", "github_repo_changed"]) {
    const gone = await at({ step: "done", full_name: "acme/shop", stopped });
    assert.doesNotMatch(words(gone), /This project is on GitHub as/u, stopped);
  }
});

test("an approval that came back says why", async () => {
  const quiet = (await open({ "github.publish": held() })).desktop;
  for (const [stopped, reason] of [
    ["github_publish_files_not_seen", /Not every file could be read/u],
    ["github_publish_head_moved", /The project changed since it was shown/u],
  ]) {
    assert.doesNotMatch(words(quiet), reason);
    const back = (await open({ "github.publish": held({ stopped }) })).desktop;
    assert.match(words(back), reason);
    assert.ok(ids(back).some((id) => id.startsWith("publish-approve")), "it can still be approved");
  }
});

test("discarding asks first and names what stays on GitHub", async () => {
  const { plugin, drawn } = await open({ "github.publish": held({ step: "created", ready: false, stopped: "github_push_failed" }) });
  await plugin.act(`publish-discard:${PROJECT}`);
  assert.equal(sent(plugin, "github.publish_discard").length, 0);
  const asked = await drawn();
  assert.deepEqual(ids(asked), [`publish-discard-yes:${PROJECT}`, `publish-keep:${PROJECT}`]);
  await plugin.act(`publish-discard-yes:${PROJECT}`);
  assert.deepEqual(sent(plugin, "github.publish_discard"), [{ project: PROJECT }]);
  const left = await open({ "github.publish": ok({ ...empty, left: "acme/shop", stopped: "github_publish_left_maybe" }) });
  assert.match(words(left.desktop), /acme\/shop may be on GitHub/u);
  const pushed = await open({ "github.publish": ok({ ...empty, left: "acme/shop", stopped: "github_publish_left_pushed" }) });
  assert.match(words(pushed.desktop), /Your files are on GitHub in acme\/shop/u);
  const maybe = await open({ "github.publish": ok({ ...empty, left: "acme/shop", stopped: "github_publish_left_maybe_pushed" }) });
  assert.match(words(maybe.desktop), /acme\/shop may hold your files/u);
  for (const each of [left, pushed, maybe]) assert.doesNotMatch(words(each.desktop), /empty repository/u);
});

test("every code a publish can stop on has its own sentence", async () => {
  const root = new URL("../../../", import.meta.url);
  const sources = (folder) => readdirSync(new URL(folder, root), { recursive: true })
    .filter((name) => name.endsWith(".rs") && !/tests|fake/u.test(name))
    .map((name) => readFileSync(new URL(`${folder}${name}`, root), "utf8"));
  const code = [
    ...sources("apps/host/src/git_publish/"), ...sources("apps/host/src/git_remote/"),
    readFileSync(new URL("apps/host/src/git_publish.rs", root), "utf8"),
    ...sources("plugins/t2/github/src/"),
  ].join("\n");
  const codes = new Set([...code.matchAll(/"(github_(?:publish|push|repo)_[a-z_]+)"/gu)].map((match) => match[1]));
  assert.ok(codes.size > 30);
  const unknown = "Publishing didn't work. Try again.";
  const missing = [];
  for (const stopped of [...codes].filter((one) => one !== "github_repo_page_invalid")) {
    const { desktop } = await open({ "github.publish": held({ step: "checking", ready: false, stopped }) });
    if (words(desktop).includes(unknown)) missing.push(stopped);
  }
  assert.deepEqual(missing, []);
});

const MOST = 64;
const many = (word) => Array.from({ length: MOST }, (_, at) => `${word}/${at}.txt`);
const ALL_RULES = Array.from({ length: 25 }, (_, at) => `rule_${at}`);

test("the largest reply the host can send still draws, on the sheet and when blocked", async () => {
  const findings = Array.from({ length: MOST }, (_, at) => ({ path: `secret/${at}.pem`, line: at + 1, kind: "private_key" }));
  const states = [
    { files: many("src"), file_count: 4000, older: many(".crazyagent"), older_count: 900, rules: ALL_RULES },
    { step: "blocked", ready: false, findings, more: true, stopped: "github_publish_secret_found" },
  ];
  for (const state of states) {
    const plugin = await loadPlugin("github-ui", { ...base, "github.publish": held(state) });
    const drawn = await plugin.renderBoth({ page: "publish", target: TARGET });
    for (const side of [drawn.desktop, drawn.tui]) assert.ok(texts(side.page).length > 0);
  }
});
