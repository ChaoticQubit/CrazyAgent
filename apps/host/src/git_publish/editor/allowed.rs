//! The addresses the owner lets a project reach. Each yes is a file of its own in the host's
//! folder, which no agent and no editor can write.

use std::fs::{self, File};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use super::super::files;
use super::address::Address;
use super::mirror::Signed;
use crate::editor::git_shim::{Question, Reach, Sending};
use crate::editor::private;

/// The folder under the state root that holds the answers.
pub(crate) const ALLOWED: &str = "editor-remotes-allowed";

const NOT_ALLOWED: &str = "This project was not allowed to reach its remote, so nothing was \
     fetched. Fetch again and confirm it in CrazyAgent.";
const DECLINED: &str = "The push was not confirmed in CrazyAgent, so nothing was sent.";

/// The owner's yes to one address for one project, which is there or not.
pub(crate) struct Allowed {
    folder: PathBuf,
    /// The digest of the project's folder and the address as git is given it, which is the
    /// file's name and all it holds.
    digest: String,
}

impl Allowed {
    /// Inputs: the state root, the project's folder and the address.
    pub(crate) fn of(state: &Path, project: &Path, address: &Address) -> Self {
        let mut hash = Sha256::new();
        hash.update(project.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(address.given().as_bytes());
        let digest = hash.finalize();
        Self {
            folder: state.join(ALLOWED),
            digest: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
        }
    }

    /// Whether the owner said yes: a file of the owner's alone, by one name, that says so.
    pub(crate) fn holds(&self) -> bool {
        let Some(mut file) = files::plain_file(&self.folder.join(&self.digest)) else {
            return false;
        };
        let own = file.metadata().is_ok_and(|about| {
            about.uid() == rustix::process::getuid().as_raw()
                && about.mode() & 0o777 == 0o600
                && about.nlink() == 1
                && about.len() == self.digest.len() as u64
        });
        let mut text = String::new();
        own && file.read_to_string(&mut text).is_ok() && text == self.digest
    }

    /// Remembers the owner's yes. One that cannot be kept is asked for again.
    pub(crate) fn keep(&self) -> std::io::Result<()> {
        private(&self.folder)?;
        let new = self.folder.join(format!("{}.new", self.digest));
        let _last_one = fs::remove_file(&new);
        let mut file = File::options();
        let mut file = file.write(true).create_new(true).mode(0o600).open(&new)?;
        file.write_all(self.digest.as_bytes())?;
        file.sync_all()?;
        fs::rename(&new, self.folder.join(&self.digest))
    }
}

/// Has the owner say yes to an address before anything is sent to it, once for a project and an
/// address. Inputs: the git that signs in, the project's folder, the address, the push that
/// waits, none for a fetch, and what asks. Output: whether the owner was asked now, or the
/// sentence for a no or for a sign-in that is not used there, before the owner is asked.
pub(super) fn may_reach(
    signed: &Signed<'_>,
    project: &Path,
    address: &Address,
    push: Option<Sending>,
    asked: &Reach<'_>,
) -> Result<bool, String> {
    signed.sign_in.fits(address)?;
    let allowed = Allowed::of(&signed.state, project, address);
    if allowed.holds() {
        return Ok(false);
    }
    let no = if push.is_some() {
        DECLINED
    } else {
        NOT_ALLOWED
    };
    if !(asked.confirm)(question(project, address, push)) {
        return Err(no.to_owned());
    }
    if let Err(error) = allowed.keep() {
        eprintln!("editor_remote_yes_unkept {:?}", error.kind());
    }
    signed.asked();
    signed.goes_on()?;
    Ok(true)
}

/// What the owner is asked. Inputs: the project's folder, the address and the push that waits.
pub(super) fn question(project: &Path, address: &Address, push: Option<Sending>) -> Question {
    let name = project.file_name().unwrap_or(project.as_os_str());
    Question {
        project: name.to_string_lossy().into_owned(),
        server: address.server().to_owned(),
        address: address.shown(),
        push,
    }
}

/// Asks about a push to an address that is allowed. Output: nothing after a yes, else the
/// sentence that says nothing was sent.
pub(super) fn confirmed(
    signed: &Signed<'_>,
    question: Question,
    asked: &Reach<'_>,
) -> Result<(), String> {
    if !(asked.confirm)(question) {
        return Err(DECLINED.to_owned());
    }
    signed.asked();
    signed.goes_on()
}
