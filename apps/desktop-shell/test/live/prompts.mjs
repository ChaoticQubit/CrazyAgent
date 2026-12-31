/** What the host writes above a message from the editor, whose lines it marks as a quote. */
const FROM_EDITOR = "A comment from the editor.";

/** What each of the user's messages in a prompt says, in parts, the oldest first. Input: a
 * request to the model. */
export function said({ body }) {
  const { messages, input } = JSON.parse(body);
  return (messages ?? input).filter((each) => each.role === "user")
    .map(({ content }) => typeof content === "string" ? [content] : content.map((each) => each.text ?? ""));
}

/** Whether a part of a prompt is a message as it was written, or a paste the harness folded
 * around it. Inputs: the route it was sent by, its text and the part. */
export function isWhole(route, text, part) {
  const quoted = `\n${text.split("\n").map((line) => `> ${line}`).join("\n")}`;
  const folded = (wanted) => /^\s*<pasted_content/u.test(part) && part.includes(wanted);
  return route === "box" ? part === text || folded(text)
    : (part.startsWith(FROM_EDITOR) && part.endsWith(quoted)) || folded(quoted);
}

/** How often the fullest of some prompts holds a message whole, in any of the user's messages:
 * a harness may send all that came while it was at work in one prompt. Claude Code ends each
 * part it joins to a next one with a line break, which is not counted as the message's.
 * Inputs: the requests to the model, the route and the text. */
export function timesTaken(requests, route, text) {
  const parts = (each) => said(each).flat().map((part) => part.replace(/\n$/u, ""));
  return Math.max(0, ...requests.map((each) => parts(each).filter((part) => isWhole(route, text, part)).length));
}
