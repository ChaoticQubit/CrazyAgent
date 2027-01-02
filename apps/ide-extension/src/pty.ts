import { StringDecoder } from "node:string_decoder";
import * as vscode from "vscode";
import { Screen, Typed } from "./screen.js";
import type { Call } from "./session.js";
import type { Reply } from "./wire.js";
import { refusal } from "./words.js";

/** A level of access a terminal can open at. */
export type Level = "sandboxed" | "own_branch" | "full";

const INPUT_BYTES_MAX = 16 * 1024;
const SIDE_MAX = 1_000;
const TRIES_MAX = 5;
const AGAIN_MS = 500;
const LOST = "CrazyAgent does not answer, so this terminal is lost.";
const LEAVE = "Press any key to close it.";

interface Output {
  data_hex: string;
  next: number;
  ended: boolean;
}

/** The refusal of a close after which something the shell started may still run. */
const UNENDED = "agents_stop_unconfirmed";

const later = (ms: number): Promise<void> => new Promise((done) => setTimeout(done, ms));

const side = (cells: number | undefined, usual: number): number =>
  Math.min(SIDE_MAX, Math.max(1, Math.trunc(cells ?? usual)));

/**
 * A terminal of the editor whose shell runs in CrazyAgent, which confines it. It opens a new
 * shell at a level, or shows one CrazyAgent opened. The host decides whether the project allows
 * the level, and what it refuses is written in the terminal. What the shell draws is shown as
 * {@link Screen} lets it through.
 */
export class HostPty implements vscode.Pseudoterminal {
  readonly #call: Call;
  readonly #from: { level: Level } | { terminal: string };
  readonly #written = new vscode.EventEmitter<string>();
  readonly #closed = new vscode.EventEmitter<void>();
  readonly onDidWrite = this.#written.event;
  readonly onDidClose = this.#closed.event;
  /** Settles once the shell's output is read here, with whether it ever was. */
  readonly shown: Promise<boolean>;
  #settle: (shown: boolean) => void = () => undefined;
  #id: string | undefined;
  #over = false;
  #left = false;
  readonly #keys = new Typed();
  #typed: Buffer[] = [];
  #sized: { rows: number; cols: number } | undefined;
  #sending = false;

  constructor(call: Call, from: { level: Level } | { terminal: string }) {
    this.#call = call;
    this.#from = from;
    this.shown = new Promise((settle) => (this.#settle = settle));
  }

  open(size: vscode.TerminalDimensions | undefined): void {
    void this.#run(size);
  }

  close(): void {
    this.#left = true;
    this.#settle(false);
    if (this.#id !== undefined) void this.#close(this.#id);
  }

  /** Ends the shell and tells when something it started may still run. Input: the terminal. */
  async #close(terminal: string): Promise<void> {
    const reply = await this.#call("ide.terminal_close", { terminal }).catch(() => undefined);
    if (reply !== undefined && reply.kind !== "ok" && reply.code === UNENDED) await vscode.window.showWarningMessage(refusal(reply.code));
  }

  handleInput(text: string): void {
    if (this.#over) return this.#closed.fire();
    this.#typed.push(Buffer.from(this.#keys.sent(text), "utf8"));
    void this.#send();
  }

  setDimensions({ rows, columns }: vscode.TerminalDimensions): void {
    this.#sized = { rows: side(rows, 24), cols: side(columns, 80) };
    void this.#send();
  }

  async #run(size: vscode.TerminalDimensions | undefined): Promise<void> {
    const cells = { rows: side(size?.rows, 24), cols: side(size?.columns, 80) };
    try {
      if ("terminal" in this.#from) {
        this.#id = this.#from.terminal;
        this.#sized = size && cells;
      } else {
        const reply = await this.#call("ide.terminal_open", { level: this.#from.level, ...cells });
        if (reply.kind !== "ok") return this.#end(refusal(reply.code));
        this.#id = (reply.data as { terminal: string }).terminal;
      }
      if (this.#left) return this.close();
      void this.#send();
      await this.#read(this.#id);
    } catch {
      this.#end(LOST);
    }
  }

  async #read(terminal: string): Promise<void> {
    const text = new StringDecoder("utf8");
    const screen = new Screen();
    let from = 0;
    while (!this.#left) {
      const reply = await this.#again("ide.terminal_read", { terminal, from });
      if (this.#left) return;
      if (reply.kind !== "ok") return this.#end(refusal(reply.code));
      this.#settle(true);
      const { data_hex, next, ended } = reply.data as Output;
      from = next;
      const shown = screen.shown(text.write(Buffer.from(data_hex, "hex")));
      if (shown !== "") this.#written.fire(shown);
      if (ended) return this.#closed.fire();
    }
  }

  /** One call that changes nothing, tried again a few times when no answer came. */
  async #again(name: string, args: object): Promise<Reply> {
    for (let tries = 1; ; tries += 1) {
      try {
        return await this.#call(name, args);
      } catch (error) {
        if (tries === TRIES_MAX || this.#left) throw error;
        await later(AGAIN_MS);
      }
    }
  }

  /** Sends the newest size and what was typed, one call at a time so that keys keep their order. */
  async #send(): Promise<void> {
    if (this.#sending || this.#id === undefined) return;
    this.#sending = true;
    const terminal = this.#id;
    try {
      while (!this.#over && !this.#left && (this.#sized !== undefined || this.#typed.length > 0)) {
        const size = this.#sized;
        this.#sized = undefined;
        if (size !== undefined) await this.#call("ide.terminal_resize", { terminal, ...size });
        const bytes = Buffer.concat(this.#typed);
        this.#typed = bytes.length > INPUT_BYTES_MAX ? [bytes.subarray(INPUT_BYTES_MAX)] : [];
        if (bytes.length === 0) continue;
        const data_hex = bytes.subarray(0, INPUT_BYTES_MAX).toString("hex");
        const reply = await this.#call("ide.terminal_input", { terminal, data_hex });
        if (reply.kind !== "ok") this.#say(`${refusal(reply.code)} What you typed was not taken.`);
      }
    } catch {
      this.#say("CrazyAgent did not answer. What you typed last may not have been taken.");
    } finally {
      this.#sending = false;
    }
  }

  #say(line: string): void {
    this.#written.fire(`\r\n${line}\r\n`);
  }

  #end(line: string): void {
    this.#settle(false);
    if (this.#left || this.#over) return;
    this.#over = true;
    this.#say(`${line} ${LEAVE}`);
  }
}
