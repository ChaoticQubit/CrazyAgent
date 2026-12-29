/** Decodes UTF-8 bytes with each maximal invalid subpart as one U+FFFD and a leading byte
 * order mark kept, the same as the Rust `String::from_utf8_lossy`; plugin hosts need not have
 * a TextDecoder. Input: the bytes. Output: the text. */
export function lossyUtf8(bytes            )         {
  const out           = [];
  let at = 0;
  while (at < bytes.length) {
    const first = bytes[at];
    if (first < 0x80) {
      out.push(String.fromCharCode(first));
      at += 1;
      continue;
    }
    let need = 0;
    let point = 0;
    let lower = 0x80;
    let upper = 0xbf;
    if (first >= 0xc2 && first <= 0xdf) {
      need = 1;
      point = first & 0x1f;
    } else if (first >= 0xe0 && first <= 0xef) {
      need = 2;
      point = first & 0x0f;
      if (first === 0xe0) lower = 0xa0;
      if (first === 0xed) upper = 0x9f;
    } else if (first >= 0xf0 && first <= 0xf4) {
      need = 3;
      point = first & 0x07;
      if (first === 0xf0) lower = 0x90;
      if (first === 0xf4) upper = 0x8f;
    }
    let next = at + 1;
    let taken = 0;
    while (taken < need && next < bytes.length && bytes[next] >= lower && bytes[next] <= upper) {
      point = (point << 6) | (bytes[next] & 0x3f);
      lower = 0x80;
      upper = 0xbf;
      next += 1;
      taken += 1;
    }
    out.push(need > 0 && taken === need ? String.fromCodePoint(point) : "\ufffd");
    at = next;
  }
  return out.join("");
}
