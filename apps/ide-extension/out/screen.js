"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.Typed = exports.Screen = void 0;
const ESC = "\x1b";
const BELL = "\x07";
const PASTE = `${ESC}[200~`;
const PASTE_OVER = `${ESC}[201~`;
const PLAIN = "\x07\b\t\n\v\f\r\x0e\x0f";
const STRINGS = "]PX^_";
const SEQUENCE_MAX = 512;
const KEY = /^(?:[\x00-\x08\x0b\x0c\x0e-\x1a\x1c-\x1f\x7f]|\x1b(?:\[(?!20[01]~)[0-9;]*[A-HP-S~]|O[A-HP-S]))$/;
class Screen {
    #state = "text";
    #bell = false;
    #held = "";
    shown(text) {
        let out = "";
        for (const char of text)
            out += this.#next(char);
        return out;
    }
    #next(char) {
        const code = char.codePointAt(0) ?? 0;
        if (code >= 0x80 && code < 0xa0)
            return this.#next(ESC) + this.#next(String.fromCharCode(code - 0x40));
        if (char === ESC)
            return this.#turn("escape", ESC);
        if (code === 0x18 || code === 0x1a)
            return this.#turn("text");
        if (this.#state === "string")
            return char === BELL && this.#bell ? this.#turn("text") : "";
        if (code < 0x20)
            return PLAIN.includes(char) ? char : "";
        if (code === 0x7f)
            return "";
        if (this.#state === "text")
            return char;
        if (code > 0x7f)
            return this.#turn("text") + char;
        return this.#sequence(char, code);
    }
    #sequence(char, code) {
        const first = this.#held === ESC;
        if (first && char === "[")
            return this.#turn("control", `${ESC}[`);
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
    #turn(state, held = "") {
        this.#state = state;
        this.#held = held;
        return "";
    }
}
exports.Screen = Screen;
class Typed {
    #pasting = false;
    #held = "";
    sent(text) {
        let before = "";
        let rest = this.#held + text;
        if (!this.#pasting) {
            const at = text.indexOf(PASTE);
            if (at < 0)
                return text;
            before = text.slice(0, at) + PASTE;
            rest = text.slice(at + PASTE.length);
        }
        else if (KEY.test(text)) {
            return text;
        }
        this.#pasting = !rest.endsWith(PASTE_OVER);
        const end = rest.length - (this.#pasting ? markBegun(rest) : PASTE_OVER.length);
        this.#held = this.#pasting ? rest.slice(end) : "";
        const pasted = rest.slice(0, end).replace(/[^\P{Cc}\t\r\n]/gu, "");
        return before + pasted + (this.#pasting ? "" : PASTE_OVER);
    }
}
exports.Typed = Typed;
function markBegun(text) {
    for (let length = PASTE_OVER.length - 1; length > 0; length -= 1)
        if (text.endsWith(PASTE_OVER.slice(0, length)))
            return length;
    return 0;
}
