import { call } from "./api";
import type { Result } from "./api";
import { failureCopy } from "./api-projects";
import type { GraphNode, ImportCommit, ImportFile, Nudges, UncommittedImport } from "./engine-client";
import { displayText } from "./screens/conversation";
import { formatRoute } from "./ui/router";

/** The most bytes one instructions text may hold; the engine refuses more. */
export const PROCESS_TEXT_BYTES_MAX = 65536;

const SKILL_NAME = /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/u;
const NAME_CHARACTER = /[A-Za-z0-9_.:-]/u;
const WORD_CHARACTER = /[A-Za-z0-9_]/u;

/** The plugin names the engine accepts before a skill name (`launch_context.rs:1514-1517`):
 * `crazyagent:tdd` names the same skill as `tdd`. */
const SKILL_NAMESPACES = ["crazyagent:", "superpowers:", "software-practices:"] as const;

/** Tells whether a name that matched up to `end` stops there: the next character is not part
 * of a name, or is punctuation such as a sentence's full stop that no letter follows.
 * Inputs: the text and the index after the name. Output: true when the name is whole. */
function endsAt(text: string, end: number): boolean {
  const next = text[end] ?? "";
  return !NAME_CHARACTER.test(next) || (!WORD_CHARACTER.test(next) && !NAME_CHARACTER.test(text[end + 1] ?? ""));
}

const REFUSALS: Record<string, string> = {
  process_text_too_large: "This text is over 64 KB. Shorten it, then save again.",
  process_text_invalid: "This text has characters CrazyAgent can't save. Remove them, then save again.",
  process_text_unsafe: "The instructions file is a link or not a plain file, so CrazyAgent won't read it. Replace it with a plain file.",
  process_text_unreadable: "The instructions file couldn't be read. Check it, then try again.",
  process_text_unwritable: "The instructions couldn't be saved. Check the folder, then try again.",
  process_project_folder_missing: "This project keeps its files without a .crazyagent folder, so it can't hold project instructions.",
  process_project_unknown: "This project has no setup yet, so it can't hold instructions.",
  process_import_missing: "That file no longer exists. Pick another one.",
  process_import_unsafe: "That file isn't a plain file you own, so CrazyAgent won't read it.",
  process_import_agents_can_write: "That file, or a link on its way, sits where agents can write, so CrazyAgent won't import it.",
  process_import_unreadable: "That file couldn't be read. Check it, then try again.",
  process_instructions_would_be_empty: "That would leave agents with no instructions, so nothing was saved; write the instructions they should get first.",
  process_import_outside: "That file links outside the project folder, so it stays where it is.",
  process_import_unmovable: "The instruction files couldn't be moved aside, so nothing changed. Check the project folder, then try again.",
  process_request_invalid: "CrazyAgent couldn't read that path. Pick the file again.",
  process_commit_staged: "Other files are staged in this project's checkout, so nothing was committed. Unstage or commit them, then try again.",
  process_commit_none: "No moved instruction file waits for a commit.",
  process_commit_busy: "Git is busy in this project's checkout (a merge, a rebase or a locked index), so nothing was committed. Finish it, then try again.",
  process_commit_detached: "This project's checkout isn't on a branch, so nothing was committed. Check out a branch, then try again.",
  process_commit_moved: "The branch changed while committing, so nothing was committed. Try again.",
  process_commit_identity: "Git has no user.name or user.email for this project, so nothing was committed. Set them, then try again.",
  process_commit_failed: "Git couldn't commit the move. Check the project's checkout, then try again.",
  process_folder_missing: "CrazyAgent's data folder is missing. Restart the engine, then try again.",
  process_folder_unsafe: "CrazyAgent's data folder isn't a plain folder, so nothing was saved.",
  process_unavailable: "Instructions aren't ready in this engine yet.",
  process_save_unavailable: "The engine couldn't save right now, so nothing was saved. Save again.",
  instructions_cleanup_pool_needed: "Pick the pool that runs this edit first.",
  instructions_cleanup_pool_not_asked: "A project's edit runs on the project's own pool, so nothing was sent. Try again.",
  instructions_cleanup_pool_unknown: "That pool no longer exists, so nothing was sent. Pick another one.",
  instructions_cleanup_project_pool_missing: "This project has no pool yet, so nothing was sent. Give it one under Pools, then try again.",
  instructions_cleanup_provider_unreachable: "Can't reach this pool's model provider, so nothing was sent. Start it or pick another account, then try again.",
  instructions_cleanup_remote_provider_unreachable: "Can't reach this pool's model provider, so nothing was sent. Check its address or the network, or pick another account, then try again.",
  instructions_cleanup_no_network: "No network: can't find this pool's model provider, so nothing was sent. Check this computer's network connection, then try again.",
  instructions_cleanup_no_account: "No account in the pool can run this edit, so nothing was sent. Sign one in under Pools, then try again.",
  instructions_cleanup_paused: "Every account in the pool hit its limit, so nothing was sent. Try again later.",
  instructions_cleanup_busy: "Edit with AI is already running on this text. Wait for it, then try again.",
  instructions_cleanup_full: "Two Edit with AI runs are already going. Wait for one to finish, then try again.",
  instructions_cleanup_empty: "There is nothing saved to clean up yet. Write the instructions first.",
  instructions_cleanup_failed: "The model run failed, so nothing changed. Try again.",
  instructions_cleanup_timed_out: "The model took longer than 5 minutes, so nothing changed. Try again.",
  instructions_cleanup_no_proposal: "The model gave no file back, so nothing changed. Try again.",
  instructions_cleanup_too_large: "The model's file is over 64 KB, so nothing changed. Try again.",
  instructions_cleanup_off: "Edit with AI is off for these instructions, so nothing was sent. Turn it on first.",
  instructions_cleanup_unavailable: "Edit with AI can't run in this engine, so nothing was sent.",
  instructions_cleanup_master_harness: "Edit with AI runs on a Codex or Claude Code master, and this project's master is neither, so nothing was sent.",
  process_outcome_unknown: "CrazyAgent couldn't confirm what happened. Reload before you try again.",
  process_agent_unknown: "This agent isn't part of this project's team.",
  process_agent_unsupported: "CrazyAgent doesn't write instructions for this agent's harness.",
  agent_instructions_unsafe: "This agent's instructions file is a link or not a plain file, so CrazyAgent won't read it.",
  agent_instructions_too_large: "This agent's instructions file is larger than CrazyAgent writes, so it isn't shown.",
  agent_instructions_invalid: "This agent's instructions file has characters CrazyAgent doesn't write, so it isn't shown.",
  agent_instructions_unreadable: "This agent's instructions file couldn't be read. Try again.",
  instruction_settings_invalid: "This project's agent settings hold a value CrazyAgent doesn't know. Pick an option to replace it.",
  instruction_settings_unavailable: "This project's agent settings couldn't be read. Try again.",
  instruction_settings_save_unavailable: "The engine couldn't save right now, so nothing was saved. Change it again.",
  process_adoption_unavailable: "Workflow adoption couldn't be read. Try again.",
  plugin_call_refused: "The Context plugin is off. Turn it on in Advanced to see or change these settings.",
};

/** The refusal codes of the process protocol that have their own sentence. */
export const PROCESS_REFUSALS = Object.keys(REFUSALS);

/** One plain sentence for a refused Process action. Input: the failed result.
 * Output: the sentence, the plain not-ready line, or the fallback naming the code. */
export function processMessage(result: Exclude<Result<unknown>, { kind: "ok" }>): string {
  if (result.kind === "not_ready") return "Instructions aren't ready in this build yet.";
  return Object.hasOwn(REFUSALS, result.code) ? REFUSALS[result.code] : failureCopy(result);
}

/** Counts the bytes the engine stores for a text. Input: the text. Output: UTF-8 bytes. */
export function textBytes(text: string): number {
  return new TextEncoder().encode(text).length;
}

/** Checks a draft before Save, as the engine does. Input: the draft.
 * Output: why it can't be saved, or undefined. */
export function processTextError(text: string): string | undefined {
  if (textBytes(text) > PROCESS_TEXT_BYTES_MAX) return REFUSALS.process_text_too_large;
  if (text.includes("\0")) return REFUSALS.process_text_invalid;
  return undefined;
}

/** Who saved a shared item's current version: nobody yet, the owner, or one agent. */
export type LastWriter = "nobody" | "owner" | { agent: string };

/** One instructions text and the version it was read at; a save names that version.
 * `outside` says a project's text is not what CrazyAgent last saved there, so agents get it
 * under the Imported heading until the owner saves it in Process. */
export interface ProcessText {
  text: string;
  version: number;
  outside?: boolean;
}

/** What a save comes to: the bytes of app and project instructions the project's agents now
 * get (the largest across set-up projects after an app save) and the most a Claude master is
 * sure to take. */
export type ProcessSaved = { bytes: number; claude_bytes_max: number };

/** What a save of instructions did: stored as the next version, with what it comes to for app
 * or project text and null for an agent's, or refused as stale because another save landed
 * after the version it named, with that newer text and who saved it. */
export type SavedText =
  | { kind: "saved"; version: number; size: ProcessSaved | null }
  | { kind: "stale"; version: number; current: ProcessText; writer: LastWriter };

/** Reads the owner's instructions. Input: null for app-wide, or the project id.
 * Output: the text, empty when nothing is saved, and the version a save names. */
export function loadProcess(projectId: string | null): Promise<Result<ProcessText>> {
  return call<ProcessText>("desktop_process_text", { projectId });
}

/** Saves the owner's instructions whole when no other save landed since they were read.
 * Inputs: null for app-wide, or the project id; the text; the version read; and, only for
 * "Keep mine" after a stale reply, the older version the owner opened. Output: saved with
 * the new version and what it comes to, or stale with the newer text. Agents launched after
 * a save get it. */
export function saveProcess(projectId: string | null, text: string, version: number, opened: number | null = null): Promise<Result<SavedText>> {
  return call<SavedText>("desktop_save_process_text", { projectId, text, version, opened });
}

/** The line shown after a save: the plain saved line, or, when a Claude master may refuse the
 * instructions, what it takes beside what agents now get. Input: what the save comes to, null
 * when it reports none. Output: the line. */
export function savedMessage(saved: ProcessSaved | null): string {
  if (saved === null || saved.bytes <= saved.claude_bytes_max) return "Instructions saved. Agents started from now on get them.";
  const size = (bytes: number) => `${(bytes / 1024).toFixed(1)} KB`;
  return `Instructions saved, but a project's agents now get ${size(saved.bytes)} of app and project instructions and a Claude master takes only ${size(saved.claude_bytes_max)}. Shorten them before a Claude master's next turn.`;
}

/** Opens the native chooser for one instructions file and reads the picked file's text for a
 * preview. Only the owner's Import click calls this; nothing is saved until the owner saves.
 * Output: the text, or null when the owner closed the chooser. */
export function importInstructionsFile(): Promise<Result<string | null>> {
  return call<string | null>("desktop_import_instructions_file");
}

/** One harness's own instructions file in the owner's home the app-wide import may read: the
 * harness's catalog id and name, the file under the home as its manifest names it, and its
 * size in bytes. */
export type InstructionSource = { harness: string; name: string; path: string; bytes: number };

/** Lists each harness's own instructions file the engine offers for the app-wide import; reads
 * no file. Output: the sources in catalog order, empty when none is there. */
export function loadInstructionSources(): Promise<Result<InstructionSource[]>> {
  return call<InstructionSource[]>("desktop_instruction_sources");
}

/** Reads one harness's own instructions file for a preview, by the harness's id; the engine
 * takes the path from the harness's manifest. Only the owner's click calls this; nothing is
 * saved until the owner saves. Input: the harness id. Output: the text. */
export function importInstructionSource(harness: string): Promise<Result<string>> {
  return call<string>("desktop_import_instruction_source", { harness });
}

/** Lists a project's own instruction files an import would copy into its instructions and
 * move into .crazyagent/imported/; nothing changes. Input: the project id. Output: the files,
 * empty when there is nothing to import. */
export function loadInstructionImport(projectId: string): Promise<Result<ImportFile[]>> {
  return call<ImportFile[]>("desktop_instruction_import", { projectId });
}

/** Copies a project's own instruction files into its instructions and moves them into
 * .crazyagent/imported/, on the owner's confirm only. Input: the project id. Output: the
 * moved files. */
export function confirmInstructionImport(projectId: string): Promise<Result<ImportFile[]>> {
  return call<ImportFile[]>("desktop_confirm_instruction_import", { projectId });
}

/** Lists the moved instruction files whose move the project's checkout has not committed,
 * with its checked-out branch. Input: the project id. Output: the paths, empty when no move
 * waits for a commit, the branch, null for a detached HEAD or when no move waits, and the
 * checked-out branch whether or not a move waits. */
export function loadUncommittedImport(projectId: string): Promise<Result<UncommittedImport>> {
  return call<UncommittedImport>("desktop_uncommitted_instruction_import", { projectId });
}

/** Commits the instruction import's move as one local commit on the checkout's current branch
 * holding only the moved files, never pushed, on the owner's click only. Input: the project id.
 * Output: the commit, its branch and its files. */
export function commitInstructionImport(projectId: string): Promise<Result<ImportCommit>> {
  return call<ImportCommit>("desktop_commit_instruction_import", { projectId });
}

/** The toast after a committed move, naming the branch and files. Input: the commit.
 * Output: the sentence. */
export function committedMessage(commit: ImportCommit): string {
  return `Committed the move on ${displayText(commit.branch)}: ${commit.files.join(", ")}. Nothing was pushed.`;
}

/** Why one found instruction file stays in place, in plain words. Input: its refusal code.
 * Output: the sentence. */
export function importRefusal(code: string): string {
  return Object.hasOwn(REFUSALS, code) ? REFUSALS[code] : "CrazyAgent won't import this file.";
}

/** Reads the CrazyAgent default process for a preview. Output: the text. */
export function defaultProcess(): Promise<Result<string>> {
  return call<string>("desktop_default_process");
}

/** Reads the instructions a project's agents get, composed by the engine as launches compose
 * them for the project's mode. Input: the project id. Output: the text, empty when agents get
 * none. */
export function loadGivenText(projectId: string): Promise<Result<string>> {
  return call<string>("desktop_process_given", { projectId });
}

/** A skill the tags can name: its engine id, its name and its one-line description. */
export interface SkillEntry {
  id: string;
  name: string;
  description: string;
}

/** One piece of instructions text: plain text, or a skill name that matches the catalog. */
export type ProcessSegment = { kind: "text"; text: string } | { kind: "skill"; id: string; name: string; description: string };

/** Finds a catalog name written with an engine namespace at `at`, such as `crazyagent:tdd`.
 * Inputs: the text, the position, catalog names by first character, longest first.
 * Output: the qualified text and the bare name, or undefined when none starts there. */
function qualifiedAt(text: string, at: number, byFirst: Map<string, string[]>): { written: string; bare: string } | undefined {
  const namespace = SKILL_NAMESPACES.find((prefix) => text.startsWith(prefix, at));
  if (namespace === undefined) return undefined;
  const start = at + namespace.length;
  const bare = byFirst.get(text[start] ?? "")?.find((candidate) => text.startsWith(candidate, start) && endsAt(text, start + candidate.length));
  if (bare === undefined) return undefined;
  const written = namespace + bare;
  if (!text.startsWith(written, at)) throw new Error("A qualified skill name is not the text it was read from.");
  return { written, bare };
}

/** Splits instructions text into plain text and skill tags: a whole skill name, bare or after
 * an engine namespace (`crazyagent:`, `superpowers:`, `software-practices:`), not part of a
 * longer name, that matches the catalog. Longer names win over names they contain.
 * Inputs: the text and the skill catalog. Output: the pieces, which join back to the text. */
export function skillSegments(text: string, skills: readonly SkillEntry[]): ProcessSegment[] {
  const known = new Map<string, SkillEntry>();
  for (const skill of skills) {
    if (SKILL_NAME.test(skill.name) && !known.has(skill.name)) known.set(skill.name, skill);
  }
  const byFirst = new Map<string, string[]>();
  for (const name of [...known.keys()].sort((left, right) => right.length - left.length)) {
    byFirst.set(name[0], [...(byFirst.get(name[0]) ?? []), name]);
  }
  const segments: ProcessSegment[] = [];
  let plain = "";
  let at = 0;
  while (at < text.length) {
    const before = at === 0 ? "" : text[at - 1];
    const inName = NAME_CHARACTER.test(before);
    const plainName = inName ? undefined
      : byFirst.get(text[at])?.find((candidate) => text.startsWith(candidate, at) && endsAt(text, at + candidate.length));
    const match = plainName !== undefined ? { written: plainName, bare: plainName }
      : inName ? undefined : qualifiedAt(text, at, byFirst);
    if (match === undefined) {
      plain += text[at];
      at += 1;
      continue;
    }
    if (plain) segments.push({ kind: "text", text: plain });
    plain = "";
    const skill = known.get(match.bare);
    if (skill === undefined) throw new Error("A matched skill name is missing from the catalog.");
    if (match.written.length < match.bare.length) throw new Error("A written skill name is shorter than its catalog name.");
    segments.push({ kind: "skill", id: skill.id, name: match.written, description: skill.description });
    at += match.written.length;
  }
  if (plain) segments.push({ kind: "text", text: plain });
  return segments;
}

/** Where a skill tag opens: that skill's detail in Settings. Input: the skill's engine id.
 * Output: the hash. */
export function skillHref(id: string): string {
  return formatRoute({ name: "settings", tab: "plugins", skill: id });
}

/** One instruction file an agent's harness reported loading: its file name and where it was.
 * For Codex the place is the folder whose AGENTS.md chain it loaded. */
export interface LoadedFile {
  name: string;
  path: string;
}

/** Which of the owner's two instruction texts a project's agents get (DEC-106). */
export type InstructionMode = "project_only" | "app_only" | "both";

/** How an edit to the instructions reaches agents that already run (DEC-111 QR1). */
export type EditDelivery = "next_message" | "restart" | "badge";

/** What agents get of a project line the app instructions already have (DEC-132 Q7). */
export type Repeated = "leave_out" | "keep";

/** One project's agent settings: which instructions its agents get, whether headless
 * Claude runs keep their transcript, how an instruction edit reaches running agents,
 * whether project lines the app instructions already have are left out and whether the
 * editor offers Edit with AI (on unless false). */
export interface InstructionSettings {
  mode: InstructionMode;
  transcripts: boolean;
  edits?: EditDelivery;
  repeated?: Repeated;
  edit_with_ai?: boolean;
}

/** One project's agent settings, the version they were read at, which a save names, and how
 * many lines of the project's file repeat the app instructions. */
export interface InstructionView {
  settings: InstructionSettings;
  version: number;
  repeats?: number;
}

/** The settings of a project the owner never changed. */
export const DEFAULT_INSTRUCTION_SETTINGS: InstructionSettings = { mode: "both", transcripts: true, edits: "next_message" };

/** Both answers to a project line the app instructions already have, the default first. */
export const REPEATED_LINES: readonly { value: Repeated; label: string }[] = [
  { value: "leave_out", label: "Leave out" },
  { value: "keep", label: "Keep" },
];

/** What the page says beside the repeated lines choice: how many lines of the project's file
 * repeat the app instructions and what agents get of them. Inputs: the project's settings and
 * the count the engine gave. */
export function repeatedNote(settings: InstructionSettings, repeats: number): string {
  if (!Number.isInteger(repeats) || repeats < 0) throw new Error(`repeatedNote: ${repeats} repeated lines is not a count`);
  if (settings.mode !== "both") return "Repeated lines only matter when agents get both the app and the project instructions.";
  if (repeats === 0) return "No line of this project's file repeats the app instructions.";
  const lines = repeats === 1 ? "1 line of this project's file repeats" : `${repeats} lines of this project's file repeat`;
  if (settings.repeated === "keep") return `${lines} the app instructions, and agents get ${repeats === 1 ? "it" : "them"} twice.`;
  return `${lines} the app instructions and ${repeats === 1 ? "is" : "are"} left out for agents. Only a line in the same place counts. Code blocks, tables and rules always stay.`;
}

/** Every way an instruction edit can reach running agents, in the order the page lists
 * them, with what each does. */
export const EDIT_DELIVERIES: readonly { value: EditDelivery; label: string; note: string }[] = [
  { value: "next_message", label: "At next task", note: "A running agent's next task starts with the sections you changed, sent once." },
  { value: "restart", label: "Restart when idle", note: "A running agent restarts when it is next idle and resumes its conversation with the new text." },
  { value: "badge", label: "Badge only", note: "Nothing is sent. A running agent shows Instructions changed until it starts again." },
];

/** Every instructions option in the order the page lists them, with what it hands agents. */
export const INSTRUCTION_MODES: readonly { value: InstructionMode; label: string; note: string }[] = [
  { value: "both", label: "App and project", note: "Agents get the app instructions, then this project's appended. An empty project text gives the app text as it is." },
  { value: "project_only", label: "Project only", note: "Agents get only this project's instructions, from its .crazyagent/instructions.md." },
  { value: "app_only", label: "App only", note: "Agents get only the app instructions from Settings > Process." },
];

/** Reads one project's agent settings. Input: the project id. Output: the settings, the
 * defaults when the owner never changed them, with their version. */
export function loadInstructionSettings(projectId: string): Promise<Result<InstructionView>> {
  return call<InstructionView>("desktop_instruction_settings", { projectId });
}

/** Stores one project's agent settings whole; agents launched after this follow them.
 * Inputs: the project id, the settings and the version the page read, null when it could
 * not read the stored settings and replaces them. Output: the settings as stored with their
 * new version, or `stale_revision` when they changed since that version. */
export function saveInstructionSettings(projectId: string, settings: InstructionSettings, version: number | null): Promise<Result<InstructionView>> {
  return call<InstructionView>("desktop_save_instruction_settings", { projectId, settings, version });
}

/** What the agent settings say after a save refused because they changed since the page
 * read them, once it shows the saved ones again. */
export const AGENT_SETTINGS_STALE = "These agent settings changed since you opened them. The page now shows the saved ones; make your change again.";

/** What the agent settings say after a save the engine could not confirm, once the page
 * shows the saved ones again. */
export const AGENT_SETTINGS_UNCONFIRMED = "CrazyAgent couldn't confirm these agent settings were saved. The page now shows the saved ones; check them before you change them again.";

/** What the agent settings page does after a save: reads the settings and their version again
 * after one that landed, one refused as stale or one the engine could not confirm, which may
 * have landed, and says what happened. Input: the save's result. Output: whether to read the
 * settings again, and the failure to show, empty for none. */
export function afterSettingsSave(result: Result<InstructionView>): { reload: boolean; failure: string } {
  if (result.kind === "ok") return { reload: true, failure: "" };
  if (result.kind === "error" && result.code === "stale_revision") return { reload: true, failure: AGENT_SETTINGS_STALE };
  if (result.kind === "error" && result.code === "process_outcome_unknown") return { reload: true, failure: AGENT_SETTINGS_UNCONFIRMED };
  return { reload: false, failure: processMessage(result) };
}

/** The version an agent settings save names: the one read, or null when the stored settings
 * could not be read and the save replaces them. Input: the read. Output: the version. */
export function settingsSaveVersion(settings: { kind: string; value?: InstructionView }): number | null {
  return settings.kind === "ok" && settings.value ? settings.value.version : null;
}

/** What became of one instruction file at a launch, as the engine recorded it. */
export type InstructionState = "given" | "same" | "too_large" | "unsafe" | "invalid" | "unreadable";

/** The engine's record of one instruction file at an agent's last launch. */
export interface InstructionRecord {
  name: string;
  bytes: number;
  state: InstructionState;
}

const FILE_STATES: Record<InstructionState, string> = {
  given: "given",
  same: "left out: the same text as the instructions or a file above",
  too_large: "left out: larger than CrazyAgent gives",
  unsafe: "left out: a link or not a plain file",
  invalid: "left out: not plain text",
  unreadable: "left out: couldn't be read",
};

/** What became of one instruction file, in the owner's words. Input: the recorded state.
 * Output: the words. */
export function fileStateWords(state: InstructionState): string {
  return FILE_STATES[state];
}

/** What one team agent received at its last launch: its harness, whether it has launched
 * and the instruction file text, read back from its private home, then the engine's own
 * records, kept outside that home, of the installed skill names and each instruction file;
 * then what its harness reported in its own session records: how many were read, the
 * instruction files it loaded and the skills it invoked. */
export interface AgentInstructions {
  agent: number;
  harness: string;
  launched: boolean;
  text: string;
  skills: string[];
  sessions: number;
  loaded: LoadedFile[];
  skills_used: string[];
  files: InstructionRecord[];
}

const GIVEN_AT_LAUNCH = "none loaded by the harness itself; CrazyAgent gives its instructions at launch";
const NO_RECORD = "A headless run reports nothing here while it keeps no transcript.";

/** The one-line summary of what an agent's harness reported: "Instructions: CLAUDE.md,
 * AGENTS.md - Skills used: tdd", each file name once, in the same words for every harness
 * (DEC-141 PA-14): with no file loaded it says CrazyAgent gave the instructions at launch,
 * and before any record that a headless run keeping no transcript reports nothing.
 * Input: the view. Output: the line, "not reported yet" before a session record. */
export function reportedLine(value: Pick<AgentInstructions, "harness" | "sessions" | "loaded" | "skills_used">): string {
  if (value.sessions === 0) return `Instructions: not reported yet - Skills used: not reported yet. ${NO_RECORD}`;
  const names = [...new Set(value.loaded.map((file) => file.name))];
  const files = names.length > 0 ? names.join(", ") : GIVEN_AT_LAUNCH;
  const used = value.skills_used.length > 0 ? value.skills_used.join(", ") : "none";
  return `Instructions: ${files} - Skills used: ${used}`;
}

/** Names the team agent whose instructions a graph card shows. Input: the card's node.
 * Output: null for the master card, which the engine reads as the project's newest master,
 * the agent id for a lead, sub-agent or teammate card, or undefined for a card with no agent,
 * such as a native teammate known only by its pane, or one whose agent id is missing, null
 * or not a positive safe integer. */
export function agentOf(node: Pick<GraphNode, "kind" | "agent">): number | null | undefined {
  if (node.kind === "master") return null;
  return typeof node.agent === "number" && Number.isSafeInteger(node.agent) && node.agent > 0 ? node.agent : undefined;
}

/** Reads what one team agent received at its last launch. Inputs: the project id and the
 * agent id, or null for the project's master. Output: the read-only view. */
export function loadAgentInstructions(projectId: string, agent: number | null): Promise<Result<AgentInstructions>> {
  return call<AgentInstructions>("desktop_agent_instructions", { projectId, agent });
}

/** A workflow habit an agent missed: editing files with no declared work, or working ten
 * minutes with no code-graph query and no context-mode call. */
export type AdoptionFlag = "edits_without_start_work" | "no_graphify_or_context_mode";

const FLAG_WORDS: Record<AdoptionFlag, string> = {
  edits_without_start_work: "Edits without start_work",
  no_graphify_or_context_mode: "10+ min without graphify or context-mode",
};

/** A flag in the owner's words. Input: the flag. Output: the words. */
export function flagWords(flag: AdoptionFlag): string {
  return FLAG_WORDS[flag];
}

/** One skill an agent called by name, with how many times. */
export interface SkillCount {
  name: string;
  count: number;
}

/** One agent's adoption row: who it is, whether it still runs, its count for each counted
 * tool in the settings' order, its calls of each enabled skill in the view's skill order
 * (zero included), the skills it called that the project has not enabled, its graphify and
 * ctx_* calls, its flags now and the flags it was already reminded of, and whether its
 * launch fires no hooks, whose calls the engine counts from its transcript instead. */
export interface AgentAdoption {
  agent: number;
  role: string;
  harness: string;
  active: boolean;
  counts: number[];
  skills?: number[];
  other_skills?: SkillCount[];
  graphify?: number;
  context_mode?: number;
  flags: AdoptionFlag[];
  reminded: AdoptionFlag[];
  hookless?: boolean;
}

/** A project's workflow adoption: its nudges option, the counted tools that name the
 * count columns, the skills its agents receive, its newest agents, and how many older agents
 * the view's size limit left out. */
export interface Adoption {
  nudges: Nudges;
  counted: string[];
  skills?: string[];
  agents: AgentAdoption[];
  hidden?: number;
}

/** Reads one project's workflow adoption. Input: the project id. Output: the view. */
export function loadAdoption(projectId: string): Promise<Result<Adoption>> {
  return call<Adoption>("desktop_adoption", { projectId });
}

/** The owner's app-wide instruction settings: whether Edit with AI may send the app
 * instructions to a model. */
export interface AppInstructionSettings {
  edit_with_ai: boolean;
}

/** Reads the app-wide instruction settings. Output: the settings, on when never stored. */
export function loadAppInstructionSettings(): Promise<Result<AppInstructionSettings>> {
  return call<AppInstructionSettings>("desktop_app_instruction_settings");
}

/** Stores the app-wide instruction settings whole. Input: the settings. Output: the settings
 * as stored. */
export function saveAppInstructionSettings(settings: AppInstructionSettings): Promise<Result<AppInstructionSettings>> {
  return call<AppInstructionSettings>("desktop_save_app_instruction_settings", { settings });
}

/** What one finding of Edit with AI's check is about (DEC-172), as the engine names it. */
export type FindingKind = "over_budget" | "duplicate" | "broken_reference" | "contradiction";

/** One finding of the check: its kind, the saved lines it covers counted from 1, none for the
 * whole file, and a plain note the page shows as text, never markup. */
export interface Finding {
  kind: FindingKind;
  lines: number[];
  note: string;
}

/** The owner's words for each finding kind, the same the TUI shows. */
export const FINDING_KINDS: Record<FindingKind, string> = {
  over_budget: "Over budget",
  duplicate: "Duplicate",
  broken_reference: "Broken reference",
  contradiction: "Contradiction",
};

/** Names the lines one finding covers. Input: the line numbers, none for the whole file.
 * Output: "Whole file", "Line 7" or "Lines 2, 9, 14". */
export function findingLines(lines: readonly number[]): string {
  if (lines.length === 0) return "Whole file";
  if (lines.length === 1) return `Line ${lines[0]}`;
  return `Lines ${lines.join(", ")}`;
}

/** A cleaned instructions file a model proposes, the version of the saved file it was made
 * from, which Accept names so a newer save is never lost, and what the check found in that
 * saved file (DEC-172). */
export interface Proposal {
  text: string;
  base_version: number;
  findings: Finding[];
}

/** Asks the engine for a cleaned version of the saved instructions (DEC-132 Q6). Inputs: null
 * for the app text or the project id, and the pool the owner picked for this run, which the
 * app text needs and a project never takes. Output: the proposal; nothing is saved. */
export function proposeProcess(projectId: string | null, pool: string | null): Promise<Result<Proposal>> {
  if ((projectId === null) !== (pool !== null)) throw new Error("proposeProcess: the app text needs a picked pool and a project takes none");
  return call<Proposal>("desktop_process_propose", { projectId, pool });
}

/** One line of a proposal beside the saved text: kept, added by the proposal or removed by it. */
export type DiffRow = { kind: "same" | "added" | "removed"; text: string };

/** The most lines either text may have for a line diff; past it the page shows both whole. */
export const DIFF_LINES_MAX = 2000;

/** Splits a text into its lines; a last line break ends the last line and adds none. */
function linesOf(text: string): string[] {
  const lines = text.split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  return lines;
}

/** Compares two texts line by line with a longest common subsequence. Inputs: the saved text
 * and the proposed one. Output: the rows in reading order, removed lines before the added
 * ones that replace them, or null when either text has more than DIFF_LINES_MAX lines. */
export function lineDiff(before: string, after: string): DiffRow[] | null {
  const old = linesOf(before);
  const next = linesOf(after);
  if (old.length > DIFF_LINES_MAX || next.length > DIFF_LINES_MAX) return null;
  const width = next.length + 1;
  const common = new Uint16Array((old.length + 1) * width);
  for (let a = old.length - 1; a >= 0; a -= 1) {
    for (let b = next.length - 1; b >= 0; b -= 1) {
      common[a * width + b] = old[a] === next[b] ? common[(a + 1) * width + b + 1] + 1 : Math.max(common[(a + 1) * width + b], common[a * width + b + 1]);
    }
  }
  const rows: DiffRow[] = [];
  let a = 0;
  let b = 0;
  while (a < old.length || b < next.length) {
    if (a < old.length && b < next.length && old[a] === next[b]) { rows.push({ kind: "same", text: old[a] }); a += 1; b += 1; }
    else if (a < old.length && (b === next.length || common[(a + 1) * width + b] >= common[a * width + b + 1])) { rows.push({ kind: "removed", text: old[a] }); a += 1; }
    else { rows.push({ kind: "added", text: next[b] }); b += 1; }
  }
  if (rows.length < Math.max(old.length, next.length) || rows.length > old.length + next.length) throw new Error("lineDiff: the rows do not cover both texts");
  return rows;
}
