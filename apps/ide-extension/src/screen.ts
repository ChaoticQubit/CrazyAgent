const ESC = "\x1b";
const BELL = "\x07";
const PASTE = `${ESC}[200~`;
const PASTE_OVER = `${ESC}[201~`;
/** The control characters a program may use as they are. */
const PLAIN = "\x07\b\t\n\v\f\r\x0e\x0f";
/** What follows the escape of a text for the terminal itself, such as a title or a clipboard write. */
const STRINGS = "]PX^_";
const SEQUENCE_MAX = 512;
/** One key that can neither end a paste nor run what was pasted: a control key other than Tab, Enter and Escape, or a cursor or function key. No such key has a number over 99. */
const KEY = /^(?:[\x00-\x08\x0b\x0c\x0e-\x1a\x1c-\x1f\x7f]|\x1b(?:\[(?:[1-9]\d?(?:;[1-9]\d?)?)?[A-HP-S~]|O[A-HP-S]))$/;
/** The end of a paste as the editor sends it, with the Enter of a command that also runs it. */
const END = /\x1b\[201~\r?$/;
/** A start or end mark in each way a program may read one, with leading zeros or further numbers. */
const MARK = /(?:\x1b\[|\x9b)0*20[01](?:[:;][\d:;]*)?~/g;
/** What may be the first part of a mark, at the end of a text. */
const MARK_BEGUN = /(?:\x1b(?:\[[\d:;]*)?|\x9b[\d:;]*)$/;
const MARK_MAX = 32;
/** How long after its last part a paste with no end is over. */
const PASTE_IDLE_MS = 1_000;

/**
 * What a program draws, made safe to show. Text, colours, cursor moves, modes and the fixed
 * queries stay. Dropped are each text for the terminal itself (clipboard, title, link, notice,
 * folder, colour query) and each window command. A sequence is given out only once it is whole.
 */
export class Screen {
  #state: "text" | "escape" | "control" | "string" = "text";
  #bell = false;
  #held = "";

  /** The part of the output that may be shown. Input: the next characters, cut anywhere. */
  shown(text: string): string {
    let out = "";
    for (const char of text) out += this.#next(char);
    return out;
  }

  #next(char: string): string {
    const code = char.codePointAt(0) ?? 0;
    if (code >= 0x80 && code < 0xa0) return this.#next(ESC) + this.#next(String.fromCharCode(code - 0x40));
    if (char === ESC) return this.#turn("escape", ESC);
    if (code === 0x18 || code === 0x1a) return this.#turn("text");
    if (this.#state === "string") return char === BELL && this.#bell ? this.#turn("text") : "";
    if (code < 0x20) return PLAIN.includes(char) ? char : "";
    if (code === 0x7f) return "";
    if (this.#state === "text") return char;
    if (code > 0x7f) return this.#turn("text") + char;
    return this.#sequence(char, code);
  }

  #sequence(char: string, code: number): string {
    const first = this.#held === ESC;
    if (first && char === "[") return this.#turn("control", `${ESC}[`);
    if (first && STRINGS.includes(char)) {
      this.#bell = char === "]";
      return this.#turn("string");
    }
    const whole = this.#held + char;
    const control = this.#state === "control";
    if (code < (control ? 0x40 : 0x30)) {
      this.#held = whole.slice(0, SEQUENCE_MAX);
      return "";
    }
    this.#turn("text");
    const refused = whole.length > SEQUENCE_MAX || (control && char === "t") || whole === `${ESC}\\`;
    return refused ? "" : whole;
  }

  #turn(state: "text" | "escape" | "control" | "string", held = ""): string {
    this.#state = state;
    this.#held = held;
    return "";
  }
}

/**
 * What the owner types and pastes. A wrapped paste is a text with a start mark that ends in the
 * end mark, or in the end mark and one Enter. It loses each mark inside it and every control
 * character but tabs and line ends, so nothing in it can end its own wrapping and press keys.
 * A text with only the end mark is the rest of a paste and is wrapped by itself. A paste may
 * come in parts. Until its end a control or cursor key goes as it is, and a pause ends it.
 */
export class Typed {
  readonly #now: () => number;
  #pasting = false;
  #held = "";
  #heard = 0;

  /** Input: a clock in milliseconds that never goes back. */
  constructor(now: () => number = () => performance.now()) {
    this.#now = now;
  }

  /** The text to send. Input: the next text of the editor: a key, a command, a paste or a part of one. */
  sent(text: string): string {
    const over = this.#pasting && this.#now() - this.#heard >= PASTE_IDLE_MS;
    if (over) this.#ended();
    return (over ? PASTE_OVER : "") + this.#taken(text);
  }

  #taken(text: string): string {
    if (this.#pasting) return KEY.test(text) ? text : this.#pasted(text);
    const at = text.indexOf(PASTE);
    if (at >= 0) return text.slice(0, at) + PASTE + this.#pasted(text.slice(at + PASTE.length));
    return END.test(text) ? PASTE + this.#pasted(text) : text;
  }

  #pasted(text: string): string {
    const whole = this.#held + text;
    const end = END.exec(whole);
    if (end !== null) {
      this.#ended();
      return plain(whole.slice(0, end.index)) + end[0];
    }
    if (!this.#pasting || text.length > 1) this.#heard = this.#now();
    this.#pasting = true;
    const begun = MARK_BEGUN.exec(whole)?.[0] ?? "";
    this.#held = begun.length > MARK_MAX ? "" : begun;
    return plain(whole.slice(0, whole.length - this.#held.length));
  }

  #ended(): void {
    this.#pasting = false;
    this.#held = "";
  }
}

/** Pasted text with no mark and no control character but tabs and line ends. */
function plain(text: string): string {
  return text.replace(MARK, "").replace(/[^\P{Cc}\t\r\n]/gu, "");
}
