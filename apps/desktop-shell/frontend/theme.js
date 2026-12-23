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

/** The Theme page of Settings, built by the frame because the choice is client state that no
 * plugin can reach. Only trusted events pick. Inputs: the document, the storage and whether
 * this is a Mac. Output: the section. */
export function themeSection(doc, storage, mac) {
  const el = (tag, cls = "", text = null) => {
    const node = doc.createElement(tag);
    if (cls !== "") node.className = cls;
    if (text !== null) node.textContent = text;
    return node;
  };
  const section = el("section", "settings-theme");
  section.setAttribute("aria-label", "Theme");
  const group = el("div", "segmented");
  group.setAttribute("role", "radiogroup");
  group.setAttribute("aria-label", "Theme");
  const notice = el("p", "frame-error");
  const follows = mac ? "System follows your Mac." : "System follows your computer's light or dark setting.";
  const buttons = CHOICES.map(([, label]) => el("button", "", label));

  const mark = (choice) => CHOICES.forEach(([value], at) => {
    buttons[at].setAttribute("aria-checked", String(value === choice));
    buttons[at].setAttribute("tabindex", value === choice ? "0" : "-1");
  });
  const pick = (at) => {
    const choice = CHOICES[at][0];
    applyTheme(doc, choice);
    notice.textContent = keepTheme(storage, choice) ? "" : NOT_KEPT;
    mark(choice);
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
      const next = (at + STEPS[event.key] + CHOICES.length) % CHOICES.length;
      pick(next);
      buttons[next].focus();
    });
  });
  mark(readTheme(storage));
  group.append(...buttons);
  section.append(el("h2", "", "Theme"), el("p", "", `${follows} This choice is kept in this app only.`), group, notice);
  return section;
}
