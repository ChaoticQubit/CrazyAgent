import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { profile } from "../../../../crates/sdk/ts/src/generated/settings.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { home } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { skip, skipped, status } from "../../../../crates/sdk/ts/src/generated/setup.ts";
import { button, clean, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { forgetInstalls, held, installing, installTool, recall, toolSection } from "../../installers-ui/src/tools.ts";
import { form, save as saveProfile } from "../../settings-ui/src/profile.ts";
import { chooseFolder } from "../../settings-ui/src/home.ts";
import { addAct, adding, addPage } from "../../models-ui/src/add.ts";
import { forgetWait, waitsOnSignIn } from "../../models-ui/src/sign_in.ts";
import { TICK } from "../../../../crates/sdk/ts/src/tick.ts";
import { harnessesDone, harnessStep, installHarnesses } from "./harness_step.ts";
import { firstAccounts, firstRun } from "./steps.ts";
import type { StepId } from "./steps.ts";

const KINDS = [
  "harness.HarnessPathChosen",
  "installer.HarnessQueued",
  "installer.HarnessInstallEnded",
  "setup.SetupQueued",
  "setup.SetupSkipped",
  "model.ModelChanged",
];

const STEPS: readonly { id: StepId; label: string; title: string; intro: string }[] = [
  {
    id: "profile", label: "Profile", title: "Tell CrazyAgent about you",
    intro: "You can change it later in Settings, Profile.",
  },
  {
    id: "tools", label: "Tools", title: "Set up tools",
    intro: "CrazyAgent installs uv, Node.js, graphify, headroom and context-mode when they're missing, at pinned versions it checks before running.",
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

let note = "";

/** The projects folder step. Output: the reply that asks for the folder. */
function folderStep(): RenderReply {
  return reply(stack(
    heading("Choose your projects folder"),
    text("Start here. CrazyAgent keeps each project in its own folder inside the one you choose.", "muted"),
    ...(note === "" ? [] : [text(clean(note), "warning")]),
    button("Choose folder", "folder"),
  ), KINDS);
}

/** The first-run steps, one at a time, until a harness is installed and an account is signed
 * in, or every step is done or skipped. A skip is kept by the host. Inputs: the bound host and
 * the render input. Output: the reply, empty when nothing is left. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  recall(input.keep);
  forgetInstalls();
  const folder = await home(host);
  const listed = await list(host);
  const owned = await firstAccounts(host);
  const tools = await status(host);
  const left = await skipped(host);
  const about = await profile(host);
  const choosing = folder.ok && !folder.value.set ? folderStep() : null;
  if (!listed.ok) return choosing ?? reply(stack(), KINDS);
  const present = listed.value.filter((one) => one.path !== null).length;
  const { done, current: at } = firstRun(
    listed.value,
    owned,
    tools.ok ? tools.value : null,
    left.ok ? left.value : [],
    present > 0 && present < listed.value.length && await harnessesDone(host, listed.value),
    about.ok ? about.value.name !== "" : null,
  );
  if (choosing !== null && at !== "profile") return choosing;
  const shown = STEPS.filter((step) => done[step.id] !== null);
  const current = shown.find((step) => step.id === at);
  if (current === undefined) return reply(stack(), KINDS, { keep: "" });
  forgetWait();
  const body: readonly Tree[] = current.id === "profile"
    ? await form(host, "Save and continue") ?? []
    : current.id === "tools"
    ? [await toolSection(host, ", and it carries on if you skip this step")]
    : current.id === "harnesses"
      ? await harnessStep(host, listed.value)
      : adding() ? [await addPage(host)] : [];
  if (current.id === "accounts" && adding() && !waitsOnSignIn()) {
    const after = await firstAccounts(host);
    if (after?.some((account) => account.signed_in) === true) return reply(stack(), KINDS, { keep: "" });
  }
  const offer = current.id === "accounts" && !adding() ? [button("Add account", "add-open", [], { look: "primary", icon: "plus" })] : [];
  return reply(stack(
    row(...shown.map((step) => el({
      kind: "status_chip",
      text: `${step.label}${done[step.id] === true ? ": done" : ""}`,
      tone: step.id === current.id ? "accent" : done[step.id] === true ? "success" : "normal",
    })), text(`Step ${shown.indexOf(current) + 1} of ${shown.length}`, "muted")),
    heading(current.title),
    text(current.intro, "muted"),
    ...(note === "" ? [] : [text(clean(note), "warning")]),
    ...body,
    row(...offer, button("Skip for now", `skip:${current.id}`, [], { look: "quiet" })),
  ), waitsOnSignIn() || installing() ? [...KINDS, TICK] : KINDS, { keep: held() });
}

/** Skips a step or queues an install.
 * Inputs: the bound host and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs?: { readonly [name: string]: string } }): Promise<void> {
  note = "";
  if (action.id.startsWith("add-") || action.id.startsWith("signin-")) {
    await addAct(host, action.id, action.inputs ?? {});
  } else if (action.id.startsWith("skip:")) {
    if (adding()) await addAct(host, "add-close", {});
    const step = STEPS.find((each) => `skip:${each.id}` === action.id);
    if (step !== undefined) {
      const kept = await skip(host, step.id);
      if (!kept.ok) note = "Couldn't skip this step. Try again.";
    }
  } else if (action.id === "profile:save") await saveProfile(host, action.inputs ?? {});
  else if (action.id === "folder") note = (await chooseFolder(host))?.text ?? "";
  else if (action.id.startsWith("tool:")) note = await installTool(host, action.id.slice("tool:".length));
  else if (action.id.startsWith("install")) note = await installHarnesses(host, action.id, action.inputs ?? {});
}
