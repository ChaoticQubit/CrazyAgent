import assert from "node:assert/strict";

/** A call that guards a sandbox against the engine root's secrets. */
export const GUARD = /\bguard_engine(?:_around)?\s*\(/;

/** A Rust function's first line; groups: indent, name. */
const FN = /^(\s*)(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+(\w+)/;

/** A comment line, by its trimmed start. */
export const COMMENT = /^\s*(?:\/\/|\/\*|\*)/;

/**
 * The functions of a Rust file: each `fn` line to the first later line that is only `}` at
 * its indent, or to itself for a declaration ending in `;`. Input: the lines.
 * Output: `{ name, start, end }` per function, 0-based and inclusive.
 */
export function functions(lines) {
  const found = [];
  lines.forEach((line, start) => {
    const head = FN.exec(line);
    if (head === null || COMMENT.test(line)) {
      return;
    }
    const closer = new RegExp(`^\\s{${head[1].length}}\\}[;,)]*\\s*$`);
    let end = start;
    if (!line.trimEnd().endsWith(";")) {
      end = lines.findIndex((text, index) => index > start && closer.test(text));
      end = end === -1 ? lines.length - 1 : end;
    }
    assert.ok(end >= start && end < lines.length, `fn ${head[2]} ends in the file`);
    found.push({ name: head[2], start, end });
  });
  return found;
}

/** A Rust char literal at the start of a text, such as `'{'`, `'\\''` or `'\\u{7b}'`. */
const CHAR = /^'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]+\}|.)|[^\\'\n])'/;

/**
 * The text of a Rust file with every string, char literal and comment blanked to spaces, so
 * each offset keeps its place and line breaks stay. Input: the text. Output: the masked text.
 */
export function masked(text) {
  const out = text.split("");
  const blank = (from, to) => {
    for (let at = from; at < to; at += 1) {
      out[at] = out[at] === "\n" ? "\n" : " ";
    }
  };
  let at = 0;
  while (at < text.length) {
    const rest = text.slice(at, at + 3);
    const raw = /^b?r(#*)"/.exec(text.slice(at, at + 260));
    if (rest.startsWith("//")) {
      const stop = text.indexOf("\n", at);
      const end = stop === -1 ? text.length : stop;
      blank(at, end);
      at = end;
    } else if (rest.startsWith("/*")) {
      const stop = text.indexOf("*/", at + 2);
      const end = stop === -1 ? text.length : stop + 2;
      blank(at, end);
      at = end;
    } else if (raw !== null && !/\w/.test(text[at - 1] ?? "")) {
      const close = `"${raw[1]}`;
      const stop = text.indexOf(close, at + raw[0].length);
      const end = stop === -1 ? text.length : stop + close.length;
      blank(at, end);
      at = end;
    } else if (text[at] === '"') {
      let end = at + 1;
      while (end < text.length && text[end] !== '"') {
        end += text[end] === "\\" ? 2 : 1;
      }
      blank(at, end + 1);
      at = end + 1;
    } else if (text[at] === "'" && CHAR.test(text.slice(at, at + 12))) {
      const end = text.indexOf("'", at + 2) + 1;
      blank(at, end);
      at = end;
    } else {
      at += 1;
    }
  }
  assert.equal(out.length, text.length, "masking keeps every offset");
  return out.join("");
}

/**
 * The body of one function in masked text: the offset just inside its first `{` and its
 * closing one, the brace depth at each offset (1 directly in the body), its blocks as
 * `{ open, close, header }` (header: where the statement opening it starts) and its statements
 * at every depth as `{ start, end, block }`. A `;` before the `{` ends a declaration only
 * outside brackets, not in a type such as `[u8; 32]`. Output: the body, or null for a
 * declaration.
 */
export function body(text, starts, fn) {
  const from = starts[fn.start];
  const to = fn.end + 1 < starts.length ? starts[fn.end + 1] : text.length;
  const open = text.indexOf("{", from);
  const head = text.slice(from, open);
  let nesting = 0;
  const ends = Array.from(head).some((char, at) => {
    const closes = ")]".includes(char) || (char === ">" && head[at - 1] !== "-");
    nesting += "([<".includes(char) ? 1 : closes ? -1 : 0;
    return char === ";" && nesting === 0;
  });
  if (open === -1 || open >= to || ends) {
    return null;
  }
  const depth = new Map();
  const statements = [];
  const blocks = [{ open, close: to, header: from }];
  const stack = [0];
  const begun = [null, open + 1];
  const push = (start, end) => {
    if (text.slice(start, end).trim() !== "") {
      statements.push({ start, end, block: stack.at(-1) });
    }
  };
  let level = 1;
  let at = open + 1;
  for (; at < to && level > 0; at += 1) {
    const char = text[at];
    depth.set(at, level);
    if (char === "{") {
      blocks.push({ open: at, close: to, header: begun[level] });
      stack.push(blocks.length - 1);
      level += 1;
      begun[level] = at + 1;
    } else if (char === "}") {
      push(begun[level], at);
      blocks[stack.pop()].close = at;
      level -= 1;
      const next = /\S/.exec(text.slice(at + 1, at + 80));
      const goes = next !== null && /^[.?),]|^else\b/.test(text.slice(at + 1 + next.index));
      if (level >= 1 && !goes) {
        push(begun[level], at + 1);
        begun[level] = at + 1;
      }
    } else if (char === ";") {
      push(begun[level], at + 1);
      begun[level] = at + 1;
    }
  }
  assert.ok(stack.length === 0 || level > 0, "the body's blocks close in order");
  return { open, close: at - 1, depth, blocks, statements };
}

/**
 * The guard calls of a function body that sit directly in it, at brace depth 1: never in an
 * `if`, `match`, loop or closure block. Inputs: the masked text and the body. Output: the
 * offsets of those calls.
 */
export function topGuards(text, fnBody) {
  const found = [];
  const all = new RegExp(GUARD.source, "g");
  all.lastIndex = fnBody.open;
  for (let call = all.exec(text); call?.index < fnBody.close; call = all.exec(text)) {
    if (fnBody.depth.get(call.index) === 1) {
      found.push(call.index);
    }
  }
  return found;
}

/** Steps that can hand back another value than the one they are called on. */
const SWAPPING = new Set(["and", "and_then", "insert", "map", "map_or", "map_or_else", "or"]);
for (const step of ["or_else", "replace", "take", "unwrap_or", "unwrap_or_else", "xor"]) {
  SWAPPING.add(step);
}

/**
 * The calls known to hand back the sandbox passed to them, guarded as it came, each matched
 * as written or as the end of a longer path: a sandbox passed to any other call is not read as
 * guarded, since that call may return another one.
 */
export const PASSES_ON = [
  "Ok",
  "Some",
  "split",
  "grant",
  "shared_folders::apply",
  "allow_harness",
  "self.native_sandboxes",
];

/** A call to a function, a path's function or a method on `self`; the group is its path. */
const CALL = /(?<![\w.])((?:[A-Za-z_]\w*::)*[A-Za-z_]\w*|self\s*\.\s*[A-Za-z_]\w*)\s*\(/g;

/**
 * The names of the calls in masked text that take a name among their arguments, past `&`,
 * `&mut` and `*`: a function, a path's function or a method on `self`, not a method on a
 * value. Inputs: the text and the name. Output: the called names, in order.
 */
export function callsOn(text, name) {
  const word = new RegExp(`\\b${name}\\b`);
  const found = [];
  for (const call of text.matchAll(CALL)) {
    const open = call.index + call[0].length - 1;
    let level = 0;
    let close = open;
    for (; close < text.length; close += 1) {
      level += "([{".includes(text[close]) ? 1 : ")]}".includes(text[close]) ? -1 : 0;
      if (level === 0) {
        break;
      }
    }
    if (word.test(text.slice(open + 1, close))) {
      found.push(call[1].replace(/\s+/g, ""));
    }
  }
  return found;
}

/** Whether every call taking a name hands it back ([`PASSES_ON`]). Inputs: text, name. */
export function passedOn(text, name) {
  const known = (called) => PASSES_ON.some((on) => called === on || called.endsWith(`::${on}`));
  return callsOn(text, name).every(known);
}

/** A closure's parameter and the start of its body: `(|s| ` or `(move |s: T| `. */
const CLOSURE = /^\(\s*(?:move\s+)?\|\s*(\w+)\s*(?::[^|]*)?\|\s*/;

/** A loop block's header, labelled or not. */
export const LOOP = /^\s*(?:'\w+\s*:\s*)?(?:for|while|loop)\b/;

/**
 * Whether a closure argument hands its input on: its body is the parameter or a chain on it,
 * a call taking it first, or a `match` whose every arm is one of those or `Ok`/`Some` of it.
 * Input: the masked call text from its `(`. Output: the answer.
 */
function passesOn(call) {
  const closure = CLOSURE.exec(call);
  if (closure === null) {
    return false;
  }
  const lead = new RegExp(
    `^\\s*(?:(?:Ok|Some)\\s*\\(\\s*${closure[1]}\\s*\\)|${closure[1]}\\b\\s*[.)?,]|` +
      `[\\w:]+\\s*\\(\\s*${closure[1]}\\b\\s*[,)])`,
  );
  const rest = call.slice(closure[0].length);
  if (!passedOn(rest, closure[1])) {
    return false;
  }
  const arms = /^match\b[^{]*\{/.exec(rest);
  if (arms === null) {
    return lead.test(rest);
  }
  let level = 1;
  let at = arms[0].length;
  for (; at < rest.length && level > 0; at += 1) {
    level += rest[at] === "{" ? 1 : rest[at] === "}" ? -1 : 0;
  }
  const values = rest.slice(arms[0].length, at - 1).split("=>").slice(1);
  return values.length > 0 && values.every((value) => lead.test(value));
}

/**
 * Whether masked text holds a step that can swap the value it is called on for another, at
 * its own chain level or an outer one: a closed call to one of [`SWAPPING`] that does not
 * hand its input on ([`passesOn`]). A step still open where the text ends holds the point
 * read, so it is not after it. Input: the text. Output: the answer.
 */
export function swaps(text) {
  let level = 0;
  for (let at = 0; at < text.length; at += 1) {
    const step = level <= 0 ? /^\.\s*(\w+)\s*\(/.exec(text.slice(at)) : null;
    if (step !== null && SWAPPING.has(step[1])) {
      const open = at + step[0].length - 1;
      let depth = 0;
      let close = open;
      for (; close < text.length; close += 1) {
        depth += "([{".includes(text[close]) ? 1 : ")]}".includes(text[close]) ? -1 : 0;
        if (depth === 0) {
          break;
        }
      }
      if (close < text.length && !passesOn(text.slice(open, close + 1))) {
        return true;
      }
    }
    level += "([{".includes(text[at]) ? 1 : ")]}".includes(text[at]) ? -1 : 0;
  }
  return false;
}

/**
 * The parts of a tuple literal: `(a, b)` split at its top-level commas, as offsets. Inputs:
 * the masked text and the span holding the literal, with its `?` or `;` tail. Output: the
 * parts as `{ from, to }`, or null when the span is no single tuple literal.
 */
export function tupleParts(text, from, to) {
  const span = text.slice(from, to);
  const start = span.search(/\S/);
  const end = span.replace(/[\s?;]*$/, "").length;
  if (start === -1 || span[start] !== "(" || span[end - 1] !== ")") {
    return null;
  }
  const parts = [];
  let level = 0;
  let part = from + start + 1;
  for (let at = from + start; at < from + end; at += 1) {
    const char = text[at];
    level += "([{".includes(char) ? 1 : ")]}".includes(char) ? -1 : 0;
    if (level === 0 && at < from + end - 1) {
      return null;
    }
    if (level === 1 && char === ",") {
      parts.push({ from: part, to: at });
      part = at + 1;
    }
  }
  parts.push({ from: part, to: from + end - 1 });
  return parts.filter((p) => text.slice(p.from, p.to).trim() !== "");
}

/**
 * The places of `ProjectSandbox` in what a function returns: under a `Result` or `Option`,
 * each tuple element that is one, or null when the value is the sandbox itself. Input: the
 * signature's text. Output: the element indexes, or null.
 */
export function sandboxPlaces(signature) {
  let type = signature.slice(signature.lastIndexOf("->") + 2).trim();
  const wrapped = /^(?:Result|Option)\s*<(.*)>$/s.exec(type);
  if (wrapped !== null) {
    let level = 0;
    let end = 0;
    for (; end < wrapped[1].length && !(level === 0 && wrapped[1][end] === ","); end += 1) {
      level += "(<".includes(wrapped[1][end]) ? 1 : ")>".includes(wrapped[1][end]) ? -1 : 0;
    }
    type = wrapped[1].slice(0, end).trim();
  }
  if (!type.startsWith("(")) {
    return null;
  }
  const kinds = [];
  let level = 0;
  let part = "";
  for (const char of type.slice(1, -1)) {
    level += "(<".includes(char) ? 1 : ")>".includes(char) ? -1 : 0;
    if (level === 0 && char === ",") {
      kinds.push(part.trim());
      part = "";
    } else {
      part += char;
    }
  }
  kinds.push(part.trim());
  return kinds.flatMap((kind, index) => (kind === "ProjectSandbox" ? [index] : []));
}
