import { button, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { SkillDetail } from "../../../../crates/sdk/ts/src/generated/packs.ts";

/** A skill's text exactly as written, not drawn as Markdown, which would hide a comment. A
 * tab becomes a space and what cannot be drawn is taken out. Input: the text. Output: it. */
export function written(value: string): string {
  return value.replace(/\r/gu, "").replace(/[^\P{Cc}\n]|\p{Cf}/gu, " ");
}

/** One skill as the owner reads it: its header lines, one part of its text and its files.
 * Inputs: the skill's detail and whether an earlier part was read. Output: the card. */
export function reading(skill: SkillDetail, later: boolean): Tree {
  return el(
    { kind: "card" },
    stack(
      heading(written(skill.name)),
      ...skill.header.map((line) => text(written(line), "muted")),
      text("Of these lines, agents get the name, the description and disable-model-invocation. The others are not used.", "muted"),
      text(written(skill.text)),
      row(
        ...(later ? [button("From the start", "more:0", [], { look: "quiet" })] : []),
        ...(skill.next === null ? [] : [button("Read more", `more:${skill.next}`)]),
        button("Close", "close", [], { look: "quiet" }),
      ),
      heading("Files"),
      ...skill.files.map((file) => text(`${written(file.path)} (${file.bytes} bytes)`, "muted")),
    ),
  );
}
