"use strict";
var __createBinding = (this && this.__createBinding) || (Object.create ? (function(o, m, k, k2) {
    if (k2 === undefined) k2 = k;
    var desc = Object.getOwnPropertyDescriptor(m, k);
    if (!desc || ("get" in desc ? !m.__esModule : desc.writable || desc.configurable)) {
      desc = { enumerable: true, get: function() { return m[k]; } };
    }
    Object.defineProperty(o, k2, desc);
}) : (function(o, m, k, k2) {
    if (k2 === undefined) k2 = k;
    o[k2] = m[k];
}));
var __setModuleDefault = (this && this.__setModuleDefault) || (Object.create ? (function(o, v) {
    Object.defineProperty(o, "default", { enumerable: true, value: v });
}) : function(o, v) {
    o["default"] = v;
});
var __importStar = (this && this.__importStar) || (function () {
    var ownKeys = function(o) {
        ownKeys = Object.getOwnPropertyNames || function (o) {
            var ar = [];
            for (var k in o) if (Object.prototype.hasOwnProperty.call(o, k)) ar[ar.length] = k;
            return ar;
        };
        return ownKeys(o);
    };
    return function (mod) {
        if (mod && mod.__esModule) return mod;
        var result = {};
        if (mod != null) for (var k = ownKeys(mod), i = 0; i < k.length; i++) if (k[i] !== "default") __createBinding(result, mod, k[i]);
        __setModuleDefault(result, mod);
        return result;
    };
})();
Object.defineProperty(exports, "__esModule", { value: true });
exports.sourceControl = sourceControl;
const vscode = __importStar(require("vscode"));
const panel_js_1 = require("./panel.js");
const read_js_1 = require("./read.js");
const sides_js_1 = require("./sides.js");
const words_js_1 = require("./words.js");
const MESSAGE_BYTES_MAX = 4096;
const INVALID = "Write a commit message of up to 4096 bytes that has no hidden characters and does not start with a dash.";
const PAGE = "Open Changes";
const DISCARD = "Discard";
const OPEN_THEM = "Open Them";
const NAMED_MAX = 5;
const OPENED_MAX = 20;
const UNSURE = "CrazyAgent has not answered. The list shows what became of it once CrazyAgent does.";
const GONE = "These changes are no longer listed as they were shown. Look at the list again.";
const CURRENT = "This opens the agent's current file. Accept takes the version CrazyAgent read.";
const PAGE_CODES = new Set([
    "agents_accept_conflict",
    "agents_changes_too_large",
    "agents_files_set_aside",
    "agents_ignored_files_not_kept",
    "agents_project_left_changed",
    "agents_your_files_in_the_way",
    "ide_change_unread",
]);
const STATUS = {
    added: ["Added", "diff-added"],
    deleted: ["Deleted", "diff-removed"],
    modified: ["Modified", "diff-modified"],
    renamed: ["Renamed", "diff-renamed"],
};
const KINDS = { text: "", binary: "Binary", link: "Symlink", submodule: "Submodule commit" };
const MARKS = {
    program: "Can run as a program",
    mode: "File mode changed",
    attributes: ".gitattributes",
    modules: ".gitmodules",
    settings: "IDE settings",
    encoding: "Not UTF-8, so changed bytes can look the same",
    endings: "Line endings changed, which looks the same",
    bom: "Byte order mark changed, which looks the same",
};
const UNSEEN = ["encoding", "endings", "bom"];
function stateOf(set) {
    if (!set.open)
        return "aside";
    if (set.problem === "too_large")
        return "large";
    return set.files === undefined ? "unread" : "open";
}
function labelOf(set) {
    if (set.problem === "too_large")
        return `${set.name} (too large to show here)`;
    if (set.problem === "unread")
        return `${set.name} (CrazyAgent couldn't read these changes)`;
    if (set.files === undefined)
        return `${set.name} (reading the files)`;
    if (!set.open)
        return `${set.name} (discarded, can be restored)`;
    return set.running ? `${set.name} (still working)` : set.name;
}
function tooltip(file) {
    const status = file.old_path === null ? STATUS[file.status][0] : `Renamed from ${(0, panel_js_1.shownPath)(file.old_path)}`;
    const kind = KINDS[file.kind];
    const current = file.kind === "binary" && file.status !== "deleted" ? CURRENT : "";
    return [status, kind, ...file.marks.map((mark) => MARKS[mark] ?? ""), current].filter(Boolean).join("\n");
}
function problem(text) {
    const fits = text.trim() !== "" && Buffer.byteLength(text) <= MESSAGE_BYTES_MAX;
    return fits && !text.startsWith("-") && !/[^\P{Cc}\n\t]/u.test(text) ? undefined : INVALID;
}
function sourceControl(call, sets) {
    const control = vscode.scm.createSourceControl("crazyagent", "CrazyAgent changes");
    control.inputBox.visible = false;
    let groups = [];
    let shown = new Map();
    const busy = new Set();
    const read = (0, read_js_1.readState)();
    const old = (0, read_js_1.oldDiffs)();
    const row = (set, file) => ({
        resourceUri: vscode.Uri.file(`${sets.listing().worktrees}/${set.id}/${(0, panel_js_1.shownPath)(file.path)}`),
        command: { command: "crazyagent.changes.file", title: "Open", arguments: [set.id, set.head, file.path] },
        decorations: {
            strikeThrough: file.status === "deleted",
            tooltip: tooltip(file),
            iconPath: new vscode.ThemeIcon(STATUS[file.status][1]),
        },
    });
    const draw = () => {
        const { sets: all, more, trouble } = sets.listing();
        old.follow(all);
        const label = (set) => read.newer(set) ? `${set.name} (newer changes are waiting)` : labelOf(set);
        const lines = all.map((set) => ({ id: `set:${set.id}`, label: label(set), set }));
        const notes = [
            ...(trouble === undefined ? [] : [{ id: "trouble", label: trouble, set: undefined }]),
            ...(more ? [{ id: "more", label: "More changes are on the Changes page", set: undefined }] : []),
        ];
        const wanted = [...lines, ...notes];
        if (wanted.map(({ id }) => id).join(" ") !== groups.map(({ id }) => id).join(" ")) {
            for (const group of groups)
                group.dispose();
            groups = wanted.map(({ id, label }) => control.createResourceGroup(id, label));
        }
        shown = new Map(lines.map(({ id, set }) => [id, set]));
        for (const [at, { label, set }] of wanted.entries()) {
            groups[at].label = label;
            groups[at].contextValue = set && stateOf(set);
            groups[at].resourceStates = set?.files?.map((file) => row(set, file)) ?? [];
        }
        control.count = all.reduce((count, set) => count + (set.open ? set.total : 0), 0);
    };
    const openPage = async () => {
        const reply = await call("ide.open_changes", {}).catch(() => undefined);
        if (reply?.kind === "ok")
            return;
        const line = reply === undefined ? UNSURE : (0, words_js_1.refusal)(reply.code);
        await vscode.window.showWarningMessage(line);
    };
    const refused = async (code) => {
        const { showWarningMessage } = vscode.window;
        if (!PAGE_CODES.has(code))
            await showWarningMessage((0, words_js_1.refusal)(code));
        else if ((await showWarningMessage((0, words_js_1.refusal)(code), PAGE)) === PAGE)
            await openPage();
    };
    const decide = async (set, name, args, done) => {
        if (busy.has(set.id))
            return;
        busy.add(set.id);
        let reply;
        try {
            reply = await call(name, { id: set.id, ...args }).catch(() => undefined);
        }
        finally {
            busy.delete(set.id);
        }
        void sets.refresh(true);
        if (reply === undefined)
            await vscode.window.showWarningMessage(UNSURE);
        else if (reply.kind !== "ok")
            await refused(reply.code);
        else
            await vscode.window.showInformationMessage(done(reply.data));
    };
    const latest = (set) => sets.listing().sets.find((one) => one.id === set.id) ?? set;
    const changed = async (set, outcome) => {
        if (!read.newer(set))
            return false;
        const { files, gone } = read.unread(set);
        const name = (path) => (0, panel_js_1.plain)((0, panel_js_1.shownPath)(path));
        const names = [...files.map((file) => name(file.path)), ...gone.map((path) => `${name(path)} (no longer changed)`)];
        const rest = names.length > NAMED_MAX ? ` and ${names.length - NAMED_MAX} more` : "";
        const list = names.length === 0 ? "" : ` Changed since you read them: ${names.slice(0, NAMED_MAX).join(", ")}${rest}.`;
        const button = set.files === undefined ? PAGE : OPEN_THEM;
        const line = `Newer changes of ${set.name} are waiting. ${outcome}${list}`;
        const chosen = await vscode.window.showWarningMessage(line, button);
        if (set.files === undefined) {
            read.forget(set.id);
            if (chosen === PAGE)
                await openPage();
        }
        else if (chosen === OPEN_THEM) {
            read.told(set, gone);
            for (const file of files.slice(0, OPENED_MAX))
                await openFile(set.id, set.head, file.path, { preview: false });
        }
        draw();
        return true;
    };
    const accept = async (set) => {
        if (await changed(set, "Nothing was accepted."))
            return;
        const stops = set.running ? " The agent stops." : "";
        const message = await vscode.window.showInputBox({
            title: `Accept ${set.name}`,
            prompt: `Commit message. CrazyAgent puts these changes on ${set.target}.${stops}`,
            value: set.message,
            ignoreFocusOut: true,
            validateInput: problem,
        });
        if (message === undefined || problem(message) || (await changed(latest(set), "Nothing was accepted.")))
            return;
        await decide(set, "ide.accept", { head: set.head, message }, (data) => {
            const { commit, branch } = data;
            read.forget(set.id);
            return `Accepted as ${commit.replace(/[^0-9a-f]/gu, "").slice(0, 7)} on ${(0, panel_js_1.plain)(branch)}.`;
        });
    };
    const discard = async (set) => {
        if (await changed(set, "Nothing was discarded."))
            return;
        const detail = `You can restore them.${set.running ? " The agent stops." : ""}`;
        const asked = `Discard the changes of ${set.name}?`;
        if ((await vscode.window.showWarningMessage(asked, { modal: true, detail }, DISCARD)) !== DISCARD)
            return;
        if (await changed(latest(set), "Nothing was discarded."))
            return;
        await decide(set, "ide.discard", { head: set.head }, () => {
            read.forget(set.id);
            return "Discarded. You can restore these changes.";
        });
    };
    const restore = (set) => decide(set, "ide.restore", {}, () => "Restored. The changes are ready to review again.");
    const openFile = async (id, head, path, ...how) => {
        const set = sets.listing().sets.find((one) => one.id === id && one.head === head);
        const file = set?.files?.find((one) => one.path === path);
        const { executeCommand } = vscode.commands;
        if (set === undefined || file === undefined) {
            await vscode.window.showInformationMessage(GONE);
            return;
        }
        read.opened(set, file);
        draw();
        if (!file.named || file.kind === "submodule" || (file.kind === "binary" && (file.status === "deleted" || !set.open))) {
            void vscode.window.showInformationMessage("This change has no text to show.");
        }
        else if (file.kind === "binary") {
            await executeCommand("vscode.open", vscode.Uri.file(`${sets.listing().worktrees}/${id}/${path}`), ...how);
        }
        else if (file.status === "deleted" || file.status === "added") {
            const side = (0, sides_js_1.sideOf)(file.status === "added" ? sides_js_1.AFTER : sides_js_1.BEFORE, set, file);
            old.add(side);
            await executeCommand("vscode.open", side, ...how);
        }
        else {
            const unseen = file.marks.filter((mark) => UNSEEN.includes(mark)).map((mark) => ` - ${MARKS[mark]}`);
            const title = `${(0, panel_js_1.shownPath)(path)} (${set.name})${unseen.join("")}`;
            const after = (0, sides_js_1.sideOf)(sides_js_1.AFTER, set, file);
            old.add(after);
            await executeCommand("vscode.diff", (0, sides_js_1.sideOf)(sides_js_1.BEFORE, set, file), after, title, ...how);
        }
    };
    const onSet = (name, states, act) => vscode.commands.registerCommand(name, async (group) => {
        const set = group && shown.get(group.id);
        if (set && states.includes(stateOf(set)))
            await act(set);
    });
    draw();
    return [
        control,
        old,
        sets.onDidChange(draw),
        onSet("crazyagent.changes.accept", ["open"], accept),
        onSet("crazyagent.changes.discard", ["open", "large"], discard),
        onSet("crazyagent.changes.restore", ["aside"], restore),
        vscode.commands.registerCommand("crazyagent.changes.refresh", () => sets.refresh(true)),
        vscode.commands.registerCommand("crazyagent.changes.page", openPage),
        vscode.commands.registerCommand("crazyagent.changes.file", openFile),
    ];
}
