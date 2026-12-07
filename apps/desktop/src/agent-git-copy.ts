/** What the window says when agent git cannot run on this computer, one sentence per code, the
 * same on every page. Input: none. Output: the sentence for each code. */
export const AGENT_GIT_COPY: Record<string, string> = {
  agent_git_needs_tools: "Agent git needs the Command Line Tools: run xcode-select --install.",
  exec_git_unavailable_windows: "Agent git isn't available on Windows in this version.",
};
