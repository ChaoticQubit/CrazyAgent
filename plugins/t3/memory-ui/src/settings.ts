import { el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { MemorySettings } from "../../../../crates/sdk/ts/src/generated/memory.ts";

const INPUTS = ["ask_first", "this_project_only"];

function chooser(id: string, label: string, on: boolean, words: readonly [string, string]): Tree {
  const choices = [{ value: "on", label: words[0] }, { value: "off", label: words[1] }];
  return el({ kind: "segmented", id, label, choices, selected: on ? 0 : 1, change: { id: `keep:${id}`, inputs: INPUTS } });
}

/** The choices a page sends back. Input: the form's inputs. Output: them, each the careful
 * one unless its input says otherwise. */
export function chosen(inputs: Readonly<Record<string, string>>): MemorySettings {
  return { ask_first: inputs["ask_first"] !== "off", this_project_only: inputs["this_project_only"] !== "off" };
}

/** The card of how agents' notes are kept. Input: the choices. Output: its tree. */
export function settingsCard(kept: MemorySettings): Tree {
  const unseen = kept.this_project_only
    ? "A note an agent saves reaches later agents of its project before you read it."
    : "A note an agent saves can reach later agents of every project before you read it.";
  return el(
    { kind: "card" },
    stack(
      heading("Notes from your agents"),
      chooser("ask_first", "When an agent suggests a note", kept.ask_first, ["Ask me first", "Save directly"]),
      chooser("this_project_only", "Where its note can go", kept.this_project_only, ["This project only", "Agent chooses"]),
      ...(kept.ask_first ? [] : [text(unseen, "warning")]),
    ),
  );
}
