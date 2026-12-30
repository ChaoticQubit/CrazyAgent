import { actionable, button, clean, el, heading, icon, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Skill } from "../../../../crates/sdk/ts/src/generated/packs.ts";

function toggle(skill: Skill, here: string | null): Tree {
  const own = here !== null && skill.project === here;
  if (here !== null && !own && !skill.on) return text("Turned off for every project in Settings.", "muted");
  const on = here === null ? skill.on : skill.on_here && (!own || skill.on);
  const label = here !== null ? "On in this project" : skill.project === null ? "On for every project" : "On";
  return el({
    kind: "switch", id: `on.${skill.name}`, label, on,
    change: { id: `toggle:${skill.name}`, inputs: [`on.${skill.name}`] },
  });
}

/** One skill's card: what it is for, whether agents get it, and what the owner can do with
 * it. A skill for every project is removed in Settings only. Inputs: the skill, the project
 * looked at, none in Settings, and the name of the skill's project when known. Output: the
 * card. */
export function card(skill: Skill, here: string | null, name?: string): Tree {
  if (!actionable(skill.name)) return text("A skill with an unreadable name is stored.", "warning");
  const off = !skill.on || (here !== null && !skill.on_here);
  const place = skill.project === null ? "Every project" : here === null ? name ?? "One project" : "This project";
  const owned = here === null || skill.project === here;
  return el(
    { kind: "card" },
    stack(
      row(
        icon("plug"),
        heading(skill.name),
        el({ kind: "status_chip", text: off ? "Turned off" : "On", tone: off ? "muted" : "success" }),
      ),
      text(clean(skill.description)),
      el({ kind: "kv", rows: [{ key: "For", value: clean(place), tone: "normal" }] }),
      row(
        toggle(skill, here),
        button("Read", `read:${skill.name}`, [], { look: "quiet" }),
        ...(owned ? [button("Remove", `remove:${skill.name}`, [], { look: "quiet" })] : []),
      ),
    ),
  );
}
