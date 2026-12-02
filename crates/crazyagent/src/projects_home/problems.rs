/// Turns a projects home refusal code into the sentence shown to the owner.
/// Input: an engine rejection code. Output: the plain sentence, or None for
/// codes that are not about the projects home.
pub fn plain_problem(code: &str) -> Option<&'static str> {
    Some(match code {
        "projects_home_path_invalid" | "home_source_invalid" | "folder_size_path_invalid" => {
            "Pick a folder from the file browser."
        }
        "projects_home_missing" => "That folder does not exist.",
        "projects_home_not_folder" => "Pick a folder, not a file or a link.",
        "projects_home_unsafe" => {
            "Pick a separate folder for your projects, not your home folder or a system folder."
        }
        "projects_home_unset" => "Choose a projects home first.",
        "home_folder_name_invalid" => {
            "Give the project a name with letters or digits, and no folder by that name."
        }
        "home_trash_invalid" | "home_trash_missing" => "That folder is no longer there.",
        "home_trash_not_folder" => "Pick a folder, not a file or a link.",
        "home_trash_outside" => {
            "Only folders directly in your projects folder can be deleted here."
        }
        "home_trash_still_set_up" => "Remove the project from CrazyAgent first.",
        "home_trash_failed" => "The folder could not be moved to the Trash. Nothing was deleted.",
        "delete_outside_home" => {
            "Only a project whose folders are all inside your projects folder can be deleted here. Remove it from the dashboard instead."
        }
        "delete_name_mismatch" => "Type the project's name exactly as shown to delete it.",
        "delete_shared_folder" => {
            "Another project uses one of its folders, so deleting it would delete that project's files too. Remove it from the dashboard instead."
        }
        "delete_research_running" => {
            "Its research is still queued or running. Cancel it or let it finish, then delete the project. Nothing was deleted."
        }
        "delete_in_progress" => {
            "This project is already being deleted. Wait for that to finish; nothing else was changed."
        }
        "projects_removed_full" => {
            "CrazyAgent keeps a record of up to 100,000 removed projects and that record is full, so no project can be removed. Nothing was removed or moved to the Trash."
        }
        "delete_not_recorded" => {
            "Nothing was deleted. CrazyAgent couldn't record the delete before starting it. Try again; if it keeps failing, restart CrazyAgent."
        }
        "delete_platform_unqualified" => {
            "Delete everything is only on macOS for now. Remove the project from the dashboard instead."
        }
        "delete_unavailable" => {
            "The engine could not check the project's agents. Nothing was deleted."
        }
        "delete_agents_running" => {
            "Its agents did not stop in time, so nothing was deleted. They stay stopped; try again."
        }
        "delete_trash_partial" => {
            "Some of its folders are in the Trash and the rest could not be moved. The project stays listed; try again."
        }
        "delete_cannot_stop" => {
            "It is moving its folders to the Trash, so it cannot stop now. Wait for it to finish on Home."
        }
        "project_delete_requires_transport" => {
            "This engine cannot delete projects. Remove it from the dashboard instead."
        }
        "home_new_project_failed" => "The project folder could not be created. Nothing was kept.",
        "home_new_project_interrupted" => {
            "Setting up the project stopped part way. Nothing was kept; set it up again from New Project."
        }
        "setup_cannot_stop" => {
            "The project is being saved, so it cannot stop now. Wait for it to finish on Home."
        }
        "home_source_missing" => "That folder is no longer there.",
        "home_source_not_folder" => "Pick a folder, not a file or a link.",
        "home_source_in_home" => "That folder is already in your projects folder.",
        "home_source_unsafe" => {
            "That folder holds your home folder or app data and cannot be added."
        }
        "home_source_hidden" | "home_source_name" => {
            "Rename the folder so it has a plain name first."
        }
        "home_destination_exists" => "Your projects folder already has a folder with that name.",
        "home_move_worktrees" => {
            "This folder has git worktrees linked to it, so moving it would break them. Use it where it is or copy it."
        }
        "home_move_project" => {
            "This folder holds or sits inside a project you already added. Use it where it is or copy it."
        }
        "home_copy_linked_checkout" => {
            "This folder is a git worktree or submodule of another repository, so a copy would still share that repository. Use it where it is, or copy the main repository folder."
        }
        "home_copy_special_file" => "The folder holds a device or pipe file that cannot be copied.",
        "home_copy_too_large" => "The folder has too many files or levels to copy.",
        "home_override_invalid" => {
            "That add asked to go past a check it cannot go past. Choose the folder again."
        }
        "home_copy_failed" | "home_move_failed" => {
            "The folder could not be added. Nothing was removed."
        }
        "home_copy_unverified" => "The copy didn't match the original, so the original was kept.",
        "home_copy_names_fold" => {
            "Two names in the folder differ only in case or accents, and your projects folder can't keep both. Rename one of them, then try again. The original is untouched."
        }
        "home_copy_entry_swapped" => {
            "Something replaced a file or folder in it while it was being copied, so the copy stopped. The original is untouched. Try again once nothing else is changing the folder."
        }
        "home_move_source_left" => {
            "The folder was added, but part of the original couldn't be removed. What's left there may be newer than the copy, so check it before you delete anything."
        }
        "home_icloud_not_downloaded" => {
            "Some files are still only in iCloud, so the folder was not added. Nothing was removed. Download them and try again."
        }
        "home_permission_denied" => super::intake::PERMISSION_DENIED,
        "icloud_download_busy" => {
            "Too many iCloud downloads are running at once. Wait for one to finish."
        }
        "icloud_folder_missing" => "That folder isn't there anymore.",
        "icloud_folder_unsafe" => "That folder can't be downloaded.",
        "icloud_folder_unreadable" => "Some files in this folder can't be read.",
        "icloud_path_invalid" => "Pick a folder from the file browser.",
        "icloud_outcome_unknown" | "icloud_owner_unavailable" => {
            "CrazyAgent couldn't confirm the iCloud download. Nothing was moved or copied. Try again."
        }
        "home_add_unverified" => {
            "The folder didn't arrive in your projects folder. Check it and try again."
        }
        "home_move_same" => "That is already your projects folder.",
        "home_move_nested" => "Pick a projects folder that is not inside the current one.",
        "home_move_too_many" => {
            "Your projects folder holds more than 512 folders, more than CrazyAgent moves at once. Move some out, then try again. Nothing was moved."
        }
        "fs_link" => {
            "The folder you picked is a link to another place, so nothing was moved. Pick the real folder instead."
        }
        "fs_owner" => {
            "The folder you picked belongs to another user on this computer, so nothing was moved. Pick a folder you own."
        }
        "fs_scope" => {
            "The folder you picked is inside your projects folder or CrazyAgent's own data, or holds your projects folder, so nothing was moved. Pick a folder outside them."
        }
        "fs_pick_refused" => {
            "That folder choice has expired, so nothing was moved. Pick the folder again."
        }
        "fs_picks_full" => {
            "CrazyAgent is handling too many folder choices right now, so nothing was moved. Wait a moment, then try again."
        }
        "home_move_other_drive" => {
            "Moving the projects home to another drive is not available on Windows yet."
        }
        "home_move_partial" => {
            "Some projects were moved and could not be moved back. Check both folders."
        }
        "home_move_in_progress" => {
            "Your projects folder is still being moved. Try again when it finishes."
        }
        "home_move_delete_in_progress" => {
            "A project in your projects folder is being deleted. Try again when it finishes. Nothing was moved."
        }
        "home_move_agent_work" => {
            "Agents still have work in projects in this folder, and moving it would cut them off from it. Land their changes and remove those agents first. An agent whose change you discarded can be removed 7 days later, when the change can no longer be restored. Nothing was moved."
        }
        "home_move_changes_restorable" => {
            "A change you discarded in a project in this folder can still be restored, and moving the folder would break that. You can move it 7 days after the discard, when the change can no longer be restored. Nothing was moved."
        }
        "home_move_research_running" => {
            "A research job is running in a project in this folder, and moving it would cut the job off. Wait for the job to finish or cancel it, then try again. Nothing was moved."
        }
        "move_project_already_home" => "This project is already in your projects folder.",
        "move_project_busy" => {
            "The project is still working: an agent, a research job, onboarding or a change being landed. Stop the team or let it finish, then try again. Nothing was moved."
        }
        "move_project_master_session" => {
            "The project's master has an open session with its own working copy. Close that session, then try again. Nothing was moved."
        }
        "move_project_copy_worktrees" => {
            "Some agents of this project work in git worktrees that a copy would leave behind. Choose Move instead. Nothing was copied."
        }
        "move_project_folder_link" => {
            "This project's folder is reached through a link. Add the real folder to CrazyAgent instead. Nothing was moved."
        }
        "move_project_in_progress" => {
            "A project is still being moved into your projects folder. Try again when it finishes."
        }
        "move_project_two_spellings" => {
            "Some of this project's saved records name its folder in two ways, and a move would overwrite one with the other. Nothing was moved."
        }
        "home_add_in_progress" => {
            "A folder is being added to your projects folder. Try again when it finishes."
        }
        "move_project_old_folder_left" => {
            "The project moved, but part of its old folder couldn't be deleted. What's left there may be newer than the copy, so check it before you delete anything."
        }
        "move_project_unavailable" => {
            "The engine could not check the project's agents. Nothing was moved."
        }
        "move_project_interrupted" => {
            "The move stopped part way. Check the project folder before trying again."
        }
        "projects_home_unreadable" => "Your projects folder cannot be read.",
        "folder_size_unsafe" => "That folder cannot be measured.",
        "folder_size_unreadable" => "Some files in that folder cannot be read.",
        "folder_size_timeout" | "folder_size_too_large" => "This folder is very large.",
        "owner_home_unknown" => "Your home folder could not be found.",
        _ => return None,
    })
}
