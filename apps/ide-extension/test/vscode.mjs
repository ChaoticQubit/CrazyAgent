import { readdirSync, lstatSync, statSync } from "node:fs";
import Module, { createRequire } from "node:module";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const OUT = fileURLToPath(new URL("../out/", import.meta.url));

function emitter() {
  const heard = new Set();
  const event = (listener) => {
    heard.add(listener);
    return { dispose: () => heard.delete(listener) };
  };
  return { event, fire: (value) => [...heard].forEach((listener) => listener(value)), dispose: () => heard.clear() };
}

function kind(path) {
  const linked = lstatSync(path).isSymbolicLink();
  const type = statSync(path).isDirectory() ? 2 : 1;
  return linked ? type | 64 : type;
}

function view() {
  const loaded = emitter();
  const shown = emitter();
  return {
    visible: false,
    message: undefined,
    onDidChangeVisibility: shown.event,
    show(visible) {
      this.visible = visible;
      shown.fire({ visible });
    },
    next: () => new Promise((done) => {
      const heard = loaded.event(() => {
        heard.dispose();
        done();
      });
    }),
    loaded,
    rows(node) {
      return this.provider.getChildren(node).map((child) => ({ node: child, item: this.provider.getTreeItem(child) }));
    },
    dispose() {},
  };
}

/**
 * A stand-in `vscode` module with what the extension uses. Inputs: the workspace folders as
 * names and paths, the owner's settings, the answer to the input box, the button pressed in a
 * dialog and the file in the active editor. Output: the module and what the extension did with it.
 */
export function editor({ folders = [], settings = {}, typed, chosen, active } = {}) {
  const views = new Map();
  const commands = new Map();
  const said = [];
  const ran = [];
  const contexts = new Map();
  const asked = [];
  const written = [];
  const configured = emitter();
  const moved = emitter();
  const watched = emitter();
  const edited = emitter();
  const closed = emitter();
  const tabs = [];
  const terminals = [];
  const shells = { shown: [], opened: emitter(), closed: emitter() };
  const profiles = new Map();
  const open = ({ name, pty }) => {
    const written = [];
    const made = { name, pty, revealed: false, closed: false, text: () => written.join("") };
    pty.onDidWrite((text) => written.push(text));
    pty.onDidClose(() => {
      made.closed = true;
      pty.close();
    });
    terminals.push(made);
    pty.open({ rows: 30, columns: 100 });
    return made;
  };
  const documents = [];
  const user = new Map(Object.entries(settings));
  const workspaceFolders = folders.map(([name, path]) => ({ name, uri: uri(path) }));
  function uri(path) {
    return from({ scheme: "file", path });
  }
  function from({ scheme, path, query = "" }) {
    const text = `${scheme}://${path}${query && `?${encodeURIComponent(query)}`}`;
    return { scheme, path, fsPath: path, query, toString: () => text };
  }
  const controls = [];
  const loaded = new Map();
  const show = async (of) => {
    const read = readers.get(of?.scheme);
    if (read === undefined || loaded.has(of.toString())) return;
    try {
      loaded.set(of.toString(), await read(of));
    } catch {
      loaded.delete(of.toString());
    }
  };
  const commenting = [];
  const marking = [];
  const readers = new Map();
  const say = (level) => async (...told) => {
    said.push([level, ...told]);
    return chosen;
  };
  const vscode = {
    FileType: { File: 1, Directory: 2, SymbolicLink: 64 },
    ConfigurationTarget: { Global: 1 },
    TreeItemCollapsibleState: { None: 0, Expanded: 2 },
    TreeItem: class {
      constructor(label, collapsibleState) {
        Object.assign(this, { label, collapsibleState });
      }
    },
    ThemeIcon: class {
      static File = { id: "file" };
      constructor(id) {
        this.id = id;
      }
    },
    RelativePattern: class {
      constructor(base, pattern) {
        Object.assign(this, { base, pattern });
      }
    },
    EventEmitter: function () {
      return emitter();
    },
    Uri: { file: uri, from, joinPath: (from, ...parts) => uri(join(from.fsPath, ...parts)) },
    Range: class {
      constructor(...at) {
        this.at = at;
        this.start = { line: at[0], character: at[1] };
      }
    },
    FileDecoration: class {
      constructor(badge, tooltip, color) {
        Object.assign(this, { badge, tooltip, color });
      }
    },
    ThemeColor: class {
      constructor(id) {
        this.id = id;
      }
    },
    CommentMode: { Editing: 0, Preview: 1 },
    CommentThreadCollapsibleState: { Collapsed: 0, Expanded: 1 },
    MarkdownString: class {
      value = "";
      appendText(text) {
        this.value += text.replace(/[\\`*_{}[\]()#+\-.!~<>|]/gu, "\\$&");
        return this;
      }
    },
    comments: {
      createCommentController(id, label) {
        const made = { id, label, threads: [], dispose() {} };
        made.createCommentThread = (uri, range, comments) => {
          const thread = { uri, range, comments, dispose: () => made.threads.splice(made.threads.indexOf(thread), 1) };
          made.threads.push(thread);
          return thread;
        };
        commenting.push(made);
        return made;
      },
    },
    TerminalProfile: class {
      constructor(options) {
        this.options = options;
      }
    },
    window: {
      terminals: shells.shown,
      onDidOpenTerminal: shells.opened.event,
      onDidCloseTerminal: shells.closed.event,
      createTerminal: (options) => {
        const made = open(options);
        return { show: () => (made.revealed = true) };
      },
      registerTerminalProfileProvider(id, provider) {
        profiles.set(id, provider);
        return { dispose: () => profiles.delete(id) };
      },
      activeTextEditor: active && { document: { uri: uri(active) } },
      tabGroups: { get all() { return [{ tabs }]; }, onDidChangeTabs: edited.event, onDidChangeTabGroups: edited.event },
      createTreeView(id, { treeDataProvider }) {
        const made = view();
        made.provider = treeDataProvider;
        treeDataProvider.onDidChangeTreeData(() => made.loaded.fire());
        views.set(id, made);
        return made;
      },
      registerFileDecorationProvider(provider) {
        marking.push(provider);
        return { dispose: () => marking.splice(marking.indexOf(provider), 1) };
      },
      showInputBox: async (options) => {
        asked.push(options);
        return typed;
      },
      showInformationMessage: say("info"),
      showWarningMessage: say("warning"),
      showErrorMessage: say("error"),
    },
    scm: {
      createSourceControl(id, label) {
        const made = { id, label, inputBox: { visible: true }, count: 0, groups: [], made: 0, dispose() {} };
        made.createResourceGroup = (group, name) => {
          const held = { id: group, label: name, resourceStates: [], dispose: () => made.groups.splice(made.groups.indexOf(held), 1) };
          made.made += 1;
          made.groups.push(held);
          return held;
        };
        controls.push(made);
        return made;
      },
    },
    commands: {
      registerCommand(name, run) {
        commands.set(name, run);
        return { dispose: () => commands.delete(name) };
      },
      executeCommand: async (...call) => {
        if (call[0] === "setContext") return void contexts.set(call[1], call[2]);
        ran.push(call);
        for (const of of call.slice(1, 3)) await show(of);
      },
    },
    workspace: {
      workspaceFolders,
      textDocuments: documents,
      onDidChangeTextDocument: edited.event,
      onDidSaveTextDocument: edited.event,
      onDidCloseTextDocument: (listener) => {
        const other = { uri: { toString: () => "" } };
        const heard = [edited.event(() => listener(other)), closed.event(listener)];
        return { dispose: () => heard.forEach((one) => one.dispose()) };
      },
      getWorkspaceFolder: (of) =>
        workspaceFolders
          .filter(({ uri: { fsPath } }) => of.fsPath === fsPath || of.fsPath.startsWith(`${fsPath}/`))
          .sort((one, other) => other.uri.fsPath.length - one.uri.fsPath.length)[0],
      registerTextDocumentContentProvider(scheme, provider) {
        readers.set(scheme, (of) => provider.provideTextDocumentContent(of));
        return { dispose: () => readers.delete(scheme) };
      },
      onDidChangeWorkspaceFolders: moved.event,
      onDidChangeConfiguration: configured.event,
      createFileSystemWatcher: () => ({
        onDidCreate: watched.event,
        onDidDelete: watched.event,
        dispose() {},
      }),
      getConfiguration: () => ({
        get: (key) => user.get(key),
        inspect: (key) => ({ globalValue: user.get(key) }),
        update: async (key, value, target) => {
          written.push([key, value, target]);
          user.set(key, value);
        },
      }),
      fs: {
        stat: async (of) => ({ type: kind(of.fsPath) }),
        readDirectory: async (of) => readdirSync(of.fsPath).map((name) => [name, kind(join(of.fsPath, name))]),
      },
    },
  };
  const change = (key, value) => {
    user.set(key, value);
    configured.fire({ affectsConfiguration: (asked) => asked === key });
  };
  return { vscode, views, commands, said, ran, asked, written, change, watched, edited, tabs, documents, terminals, shells, profiles, open, contexts, controls, closed, readers, commenting, marking, threads: () => commenting.flatMap((one) => one.threads) };
}

/** Workspace state as the editor keeps it, over a plain map of JSON texts. */
export function memento() {
  const held = new Map();
  return {
    held,
    get: (key, other) => (held.has(key) ? JSON.parse(held.get(key)) : other),
    update: async (key, value) => void held.set(key, JSON.stringify(value)),
  };
}

/** Loads a fresh copy of the built extension over a stand-in. Input: the stand-in. */
export function load(stand) {
  const before = Module._load;
  Module._load = function (request, ...rest) {
    return request === "vscode" ? stand.vscode : before.call(this, request, ...rest);
  };
  for (const name of Object.keys(require.cache)) {
    if (name.startsWith(OUT)) delete require.cache[name];
  }
  try {
    const { activate } = require(join(OUT, "extension.js"));
    return { activate: (context) => activate(Object.assign(context, { workspaceState: context.workspaceState ?? memento() })) };
  } finally {
    Module._load = before;
  }
}

/** One built file that needs no editor. Input: its name. */
export const part = (name) => require(join(OUT, name));
