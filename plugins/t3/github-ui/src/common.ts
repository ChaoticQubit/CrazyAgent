import type { Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { clean, el, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tone } from "../../../../crates/sdk/ts/src/ui.ts";

const UNKNOWN = "Publishing didn't work. Try again.";
const PUSH_AGAIN = "Press Try again to send it.";

/** What each code of publishing means and what to do next. */
const SENTENCES: { readonly [code: string]: string } = {
  github_not_signed_in: "You're not signed in to GitHub. Sign in on the GitHub settings page.",
  curl_missing: "CrazyAgent needs curl and this computer doesn't have it, so install curl and try again.",
  github_unreachable: "Couldn't reach GitHub. Check your connection and try again.",
  github_rate_limited: "GitHub is limiting requests from your account. Wait a few minutes and try again.",
  github_token_refused: "GitHub no longer accepts your sign-in. Sign out and sign in again on the GitHub settings page.",
  github_access_refused: "GitHub refused access. If it is an organization, allow this sign-in for it on GitHub, then try again.",
  github_reply_invalid: "GitHub's answer couldn't be read. Try again in a few minutes.",
  github_not_granted: "GitHub isn't allowed to do that. Turn the GitHub plugin on and try again.",
  github_job_stale: "A newer request replaced that one. Press it again.",
  github_job_invalid: "The app couldn't run that request. Press it again.",
  github_input_too_large: "Something here is longer than GitHub takes. Shorten it and try again.",
  github_git_missing: "Git wasn't found on this computer. Install it, then try again.",
  github_git_replaceable:
    "Someone else who uses this computer could replace the git that was found, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  github_git_second_name:
    "The git that was found has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. Uninstall this Git. Then install Git for all users: right-click its installer and choose \"Run as administrator\", which needs an administrator once. Then try again.",
  github_orgs_refused: "GitHub did not list your organizations. Allow this sign-in for them on GitHub, then reopen this form.",
  github_orgs_cut: "Only the first organizations are listed.",
  github_scope_missing_read_org: "This sign-in can't see your organizations. Sign in again to publish under one.",
  github_repo_name_invalid: "Use only letters, digits, dots, dashes and underscores in the name.",
  github_repo_name_unsupported: "That name isn't supported. Choose another one.",
  github_repo_name_taken: "A repository with that name is already there. Choose another name.",
  github_repo_maybe_ours: "A repository with that name is there, and this publish may have made it. Check on GitHub.",
  github_repo_description_invalid: "The description is too long or has characters GitHub can't take.",
  github_repo_create_refused: "GitHub refused to create the repository. Check that you may create one under that account.",
  github_repo_not_found: "GitHub no longer shows that repository to your account.",
  github_repo_changed: "Another repository now has that name on GitHub, so nothing was sent to it.",
  github_repo_visibility_mismatch: "GitHub made the repository with another visibility, so nothing was sent to it. Fix or delete it on GitHub.",
  github_publish_approval_differs: "The project or the plan changed since it was shown. Read it again, then press Publish.",
  github_publish_busy: "Too many projects are waiting to publish. Try again shortly.",
  github_publish_running: "This publish is still working. Wait for it to finish.",
  github_publish_stopped: "Publishing stopped before this step finished.",
  github_publish_step_invalid: "That step has passed. The card shows where the publish is now.",
  github_publish_not_started: "There is no publish for this project any more.",
  github_publish_in_progress: "An earlier publish may already have made its repository. Finish or discard it first.",
  github_publish_other_account: "You're signed in to GitHub as someone else now. Sign in with the account that started this.",
  github_publish_project_invalid: "This project can't be published.",
  github_publish_project_missing: "The project's folder can't be found.",
  github_publish_private_folder: "A private folder of the app is in the way. Move it out of the project, then check again.",
  github_publish_unsupported: "Publishing isn't available on this computer yet.",
  github_publish_unsupported_repository: "This project's git setup isn't one that can be published yet.",
  github_publish_not_plain_repo: "This project's git folder is linked or unusual, so it can't be published safely.",
  github_publish_shallow_clone: "This project has only part of its history. Fetch the rest, then check again.",
  github_publish_nested_repository: "A folder inside this project is its own git repository. Leave it out or remove its .git, then check again.",
  github_publish_detached: "The project isn't on a branch. Switch to a branch, then check again.",
  github_publish_head_moved: "The project changed since it was shown, so nothing was sent. Check again.",
  github_publish_files_not_seen: "Not every file could be read before you approved. Look at the list again, then approve.",
  github_publish_older_private_files: "Older commits hold files of this app's own that weren't shown. Check again.",
  github_publish_secret_found: "These files look like they hold secrets, so nothing was published.",
  github_publish_secret_in_history: "The secret is already in a commit. Remove it from the history, then check again.",
  github_publish_exclude_invalid: "That file can't be left out this way. Add your own line and check again.",
  github_publish_ignore_invalid: "The lines have characters git can't take. Fix them and try again.",
  github_publish_ignore_file_invalid: "An ignore file in the project can't be read. Fix it, then check again.",
  github_publish_gitignore_invalid: "The project's .gitignore can't be read or is too large. Fix it, then check again.",
  github_publish_file_invalid: "A file the publish needs to write is a link or a folder. Fix it, then check again.",
  github_publish_file_changed: "A file changed while it was being read. Try again.",
  github_publish_unreadable_file: "A file in the project can't be read. Fix its permissions or leave it out, then check again.",
  github_publish_path_invalid: "A file name in the project can't be published. Rename it or leave it out.",
  github_publish_identity_invalid: "The GitHub account's name can't be used for a commit. Sign in again.",
  github_publish_index_locked: "Another git command is running in the project. Try again when it has finished.",
  github_publish_disk_cannot_lock: "This project is on a disk that has no safe way to lock Git's files, so nothing was changed. Move the project to the disk of this computer, then try again.",
  github_publish_config_locked: "The project's git settings are in use. Try again in a moment.",
  github_publish_sandbox_refused: "This computer refused to run git safely, so nothing was done.",
  github_publish_timed_out: "This took too long and was stopped. Try again.",
  github_publish_too_large: "The project is too large to publish from here. Leave large folders out.",
  github_publish_failed: "Git couldn't finish this step. Try again.",
  github_publish_workflow_scope: "This sign-in may not add GitHub Actions workflows. Sign in again with a token that may.",
  github_publish_origin_kept: "The project already had a remote, so it was left as it is.",
  github_publish_origin_invalid: "The repository's address couldn't be saved in the project.",
  github_publish_left_empty: "You discarded the publish. The empty repository is still on GitHub.",
  github_publish_left_maybe: "You discarded the publish. A repository may still be on GitHub.",
  github_publish_left_pushed: "You discarded the publish after your files were sent. They are on GitHub.",
  github_publish_left_maybe_pushed: "You discarded the publish. Your files may already be on GitHub.",
  github_rules_busy: "The rules are still being changed. Wait a moment, then try again.",
  github_rules_not_published: "Publish this project from its Overview first.",
  github_rule_is_a_file: "That rule is a file written when the project is published.",
  github_rule_unknown: "That rule isn't one the app knows.",
  github_push_failed: `GitHub didn't take the push. ${PUSH_AGAIN}`,
  github_push_stopped: `The push stopped before it finished. ${PUSH_AGAIN}`,
  github_push_timed_out: `The push took too long and was stopped. ${PUSH_AGAIN}`,
  github_push_unsupported: "Pushing isn't available on this computer yet.",
  github_push_commit_invalid: "The commit to send can't be used. Discard and start again.",
  github_push_commit_not_kept: "The checked commit is no longer kept. The project is being looked at again.",
};

const WORDS = /(?<=\.) /u;

export const codeOf = (refusal: Refusal): string => ("code" in refusal ? refusal.code : refusal.kind);
export const sentence = (code: string): string => (Object.hasOwn(SENTENCES, code) ? SENTENCES[code] as string : UNKNOWN);
export const notice = (words: string, tone: Tone = "danger"): Tree => el({ kind: "notice", text: words, tone });
/** Long text cut at its sentences, so that none is cut short when drawn. */
export const prose = (words: string, tone: Tone = "normal"): readonly Tree[] =>
  words.split(WORDS).map((part) => text(clean(part), tone));

/** The words of each standard branch rule. */
export const RULE_LABELS: { readonly [rule: string]: string } = {
  squash_only: "Squash merge only",
  delete_head_branches: "Delete branches after merge",
  issues_on: "Issues on",
  wiki_off: "Wiki off",
  projects_off: "Projects off",
  auto_merge_off: "Auto-merge off",
  pull_request: "Changes go through pull requests",
  conversation_resolution: "Resolve conversations before merging",
  no_force_push: "No force pushes to main",
  no_deletion: "Main can't be deleted",
  linear_history: "Linear history",
  required_checks: "Required checks pass before merging",
  signed_commits: "Signed commits",
  tag_protection: "Release tags protected",
  dependabot_alerts: "Dependabot alerts",
  dependabot_security_updates: "Dependabot security updates",
  secret_scanning: "Secret scanning",
  push_protection: "Push protection for secrets",
  private_vulnerability_reporting: "Private vulnerability reporting",
  actions_verified_only: "Actions from GitHub and verified creators only",
  actions_read_only_token: "Read-only token for Actions",
  actions_outside_pr_approval: "Approval for outside contributors' workflows",
  codeql_default_setup: "CodeQL code scanning",
  dependabot_version_updates: "Dependabot version updates",
  security_policy: "Security policy (SECURITY.md)",
};

export const ruleLabel = (rule: string): string => (Object.hasOwn(RULE_LABELS, rule) ? RULE_LABELS[rule] as string : clean(rule));
