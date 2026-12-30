const ESC = "\x1b";
const BELL = "\x07";
const PASTE = `${ESC}[200~`;
const PASTE_OVER = `${ESC}[201~`;
/** The control characters a program may use as they are. */
const PLAIN = "\x07\b\t\n\v\f\r\x0e\x0f";
/** What follows the escape of a text for the terminal itself, such as a title or a clipboard write. */
const STRINGS = "]PX^_";
const SEQUENCE_MAX = 512;
/** One key that can neither end a paste nor run what was pasted: a control key other than Tab, Enter and Escape, or a cursor or function key. */
const KEY = /^(?:[\x00-\x08\x0b\x0c\x0e-\x1a\x1c-\x1f\x7f]|\x1b(?:\[(?!20[01]~)[0-9;]*[A-HP-S~]|O[A-HP-S]))$/;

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
 * What the owner types and pastes. A wrapped paste keeps its tabs and line ends and loses every
 * other control character, so nothing in it can end its own wrapping and press keys. It ends
 * only with a part that ends in the end mark. Until then a single key goes as it is, except
 * Escape, which could be the start of that mark.
 */
export class Typed {
  #pasting = false;
  #held = "";

  /** The text to send. Input: the next text of the editor, one key or a part of a paste. */
  sent(text: string): string {
    let before = "";
    let rest = this.#held + text;
    if (!this.#pasting) {
      const at = text.indexOf(PASTE);
      if (at < 0) return text;
      before = text.slice(0, at) + PASTE;
      rest = text.slice(at + PASTE.length);
    } else if (KEY.test(text)) {
      return text;
    }
    this.#pasting = !rest.endsWith(PASTE_OVER);
    const end = rest.length - (this.#pasting ? markBegun(rest) : PASTE_OVER.length);
    this.#held = this.#pasting ? rest.slice(end) : "";
    const pasted = rest.slice(0, end).replace(/[^\P{Cc}\t\r\n]/gu, "");
    return before + pasted + (this.#pasting ? "" : PASTE_OVER);
  }
}

/** How many characters at the end of a text may be the start of the end mark. */
function markBegun(text: string): number {
  for (let length = PASTE_OVER.length - 1; length > 0; length -= 1)
    if (text.endsWith(PASTE_OVER.slice(0, length))) return length;
  return 0;
}
