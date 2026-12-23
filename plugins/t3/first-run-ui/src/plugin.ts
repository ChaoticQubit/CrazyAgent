import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { accounts } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { status } from "../../../../crates/sdk/ts/src/generated/setup.ts";
import { button, clean, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { installTool, toolSection } from "../../installers-ui/src/tools.ts";
import { addAct, adding, addPage } from "../../models-ui/src/add.ts";
import { harnessStep, installHarnesses } from "./harness_step.ts";

const ACCOUNTS_PAGE = 64;

type StepId = "tools" | "harnesses" | "accounts";

const STEPS: readonly { id: StepId; label: string; title: string; intro: string }[] = [
  {
    id: "tools", label: "Tools", title: "Set up tools",
    intro: "CrazyAgent installs uv and Node.js when they're missing, at pinned versions it checks before running.",
  },
  {
    id: "harnesses", label: "Harnesses", title: "Choose your harnesses",
    intro: "A harness is the coding agent a master or agent runs in. Pick any to install now, or add them later in Settings, Harnesses.",
  },
  {
    id: "accounts", label: "Accounts", title: "Add an account",
    intro: "Agents need a model account to work. Sign in with ChatGPT or Claude, or add an API key or a local model.",
  },
];

const skipped = new Set<StepId>();
let note = "";

/** The first-run steps, one at a time, until a harness is installed and an account is signed
 * in, or every step is done or skipped. A skip lasts while Home stays open. Inputs: the bound
 * host and the render input. Output: the reply, empty when nothing is left. */
export async function render(host: Host, _input: RenderInput): Promise<RenderReply> {
  const listed = await list(host);
  const owned = await accounts(host, null, ACCOUNTS_PAGE);
  const tools = await status(host);
  if (!listed.ok) return reply(stack());
  const signedIn = owned.ok ? owned.value.items.some((account) => account.signed_in) : null;
  if (signedIn !== false && listed.value.some((one) => one.path !== null)) return reply(stack());
  const done: Record<StepId, boolean | null> = {
    tools: tools.ok ? !tools.value.some((one) => one.installable && one.path === null) : null,
    harnesses: listed.value.every((one) => one.path !== null),
    accounts: signedIn,
  };
  const shown = STEPS.filter((step) => done[step.id] !== null);
  const current = shown.find((step) => done[step.id] === false && !skipped.has(step.id));
  if (current === undefined) return reply(stack());
  const body: Tree[] = current.id === "tools"
    ? [await toolSection(host)]
    : current.id === "harnesses"
      ? await harnessStep(host, listed.value)
      : [adding() ? await addPage(host) : button("Add account", "add-open")];
  return reply(stack(
    row(...shown.map((step) => text(
      `${step.label}${done[step.id] === true ? ": done" : ""}`,
      step.id === current.id ? "accent" : "muted",
    ))),
    heading(current.title),
    text(current.intro, "muted"),
    ...(note === "" ? [] : [text(clean(note), "warning")]),
    ...body,
    row(button("Check again", "check"), button("Skip for now", `skip:${current.id}`)),
  ));
}

/** Skips a step or queues an install; "check" changes nothing and the redraw reads again.
 * Inputs: the bound host and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs?: { readonly [name: string]: string } }): Promise<void> {
  note = "";
  if (action.id.startsWith("add-") || action.id.startsWith("signin-")) {
    await addAct(host, action.id, action.inputs ?? {});
  } else if (action.id.startsWith("skip:")) {
    if (adding()) await addAct(host, "add-close", {});
    const step = STEPS.find((each) => `skip:${each.id}` === action.id);
    if (step !== undefined) skipped.add(step.id);
  } else if (action.id.startsWith("tool:")) note = await installTool(host, action.id.slice("tool:".length));
  else if (action.id.startsWith("install")) note = await installHarnesses(host, action.id, action.inputs ?? {});
}
