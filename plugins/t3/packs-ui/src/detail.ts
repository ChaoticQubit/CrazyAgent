import { button, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { SkillDetail } from "../../../../crates/sdk/ts/src/generated/packs.ts";

/** A skill's text exactly as written, not drawn as Markdown, which would hide a comment. A
 * tab becomes a space and what cannot be drawn is taken out. Input: the text. Output: it. */
function written(value: string): string {
  return value.replace(/\r/gu, "").replace(/[^\P{Cc}\n]|\p{Cf}/gu, " ");
}

/** One skill as the owner reads it: its header lines, one part of its text and its files.
 * Inputs: the skill's detail and whether an earlier part was read. Output: the card. */
export function reading(skill: SkillDetail, later: boolean): Tree {
  const files = skill.files.map((file) => `${written(file.path)} (${file.bytes} bytes)`).join("\n");
  return el(
    { kind: "card" },
    stack(
      heading(written(skill.name)),
      text(written(skill.header.join("\n")).slice(0, 2000), "muted"),
      text(written(skill.text)),
      row(
        ...(later ? [button("From the start", "more:0", [], { look: "quiet" })] : []),
        ...(skill.next === null ? [] : [button("Read more", `more:${skill.next}`)]),
        button("Close", "close", [], { look: "quiet" }),
      ),
      heading("Files"),
      text(files.slice(0, 2000), "muted"),
    ),
  );
}
