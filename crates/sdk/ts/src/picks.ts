export const ELSEWHERE = "This changed elsewhere, so your pick wasn't saved. What's saved now is shown.";

export const UNWRITTEN = "Your pick wasn't saved because CrazyAgent couldn't write it.";

/** What one page's choices saved, so a pick made before the page drew again can tell the page's
 * own save from a change made elsewhere. `drawn` takes the stored value a draw read, `older`
 * says whether the value a pick was made on is no longer the stored one, `wrote` takes a save. */
export function picks() {
  const saved = new Map<string, string>();
  return {
    drawn(key: string, stored: string): void {
      if (saved.get(key) !== stored) saved.delete(key);
    },
    older(key: string, seen: string | undefined, stored: string): boolean {
      return seen !== stored && saved.get(key) !== stored;
    },
    wrote(key: string, value: string): void {
      saved.set(key, value);
    },
  };
}
