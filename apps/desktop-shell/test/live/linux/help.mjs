import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { KEY, MODEL, nameAccount } from "../stand-in.mjs";
import { until } from "../steps.mjs";
import { click, inside, key, still, sway } from "./desk.mjs";
import { APP, home, state } from "./harness.mjs";
import { openAgent } from "./way.mjs";

/** What a step needs and a step before it failed to make, made through the host itself by
 * `ask_host`, so that one run tells about every step. Each function looks first and gives the words
 * for what it made, or null when it was there. */
export const SESSION = "Interactive session";
const HARNESS = "claude-code";
const PAGE = { after: null, limit: 32 };
const WAIT_MS = 30_000;
const TRIES = 4;
/** The middle of the folder window's Cancel button from its left and top edges, or from its right and
 * bottom ones where GTK draws no title bar. */
const CANCEL = sway ? [49, 23] : [145, 23];

/** Makes one call to the host as a plugin. Inputs: the plugin, the capability, its input and the
 * owner's folder or key. Output: what the host gave. */
export function ask(plugin, capability, input = {}, given = null) {
  const words = [APP, plugin, capability, JSON.stringify(input), ...(given === null ? [] : [given])];
  const { stdout, stderr, error } = spawnSync(process.env.CA_ASK, words, { encoding: "utf8", timeout: WAIT_MS });
  if (error !== undefined) throw error;
  const reply = stdout === "" ? {} : JSON.parse(stdout);
  if (!Object.hasOwn(reply ?? {}, "ok")) throw new Error(`the host refused ${capability}: ${stdout}${stderr}`);
  return reply.ok;
}

/** Closes what a failed step left over the page: a folder window, a menu or the owner's sheet. An
 * app whose folder window stays open all the same is ended. Input: the app. */
export async function clear(app) {
  const open = () => app.windows().find((each) => each.name.startsWith("Choose"));
  const left = open() !== undefined;
  let by = "Escape";
  for (let each = 0; each === 0 || (each < TRIES && open() !== undefined); each += 1) {
    key("Escape");
    await still();
  }
  if (open() !== undefined) {
    by = "its Cancel button, as Escape did not";
    const [x, y, width, height] = inside(open());
    await click(sway ? [x + CANCEL[0], y + CANCEL[1]] : [x + width - CANCEL[0], y + height - CANCEL[1]]);
    await still();
  }
  if (open() !== undefined) {
    app.forget();
    app.shell.kill();
    await until("the app to end", app.ended);
    return "the app ended, as its folder window stayed open";
  }
  const sheet = await app.page(`return document.querySelector(".ask-panel") !== null`);
  if (sheet) await app.tap("Cancel", ".ask-panel");
  return [...(left ? [`the folder window closed by ${by}`] : []), ...(sheet ? ["the owner's sheet closed"] : [])].join("; ") || null;
}

/** The first start's questions, all answered. */
export function answered() {
  const made = [];
  const about = ask("first-run-ui", "settings.profile");
  if (about.name === "") {
    ask("first-run-ui", "app_settings.save_profile", { profile: { ...about, name: "Ada" } });
    made.push("the profile");
  }
  if (!ask("first-run-ui", "projects.home").set) {
    ask("first-run-ui", "owner.set_projects_folder", {}, join(home, "Projects"));
    made.push("the projects folder");
  }
  const skipped = ask("first-run-ui", "setup.skipped");
  for (const step of ["tools", "harnesses"].filter((each) => !skipped.includes(each))) {
    ask("first-run-ui", "setup.skip", { step });
    made.push(`no ${step}`);
  }
  return made.length === 0 ? null : made.join(", ");
}

const named = (name) => ask("projects-ui", "projects.list", PAGE).items.find((each) => each.name === name)?.id ?? null;

/** The project of a folder. Inputs: the folder and its name. Output: the project's id and the
 * words for it. */
export function project(folder, name) {
  const there = named(name);
  if (there !== null) return { id: there, made: null };
  try {
    ask("projects-ui", "owner.add_folder_in_place", {}, folder);
  } catch (error) {
    if (!error.message.includes("home_destination_exists")) throw error;
  }
  return { id: ask("projects-ui", "projects.adopt", { folder: name }).id, made: "the project" };
}

/** The account the agents run on. Input: the stand-in model's URL. */
export function account(url) {
  const missing = ask("models-ui", "model.accounts", PAGE).items.length === 0;
  if (missing) {
    ask("models-ui", "model.add", { draft: { provider: "openai_compatible", method: "url", name: "Claude 1", url, model: MODEL, with_key: true } }, KEY);
  }
  nameAccount(state);
  return missing ? "the account" : null;
}

/** An agent at work on a task. Inputs: the project's id and the task. */
export function agent(id, task) {
  const { items } = ask("agents-ui", "agent_desk.list", { project: id, after: 0 });
  if (items.some((each) => each.task === task && ["running", "starting"].includes(each.state))) return null;
  ask("agents-ui", "agent_desk.start", { project: id, harness: HARNESS, task });
  return "the agent";
}

/** The Linux call supervisor as a step finds it. Input: "on" or "off". */
export function supervisor(choice) {
  const { settings, version } = ask("settings-ui", "sandbox.settings");
  if (settings.linux_supervisor === choice) return null;
  ask("settings-ui", "sandbox.save_settings", { settings: { ...settings, linux_supervisor: choice }, version });
  return `the call supervisor ${choice}`;
}

/** The terminal of one agent in front. Inputs: the app, the project's id and the agent's name. */
export async function front(app, id, name) {
  const shown = () => app.page(`return document.querySelector("section.terminal-box")?.getAttribute("aria-label") ?? ""`);
  if (await shown() === name) return null;
  await app.go(`#/project/${id}/agents`);
  if (await shown() !== name) await openAgent(app, name);
  await until(`the terminal of ${name} in front`, async () => (await shown()) === name);
  await app.terminalSays("stand-in ready");
  return `the terminal of ${name} brought to the front`;
}
