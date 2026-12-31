const HIDDEN = /[\p{Cc}\p{Cf}\p{Cs}\u2028\u2029\u3164\u2800\u034f]/gu;

/** Agent text made safe to draw: a tab becomes spaces and any hidden or blank character a mark the
 * owner can see. */
export const visible = (value: string): string => value.replaceAll("\t", "    ").replace(HIDDEN, "�");
