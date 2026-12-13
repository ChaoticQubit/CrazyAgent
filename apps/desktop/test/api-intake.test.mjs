import { eachComputer } from "./load-source.mjs";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

const api = await import("../src/api-intake.ts");
const { thisComputer } = await import("../src/ui/keys.ts");

const failed = (code, message = "Something went wrong. Try again.") => ({ kind: "error", code, message });

test("every DEC-078 intake, GitHub and setup name has a client function", () => {
  for (const name of [
    "loadProjectsHome", "setProjectsHome", "moveProjectsHome", "loadFoundProjects", "loadFolderSize", "addExistingFolder", "startOnboarding", "loadOnboarding",
    "gitHubSignIn", "gitHubToken", "gitHubUseCli", "gitHubSignOut", "loadGitHubStatus", "loadGitHubRepos", "cloneRepo",
    "loadSetupStatus", "runSetup", "setPackEntry", "removePackEntry",
  ]) assert.equal(typeof api[name], "function", name);
  const client = readFileSync(new URL("../src/engine-client.ts", import.meta.url), "utf8");
  for (const [name, command] of [
    ["projectsHome", "desktop_projects_home"], ["setProjectsHome", "desktop_set_projects_home"], ["moveProjectsHome", "desktop_move_projects_home"],
    ["foundProjects", "desktop_found_projects"], ["folderSize", "desktop_folder_size"], ["addExistingFolder", "desktop_add_existing_folder"],
    ["startOnboarding", "desktop_start_onboarding"], ["onboarding", "desktop_onboarding"],
    ["githubSignIn", "desktop_github_sign_in"], ["githubToken", "desktop_github_token"], ["githubUseCli", "desktop_github_use_cli"],
    ["githubSignOut", "desktop_github_sign_out"], ["githubStatus", "desktop_github_status"], ["githubRepos", "desktop_github_repos"],
    ["cloneRepo", "desktop_clone_repo"], ["setupStatus", "desktop_setup_status"], ["runSetup", "desktop_run_setup"],
    ["setPackEntry", "desktop_set_pack_entry"], ["removePackEntry", "desktop_remove_pack_entry"],
  ]) assert.match(client, new RegExp(`export function ${name}\\([^)]*\\)[^{]*\\{\\s*return invoke<[A-Za-z\\[\\]]+>\\("${command}"`), name);
  assert.match(client, /invoke<CloneReceipt>\("desktop_clone_repo", \{ fullName \}\)/);
  for (const name of ["downloadFromIcloud", "loadIcloudProgress", "cancelIcloudDownload"]) assert.equal(api[name], undefined, `${name} left with the standalone download`);
  assert.match(client, /invoke<SetupStatus>\("desktop_run_setup", \{ pack, generation \}\)/);
  assert.match(client, /invoke<SetupStatus>\("desktop_set_pack_entry", \{ id, on, version, generation \}\)/);
});

test("the intake job has a client call for each command and its own sentences", async () => {
  for (const name of ["startIntake", "loadIntakeJobs", "stopIntake", "dismissIntake"]) assert.equal(typeof api[name], "function", name);
  const client = readFileSync(new URL("../src/engine-client.ts", import.meta.url), "utf8");
  assert.match(client, /return invoke<IntakeJob>\("desktop_intake_start", \{ path, mode, overrides \}\)/);
  assert.match(client, /return invoke<IntakeJob\[\]>\("desktop_intake_status"\)/);
  assert.match(client, /return invoke<boolean>\("desktop_intake_stop", \{ id \}\)/);
  assert.match(client, /return invoke<boolean>\("desktop_intake_dismiss", \{ id \}\)/);
  assert.equal(api.intakeCopy("job_busy"), "Several folders are already waiting. Wait for one to finish on Home.");
  assert.equal(api.intakeCopy("home_add_in_progress"), "A folder is being added to your projects folder. Try again when it finishes.");
  assert.equal(api.intakeCopy("home_add_cancelled"), "Adding the folder stopped. Nothing was moved or copied.");
  assert.equal(api.intakeCopy("intake_failed"), "Adding the folder failed. Check your projects folder before trying again.");
  assert.deepEqual(await api.loadIntakeJobs(), failed("engine_unreachable", "CrazyAgent's engine isn't running."));
  assert.deepEqual(await api.startIntake("relative/site", "move", []), failed("engine_unreachable", "CrazyAgent's engine isn't running."), "the native bridge checks the path, not the window");
});

test("without the native bridge an intake read reports the engine as unreachable, never sample data", async () => {
  assert.deepEqual(await api.loadFoundProjects(), failed("engine_unreachable", "CrazyAgent's engine isn't running."));
  assert.deepEqual(await api.loadProjectsHome(), failed("engine_unreachable", "CrazyAgent's engine isn't running."));
});

test("a GitHub token is checked before it leaves the window and is never echoed back", async () => {
  assert.deepEqual(await api.gitHubToken("   "), failed("github_token_blank", "Paste a GitHub token."));
  assert.deepEqual(await api.gitHubToken("ghp_abc def"), failed("github_token_invalid", "GitHub didn't accept this token. Check it and try again."));
  assert.deepEqual(await api.gitHubToken("x".repeat(256)), failed("github_token_invalid", "GitHub didn't accept this token. Check it and try again."));
  const sent = await api.gitHubToken("github_pat_" + "a".repeat(40));
  assert.equal(sent.kind, "error");
  assert.equal(sent.code, "engine_unreachable");
  assert.doesNotMatch(JSON.stringify(sent), /github_pat_/);
});

test("repository pages start at 1 and a bad page is a programming error", async () => {
  await assert.rejects(() => api.loadGitHubRepos(0), /page/);
  await assert.rejects(() => api.loadGitHubRepos(1.5), /page/);
  assert.equal((await api.loadGitHubRepos(1)).code, "engine_unreachable");
});

test("intake failures read as plain sentences", () => {
  assert.equal(api.intakeCopy("projects_home_unset"), "Choose your projects folder first.");
  assert.equal(api.intakeCopy("home_destination_exists"), "Your projects folder already has a folder with this name. Rename one of them first.");
  assert.equal(api.intakeCopy("clone_destination_exists"), "Your projects folder already has a folder with this repository's name.");
  assert.equal(api.intakeCopy("github_sign_in_expired"), "The GitHub code expired before it was entered. Start again.");
  assert.equal(api.intakeCopy("github_publish_nested_repository"), "A folder in the project holds a git repository of its own, such as a submodule, so CrazyAgent won't publish this project. Move that repository out of the project, then try again.");
  assert.equal(api.intakeCopy("github_publish_not_plain_repo"), "The project's .git is a link or a file, or points git at another place, so CrazyAgent won't publish it.");
  assert.equal(api.intakeCopy("github_publish_tree_too_large"), "The project folder holds over 2,000,000 files and folders, ignored ones too, more than CrazyAgent checks before it publishes.");
  assert.equal(api.intakeCopy("home_move_partial"), "Some projects were moved and couldn't be moved back. Check both folders.");
  assert.equal(api.intakeCopy("home_move_worktrees"), "This folder has git worktrees linked to it, so moving it would break them. Use it where it is or copy it.");
  assert.equal(api.intakeCopy("home_copy_linked_checkout"), "This folder is a git worktree or submodule of another repository, so a copy would still share it. Use it where it is, or copy the main repository folder.");
  assert.equal(api.intakeCopy("home_move_project"), "This folder holds or sits inside a project you already added. Use it where it is or copy it.");
  assert.equal(api.intakeCopy("home_move_agent_work"), "Agents still have work in projects in this folder, and moving it would cut them off from it. Land their changes and remove those agents first. An agent whose change you discarded can be removed 7 days later, when the change can no longer be restored. Nothing was moved.");
  assert.equal(api.intakeCopy("home_move_changes_restorable"), "A change you discarded in a project in this folder can still be restored, and moving the folder would break that. You can move it 7 days after the discard, when the change can no longer be restored. Nothing was moved.");
  assert.equal(api.intakeCopy("home_move_research_running"), "A research job is running in a project in this folder, and moving it would cut the job off. Wait for the job to finish or cancel it, then try again. Nothing was moved.");
  assert.equal(api.intakeCopy("home_move_delete_in_progress"), "A project in your projects folder is being deleted. Try again when it finishes. Nothing was moved.");
  assert.equal(api.intakeCopy("pending_intent"), "Another change isn't confirmed yet. Use Check again at the top of the window, then try again.");
  assert.equal(api.intakeCopy("made_up"), "Something went wrong. Try again. (made_up)");
  assert.equal(api.intakeCopy({ code: "made_up", cause: "engine_detail" }), "Something went wrong. Try again. (engine_detail)");
  assert.equal(api.intakeCopy({ code: "setup_busy", cause: "engine_detail" }), "Setup is already running. Wait for it to finish. (engine_detail)");
});

test("an id a removal holds and a folder name with every id taken read as plain sentences (DEC-178 addendum 1)", () => {
  assert.equal(api.intakeCopy("onboarding_project_ids_used"),
    "Every id this folder's name can get, 99 in all, is taken by your projects or ones you removed. Rename the folder first.");
  assert.equal(api.intakeCopy("project_id_removed"),
    "A project you removed used this name, so it can't be used again. Choose another project name.");
  assert.equal(api.intakeCopy("projects_removed_full"),
    "CrazyAgent keeps a record of up to 100,000 removed projects and that record is full, so no project can be removed. Nothing was removed or moved to the Trash.");
});

test("setup takes at most 64 pack entries and its failures read as plain sentences", async () => {
  assert.throws(() => api.runSetup(Array.from({ length: 65 }, (_, index) => `entry-${index}`)), /64/);
  assert.equal((await api.runSetup(["superpowers"])).code, "engine_unreachable");
  assert.equal(api.intakeCopy("pack_required"), "Something went wrong. Try again. (pack_required)");
  assert.equal(api.intakeCopy("setup_busy"), "Setup is already running. Wait for it to finish.");
  assert.equal(api.intakeCopy("owner_outcome_unknown_reconcile_same_identity"), "CrazyAgent didn't answer in time. Try again.");
});

test("a setup refusal for an unsafe download, an unlocked pin, a missing app data folder, an unsupported system or missing Command Line Tools reads as its own sentence (DEC-141)", () => {
  const words = {
    setup_archive_unsafe: "The download held a file it shouldn't, so it wasn't installed.",
    setup_pin_unlocked: "Setup has no locked list of this tool's files, so it wasn't installed.",
    setup_local_app_data_missing: "Windows didn't say where your local app data folder is, so setup can't install here.",
    setup_platform_unsupported: "Setup can't install this on this system yet. Install it yourself, then check again.",
    agent_git_needs_tools: "Agent git needs the Command Line Tools: run xcode-select --install.",
  };
  const bridge = readFileSync(new URL("../src-tauri/src/bridge/intake.rs", import.meta.url), "utf8");
  const listed = bridge.slice(bridge.indexOf("const SETUP_CODES"), bridge.indexOf("];", bridge.indexOf("const SETUP_CODES")));
  for (const [code, sentence] of Object.entries(words)) {
    assert.equal(api.intakeCopy(code), sentence, code);
    assert.ok(listed.includes(`"${code}",`), `${code} reaches the window by name, never as setup_failed`);
  }
});

test("a home move refused for a link, another user's folder, a folder in scope, an expired or full folder pick or another drive reads as its own sentence and reaches the window by name", () => {
  const words = {
    fs_link: "The folder you picked is a link to another place, so nothing was moved. Pick the real folder instead.",
    fs_owner: "The folder you picked belongs to another user on this computer, so nothing was moved. Pick a folder you own.",
    fs_scope: "The folder you picked is inside your projects folder or CrazyAgent's own data, or holds your projects folder, so nothing was moved. Pick a folder outside them.",
    fs_pick_refused: "That folder choice has expired, so nothing was moved. Pick the folder again.",
    fs_picks_full: "CrazyAgent is handling too many folder choices right now, so nothing was moved. Wait a moment, then try again.",
    home_move_other_drive: "Moving the projects home to another drive is not available on Windows yet.",
  };
  const bridge = readFileSync(new URL("../src-tauri/src/bridge/intake/intake_codes.rs", import.meta.url), "utf8");
  const listed = bridge.slice(bridge.indexOf("pub const INTAKE_CODES"), bridge.indexOf("];", bridge.indexOf("pub const INTAKE_CODES")));
  for (const [code, sentence] of Object.entries(words)) {
    assert.equal(api.intakeCopy(code), sentence, code);
    assert.ok(listed.includes(`"${code}",`), `${code} reaches the window by name, never as owner_read_failed`);
  }
});

test("a Windows copy refusal for a name, a link, a cloud file, hidden data or an encrypted file reads as its own sentence and reaches the window by name", () => {
  const words = {
    home_copy_name_refused: "A file or folder in it has a name Windows can't keep, such as one ending in a dot or a space, or a reserved name like CON. Rename it, then try again. The original is untouched.",
    home_copy_link_point: "The folder holds a link or junction to another place, which can't be copied. Remove it or use the folder where it is. The original is untouched.",
    home_cloud_not_downloaded: "Some files are still only in the cloud, so the folder wasn't added. Nothing was removed. Download them and try again.",
    home_copy_named_stream: "A file or folder in it holds extra hidden data that a copy would lose. Use the folder where it is, or remove that data and try again. The original is untouched.",
    home_copy_encrypted: "The folder holds an encrypted file, which can't be copied. Decrypt it or use the folder where it is. The original is untouched.",
  };
  const bridge = readFileSync(new URL("../src-tauri/src/bridge/intake/intake_codes.rs", import.meta.url), "utf8");
  const listed = bridge.slice(bridge.indexOf("pub const INTAKE_CODES"), bridge.indexOf("];", bridge.indexOf("pub const INTAKE_CODES")));
  for (const [code, sentence] of Object.entries(words)) {
    assert.equal(api.intakeCopy(code), sentence, code);
    assert.ok(listed.includes(`"${code}",`), `${code} reaches the window by name, never as setup_failed`);
  }
});

test("every refusal code the native bridge can return has a plain sentence", () => {
  const bridge = ["intake.rs", "intake/github_codes.rs", "intake/intake_codes.rs"].map((path) => readFileSync(new URL(`../src-tauri/src/bridge/${path}`, import.meta.url), "utf8")).join("\n");
  const codes = new Set();
  for (const name of ["INTAKE_CODES", "GITHUB_CODES", "SETUP_CODES"]) {
    const start = bridge.indexOf(`const ${name}`);
    assert.ok(start >= 0, name);
    for (const match of bridge.slice(start, bridge.indexOf("];", start)).matchAll(/"([a-z_]+)"/g)) codes.add(match[1]);
  }
  for (const match of bridge.matchAll(/failure\("([a-z_]+)"\)/g)) codes.add(match[1]);
  assert.ok(codes.size > 100);
  for (const code of codes) assert.doesNotMatch(api.intakeCopy(code), / \([a-z0-9_]+\)$/, code);
});

test("an intake code named like an object built-in gets the plain fallback sentence", () => {
  for (const code of ["constructor", "__proto__", "toString"]) {
    assert.equal(api.intakeCopy(code), `Something went wrong. Try again. (${/^[a-z0-9_]+$/.test(code) ? code : "unknown"})`, code);
  }
});

test("each Move anyway and Copy anyway warning reads exactly as the owner asked", () => {
  assert.deepEqual(api.ADD_WARNINGS, {
    close_apps: "Close editors, terminals and apps that use this folder first. Files saved while it moves can be lost.",
    old_place: "Anything that points at the old place (terminals, editors, scripts, shortcuts) stops working.",
    across_disks: `This copies every file to the other disk, then removes the original. It can take a long time and needs as much free space again. If ${thisComputer()} sleeps, loses power or the disk fills while it copies, your original stays whole and a part copy may be left in your projects folder to delete. If it stops while it removes the original, the full copy stays in your projects folder (keep it) and part of the original is left.`,
    same_disk: "This is a rename on the same disk; it is quick.",
    copy_all: `This copies every file into your projects folder. It can take a long time and needs as much free space again. If ${thisComputer()} sleeps, loses power or the disk fills, the copy stops: your original stays, and a part copy may be left in your projects folder to delete.`,
    large: "This folder is very large.",
    unmeasured: "CrazyAgent couldn't measure it.",
    too_many: "The folder is deeper or bigger than CrazyAgent checks, so the copy check can take a long time.",
    unreadable: "Some files can't be read. They can't be copied, so a move across disks keeps the original in place and fails rather than leave them behind.",
    unreadable_copy: "Some files can't be read. They can't be copied, so the copy fails rather than leave them behind.",
    worktrees: "Git worktrees linked to this folder stop working until you run git worktree repair in each. Their files stay, but git there fails until repaired.",
    linked_checkout: "The copy keeps this folder's link to another repository's git data. Where that link still reaches it, the copy and this folder share one index and current branch: switching branches, staging or resetting in either one changes the other, and uncommitted work in either can be lost. Where it does not, git fails in the copy.",
    linked_worktree: "This folder is a git worktree of another repository, and that repository keeps this folder's staged changes and branch link. Right after the move, go to that repository and run git worktree repair with the moved folder's path. Until then git here may fail or seem to work, and a git worktree prune or git gc there drops those staged changes and the branch link for good; commits here that are on no branch can be lost too. The files stay.",
    submodule: "This folder is a submodule of another repository. After the move, git here fails and the parent repository no longer finds it. Its git data stays in the parent repository, so moving the folder back brings git here back.",
    git_data_unread: "CrazyAgent could not read this folder's git data, so it cannot tell what a move breaks.",
    no_git: "This folder has no git history. Agents' changes can't be shown or undone with git until you run git init here.",
    git_unread: "CrazyAgent couldn't read this folder's git setup, so it can't tell what moving or copying it breaks.",
  });
  assert.equal(api.measuredLine(42 * 1024 ** 3), "It is about 42 GB.");
});

test("V243-ICLOUD slice 4: the standalone iCloud download is gone from the window, the bridge and the e2e routes; jobs download their own", () => {
  const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
  for (const [path, text] of [["../src/engine-client.ts", read("../src/engine-client.ts")], ["../src-tauri/src/lib.rs", read("../src-tauri/src/lib.rs")],
    ["../src-tauri/build.rs", read("../src-tauri/build.rs")], ["../src-tauri/e2e_bridge/routes.rs", read("../src-tauri/e2e_bridge/routes.rs")],
    ["../src-tauri/src/bridge/intake.rs", read("../src-tauri/src/bridge/intake.rs")]]) {
    assert.doesNotMatch(text, /desktop_icloud_(download|progress|cancel)|fn icloud_(download|progress|cancel)\b/, path);
  }
  assert.equal(api.intakeCopy("icloud_download_busy"), "Too many iCloud downloads are running at once. Wait for one to finish.");
});

test("an add anyway sends the overrides with the add and a bad override reads as a plain sentence", () => {
  const client = readFileSync(new URL("../src/engine-client.ts", import.meta.url), "utf8");
  assert.match(client, /export type AddOverride = "worktrees" \| "linked_checkout" \| "too_large" \| "download_everything";/);
  assert.match(client, /invoke<IntentReceipt>\("desktop_add_existing_folder", \{ source, mode, overrides, generation \}\)/);
  assert.equal(api.intakeCopy("home_override_invalid"), "CrazyAgent couldn't match what you agreed to with this folder. Choose the folder again.");
});

test("an iCloud refusal reads as a plain sentence that keeps the folder safe", () => {
  assert.equal(api.intakeCopy("home_icloud_not_downloaded"), "Some files are still only in iCloud, so the folder wasn't added. Nothing was removed. Download them and try again.");
  assert.match(api.intakeCopy("home_permission_denied", true), /System Settings > Privacy & Security > Files and Folders/);
  const elsewhere = api.intakeCopy("home_permission_denied", false);
  assert.equal(elsewhere, "CrazyAgent couldn't read or move this folder: its permissions don't allow it. Check the folder's owner and permissions, then try again. Nothing was removed.");
  assert.doesNotMatch(elsewhere, /macOS|System Settings/);
});

test("a started onboarding's kept change guesses no project from the folder name, so only the engine's id names it (rv-secreview S2 F1)", () => {
  const bridge = readFileSync(new URL("../src-tauri/src/bridge.rs", import.meta.url), "utf8");
  assert.match(bridge, /OwnerMutation::StartOnboarding \{ \.\. \} => \("start_onboarding", None, None\)/);
  assert.ok(!bridge.includes("onboarded_project("), "no folder-name guess is left in the bridge");
});

test("the GitHub sign-in store lines name each computer's store, and macOS keeps saying your keychain", async () => {
  const kept = (os, store) => (os === "mac" ? "your keychain" : store);
  await eachComputer("../src/api-intake.ts", (each, { os, store }) => {
    assert.equal(each.intakeCopy("credential_missing"), `The saved GitHub sign-in is gone from ${kept(os, store)}. Sign in again.`, os);
    const lead = os === "mac" ? "Your system keychain" : store[0].toUpperCase() + store.slice(1);
    assert.equal(each.intakeCopy("credential_store_unavailable"), `${lead} can't be used right now.`, os);
  });
  await eachComputer("../src/screens/intake/clone.tsx", (clone, { os, store }) => {
    const noop = () => {};
    const html = renderToStaticMarkup(createElement(clone.GitHubSignInView, { device: null, now: 0, busy: false, problem: "", tokenOpen: true, tokenRef: { current: null },
      onDevice: noop, onCli: noop, onTokenOpen: noop, onToken: noop, onOpenPage: noop }));
    assert.ok(html.includes(`It goes to ${kept(os, store)} and isn`), `${os}: ${html}`);
  });
});
