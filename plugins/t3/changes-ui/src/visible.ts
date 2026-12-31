const HIDDEN = /[\p{Cc}\p{Cf}\p{Cs}]/gu;

/** Agent text made safe to draw: a tab becomes spaces and any hidden character a mark the
 * owner can see. */
export const visible = (value: string): string => value.replaceAll("\t", "    ").replace(HIDDEN, "�");
