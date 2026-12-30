import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const settings = (changed = {}) => ({
  main_number: "dollars", prices: "bundled", project_limits: "hidden",
  spend_confirm: "confirm_each", all_limited: "notice", resets_source: "off", ...changed,
});
const account = (id, label, provider = "chatgpt", changed = {}) => ({
  id: String(id), provider, label, limited: false, signed_in: true, five_hour: null, weekly: null, ...changed,
});
const held = (id, changed = {}) => ({
  account: String(id), count: 2, expires_ms: null, read_ms: String(Date.now()), ready: true, blocked: null,
  state: null, outcome: null, origin: null, requested_ms: null, settled_ms: null, ...changed,
});
const fixtures = ({ money = {}, resets = [held(1)], accounts = [account(1, "Home")], ...changed } = {}) => ({
  "model.money": ok(settings(money)),
  "model.accounts": ok({ items: accounts, more: false }),
  "model.resets": ok({ items: resets }),
  "model.pools": ok({ pools: [] }),
  "model.usage_table": ok({ rows: [], more: false }),
  "model.limit_reads": ok({ items: [] }),
  "projects.list": ok({ items: [], more: false }),
  "model.spend_reset": ok(null),
  "model.spend_reset_now": ok(null),
  "model.set_money": ok(null),
  "model.allow_spend": ok(null),
  ...changed,
});
const load = (given) => loadPlugin("usage-ui", fixtures(given));
const spends = (plugin) => plugin.calls.filter(([name]) => name.startsWith("model.spend_reset")).map(([name, input]) => [name, String(input.account)]);
const presses = (page) => actions(page).filter((id) => id.startsWith("reset:"));

for (const page of ["metrics", "spend"]) {
  test(`the ${page} page shows what each account holds and what is not reported`, async () => {
    const plugin = await load({
      accounts: [account(1, "Home"), account(2, "Spare")],
      resets: [held(1, { expires_ms: String(new Date(2999, 0, 2, 3, 4).getTime()) }), held(2, { count: null, ready: false, blocked: "usage_reset_unknown" })],
    });
    const { desktop, tui } = await plugin.renderBoth({ page });
    for (const drawn of [desktop, tui]) {
      const seen = texts(drawn.page).join("\n");
      assert.ok(seen.includes("2 free resets held, the next expires 2999-01-02 03:04"), seen);
      assert.ok(seen.includes("Free resets: not reported"), seen);
      assert.ok(!seen.includes("0 free resets"), seen);
      assert.deepEqual(presses(drawn.page), ["reset:ask:1"]);
    }
  });
}

test("under Confirm each the press raises the confirmed verb, under One click the other", async () => {
  const asked = await load({});
  await asked.act("reset:ask:1");
  assert.deepEqual(spends(asked), [["model.spend_reset", "1"]]);
  const clicked = await load({ money: { spend_confirm: "one_click" } });
  assert.deepEqual(presses((await clicked.render({ page: "metrics" })).page), ["reset:now:1"]);
  await clicked.act("reset:now:1");
  assert.deepEqual(spends(clicked), [["model.spend_reset_now", "1"]]);
});

test("Off offers no button and says so", async () => {
  const plugin = await load({ money: { spend_confirm: "off" } });
  const page = (await plugin.render({ page: "metrics" })).page;
  assert.deepEqual(presses(page), []);
  assert.ok(texts(page).includes("Using free resets is off."));
});

test("a Claude account shows no button", async () => {
  const plugin = await load({ accounts: [account(1, "Work", "claude")], resets: [held(1, { count: null, ready: false, blocked: "usage_spend_not_in_app" })] });
  const page = (await plugin.render({ page: "metrics" })).page;
  assert.deepEqual(presses(page), []);
  assert.ok(texts(page).join("\n").includes("Claude's own app"));
});

test("an attempt in flight has no button and an unknown one offers the same attempt again", async () => {
  for (const state of ["queued", "sent"]) {
    const plugin = await load({ resets: [held(1, { state, ready: false })] });
    const page = (await plugin.render({ page: "metrics" })).page;
    assert.deepEqual(presses(page), []);
    assert.ok(texts(page).includes("Using a free reset now."), state);
  }
  const plugin = await load({ resets: [held(1, { state: "unknown" })] });
  const { desktop, tui } = await plugin.renderBoth({ page: "metrics" });
  for (const drawn of [desktop, tui]) {
    const seen = texts(drawn.page);
    assert.ok(seen.includes("It is not known whether the last try used a reset."));
    assert.ok(seen.includes("Try the same request again"));
    assert.deepEqual(presses(drawn.page), ["reset:ask:1"]);
  }
  const likely = await load({ resets: [held(1, { state: "unknown", count: 1, ready: false, blocked: "usage_reset_likely_used" })] });
  const page = (await likely.render({ page: "metrics" })).page;
  assert.deepEqual(presses(page), []);
  assert.ok(texts(page).join("\n").includes("likely used one"));
});

test("how the last try ended is said in words", async () => {
  for (const [outcome, words] of [
    ["reset", "A free reset was used."],
    ["nothing_to_reset", "The provider found nothing to reset."],
    ["usage_spend_refused", "The provider refused, so no reset was used."],
    ["usage_spend_not_sent", "The app stopped before the request left, so no reset was used."],
    ["usage_reset_likely_used", "The provider's answer was lost. The account held fewer resets after it, so one was likely used."],
    ["usage_reset_unknown", "How many free resets the account held was not known, so nothing was sent."],
    ["usage_reading_old", "The limits were not read lately enough, so nothing was sent."],
    ["usage_spend_signed_out", "The account signed out before the request left, so no reset was used."],
    ["usage_spend_signed_out_unknown", "The account signed out before the provider answered, so it is not known whether a reset was used."],
    ["usage_reset_just_used", "This pool already had a try open or made within the hour, so no second reset was used."],
    ["something_new", "It is not known how the last try ended."],
  ]) {
    const plugin = await load({ resets: [held(1, { state: "settled", outcome, settled_ms: String(Date.now()) })] });
    const seen = texts((await plugin.render({ page: "metrics" })).page).join("\n");
    assert.ok(seen.includes(words), `${outcome}: ${seen}`);
    assert.ok(!seen.includes("usage_"), seen);
  }
});

test("a refused press says why, and a declined sheet says nothing", async () => {
  const plugin = await load({ "model.spend_reset": refused("usage_no_reset") });
  await plugin.act("reset:ask:1");
  assert.ok(texts((await plugin.render({ page: "metrics" })).page).includes("This account holds no free reset."));
  const declined = await load({ "model.spend_reset": refused("owner_declined") });
  await declined.act("reset:ask:1");
  const seen = texts((await declined.render({ page: "metrics" })).page).join("\n");
  assert.ok(!seen.includes("Couldn't use"), seen);
});

test("a looser spend setting goes through the confirmed verb, a tighter one does not", async () => {
  const plugin = await load({});
  await plugin.act("money:spend_confirm", { spend_confirm: "one_click" });
  await plugin.act("money:all_limited", { all_limited: "auto_spend" });
  await plugin.act("money:spend_confirm", { spend_confirm: "off" });
  const sent = plugin.calls.map(([name, input]) => [name, input.value]);
  assert.deepEqual(sent, [["model.allow_spend", "one_click"], ["model.allow_spend", "auto_spend"], ["model.set_money", "off"]]);
});

test("a Claude account says not read while the source is off, and what it holds once read", async () => {
  const claude = { accounts: [account(1, "Work", "claude")] };
  const none = held(1, { count: null, ready: false, blocked: "usage_spend_not_in_app" });
  const off = await load({ ...claude, resets: [none] });
  assert.ok(texts((await off.render({ page: "metrics" })).page).includes("Free resets: not read. Settings, Pools turns reading on."));
  const stale = await load({ ...claude, resets: [held(1, { ready: false, blocked: "usage_spend_not_in_app" })] });
  assert.ok(!texts((await stale.render({ page: "metrics" })).page).join("\n").includes("2 free resets"), "off shows no count");
  const unread = await load({ ...claude, resets: [none], money: { resets_source: "as_claude_code" } });
  assert.ok(texts((await unread.render({ page: "metrics" })).page).includes("Free resets: not reported"));
  const read = await load({ ...claude, money: { resets_source: "as_claude_code" }, resets: [held(1, { ready: false, blocked: "usage_spend_not_in_app" })] });
  const seen = texts((await read.render({ page: "metrics" })).page).join("\n");
  assert.ok(seen.includes("2 free resets held"), seen);
});

const full = { five_hour: { percent: 100, resets_at_ms: String(Date.now() + 3_600_000) } };
const pool = (members) => ok({ pools: [{ id: "p", name: "Main", members, projects: [], strategy: null, fallback_allowed: false }] });
const limitedPool = (changed = {}) => ({
  accounts: [account(1, "Home", "chatgpt", full), account(2, "Spare", "chatgpt", full)],
  resets: [held(1), held(2, { count: 0, ready: false, blocked: "usage_no_reset" })],
  "model.pools": pool(["1", "2"]), ...changed,
});

test("under Notice a pool at its limit names the accounts that hold a free reset", async () => {
  for (const page of ["metrics", "spend"]) {
    const plugin = await load(limitedPool());
    const { desktop, tui } = await plugin.renderBoth({ page });
    for (const drawn of [desktop, tui]) {
      assert.ok(texts(drawn.page).includes("Every account in Main is at its limit. A free reset is held by Home."), page);
    }
  }
  const none = await load(limitedPool({ resets: [held(1, { count: null }), held(2, { count: 0 })] }));
  const seen = texts((await none.render({ page: "metrics" })).page);
  assert.ok(seen.includes("Every account in Main is at its limit. None is known to hold a free reset."), seen.join("\n"));
});

test("no notice under the other choices or while one account has room", async () => {
  for (const given of [
    limitedPool({ money: { all_limited: "no_hint" } }),
    limitedPool({ money: { all_limited: "auto_spend" } }),
    limitedPool({ accounts: [account(1, "Home", "chatgpt", full), account(2, "Spare")] }),
  ]) {
    const plugin = await load(given);
    const seen = texts((await plugin.render({ page: "metrics" })).page).join("\n");
    assert.ok(!seen.includes("is at its limit"), seen);
  }
});

test("a reset used on its own is said to have been", async () => {
  const plugin = await load({ resets: [held(1, { state: "settled", outcome: "reset", origin: "auto", settled_ms: String(Date.now()) })] });
  const seen = texts((await plugin.render({ page: "metrics" })).page).join("\n");
  assert.ok(seen.includes("On its own: A free reset was used."), seen);
});

test("a use soon after another says it would be a second one, and can still be pressed", async () => {
  const SECOND = "One was used within the last hour, so this would be a second.";
  const MAYBE = "One may have been used within the last hour, so this could be a second.";
  const ago = (minutes) => String(Date.now() - minutes * 60_000);
  for (const [changed, said] of [
    [{ outcome: "reset", origin: "auto", settled_ms: ago(5) }, true],
    [{ outcome: "usage_reset_likely_used", origin: "auto", settled_ms: ago(5) }, MAYBE],
    [{ outcome: "usage_spend_signed_out_unknown", origin: "confirmed", settled_ms: ago(5) }, MAYBE],
    [{ outcome: "reset", origin: "confirmed", settled_ms: ago(5) }, true],
    [{ outcome: "reset", origin: "auto", settled_ms: ago(61) }, false],
    [{ outcome: "usage_rate_limited", origin: "auto", settled_ms: ago(5) }, false],
  ]) {
    const plugin = await load({ resets: [held(1, { state: "settled", ...changed })] });
    const { desktop, tui } = await plugin.renderBoth({ page: "metrics" });
    for (const drawn of [desktop, tui]) {
      const shown = [SECOND, MAYBE].filter((line) => texts(drawn.page).includes(line));
      const wanted = said === true ? [SECOND] : said === false ? [] : [said];
      assert.deepEqual(shown, wanted, JSON.stringify(changed));
      assert.deepEqual(presses(drawn.page), ["reset:ask:1"]);
    }
  }
});
