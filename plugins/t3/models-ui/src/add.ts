import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { add, catalog, check, localModels, pools, remove, savePool } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { MethodEntry, ProviderEntry } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { signInStatus } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { allAccounts, failed, field, form, hint, note, picker, why } from "./common.ts";
import { harnessOf, openPanel, readSignIn, signInAct, signInPanel, starts, subscriptionProvider } from "./sign_in.ts";
import type { Panel } from "./sign_in.ts";

const MODELS_MAX = 64;
const MEMBERS_MAX = 15;

type Pooling =
  | { readonly kind: "offer" }
  | { readonly kind: "picking"; readonly error: string }
  | { readonly kind: "added"; readonly name: string };

const TILES: { readonly [provider: string]: { readonly name: string; readonly line: string } } = {
  chatgpt: { name: "ChatGPT", line: "Sign in with your ChatGPT subscription." },
  claude: { name: "Claude", line: "Sign in with your Claude subscription." },
  openai_api: { name: "OpenAI", line: "Use an OpenAI API key." },
  anthropic_api: { name: "Anthropic", line: "Use an Anthropic API key." },
  gemini: { name: "Gemini", line: "Pay-as-you-go Google Gemini API key." },
  openrouter: { name: "OpenRouter", line: "One key for many models." },
  openai_compatible: { name: "OpenAI-compatible URL", line: "Any server that speaks the OpenAI API." },
  local: { name: "Local models (Ollama)", line: "Ollama, LM Studio or a server on this computer." },
};

type Draft = {
  readonly name: string;
  readonly url: string;
  readonly model: string;
  readonly keyed: boolean;
};

type Step =
  | { readonly kind: "closed" }
  | { readonly kind: "tiles" }
  | {
    readonly kind: "form";
    readonly provider: string;
    readonly draft: Draft | null;
    readonly found: readonly string[];
    readonly error: string;
  }
  | {
    readonly kind: "done";
    readonly account: bigint;
    readonly name: string;
    readonly line: string;
    readonly pool: Pooling;
  }
  | { readonly kind: "signin"; readonly name: string; readonly panel: Panel };

let step: Step = { kind: "closed" };

export const adding = (): boolean => step.kind !== "closed";

type Offer = { readonly provider: ProviderEntry; readonly entry: MethodEntry };

async function offers(host: Host): Promise<readonly Offer[] | null> {
  const read = await catalog(host);
  if (!read.ok) return null;
  return read.value.providers
    .flatMap((provider) => {
      const own = subscriptionProvider(provider.provider);
      const entry = provider.methods.find((method) => (method.method === "subscription") === own);
      return entry === undefined ? [] : [{ provider, entry }];
    });
}

const tileOf = (provider: ProviderEntry): { readonly name: string; readonly line: string } =>
  Object.hasOwn(TILES, provider.provider)
    ? TILES[provider.provider] as { name: string; line: string }
    : { name: clean(provider.name), line: "" };

async function defaultName(host: Host, provider: ProviderEntry): Promise<string> {
  const read = await allAccounts(host, null);
  const taken = new Set(read.ok ? read.value.items.map((account) => account.label) : []);
  const short = (provider.name.split(" / ")[0] as string).replace(/ \(.*\)$/u, "");
  let index = 1;
  while (taken.has(`${short} ${index}`)) index += 1;
  return `${short} ${index}`;
}

function tiles(list: readonly Offer[]): Tree {
  return stack(
    heading("Add an account"),
    ...list.map(({ provider }) => el(
      { kind: "card", action: { id: `add-pick:${provider.provider}` } },
      heading(tileOf(provider).name),
      hint(tileOf(provider).line),
    )),
    button("Cancel", "add-close"),
  );
}

async function entryForm(host: Host, offer: Offer, at: Extract<Step, { kind: "form" }>): Promise<Tree> {
  const { entry, provider } = offer;
  const local = provider.provider === "local";
  const draft = at.draft ?? {
    name: await defaultName(host, provider),
    url: entry.url_preset ?? "",
    model: "",
    keyed: false,
  };
  const inputs = ["account-name"];
  const kids: Tree[] = [field("account-name", "Account name", draft.name)];
  if (entry.url !== "hidden") {
    inputs.push("account-url");
    kids.push(
      field("account-url", "Base URL", draft.url),
      hint(local ? "Ollama listens on http://127.0.0.1:11434/v1 by default." : "For example https://api.together.xyz/v1"),
    );
  }
  if (entry.key === "optional") {
    inputs.push("account-keyed");
    kids.push(el({ kind: "switch", id: "account-keyed", label: "This server needs an API key", on: draft.keyed }));
  }
  if (entry.key !== "hidden") {
    kids.push(hint("CrazyAgent asks you for the key after you choose Save. You won't see it again."));
  }
  if (entry.model !== "hidden") {
    inputs.push("account-model");
    const label = local || entry.method === "url" ? "Model" : "Default model";
    kids.push(at.found.length > 0
      ? picker("select", "account-model", label, at.found.map((model, index) => ({ value: `m${index}`, label: model })), `m${at.found.indexOf(draft.model)}`)
      : field("account-model", label, draft.model));
  }
  if (local) kids.push(row(button("Find models", "add-find", ["account-name", "account-url", "account-model"])));
  return stack(
    heading(clean(entry.label)),
    ...(entry.method === "subscription"
      ? [...kids, starts(provider.provider, inputs)]
      : [form("add-account", "Add account", "add-save", inputs, ...kids)]),
    ...note(at.error, "danger"),
    row(button("Back", "add-open"), button("Cancel", "add-close")),
  );
}

const doneWith = (account: bigint, name: string, line: string): Step =>
  ({ kind: "done", account, name, line, pool: { kind: "offer" } });

async function pooled(host: Host, at: Extract<Step, { kind: "done" }>): Promise<readonly Tree[]> {
  if (at.pool.kind === "added") return [text(`Added to ${clean(at.pool.name)}.`, "success")];
  const read = await pools(host);
  if (at.pool.kind === "offer") {
    const held = read.ok ? read.value.pools.find((pool) => pool.members.includes(at.account)) : undefined;
    return held === undefined ? [row(button("Add to a pool", "add-pool-open"))]
      : [text(`Added to ${clean(held.name)}.`, "success")];
  }
  if (!read.ok) return [el({ kind: "notice", text: "Couldn't load pools.", tone: "danger" })];
  const open = read.value.pools
    .filter((pool) => pool.members.length < MEMBERS_MAX && !pool.members.includes(at.account));
  if (open.length === 0) return [hint("No pool can take this account."), row(button("New pool", "go:settings:pools"))];
  const offered = open.map((pool, index) => ({ value: `p${index}`, label: clean(pool.name) }));
  return [
    picker("select", "add-pool-choice", "Pool", offered, "p0"),
    row(button("Add to pool", "add-pool", ["add-pool-choice"])),
    ...note(at.pool.error, "danger"),
  ];
}

export async function addPage(host: Host): Promise<Tree> {
  if (step.kind === "signin") {
    const read = await readSignIn(host, step.panel);
    if (read?.ok === true && read.value.state === "signed_in") {
      step = doneWith(step.panel.account, step.name, "Signed in.");
    } else {
      return signInPanel(step.panel, read, [
        hint("Leaving before it's signed in removes this account."),
        row(button("Stop signing in", "add-close")),
      ]);
    }
  }
  const at = step;
  if (at.kind === "done") {
    return stack(
      heading("Account added"),
      text(clean(at.name)),
      text(at.line),
      ...await pooled(host, at),
      row(button("Done", "add-close"), button("Add another account", "add-open")),
    );
  }
  const list = await offers(host);
  if (list === null) return stack(failed("Couldn't load the kinds of account."), button("Cancel", "add-close"));
  if (at.kind === "form") {
    const offer = list.find((each) => each.provider.provider === at.provider);
    if (offer !== undefined) return entryForm(host, offer, at);
  }
  return tiles(list);
}

async function addedLine(host: Host, account: bigint, method: string): Promise<string> {
  if (method === "api_key") return "Key saved. CrazyAgent will check it the first time an agent uses it.";
  const checked = await check(host, account);
  if (!checked.ok) {
    const unsupported = "code" in checked.refusal && checked.refusal.code === "account_check_unsupported";
    return unsupported ? "Saved." : `Saved. ${why(checked.refusal)}`;
  }
  if (!checked.value.reachable) return "Saved. Can't reach this URL. Check the address and that the server is running.";
  if (!checked.value.accepted) return "Saved. This URL didn't accept the key. Check it and try again.";
  const count = checked.value.models.length;
  return `Connected. ${count} ${count === 1 ? "model" : "models"} found.`;
}

async function find(host: Host, url: string): Promise<{ readonly found: readonly string[]; readonly error: string }> {
  const read = await localModels(host, url);
  if (!read.ok) return { found: [], error: why(read.refusal) };
  const found = [...new Set(read.value.models.filter((model) => clean(model) === model && model !== ""))]
    .slice(0, MODELS_MAX);
  const error = found.length > 0 ? ""
    : `No models found. Pull one on the local server at ${url}, then try again.`;
  return { found, error };
}

/** The model the form holds: the picked server model, else the typed text. Inputs: the step
 * and the input values. Output: the model. */
function typedModel(at: Extract<Step, { kind: "form" }>, inputs: Inputs): string {
  const value = (inputs["account-model"] ?? "").trim();
  return at.found.length > 0 ? at.found[Number(value.slice(1))] ?? "" : value;
}

async function save(
  host: Host,
  at: Extract<Step, { kind: "form" }>,
  inputs: Inputs,
  press: string,
): Promise<void> {
  const offer = (await offers(host))?.find((each) => each.provider.provider === at.provider);
  if (offer === undefined) return;
  const { entry, provider } = offer;
  const name = (inputs["account-name"] ?? "").trim();
  const url = (inputs["account-url"] ?? "").trim();
  const model = typedModel(at, inputs);
  const keyed = entry.key === "required" || (entry.key === "optional" && inputs["account-keyed"] === "true");
  const draft = { name, url, model, keyed };
  const refuse = (error: string): void => {
    step = { ...at, draft, error };
  };
  if (name === "" || [...name].length > 60 || /\p{Cc}/u.test(name)) {
    return refuse("Use an account name of up to 60 characters on one line.");
  }
  if (entry.url === "required" && url === "") {
    return refuse("Enter a full URL that starts with https://, or http://127.0.0.1 for this computer.");
  }
  if (entry.model === "required" && model === "") return refuse("Choose a model.");
  if (/\s/u.test(model)) return refuse("Use a model name without spaces.");
  const added = await add(host, {
    provider: provider.provider,
    method: entry.method,
    name,
    url: entry.url === "hidden" || url === "" ? null : url,
    model: entry.model === "hidden" || model === "" ? null : model,
    with_key: keyed,
  });
  if (!added.ok) return refuse(why(added.refusal));
  if (entry.method === "subscription") {
    const panel = await signInAct(host, openPanel(added.value, provider.provider), press, inputs);
    step = { kind: "signin", name, panel };
    return;
  }
  step = doneWith(added.value, name, await addedLine(host, added.value, entry.method));
}

type Inputs = { readonly [id: string]: string };

/** Ends the sign-in of an account added in this flow and removes the account, unless it is
 * signed in by now. Inputs: the bound host and the panel. Output: none. */
async function abandon(host: Host, panel: Panel): Promise<string> {
  const harness = harnessOf(panel.provider);
  if (panel.started) {
    const read = await signInStatus(host, harness, panel.account);
    if (read.ok && read.value.state === "signed_in") return "";
    await signInAct(host, panel, "signin-cancel", {});
  }
  const removed = await remove(host, panel.account);
  return removed.ok ? "" : why(removed.refusal);
}

async function onSignIn(host: Host, at: Extract<Step, { kind: "signin" }>, id: string, inputs: Inputs): Promise<void> {
  step = { ...at, panel: await signInAct(host, at.panel, id, inputs) };
}

async function toPool(host: Host, at: Extract<Step, { kind: "done" }>, inputs: Inputs): Promise<void> {
  const refuse = (error: string): void => {
    step = { ...at, pool: { kind: "picking", error } };
  };
  const read = await pools(host);
  if (!read.ok) return refuse(why(read.refusal));
  const open = read.value.pools
    .filter((pool) => pool.members.length < MEMBERS_MAX && !pool.members.includes(at.account));
  const picked = open[Number((inputs["add-pool-choice"] ?? "").slice(1))];
  if (picked === undefined) return refuse("Choose a pool.");
  const saved = await savePool(host, { ...picked, members: [...picked.members, at.account] });
  if (!saved.ok) return refuse(why(saved.refusal));
  step = { ...at, pool: { kind: "added", name: picked.name } };
}

export async function addAct(host: Host, id: string, inputs: Inputs): Promise<void> {
  const at = step;
  if (at.kind === "signin") {
    if (id === "add-close") {
      await abandon(host, at.panel);
      step = { kind: "closed" };
    } else await onSignIn(host, at, id, inputs);
    return;
  }
  if (id === "add-open") step = { kind: "tiles" };
  else if (id === "add-close") step = { kind: "closed" };
  else if (id.startsWith("add-pick:")) {
    step = { kind: "form", provider: id.slice("add-pick:".length), draft: null, found: [], error: "" };
  } else if (at.kind === "done") {
    if (id === "add-pool-open") step = { ...at, pool: { kind: "picking", error: "" } };
    else if (id === "add-pool") await toPool(host, at, inputs);
  } else if (at.kind !== "form") return;
  else if (["add-save", "signin-start", "signin-browser"].includes(id)) await save(host, at, inputs, id);
  else if (id === "add-find") {
    const url = (inputs["account-url"] ?? "").trim();
    const draft = {
      name: inputs["account-name"] ?? "", url, model: typedModel(at, inputs), keyed: false,
    };
    step = { ...at, draft, ...await find(host, url) };
  }
}
