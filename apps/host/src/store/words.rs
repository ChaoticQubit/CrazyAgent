use super::{DAMAGED, HELD, LINKED, NEWER, OPEN, SCHEMA, UNKNOWN, UPGRADE, WAL, copy::COPY};
use std::path::Path;

/// What the owner is told of a store the host could not start on: what happened, that the
/// store is as it was, and what to do. Inputs: the code of the refusal and the state root.
/// Output: one line, none for a code that is not the store's.
pub(crate) fn words(code: &str, state_root: &Path) -> Option<String> {
    let folder = state_root.display().to_string();
    let folder = folder.replace(char::is_control, "?");
    Some(match code {
        NEWER => {
            "A newer version of CrazyAgent has used your data since, and this older one cannot \
                  read it. Nothing was changed. Install the newest CrazyAgent and open it again."
                .to_owned()
        }
        UNKNOWN => format!(
            "CrazyAgent does not recognize the data file engine.db in {folder}, so it left it as \
             it is. If you put another file there, put the old one back and try again."
        ),
        DAMAGED => format!(
            "The data file engine.db in {folder} is damaged, so CrazyAgent left it as it is. \
             Copies made before earlier updates, if there were any, are in the folder backups \
             there."
        ),
        HELD => format!(
            "Another program is using the data file engine.db in {folder}. Nothing was changed. \
             Close that program and try again."
        ),
        LINKED => format!(
            "The data file engine.db in {folder} is a link to another place, which CrazyAgent \
             does not follow. Nothing was changed. Put the file itself there and try again."
        ),
        COPY => format!(
            "CrazyAgent has to update your data and could not make a safety copy first, so it \
             changed nothing. Free some disk space, check that you can write to {folder}, and \
             try again."
        ),
        UPGRADE => format!(
            "CrazyAgent could not update your data and left it as it was. Free some disk space, \
             check that you can write to {folder}, and try again."
        ),
        OPEN | WAL | SCHEMA => format!(
            "CrazyAgent could not open its data file engine.db in {folder}. Check that the disk \
             has room and that you can write there, and try again."
        ),
        _ => return None,
    })
}
