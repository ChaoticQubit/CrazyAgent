import type { Host, Result } from "../../../../crates/sdk/ts/src/core.ts";
import { signIn, signInCancel, signInCode, signInStatus } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import type { SignIn } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { field, form, hint, note, why } from "./common.ts";

/** The subscription providers, each with the harness that signs it in and its maker's name. */
const MAKERS: { readonly [provider: string]: { readonly harness: string; readonly maker: string } } = {
  chatgpt: { harness: "codex", maker: "ChatGPT" },
  claude: { harness: "claude-code", maker: "Claude" },
};

const UNDRAWABLE = /[\p{Cc}\p{Cf}]/gu;
const LINK_CHARS_MAX = 8192;

/** One account's open sign-in panel: what the owner has done in it, never a code. */
export type Panel = {
  readonly account: bigint;
  readonly provider: string;
  readonly started: boolean;
  readonly codeSent: boolean;
  readonly cancelled: boolean;
  readonly problem: string;
};

export const subscriptionProvider = (provider: string): boolean => Object.hasOwn(MAKERS, provider);

export const harnessOf = (provider: string): string => MAKERS[provider]?.harness ?? "";

export const openPanel = (account: bigint, provider: string): Panel =>
  ({ account, provider, started: false, codeSent: false, cancelled: false, problem: "" });

let pending = false;

/** Whether a panel drawn since [`forgetWait`] still waits on its vendor. Output: the answer. */
export const waitsOnSignIn = (): boolean => pending;

/** Starts a draw with no panel waiting. */
export const forgetWait = (): void => {
  pending = false;
};

const cancelButton = (label: string): Tree => button(label, "signin-cancel");

/** The buttons that start a sign-in. Inputs: the provider and the fields each press sends.
 * Output: the row. */
export function starts(provider: string, inputs: readonly string[] = []): Tree {
  if (provider === "chatgpt") {
    return row(
      button("Get sign-in code", "signin-start", inputs),
      button("Sign in in this browser instead", "signin-browser", inputs),
    );
  }
  return row(button("Open Claude sign-in", "signin-start", inputs));
}

/** The vendor's address as plain text, whole: nothing in a page follows a link. Input: the
 * address the host accepted. Output: the text drawn. */
const address = (url: string): string => url.replace(UNDRAWABLE, " ").slice(0, LINK_CHARS_MAX);

function codeForm(): Tree {
  return stack(
    form("signin-code-form", "Send code", "signin-send", ["signin-code"],
      field("signin-code", "Paste the code from the Claude page", "")),
    hint("Only if Claude shows you a code. It's sent once and not kept."),
  );
}

function waiting(panel: Panel, read: SignIn): readonly Tree[] {
  const kids: Tree[] = [];
  if (read.code !== "") {
    kids.push(text("Enter this code on the sign-in page:"), text(clean(read.code), "accent"), hint("Sign-in page"));
  } else kids.push(hint("Open this page in your browser to sign in"));
  if (read.url !== "") kids.push(text(address(read.url)));
  if (read.wants_code && !panel.codeSent) kids.push(codeForm());
  kids.push(
    text(panel.codeSent ? "Code sent. Waiting for Claude to finish signing in..." : "Waiting for you to finish signing in..."),
    row(cancelButton("Cancel sign-in")),
  );
  return kids;
}

function body(panel: Panel, read: SignIn): readonly Tree[] {
  if (read.state === "starting") {
    return [text("Starting sign-in..."), row(cancelButton("Cancel sign-in"))];
  }
  if (read.state === "waiting") return waiting(panel, read);
  if (read.state === "failed") {
    return [text("Sign-in didn't finish.", "danger"), starts(panel.provider)];
  }
  return [starts(panel.provider)];
}

/** Where a panel's sign-in stands, or null before the owner starts it. Inputs: the bound host
 * and the panel. Output: the read. */
export async function readSignIn(host: Host, panel: Panel): Promise<Result<SignIn> | null> {
  return panel.started ? signInStatus(host, harnessOf(panel.provider), panel.account) : null;
}

/** Draws the sign-in of one account: the way to start it until the owner has, then where the
 * vendor's program says it stands. A sign-in still running, or one that could not be read,
 * makes [`waitsOnSignIn`] true. Inputs: the panel, its read and what to add while the account
 * is not signed in. Output: the tree. */
export function signInPanel(panel: Panel, read: Result<SignIn> | null, unfinished: readonly Tree[] = []): Tree {
  const maker = MAKERS[panel.provider]?.maker ?? "";
  const head = [heading(`Sign in with ${maker}`), ...note(panel.problem, "danger")];
  if (read === null) {
    const cancelled = panel.cancelled ? [text("Sign-in cancelled.", "danger")] : [];
    return stack(...head, ...cancelled, starts(panel.provider), ...unfinished);
  }
  if (!read.ok) {
    pending = true;
    const refused = el({ kind: "notice", text: why(read.refusal), tone: "danger" });
    return stack(...head, refused, row(cancelButton("Cancel sign-in")), ...unfinished);
  }
  pending = read.value.state === "starting" || read.value.state === "waiting";
  return stack(...head, ...body(panel, read.value), ...unfinished);
}

/** Runs one press of a panel. Inputs: the bound host, the panel, the action id and the input
 * values. Output: the panel as it now stands; a cancel or done leaves it unchanged, as the
 * caller closes it. */
export async function signInAct(
  host: Host,
  panel: Panel,
  id: string,
  inputs: { readonly [id: string]: string },
): Promise<Panel> {
  const harness = harnessOf(panel.provider);
  if (id === "signin-start" || id === "signin-browser") {
    const device = panel.provider === "chatgpt" && id === "signin-start";
    const begun = await signIn(host, harness, panel.account, device);
    if (!begun.ok) return { ...panel, problem: why(begun.refusal) };
    return { ...panel, started: true, codeSent: false, cancelled: false, problem: "" };
  }
  if (id === "signin-send") {
    const code = (inputs["signin-code"] ?? "").trim();
    if (code === "") return { ...panel, problem: "Paste the code first." };
    const sent = await signInCode(host, harness, panel.account, code);
    return sent.ok ? { ...panel, codeSent: true, problem: "" } : { ...panel, problem: why(sent.refusal) };
  }
  if (id === "signin-cancel") {
    const stopped = await signInCancel(host, harness, panel.account);
    return stopped.ok ? { ...panel, started: false, cancelled: true, problem: "" } : { ...panel, problem: why(stopped.refusal) };
  }
  return { ...panel, problem: "" };
}
