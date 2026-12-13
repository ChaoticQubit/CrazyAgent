import { isMac } from "./ui/keys";

const PERMISSION_DENIED_MAC = "macOS didn't let CrazyAgent read or move this folder. Allow CrazyAgent in System Settings > Privacy & Security > Files and Folders, check the folder's permissions, then try again. Nothing was removed.";
const PERMISSION_DENIED_ELSEWHERE = "CrazyAgent couldn't read or move this folder: its permissions don't allow it. Check the folder's owner and permissions, then try again. Nothing was removed.";

/** The plain sentence for `home_permission_denied`: macOS privacy settings on macOS, the
 * folder's own permissions on Windows and Linux. Input: whether this is macOS, by default the
 * window's. Output: the sentence. */
export function permissionRefusal(mac: boolean = isMac()): string {
  return mac ? PERMISSION_DENIED_MAC : PERMISSION_DENIED_ELSEWHERE;
}

/** The plain sentences for a projects folder the owner picked and the engine refused: a
 * nested choice, a link, another user's folder, one in scope, an expired or full pick, or another
 * drive on Windows. Input: none. Output: the sentence for each code. */
export const HOME_PICK_COPY: Record<string, string> = {
  home_move_nested: "Choose a projects folder that isn't inside the current one.",
  fs_link: "The folder you picked is a link to another place, so nothing was moved. Pick the real folder instead.",
  fs_owner: "The folder you picked belongs to another user on this computer, so nothing was moved. Pick a folder you own.",
  fs_scope: "The folder you picked is inside your projects folder or CrazyAgent's own data, or holds your projects folder, so nothing was moved. Pick a folder outside them.",
  fs_pick_refused: "That folder choice has expired, so nothing was moved. Pick the folder again.",
  fs_picks_full: "CrazyAgent is handling too many folder choices right now, so nothing was moved. Wait a moment, then try again.",
  home_move_other_drive: "Moving the projects home to another drive is not available on Windows yet.",
};

/** The plain sentences for a copy Windows refused: a name it can't keep, a link or junction,
 * a file still only in the cloud, hidden data a copy would lose, or an encrypted file. Input:
 * none. Output: the sentence for each code. */
export const WINDOWS_COPY_COPY: Record<string, string> = {
  home_copy_name_refused: "A file or folder in it has a name Windows can't keep, such as one ending in a dot or a space, or a reserved name like CON. Rename it, then try again. The original is untouched.",
  home_copy_link_point: "The folder holds a link or junction to another place, which can't be copied. Remove it or use the folder where it is. The original is untouched.",
  home_cloud_not_downloaded: "Some files are still only in the cloud, so the folder wasn't added. Nothing was removed. Download them and try again.",
  home_copy_named_stream: "A file or folder in it holds extra hidden data that a copy would lose. Use the folder where it is, or remove that data and try again. The original is untouched.",
  home_copy_encrypted: "The folder holds an encrypted file, which can't be copied. Decrypt it or use the folder where it is. The original is untouched.",
};
