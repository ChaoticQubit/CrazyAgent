import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { signOut } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { check, pools, profile, remove, rename } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Account, AccountProfile, Pool } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { button, clean, el, heading, list as rowsOf, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tone } from "../../../../crates/sdk/ts/src/ui.ts";
import { adding, addAct, addPage } from "./add.ts";
import { readyPart } from "./ready.ts";
import { harnessOf, openPanel, readSignIn, signInAct, signInPanel, subscriptionProvider } from "./sign_in.ts";
import type { Panel } from "./sign_in.ts";
import { allAccounts, andList, failed, field, form, hint, note, picker, why } from "./common.ts";

type Entry = { readonly account: Account; readonly profile: AccountProfile | null };

let after: bigint | null = null;
let opened: bigint | null = null;
let confirming = false;
let search = "";
let provider = "";
let message = "";
let problem = "";
let checkLine = "";
let panel: Panel | null = null;

function status({ account, profile: held }: Entry): string {
  if (account.limited) return "At a limit";
  if (account.signed_in) return "Signed in";
  if (held?.keyed === true) return "Key saved";
  return held?.method === "subscription" ? "Not signed in" : "Saved";
}

const TONES: Readonly<Record<string, Tone>> = {
  "At a limit": "warning", "Not signed in": "warning", "Signed in": "success", "Key saved": "success",
};

async function entry(host: Host, account: Account): Promise<Entry> {
  const read = await profile(host, account.id);
  return { account, profile: read.ok ? read.value : null };
}

const providerName = (held: Entry): string => clean(held.profile?.provider_name ?? held.account.provider);

const memberOf = (list: readonly Pool[], account: bigint): readonly Pool[] =>
  list.filter((pool) => pool.members.includes(account));

/** What deleting an account does to the pools it is in. Inputs: the pools and the account.
 * Output: the sentence, empty when it is in none. */
function poolEffect(list: readonly Pool[], account: bigint): string {
  const left = memberOf(list, account);
  if (left.length === 0) return "";
  const emptied = left.filter((pool) => pool.members.length === 1).map((pool) => clean(pool.name));
  const names = andList(left.map((pool) => clean(pool.name)));
  const words = `It leaves ${left.length === 1 ? "pool" : "pools"} ${names}.`;
  if (emptied.length === 0) return words;
  return `${words} ${andList(emptied)} ${emptied.length === 1 ? "has" : "have"} no other account.`;
}

function confirmDelete(held: Entry, list: readonly Pool[]): Tree {
  const name = clean(held.account.label);
  const effect = poolEffect(list, held.account.id);
  const removed = held.profile?.keyed === true
    ? `${name} and its saved key are removed from CrazyAgent.`
    : `${name} is removed from CrazyAgent.`;
  return el(
    { kind: "dialog", title: `Delete ${name}?`, close: "delete-no" },
    stack(
      text(removed),
      ...(effect === "" ? [] : [text(effect)]),
      row(
        button(effect === "" ? "Delete account" : "Remove from pools and delete", "delete-yes"),
        button("Cancel", "delete-no"),
      ),
    ),
  );
}

const subscribed = (held: Entry): boolean =>
  held.profile?.method === "subscription" && subscriptionProvider(held.account.provider);

/** The read of the drawer's open panel. */
type Signing = Awaited<ReturnType<typeof readSignIn>>;

/** The sign-in part of the drawer: the open panel, else the buttons that fit the account. A
 * signed-out account's "Sign in" is drawn by its blocker, so it is not repeated here. */
function signInPart(held: Entry, signing: Signing): readonly Tree[] {
  if (!subscribed(held)) return [];
  if (panel?.account === held.account.id) return [signInPanel(panel, signing)];
  if (!held.account.signed_in) return [];
  return [row(button("Sign in again", "signin-open"), button("Sign out", "signin-out"))];
}

function details(held: Entry, list: readonly Pool[], signing: readonly Tree[]): Tree {
  const { account, profile: set } = held;
  const id = `rename-${account.id}`;
  const facts = [{ key: "Status", value: status(held), tone: "normal" as const }];
  if (set?.url != null) facts.push({ key: "Base URL", value: clean(set.url), tone: "normal" });
  if (set !== null && set.model !== "native-default") {
    facts.push({ key: "Default model", value: clean(set.model), tone: "normal" });
  }
  if (set?.keyed === true) facts.push({ key: "Key", value: "Key saved", tone: "normal" });
  const inside = memberOf(list, account.id).map((pool) => clean(pool.name));
  facts.push({ key: "Pools", value: inside.length === 0 ? "Not in a pool" : clean(inside.join(", ")), tone: "normal" });
  const checks = set?.method === "url"
    ? [row(button("Check again", "check")), ...(checkLine === "" ? [] : [text(checkLine)])]
    : [];
  return el(
    { kind: "drawer", title: clean(account.label), close: "close" },
    stack(
      hint(clean(`${providerName(held)}. ${set?.method_label ?? ""}`)),
      form(`form-${id}`, "Rename account", "rename", [id], field(id, "Name", account.label)),
      el({ kind: "kv", rows: facts }),
      ...signing,
      ...checks,
      row(button("Delete account", "delete"), button("Close", "close")),
      ...note(poolEffect(list, account.id)),
    ),
  );
}

function filtered(held: readonly Entry[]): readonly Entry[] {
  const needle = search.trim().toLowerCase();
  return held.filter((each) => (provider === "" || each.account.provider === provider)
    && (needle === "" || [each.account.label, providerName(each), each.profile?.method_label ?? ""]
      .some((value) => value.toLowerCase().includes(needle))));
}

/** The accounts, each a row that opens it: its name, what it is and its status. Inputs: the
 * accounts and the pools, null when they could not be read. Output: the list. */
function table(shown: readonly Entry[], list: readonly Pool[] | null): Tree {
  return rowsOf(...shown.map((held) => {
    const word = status(held);
    const inside = list === null ? null : memberOf(list, held.account.id).length;
    const about = [
      providerName(held),
      ...(held.profile === null ? [] : [held.profile.method_label]),
      ...(inside === null ? [] : [inside === 0 ? "Not in a pool" : `In ${inside} ${inside === 1 ? "pool" : "pools"}`]),
    ];
    return el(
      { kind: "list_row", action: { id: `open:${held.account.id}` } },
      text(clean(held.account.label)),
      hint(clean(about.join(" · "))),
      el({ kind: "status_chip", text: word, tone: TONES[word] ?? "muted" }),
    );
  }));
}

function listed(held: readonly Entry[], more: boolean, list: readonly Pool[] | null): readonly Tree[] {
  const shown = filtered(held);
  const providers = new Map(held.map((each) => [each.account.provider, providerName(each)]));
  const total = `${held.length} ${held.length === 1 ? "account" : "accounts"}`;
  const count = shown.length === held.length ? total : `${shown.length} of ${total}`;
  const pager: Tree[] = [];
  if (after !== null) pager.push(button("First accounts", "first"));
  if (more) pager.push(button("More accounts", `more:${held.at(-1)?.account.id}`));
  return [
    form("filter-accounts", "Search", "filter", ["account-search", "account-provider"], row(
      field("account-search", "Search accounts", search),
      picker("select", "account-provider", "Provider", [
        { value: "all", label: "All providers" },
        ...[...providers].map(([value, label]) => ({ value, label })),
      ], provider === "" ? "all" : provider, "filter-provider"),
    )),
    hint(count),
    shown.length === 0
      ? stack(text("No accounts match."), button("Clear filters", "clear"))
      : table(shown, list),
    row(...pager),
  ];
}

export async function accountsPage(host: Host): Promise<Tree> {
  if (adding()) return addPage(host);
  const signing = panel === null ? null : await readSignIn(host, panel);
  if (signing?.ok === true && signing.value.state === "signed_in") {
    panel = null;
    message = "Signed in.";
  }
  const read = await allAccounts(host, after);
  if (!read.ok) return failed("Couldn't load accounts.");
  const held = await Promise.all(read.value.items.map((account) => entry(host, account)));
  const none = held.length === 0 && after === null;
  const add = button("Add account", "add-open", [], { look: "primary", icon: "plus" });
  const head = [
    none ? heading("Accounts") : row(heading("Accounts"), add),
    hint("ChatGPT, Claude, API key and local model accounts your agents can use."),
    ...note(problem, "danger"),
    ...note(message, "success"),
  ];
  if (none) {
    return stack(
      ...head,
      el({ kind: "empty", text: "No accounts yet" }),
      hint("Add a ChatGPT, Claude, API key or local model account. You can add as many as you like."),
      add,
    );
  }
  const poolRead = await pools(host);
  const list = poolRead.ok ? poolRead.value.pools : null;
  const current = held.find((each) => each.account.id === opened);
  const drawer = current === undefined ? []
    : [confirming ? confirmDelete(current, list ?? []) : details(current, list ?? [], [
      ...await readyPart(host, current.account, current.profile, list,
        panel?.account === current.account.id ? null : button("Sign in", "signin-open")),
      ...signInPart(current, signing),
    ])];
  return stack(...head, ...drawer, ...listed(held, read.value.more, list));
}

/** Ends the drawer's sign-in panel, stopping a sign-in it left open. */
async function leavePanel(host: Host): Promise<void> {
  if (panel?.started === true) await signInAct(host, panel, "signin-cancel", {});
  panel = null;
}

/** Signs an account out through its maker's program. Inputs: the bound host and the account.
 * Output: whether nothing of its sign-in is left to keep. */
async function signedOut(host: Host, account: Account): Promise<boolean> {
  const out = await signOut(host, harnessOf(account.provider), account.id);
  if (out.ok) return true;
  problem = why(out.refusal);
  const code = "code" in out.refusal ? out.refusal.code : "";
  return ["agents_sign_out_unconfirmed", "exec_program_missing", "exec_program_replaceable", "exec_program_second_name"].includes(code);
}

async function onSignIn(host: Host, held: Account, id: string, inputs: { readonly [id: string]: string }): Promise<void> {
  if (id === "signin-open") panel = openPanel(held.id, held.provider);
  else if (id === "signin-out") {
    if (await signedOut(host, held) && problem === "") message = "Signed out.";
  } else if (panel === null) return;
  else panel = await signInAct(host, panel, id, inputs);
}

async function onDelete(host: Host, held: Account): Promise<void> {
  confirming = false;
  await leavePanel(host);
  if (held.signed_in && subscriptionProvider(held.provider) && !await signedOut(host, held)) return;
  const removed = await remove(host, held.id);
  if (removed.ok) {
    opened = null;
    message = "Account deleted.";
  } else problem = `Couldn't delete the account. ${why(removed.refusal)}`;
}

async function accountOf(host: Host, account: bigint): Promise<Account | undefined> {
  const read = await allAccounts(host, after);
  return read.ok ? read.value.items.find((each) => each.id === account) : undefined;
}

async function onOpened(host: Host, account: bigint, id: string, inputs: { readonly [id: string]: string }): Promise<void> {
  if (id.startsWith("signin-") || (id === "delete-yes" && confirming)) {
    const held = await accountOf(host, account);
    if (held === undefined) return;
    if (id === "delete-yes") await onDelete(host, held);
    else await onSignIn(host, held, id, inputs);
  } else if (id === "rename") {
    const name = (inputs[`rename-${account}`] ?? "").trim();
    const renamed = await rename(host, account, name);
    if (renamed.ok) message = "Account renamed.";
    else problem = why(renamed.refusal);
  } else if (id === "check") {
    const checked = await check(host, account);
    if (!checked.ok) checkLine = why(checked.refusal);
    else if (!checked.value.reachable) checkLine = "Can't reach this URL. Check the address and that the server is running.";
    else if (!checked.value.accepted) checkLine = "This URL didn't accept the key. Check it and try again.";
    else {
      const count = checked.value.models.length;
      checkLine = `Connected. ${count} ${count === 1 ? "model" : "models"} found.`;
    }
  }
}

export async function accountsAct(host: Host, id: string, inputs: { readonly [id: string]: string }): Promise<void> {
  message = "";
  problem = "";
  if (id.startsWith("add-") || (adding() && id.startsWith("signin-"))) {
    await leavePanel(host);
    opened = null;
    await addAct(host, id, inputs);
  } else if (id.startsWith("open:")) {
    await leavePanel(host);
    opened = BigInt(id.slice("open:".length));
    confirming = false;
    checkLine = "";
  } else if (id === "close") {
    await leavePanel(host);
    opened = null;
  }
  else if (id === "delete") confirming = true;
  else if (id === "delete-no") confirming = false;
  else if (id === "filter" || id === "filter-provider") {
    if (id === "filter") search = inputs["account-search"] ?? "";
    const chosen = inputs["account-provider"] ?? "all";
    provider = chosen === "all" ? "" : chosen;
  } else if (id === "clear") {
    search = "";
    provider = "";
  } else if (id === "first") after = null;
  else if (id.startsWith("more:")) after = BigInt(id.slice("more:".length));
  else if (opened !== null) await onOpened(host, opened, id, inputs);
}
