use kernel_processes::update::{Channel, write_channel};
use sdk::Refusal;
use sdk::generated::update;
use std::path::Path;

#[cfg(test)]
mod tests;

/// The `update.*` provider: the channel saved in the host's state root.
pub struct UpdateCaps<'a> {
    state_root: &'a Path,
}

impl<'a> UpdateCaps<'a> {
    /// The provider over a state root. Input: the folder. Output: the provider.
    pub fn new(state_root: &'a Path) -> Self {
        Self { state_root }
    }
}

impl update::Provide for UpdateCaps<'_> {
    fn set_channel(&self, _: &'static str, channel: update::UpdateChannel) -> Result<(), Refusal> {
        let channel = match channel {
            update::UpdateChannel::Stable => Channel::Stable,
            update::UpdateChannel::Dev => Channel::Dev,
        };
        write_channel(self.state_root, channel).map_err(|error| Refusal::Failed {
            code: error.code.to_owned(),
        })
    }
}
