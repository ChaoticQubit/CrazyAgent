import type { Host, Refusal, Result } from "../../../../crates/sdk/ts/src/core.ts";
import { finished, list as agentList, open, repository, start } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { list as harnessList } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { pools } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Pool } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { adopt, saveSetup } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { list as questionList } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import { guide } from "../../../../crates/sdk/ts/src/generated/settings.ts";
import { gitStep, makeCommit } from "../../../../crates/sdk/ts/src/git_step.ts";
import { actionable, button, clean, el, heading, list as rows, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { firstAccounts } from "../../first-run-ui/src/steps.ts";
import { assignPool } from "../../project-ui/src/pool.ts";

/** The demo project's name and folder, as the host makes it. */
export const NAME = "CrazyAgent demo";

/** The goal the demo's one agent is started with. */
export const GOAL = "You are in the project CrazyAgent made for its demo, a web page that says which plant on a windowsill needs water next. It has index.html, style.css, app.js and test/app.test.js. Give the page a second, dark set of colors and a button in its header that changes between the two. The page keeps the choice for the next visit. Write a test for it in the test folder and make sure node --test still passes. Stay with plain HTML, CSS and JavaScript, and install or download nothing. Ask me whether the page should open light or dark the first time, and build it to open light while you wait for my answer.";

const SETUP = {
  about: "A web page that says which plant on a windowsill needs water next, made for the CrazyAgent demo.",
  tech_stack: ["HTML", "CSS", "JavaScript"],
  platforms: ["website" as const],
  research: [],
};

const PROVIDER_HARNESS: Readonly<Record<string, string>> = { claude: "claude-code", chatgpt: "codex" };
const HARNESSES = ["claude-code", "codex"];
const NONE = "none";

const SENTENCES: Readonly<Record<string, string>> = {
  home_folder_exists: "Your projects folder already holds a project or folder named CrazyAgent demo. Rename or move it, then try again.",
  home_folder_failed: "CrazyAgent couldn't write the demo's files into your projects folder. Check that it can be written to, then try again.",
  projects_home_unset: "Choose your projects folder first, in Settings, Projects folder.",
  home_move_in_progress: "An earlier move of your projects folder stopped part way. Finish or undo it in Settings, Projects folder.",
  agents_project_no_pool: "The pool you picked wasn't given to the demo. Pick it again and create the demo.",
  agents_harness_unserved: "No harness on this computer can run the demo's agent. Add one in Settings, Harnesses.",
  agents_harness_unavailable: "No harness on this computer can run the demo's agent. Add one in Settings, Harnesses.",
};

type Flow = { readonly step: "closed" | "form" | "started"; readonly made: boolean; readonly project: string | null; readonly note: string };

const CLOSED: Flow = { step: "closed", made: false, project: null, note: "" };

let flow: Flow = CLOSED;

/** The project in the folder the app made for the demo, whatever other project carries its
 * name, or null when there is none or it can't be read. Input: the bound host. Output: the id. */
export async function demoProject(host: Host): Promise<string | null> {
  const read = await guide(host);
  const found = read.ok ? read.value.demo : null;
  return found !== null && actionable(found) ? found : null;
}

const note = (): Tree[] => (flow.note === "" ? [] : [text(clean(flow.note), "warning")]);

function form(offered: readonly Pool[] | null): Tree {
  const head = [
    heading("Try the demo"),
    text("The demo is a real run. Its agent spends the limits of the pool you pick, like any project, and any account in that pool may be used, since a pool moves to its next account when one runs out."),
    text("CrazyAgent makes a project named CrazyAgent demo in your projects folder. It has no remote, so nothing is pushed.", "muted"),
    ...note(),
  ];
  const cancel = button("Cancel", "demo:cancel", [], { look: "quiet" });
  if (offered === null) return stack(...head, text("Couldn't read your pools.", "warning"), row(cancel));
  if (offered.length === 0) {
    return stack(...head, text("You have no pool yet. Create one with an account that is ready for agents, then come back."),
      row(button("Create a pool", "go:settings:pools"), cancel));
  }
  return stack(
    ...head,
    el({ kind: "select", id: "demo-pool", label: "Pool the demo runs on",
      choices: [{ value: NONE, label: "Pick a pool" }, ...offered.map((pool) => ({ value: pool.id, label: clean(pool.name) }))], selected: 0 }),
    row(button("Create the demo", "demo:create", ["demo-pool"], { look: "primary" }), cancel),
  );
}

const card = (...kids: readonly Tree[]): Tree => el({ kind: "card", action: null }, stack(...kids));

/** Whether an agent runs in the project, and whether it has had one. A list that can't be read
 * counts as one that has, so no second agent is offered blind. */
async function agentsOf(host: Host, project: string): Promise<{ readonly running: boolean; readonly any: boolean }> {
  const [live, ended] = [await agentList(host, project, 0), await finished(host, project, 0)];
  return {
    running: live.ok && live.value.items.some((agent) => agent.state === "running"),
    any: !live.ok || !ended.ok || live.value.items.length + ended.value.items.length > 0,
  };
}

/** The demo's card on Home: the offer, the form that makes the demo, or the way into it.
 * Input: the bound host. Output: the card. */
export async function offer(host: Host): Promise<Tree> {
  if (flow.step === "form") {
    const read = await pools(host);
    return card(form(read.ok ? read.value.pools.filter((pool) => actionable(pool.id)) : null));
  }
  const project = await demoProject(host);
  const agents = project === null ? null : await agentsOf(host, project);
  if (project !== null && agents !== null && (flow.step === "started" || agents.any)) {
    const words = agents.running ? "The demo's agent is running." : "Your demo project is ready.";
    return card(heading("Try the demo"), text(`${words} Open it to follow the guide.`, "muted"),
      row(button("Open the demo", `go:project:agents:${project}`)));
  }
  return card(
    heading("Try the demo"),
    text("Watch the whole loop on a small web page: an agent works, asks you a question, and you accept its change set. It runs for real on a pool you pick.", "muted"),
    row(button("Try the demo", "demo:open")),
  );
}

function refused(refusal: Refusal, what: string): string {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  if (code === "owner_declined") return "";
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code]! : `${what} (${code})`;
}

async function harnesses(host: Host, pool: string): Promise<readonly string[]> {
  const [listed, grouped, owned] = [await harnessList(host), await pools(host), await firstAccounts(host)];
  const installed = listed.ok ? listed.value.filter((one) => one.path !== null).map((one) => one.id) : [];
  const members = grouped.ok ? grouped.value.pools.find((each) => each.id === pool)?.members ?? [] : [];
  const served = (owned ?? []).filter((account) => members.includes(account.id)).map((account) => PROVIDER_HARNESS[account.provider]);
  const usable = HARNESSES.filter((harness) => installed.length === 0 || installed.includes(harness));
  return [...usable.filter((harness) => served.includes(harness)), ...usable.filter((harness) => !served.includes(harness))];
}

async function startAgent(host: Host, project: string, pool: string, desktop: boolean): Promise<Result<unknown> | null> {
  let last: Result<unknown> | null = null;
  for (const harness of await harnesses(host, pool)) {
    last = await (desktop ? open : start)(host, project, harness, GOAL);
    if (last.ok || !("code" in last.refusal) || !last.refusal.code.startsWith("agents_harness_")) return last;
  }
  return last;
}

async function create(host: Host, pool: string, desktop: boolean): Promise<Flow> {
  let at: Flow = { ...flow, note: "" };
  const stop = (why: string): Flow => ({ ...at, step: "form", note: why });
  if (!at.made && await demoProject(host) === null) {
    const folder = await host.call("owner.new_demo_folder", {});
    if (!("ok" in folder)) return stop(refused(folder.refused, "Couldn't make the demo's folder."));
    at = { ...at, made: true };
  }
  const added = await adopt(host, NAME);
  if (!added.ok) return stop(refused(added.refusal, "Couldn't add the demo project."));
  const project = added.value.id;
  if (await demoProject(host) !== project) return stop(SENTENCES["home_folder_exists"]!);
  at = { ...at, project };
  const pooled = await assignPool(host, project, pool);
  if (!pooled.ok) return stop(refused(pooled.refusal, "Couldn't give the demo its pool."));
  const saved = await saveSetup(host, project, { ...SETUP, pool });
  if (!saved.ok) return stop(refused(saved.refusal, "Couldn't save the demo's setup."));
  await gitStep(host, project, "demo:commit");
  const unmade = await makeCommit(host, project);
  if (unmade !== null) return stop(refused(unmade, "Couldn't make the demo's first commit."));
  const ready = await repository(host, project);
  if (!ready.ok) return stop(refused(ready.refusal, "Couldn't read the demo's repository."));
  if (ready.value.state !== "ready") return stop("The demo has no first commit yet. Create the demo again to make it.");
  const started = await startAgent(host, project, pool, desktop);
  if (started === null) return stop(SENTENCES["agents_harness_unavailable"]!);
  if (!started.ok) return stop(refused(started.refusal, "Couldn't start the demo's agent."));
  return { ...at, step: "started" };
}

/** Opens, closes or runs the demo's form. With no pool picked, Create does nothing. Inputs:
 * the bound host, the action id, the typed values and whether the client is the desktop app.
 * Output: none. */
export async function demoAct(host: Host, id: string, inputs: Readonly<Record<string, string>>, desktop: boolean): Promise<void> {
  if (id === "demo:open") flow = { ...CLOSED, step: "form" };
  else if (id === "demo:cancel") flow = CLOSED;
  else if (id === "demo:create" && flow.step === "form") {
    const pool = inputs["demo-pool"] ?? NONE;
    if (pool !== NONE) flow = await create(host, pool, desktop);
  }
}

async function ticks(host: Host, project: string): Promise<readonly boolean[]> {
  const [live, ended, asked] = [await agentList(host, project, 0), await finished(host, project, 0), await questionList(host, project, null)];
  const agents = [...(live.ok ? live.value.items : []), ...(ended.ok ? ended.value.items : [])];
  const answered = asked.ok && asked.value.items.some((one) => one.status === "answered" || one.status === "answered_in_terminal");
  return [agents.length > 0, answered, agents.some((agent) => agent.state === "accepted"), false];
}

/** The demo guide on the demo project's Agents page: its four steps, each with its tick and
 * the way there. It draws nothing on any other project and never holds a step back. Inputs:
 * the bound host and the page's project. Output: the guide. */
export async function guidePage(host: Host, project: string): Promise<Tree> {
  if (await demoProject(host) !== project) return stack();
  const done = await ticks(host, project);
  const steps = [
    { title: "Watch the agent work", body: "The agent works in its own copy of the project. Agents shows what it does.", action: null, to: "" },
    { title: "Answer the question", body: "The agent asks which theme the page starts in. Answer it on Questions.", action: "Open questions", to: "questions" },
    { title: "Accept the change set", body: "The agent's work lands as one change set. Review it on Changes and accept it.", action: "Open changes", to: "changes" },
    { title: "Delete the demo", body: "When you are done, open Remove project in Settings and move the folder to the Trash.", action: "Open Remove project", to: "settings-remove" },
  ];
  return card(
    heading("Demo guide"),
    rows(...steps.map((step, at) => listRow(
      done[at] === true ? "circle-check" : "circle-dashed",
      row(heading(step.title), ...(done[at] === true ? [el({ kind: "status_chip", text: "Done", tone: "success" })] : [])),
      text(step.body, "muted"),
      ...(step.action === null ? [] : [button(step.action, `go:project:${step.to}:${project}`)]),
    ))),
  );
}
