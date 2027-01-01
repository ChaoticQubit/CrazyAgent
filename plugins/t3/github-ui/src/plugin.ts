import type { Host, Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { cancelSignIn, reposLoad, saveToken, signIn, signOut, status } from "../../../../crates/sdk/ts/src/generated/github.ts";
import type { Status } from "../../../../crates/sdk/ts/src/generated/github.ts";
import { button, clean, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Client, RenderInput, RenderReply, Tone } from "../../../../crates/sdk/ts/src/ui.ts";
import { cloneAct, clonePage } from "./clone.ts";
import { publishAct, publishPage } from "./publish.ts";
import { defaultsAct, defaultsCard } from "./defaults.ts";
import { rulesAct, rulesPage } from "./rules.ts";

const KINDS = ["github.GithubChanged"];
const USER_CODE = /^[A-Z0-9-]{4,16}$/u;
const ADDRESS = /^https:\/\/github\.com\/[A-Za-z0-9/_-]{0,128}$/u;

/** What each code the sign-in can end on tells the owner to do. */
const SENTENCES: { readonly [code: string]: string } = {
  github_sign_in_expired: "The code expired. Sign in again to get a new one.",
  github_sign_in_denied: "The request was declined on GitHub. Sign in again and approve it.",
  github_sign_in_lost: "GitHub no longer knows that code. Sign in again to get a new one.",
  github_sign_in_pending: "GitHub is still waiting for your approval on its page.",
  github_sign_in_slow_down: "GitHub asked us to check less often. Keep this page open and it moves on.",
  github_device_flow_refused: "GitHub has code sign-in turned off for this app. Paste a token instead.",
  github_client_id_refused: "GitHub refused this app's sign-in. Paste a token instead.",
  github_reply_invalid: "GitHub's answer could not be read. Try again in a few minutes.",
  curl_missing: "CrazyAgent needs curl and this computer doesn't have it, so install curl and try again.",
  github_unreachable: "GitHub could not be reached. Check your connection and try again.",
  github_token_refused: "GitHub refused that token. Make a new one on GitHub and paste it.",
  github_token_unsaved: "The sign-in could not be saved. Unlock your keychain and sign in again.",
  github_token_not_deleted: "The old sign-in could not be removed. Unlock your keychain and keep the app open.",
  github_not_granted: "GitHub sign-in isn't allowed to run. Turn the GitHub plugin on and try again.",
  github_sign_in_busy: "The last sign-in is still being cleared. Wait a few seconds and press again.",
  github_already_signed_in: "You're already signed in. Sign out first to use another account.",
  secret_owner_entry_missing: "No token was pasted, so nothing was saved.",
};
const UNKNOWN = "The GitHub sign-in didn't work. Try again.";

const METHODS = {
  device: "Signed in with a code typed at GitHub.",
  cli: "Signed in with the GitHub CLI's account. Signing out here leaves the GitHub CLI signed in.",
  token: "Signed in with a pasted token.",
};

const sentence = (code: string): string => (Object.hasOwn(SENTENCES, code) ? SENTENCES[code] as string : UNKNOWN);
const refusalSentence = (refusal: Refusal): string => sentence("code" in refusal ? refusal.code : refusal.kind);
const notice = (words: string, tone: Tone = "danger"): readonly Tree[] =>
  (words === "" ? [] : [el({ kind: "notice", text: words, tone })]);

let failed = "";
let copied = "";
let toClone = false;

function signedOut(): readonly Tree[] {
  return [
    text("Signing in keeps your GitHub sign-in in your system's keychain. Agents never get it."),
    row(
      button("Sign in with GitHub", "sign-in", [], { look: "primary" }),
      button("Paste a token instead", "save-token", [], { look: "quiet" }),
    ),
  ];
}

const cancel = (): Tree => row(button("Cancel sign-in", "cancel-sign-in"));

function code(read: Status, client: Client): readonly Tree[] {
  const value = read.user_code ?? "";
  if (!USER_CODE.test(value)) return [text("Sign-in code:"), text(clean(value), "accent")];
  const shown = el({ kind: "markdown", text: `# ${value}` });
  if (client === "tui") return [shown];
  return [
    shown,
    row(button("Copy code", `copy:${value}`, [], { look: "primary" })),
    ...(copied === value ? [text("Code copied.", "success")] : []),
  ];
}

function waiting(read: Status, client: Client): readonly Tree[] {
  const address = read.url !== null && ADDRESS.test(read.url) ? [text(read.url)] : [];
  return [
    text("GitHub's page opens in your browser. Enter this code there and approve:"),
    ...code(read, client),
    ...(address.length === 0 ? [] : [text("If no page opened, go to this address:", "muted"), ...address]),
    text("Waiting for you to approve on GitHub. This page moves on by itself."),
    cancel(),
  ];
}

function step(read: Status, client: Client): readonly Tree[] {
  if (read.state === "signed_in") {
    return [
      text(`Signed in as ${clean(read.login ?? "")}`),
      text(read.method === null ? "" : METHODS[read.method], "muted"),
      row(button("Clone a repository", "clone-open", [], { look: "primary" }), button("Sign out of GitHub", "sign-out", [], { look: "danger" })),
    ];
  }
  if (read.state === "starting") return [text("Asking GitHub for a code..."), cancel()];
  if (read.state === "checking") return [text("Checking the sign-in with GitHub..."), cancel()];
  return read.state === "waiting" ? waiting(read, client) : signedOut();
}

/** What went wrong with the sign-in, over a card of the account or of the step the owner is at.
 * Inputs: the sign-in and the client. Output: the trees. */
function body(read: Status, client: Client): readonly Tree[] {
  if (read.problem === "github_sign_in_unavailable") {
    return notice("Signing in to GitHub is off on Linux in this version.", "warning");
  }
  return [
    ...notice(read.problem === null ? "" : sentence(read.problem)),
    el({ kind: "card", action: null }, heading("Your account"), ...step(read, client)),
  ];
}

export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.page === "clone") return clonePage(host);
  if (input.page === "publish") return publishPage(host, input);
  if (input.page === "rules") return rulesPage(host, input);
  const read = await status(host);
  if (!read.ok) {
    return reply(stack(heading("GitHub"), el({ kind: "load_error", text: "Couldn't load your GitHub sign-in." })), KINDS);
  }
  const tree = stack(heading("GitHub"), ...notice(failed), ...body(read.value, input.client), ...(read.value.state === "signed_in" ? await defaultsCard(host) : []));
  return reply(tree, KINDS, toClone ? { go: "go:clone" } : {});
}

export async function act(host: Host, press: { readonly id: string; readonly inputs?: Readonly<Record<string, string>> }): Promise<void> {
  if (press.id.startsWith("publish-")) return publishAct(host, press.id, press.inputs ?? {});
  const inputs = press.inputs ?? {};
  if (press.id.startsWith("rules-default:") || press.id === "rules-standard") return defaultsAct(host, press.id, inputs);
  if (press.id.startsWith("rules-")) return rulesAct(host, press.id, inputs);
  failed = "";
  toClone = press.id === "clone-open";
  if (toClone) await reposLoad(host, 1);
  await cloneAct(host, press.id, press.inputs ?? {});
  copied = press.id.startsWith("copy:") ? press.id.slice("copy:".length) : "";
  const calls = { "sign-in": signIn, "cancel-sign-in": cancelSignIn, "save-token": saveToken, "sign-out": signOut };
  if (!Object.hasOwn(calls, press.id)) return;
  const done = await calls[press.id as keyof typeof calls](host);
  if (!done.ok) failed = refusalSentence(done.refusal);
}
