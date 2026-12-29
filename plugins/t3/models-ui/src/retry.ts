import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { providerRetry, setProviderRetry } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { el, heading } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { form, hint, picker, why } from "./common.ts";

const CHOICES = [
  { value: "stop_at_once", label: "Stop at once", summary: "Runs fail with the provider's error instead of retrying, where the harness allows it." },
  { value: "retry_briefly", label: "Retry briefly", summary: "Harnesses keep their own retries, but none waits for the network without end." },
  { value: "harness_default", label: "Harness default", summary: "CrazyAgent sets nothing, so each harness does what it does on its own." },
];

let picked: string | null = null;

/** Keeps the choice the owner picked but has not saved, so its line is the one shown. Input:
 * the picked value. */
export function pickRetry(value: string): void {
  if (CHOICES.some((choice) => choice.value === value)) picked = value;
}

/** What harnesses do when a provider cannot be reached: the choices, the line of the picked one
 * and Save. Input: the host. Output: the section. */
export async function retrySection(host: Host): Promise<Tree> {
  const read = await providerRetry(host);
  if (!read.ok) return el({ kind: "load_error", text: "Couldn't load the setting for model providers that can't be reached." });
  const value = picked ?? read.value;
  return el(
    { kind: "card", action: null },
    heading("When a model provider can't be reached"),
    form("form-retry", "Save changes", "retry-save", ["provider-retry"],
      picker("segmented", "provider-retry", "What harnesses do", CHOICES, value, "retry-pick"),
      hint(CHOICES.find((choice) => choice.value === value)?.summary ?? "")),
    hint("New runs take the choice; runs already going keep theirs."),
  );
}

export async function saveRetry(host: Host, choice: string): Promise<{ readonly ok: boolean; readonly words: string }> {
  const saved = await setProviderRetry(host, choice);
  if (saved.ok) picked = null;
  return saved.ok ? { ok: true, words: "Model provider setting saved." } : { ok: false, words: why(saved.refusal) };
}
