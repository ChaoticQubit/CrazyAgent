/** What passed between the app and its page. Input: the kept bytes. Output: each message's way,
 * kind, name and bytes, a last one cut short left out. */
export function parted(bytes) {
  const found = [];
  let at = 0;
  for (;;) {
    const end = bytes.indexOf(0x0a, at);
    if (end < 0) return found;
    const [way, kind, length, name] = bytes.subarray(at, end).toString("utf8").split(" ");
    const from = end + 1;
    if (from + Number(length) >= bytes.length) return found;
    found.push({ way, kind, name, body: bytes.subarray(from, from + Number(length)) });
    at = from + Number(length) + 1;
  }
}

/** Every way a word may be written in a message: as it is, as bytes in tens or in sixteens, and in
 * base64 wherever in the text it begins. Input: the word. Output: the writings. */
export function forms(word) {
  const bytes = Buffer.from(word);
  const based = [0, 1, 2].map((before) => Buffer.concat([Buffer.alloc(before), bytes]).toString("base64")
    .slice(Math.ceil((before * 8) / 6), Math.floor(((before + bytes.length) * 8) / 6)));
  const hex = bytes.toString("hex");
  return [word, [...bytes].join(","), [...bytes].join(", "), hex, hex.toUpperCase(), ...based, ...based.map((each) => each.replaceAll("+", "-").replaceAll("/", "_"))];
}

/** The messages that hold a word in any form. Inputs: the messages and the word. Output: their
 * ways, kinds and names. */
export function holding(messages, word) {
  const wanted = [...new Set(forms(word))].map((each) => Buffer.from(each));
  return messages.filter(({ body }) => wanted.some((each) => body.includes(each))).map(({ way, kind, name }) => `${way} ${kind} ${name}`);
}
