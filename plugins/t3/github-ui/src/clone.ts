import type { Host, Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { clone, cloneStatus, repos, reposLoad, status } from "../../../../crates/sdk/ts/src/generated/github.ts";
import type { CloneStatus, Repo } from "../../../../crates/sdk/ts/src/generated/github.ts";
import { button, clean, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";

const KINDS = ["github.GithubChanged"];
const PAGES_WALKED_MAX = 20;
const ROWS_MAX = 200;
const FULL_NAME = /^([A-Za-z0-9-]{1,39})\/([A-Za-z0-9_.-]{1,100})$/u;
const HOME_CODES = ["projects_home_unset", "projects_home_missing"];
const BY_HAND = "Clone it yourself, then add the folder from Home.";

/** What each code of the list and the clone means and what to do next. */
const SENTENCES: { readonly [code: string]: string } = {
  github_not_signed_in: "You're not signed in to GitHub. Sign in on the GitHub settings page.",
  github_repo_page_invalid: "That page of repositories doesn't exist. Press Load again.",
  github_repo_name_invalid: "That repository name isn't valid. Load the list again and pick it there.",
  github_repo_name_unsupported: "CrazyAgent can't clone a name that starts with a dot or dash, ends in .git or has characters other than letters, digits, dots, dashes and underscores. Rename it on GitHub, or clone it yourself and add the folder.",
  github_reply_invalid: "GitHub's answer couldn't be read. Try again in a few minutes.",
  github_unreachable: "Couldn't reach GitHub. Check your connection and try again.",
  github_rate_limited: "GitHub is limiting requests from your account. Wait a few minutes and try again.",
  github_token_refused: "GitHub no longer accepts your sign-in. Sign out and sign in again on the GitHub settings page.",
  github_access_refused: "GitHub refused access. If an organization owns the repository, allow this sign-in for it on GitHub, then try again.",
  github_repo_not_found: "GitHub no longer shows this repository to your account. Load the list again.",
  github_clone_too_large: `This repository is larger than 8 GB, which CrazyAgent doesn't clone. ${BY_HAND}`,
  github_clone_failed: "Git couldn't clone it. Nothing was kept. Try again.",
  github_clone_stopped: "Cloning stopped before it finished. Nothing was kept. Try again.",
  github_clone_timed_out: "Cloning took too long and was stopped. Nothing was kept. Try again, or clone it yourself and add the folder.",
  github_clone_unsupported: `Cloning isn't available on this computer yet. ${BY_HAND}`,
  github_clone_busy: "Another clone is still running. Wait for it to finish, then try again.",
  github_job_stale: "A newer request replaced that one. Press it again.",
  github_job_invalid: "The app couldn't run that request. Press it again.",
  github_not_granted: "GitHub isn't allowed to do that. Turn the GitHub plugin on in Settings and try again.",
  github_not_ready: "This isn't in this build yet. Update CrazyAgent and try again.",
  github_input_too_large: `That repository name is too long. ${BY_HAND}`,
  github_git_missing: "Git isn't installed on this computer. Install git, then try again.",
  github_git_replaceable:
    "Someone else who uses this computer could replace the git that was found, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  github_git_second_name:
    "The git that was found has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. Uninstall this Git. Then install Git for all users: right-click its installer and choose \"Run as administrator\", which needs an administrator once. Then try again.",
  clone_destination_exists: "Your projects folder already has a folder with this repository's name. Rename or move that folder, then clone again.",
  projects_home_unset: "Choose your projects folder first, then clone again.",
  home_move_in_progress: "Your projects folder is being moved. Wait for that to finish, then clone again.",
  projects_home_missing: "Your projects folder isn't there. Choose it again, then clone again.",
  cap_provider_absent: `This computer can't clone from inside the app yet. ${BY_HAND}`,
};

const sentence = (code: string): string =>
  (Object.hasOwn(SENTENCES, code) ? SENTENCES[code] as string : "That didn't work. Try again.");
const codeOf = (refusal: Refusal): string => ("code" in refusal ? refusal.code : refusal.kind);
const notice = (words: string, tone: "danger" | "warning" | "success" = "danger"): Tree => el({ kind: "notice", text: words, tone });
const homeSettings = (code: string): readonly Tree[] =>
  (HOME_CODES.includes(code) ? [row(button("Choose projects folder", "go:settings:home"))] : []);

let query = "";
let failed = "";

type List = {
  readonly items: readonly Repo[];
  readonly readMs: bigint | null;
  readonly more: boolean;
  readonly pages: number;
  readonly loadingFirst: boolean;
  readonly loadingNext: boolean;
  readonly problem: string;
};

/** Every page of the list stored so far, with where the read of the next one stands. Input:
 * the bound host. Output: the list, or the refusal of its first page. */
async function loaded(host: Host): Promise<List | Refusal> {
  const first = await repos(host, 1);
  if (!first.ok) return first.refusal;
  const items = new Map(first.value.items.map((item) => [item.full_name, item]));
  let last = first.value;
  let pages = 1;
  let loadingNext = false;
  let problem = first.value.problem ?? "";
  while (last.read_ms !== null && last.more && pages < PAGES_WALKED_MAX) {
    const next = await repos(host, pages + 1);
    if (!next.ok) break;
    if (next.value.read_ms === null || next.value.loading || next.value.problem !== null) {
      loadingNext = next.value.loading;
      problem = next.value.problem ?? problem;
    }
    if (next.value.read_ms === null) break;
    for (const item of next.value.items) items.set(item.full_name, item);
    last = next.value;
    pages += 1;
  }
  return {
    items: [...items.values()],
    readMs: first.value.read_ms,
    more: last.read_ms !== null && last.more && pages < PAGES_WALKED_MAX,
    pages,
    loadingFirst: first.value.loading,
    loadingNext,
    problem,
  };
}

/** How long ago the list was read. Inputs: the time and now, in milliseconds. Output: the
 * sentence. */
function readAgo(at: number, now: number): string {
  const minutes = Math.floor((now - at) / 60_000);
  if (minutes < 1) return "Read just now.";
  if (minutes < 60) return `Read ${minutes} min ago.`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `Read ${hours} h ago.`;
  const days = Math.floor(hours / 24);
  return days === 1 ? "Read yesterday." : `Read ${days} days ago.`;
}

function progress(read: CloneStatus): readonly Tree[] {
  const name = clean(read.full_name ?? "");
  if (read.state === "running") {
    return [row(el({ kind: "status_chip", tone: "accent", text: "Working" })), text(`Cloning ${name}. You can leave this page; it carries on.`)];
  }
  if (read.state === "done") {
    return [
      notice(`${name} is cloned into ${clean(read.folder ?? "your projects folder")}.`, "success"),
      text('It is on Home under "In your projects folder".'),
      row(button("Go to Home", "go:home", [], { look: "primary" })),
    ];
  }
  if (read.state !== "stopped") return [];
  const code = read.code ?? "";
  return [notice(`Couldn't clone ${name}. ${sentence(code)}`)];
}

function repoRow(repo: Repo, busy: boolean): Tree {
  const parts = FULL_NAME.exec(repo.full_name);
  const offer = busy || repo.refused !== null || parts === null
    ? [] : [button("Clone", `clone:${parts[1]}:${parts[2]}`)];
  return el(
    { kind: "list_row", action: null },
    row(
      text(clean(repo.full_name), "accent"),
      ...(repo.is_private ? [el({ kind: "status_chip", tone: "normal", text: "Private" })] : []),
      ...offer,
    ),
    ...(repo.refused === null ? [] : [text(sentence(repo.refused), "warning")]),
  );
}

function matches(list: List, busy: boolean): readonly Tree[] {
  if (list.items.length === 0) return list.readMs === null ? [] : [text("No repositories on this account.", "muted")];
  const needle = query.toLowerCase();
  const found = list.items.filter((repo) => repo.full_name.toLowerCase().includes(needle));
  const search = el(
    { kind: "form", id: "find", label: "Search", submit: { id: "search", inputs: ["query"] } },
    el({ kind: "field", id: "query", label: "Search your repositories", value: query, multiline: false }),
  );
  return [
    search,
    ...(query === "" ? [] : [row(button("Clear search", "clear", [], { look: "quiet" }))]),
    ...(query !== "" && list.more ? [text(`Search covers the ${list.items.length} loaded.`, "muted")] : []),
    ...(found.length === 0 ? [text(`No repositories match "${clean(query)}".`, "muted")] : []),
    el({ kind: "list", selectable: false }, ...found.slice(0, ROWS_MAX).map((repo) => repoRow(repo, busy))),
    ...(found.length > ROWS_MAX ? [text(`Showing ${ROWS_MAX} of ${found.length}. Search to find the others.`, "muted")] : []),
  ];
}

function listing(list: List, busy: boolean): readonly Tree[] {
  const loading = list.loadingFirst ? [text("Loading your repositories from GitHub...")] : [];
  const problem = list.problem === "" ? [] : [notice(sentence(list.problem))];
  const read = list.readMs === null ? [] : [text(readAgo(Number(list.readMs), Date.now()), "muted")];
  const reload = list.loadingFirst ? []
    : [button(list.readMs === null ? "Load your repositories" : "Load again", "reload", [],
      { look: list.readMs === null ? "primary" : "quiet" })];
  const more = list.loadingNext ? [text("Loading more...")]
    : list.more && !list.loadingFirst ? [row(button("Show more", `load:${list.pages + 1}`))] : [];
  return [...loading, ...problem, row(...read, ...reload), ...matches(list, busy), ...more];
}

function signedOut(): readonly Tree[] {
  return [
    text("Sign in to GitHub to see your repositories."),
    row(button("Go to GitHub settings", "go:settings:github", [], { look: "primary" })),
  ];
}

type Body = { readonly trees: readonly Tree[]; readonly done: boolean };

/** What the page holds under its heading, and whether it offers Home itself because a clone
 * finished. Input: the bound host. Output: both. */
async function body(host: Host): Promise<Body> {
  const account = await status(host);
  if (!account.ok) {
    return { trees: [el({ kind: "load_error", text: "Couldn't load your GitHub sign-in." }), row(button("Try again", "retry"))], done: false };
  }
  if (account.value.state !== "signed_in") return { trees: signedOut(), done: false };
  const cloning = await cloneStatus(host);
  const list = await loaded(host);
  const busy = cloning.ok && cloning.value.state === "running";
  const top = [
    text(`Signed in as ${clean(account.value.login ?? "")}. A repository you pick is cloned into your projects folder.`, "muted"),
    ...(failed === "" ? [] : [notice(sentence(failed))]),
    ...(cloning.ok ? progress(cloning.value) : []),
    ...homeSettings(HOME_CODES.includes(failed) || !cloning.ok ? failed : cloning.value.code ?? ""),
  ];
  const done = cloning.ok && cloning.value.state === "done";
  if ("kind" in list) {
    return { trees: [...top, notice(sentence(codeOf(list))), row(button("Try again", "reload"))], done };
  }
  return { trees: [...top, ...listing(list, busy)], done };
}

/** Draws the repositories of the signed-in account, to clone one. Input: the bound host.
 * Output: the reply. */
export async function clonePage(host: Host): Promise<RenderReply> {
  const shown = await body(host);
  const home = shown.done ? [] : [row(button("Back to Home", "go:home", [], { look: "quiet" }))];
  return reply(stack(...home, heading("Clone from GitHub"), ...shown.trees), KINDS);
}

/** Carries out one action of the clone page. Inputs: the bound host, the action id and the
 * form's inputs. Output: none. */
export async function cloneAct(host: Host, id: string, inputs: Readonly<Record<string, string>>): Promise<void> {
  failed = "";
  if (id === "search") query = (inputs["query"] ?? "").trim();
  if (id === "clear") query = "";
  const [verb, first = "", second = ""] = id.split(":");
  const done = verb === "reload" ? await reposLoad(host, 1)
    : verb === "load" ? await reposLoad(host, Number(first))
    : verb === "clone" ? await clone(host, `${first}/${second}`)
    : null;
  if (done !== null && !done.ok && codeOf(done.refusal) !== "owner_declined") failed = codeOf(done.refusal);
}
