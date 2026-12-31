use std::collections::BTreeSet;

use kernel_storage::folder::folders_of;

use super::super::Git;
use super::names;

impl Git<'_> {
    /// The folders in which a look took files as any others, or had taken them before it: those with
    /// something in the index as the look began or as it is now. Input: the bytes an object id takes.
    /// Output: them, sorted, or none without a look or for an index that cannot be read.
    pub(crate) fn staged_folders(&self, id: usize) -> Option<BTreeSet<Vec<u8>>> {
        let look = self.look.borrow();
        let look = look.as_ref()?;
        let mut folders = BTreeSet::new();
        for parts in [&look.own, &look.parts] {
            for name in names::listed(parts, id)? {
                for folder in folders_of(&name.path) {
                    if !folders.contains(folder) {
                        folders.insert(folder.to_vec());
                    }
                }
            }
        }
        Some(folders)
    }
}
