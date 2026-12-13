import { call } from "./api";
import type { Result } from "./api";
import type { ImportCommit, ImportFile, UncommittedImport } from "./engine-client";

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
