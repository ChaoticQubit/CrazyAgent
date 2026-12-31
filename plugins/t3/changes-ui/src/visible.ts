const BLANK = String.fromCodePoint(0x3164, 0x2800, 0x34f);
const HIDDEN = new RegExp(`[\\p{Cc}\\p{Cf}\\p{Cs}\\p{Zl}\\p{Zp}${BLANK}]`, "gu");

/** Agent text made safe to draw: a tab becomes spaces and any hidden or blank character a mark the
 * owner can see. */
export const visible = (value: string): string => value.replaceAll("\t", "    ").replace(HIDDEN, "�");
