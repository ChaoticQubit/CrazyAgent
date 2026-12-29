const PRESS = /^tag:terminal:[0-9]{1,9}:[0-9]{1,3}$/u;
const UNSAFE = /[\p{Cc}\p{Cf}\p{Cs}"]|(?! )[\p{Z}\s]/u;
const PATH_MAX = 512;
const PAGE = "agents-ui";
const UNTYPED = "Couldn't add it to the message. Type it in the terminal instead.";

/** A file's tag for a message, or null for a name that could add a line or end its quotes, or
 * holds a character that does not show. Input: the path. Output: `@` and the path, between
 * quotes where it holds a space. */
export const fileTag = (path) =>
  typeof path === "string" && path !== "" && path.length <= PATH_MAX && !UNSAFE.test(path)
    ? (path.includes(" ") ? `@"${path}"` : `@${path}`)
    : null;

/** Serves the agents page's "Add to message" press for a terminal: the file named just before
 * the button goes into the box under this project's terminal, unsent, and with no box it is
 * copied for the owner to paste. Inputs: the plugin that drew the button, the action id, the
 * button, the window's terminals, the route and the element that shows what happened.
 * Output: whether the press is done with. */
export function tagPressed(plugin, id, button, terminals, route, note) {
  if (plugin !== PAGE || !PRESS.test(id)) return false;
  const words = route.name === "project" ? fileTag(button?.previousElementSibling?.textContent) : null;
  note.textContent = "";
  if (words !== null && terminals?.tag?.(route.id, words) === true) return true;
  const written = words === null ? undefined : note.ownerDocument?.defaultView?.navigator?.clipboard?.writeText(`${words} `);
  const failed = () => { note.textContent = UNTYPED; };
  if (written === undefined) failed();
  else {
    written.then(() => {
      button.textContent = "Copied, paste it";
      note.textContent = "Copied: paste it into the terminal.";
    }, failed);
  }
  return true;
}
