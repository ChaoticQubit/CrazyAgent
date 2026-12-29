export const THEME_KEY = "crazyagent.theme";
export const THEME_AREA = "theme";

const CHOICES = Object.freeze([["system", "System"], ["light", "Light"], ["dark", "Dark"]]);
const NOT_KEPT = "This theme shows now, but CrazyAgent couldn't keep it, so the next start uses the one before. Try again.";
const STEPS = Object.freeze({ ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 });

/** The owner's kept appearance choice. Input: the client's storage. Output: system, light or
 * dark; system for anything else and when storage cannot be read. */
export function readTheme(storage) {
  try {
    const kept = storage.getItem(THEME_KEY);
    return kept === "light" || kept === "dark" ? kept : "system";
  } catch {
    return "system";
  }
}

/** Puts a choice on the document; system leaves the computer's setting in charge. Inputs: the
 * document and the choice. Output: none. */
export function applyTheme(doc, choice) {
  if (choice === "system") doc.documentElement?.removeAttribute("data-theme");
  else doc.documentElement?.setAttribute("data-theme", choice);
}

/** Keeps a choice for the next start. Inputs: the storage and the choice. Output: false when
 * storage refused it. */
function keepTheme(storage, choice) {
  try {
    if (choice === "system") storage.removeItem(THEME_KEY);
    else storage.setItem(THEME_KEY, choice);
    return true;
  } catch {
    return false;
  }
}

/** Asks the shell to hold the window, its bar and its menus to a choice. Inputs: the shell's
 * `invoke` and system, light or dark. Output: none. */
export function holdWindow(invoke, choice) {
  return invoke("window_theme", { choice }).catch(() => {});
}

/** A control holding one of a closed list, moved through with the arrows. Only trusted
 * events pick. Inputs: the document, the control's name, the choices as value and words, the
 * one held now and what a pick does. Output: the control. */
export function radios(doc, label, choices, held, picked) {
  const group = doc.createElement("div");
  group.className = "segmented";
  group.setAttribute("role", "radiogroup");
  group.setAttribute("aria-label", label);
  const buttons = choices.map(([, words]) => {
    const button = doc.createElement("button");
    button.textContent = words;
    return button;
  });
  const mark = (value) => choices.forEach(([each], at) => {
    buttons[at].setAttribute("aria-checked", String(each === value));
    buttons[at].setAttribute("tabindex", each === value ? "0" : "-1");
  });
  const pick = (at) => {
    mark(choices[at][0]);
    picked(choices[at][0]);
  };
  buttons.forEach((button, at) => {
    button.setAttribute("type", "button");
    button.setAttribute("role", "radio");
    button.addEventListener("click", (event) => {
      if (event.isTrusted === true) pick(at);
    });
    button.addEventListener("keydown", (event) => {
      if (event.isTrusted !== true || !Object.hasOwn(STEPS, event.key)) return;
      event.preventDefault();
      const next = (at + STEPS[event.key] + choices.length) % choices.length;
      pick(next);
      buttons[next].focus();
    });
  });
  mark(held);
  group.append(...buttons);
  return group;
}

/** The Theme page of Settings, built by the frame because the choice is client state that no
 * plugin can reach. Inputs: the document, the storage, whether this is a Mac and what else a
 * pick does. Output: the section. */
export function themeSection(doc, storage, mac, picked = () => {}) {
  const el = (tag, cls = "", text = null) => {
    const node = doc.createElement(tag);
    if (cls !== "") node.className = cls;
    if (text !== null) node.textContent = text;
    return node;
  };
  const section = el("section", "settings-theme");
  section.setAttribute("aria-label", "Theme");
  const notice = el("p", "frame-error");
  const follows = mac ? "System follows your Mac." : "System follows your computer's light or dark setting.";
  const group = radios(doc, "Theme", CHOICES, readTheme(storage), (choice) => {
    applyTheme(doc, choice);
    notice.textContent = keepTheme(storage, choice) ? "" : NOT_KEPT;
    picked(choice);
  });
  section.append(el("h2", "", "Theme"), el("p", "", `${follows} This choice is kept in this app only.`), group, notice);
  return section;
}
