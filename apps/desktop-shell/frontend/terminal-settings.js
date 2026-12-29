import { radios, readTheme } from "./theme.js";

export const TERMINAL_KEY = "crazyagent.terminal";
export const TERMINAL_AREA = "terminal";

const SIZES = Object.freeze([11, 12, 13, 14, 15, 16, 18, 20, 24]);
const COLOURS = Object.freeze([["dark", "Dark"], ["light", "Light"], ["app", "Follow the app"]]);
const INPUTS = Object.freeze([["terminal", "Terminal only"], ["box", "Message box only"], ["both", "Both"]]);
const NOT_KEPT = "CrazyAgent couldn't keep this choice, so the next start uses the one before.";
const NOT_TAKEN = "The terminal didn't take this choice. Try another one.";

/** The kept terminal choices, each one of its list and else the default. Input: the client's
 * storage. Output: `font`, `size`, `colours` and `input`, where the owner types. */
export function readTerminal(storage) {
  let kept = null;
  try {
    kept = JSON.parse(storage.getItem(TERMINAL_KEY));
  } catch {
    kept = null;
  }
  const font = typeof kept?.font === "string" && kept.font !== "" ? kept.font : "JetBrains Mono";
  const size = SIZES.includes(kept?.size) ? kept.size : 13;
  const colours = COLOURS.some(([value]) => value === kept?.colours) ? kept.colours : "dark";
  const input = INPUTS.some(([value]) => value === kept?.input) ? kept.input : "terminal";
  return { font, size, colours, input };
}

/** The terminal choices: kept in the client's storage, told to the shell and drawn as the
 * Terminal page of Settings. Inputs: the document, the storage, the shell's `invoke` and the
 * query that matches a dark system. Output: `send`, `section` and `input`, where the owner
 * types. */
export function createTerminalSettings({ doc, storage, invoke, media }) {
  const kept = readTerminal(storage);
  let page = null;
  const el = (tag, cls = "", text = null) => {
    const node = doc.createElement(tag);
    if (cls !== "") node.className = cls;
    if (text !== null) node.textContent = text;
    return node;
  };
  const notice = el("p", "frame-error");
  notice.setAttribute("role", "status");
  let drawn = null;
  let names = [];
  let fonts = null;

  function light() {
    if (kept.colours !== "app") return kept.colours === "light";
    const theme = readTheme(storage);
    return theme === "light" || (theme === "system" && media.matches !== true);
  }

  /** Tells the shell the choices, which every terminal opened after draws. */
  async function send() {
    const colours = light() ? "light" : "dark";
    if (colours === "light") doc.documentElement?.setAttribute("data-terminal", colours);
    else doc.documentElement?.removeAttribute("data-terminal");
    const font = kept.font;
    try {
      const [, used] = await Promise.all([
        invoke("terminal_input", { typing: kept.input !== "box" }),
        invoke("terminal_style", { font, size: kept.size, colours }),
      ]);
      if (font !== kept.font) return;
      drawn = typeof used === "string" && used !== font ? used : null;
      if (drawn !== null) notice.textContent = `${font} isn't installed, so terminals use ${drawn}.`;
      paint();
    } catch {
      notice.textContent = NOT_TAKEN;
    }
  }

  /** Draws the font buttons with the one the terminals draw marked. */
  function paint() {
    if (fonts === null || names.length === 0) return;
    const choices = names.map((name) => [name, name]);
    fonts.replaceChildren(radios(doc, "Font", choices, drawn ?? kept.font, (value) => choose("font", value)));
  }

  function choose(name, value) {
    kept[name] = value;
    if (name === "font") drawn = null;
    notice.textContent = "";
    try {
      storage.setItem(TERMINAL_KEY, JSON.stringify(kept));
    } catch {
      notice.textContent = NOT_KEPT;
    }
    send();
  }

  const card = (title, ...kids) => {
    const node = el("article", "ui-card");
    node.append(el("h3", "", title), ...kids);
    return node;
  };
  const choice = (name, label, choices) => radios(doc, label, choices, kept[name], (value) => choose(name, value));

  function section() {
    if (page !== null) return page;
    page = el("section", "settings-theme settings-terminal");
    page.setAttribute("aria-label", "Terminal");
    fonts = el("div", "settings-fonts");
    Promise.resolve(invoke("terminal_fonts")).then((listed) => {
      names = listed;
      paint();
    }).catch(() => {});
    page.append(
      el("h2", "", "Terminal"),
      card("Font", fonts),
      card("Size", choice("size", "Size", SIZES.map((size) => [size, String(size)]))),
      card("Colours", choice("colours", "Colours", COLOURS)),
      card("Typing", choice("input", "Typing", INPUTS)),
      notice,
    );
    return page;
  }

  return Object.freeze({ send, section, input: () => kept.input });
}
