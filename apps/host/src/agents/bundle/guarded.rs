use kernel_sandbox::net::{SandboxNetwork, SandboxRemote};
use kernel_sandbox::ports::REMOTES_MAX;
use kernel_security::secret::SecretString;
use sdk::launch::{Runs, Server};

use super::keys::{Keyed, Under};
use super::{Entry, Servers};
use crate::agents::reach::Reach;
use crate::agents::relay::{Behind, ServerRelay};

/// The header a harness sends its token in.
const TOKEN_HEADER: &str = "Authorization";

impl Servers {
    /// Puts each given server reached by address with saved keys behind one relay of the
    /// host, which holds the keys: the harness is given the relay's address and a token for
    /// that server and run instead. Call it after [`Self::reached`], which judges the saved
    /// addresses. Input: the reach of a sandboxed run, none for Full access. Output: the
    /// servers left, a server the relay can't hold left out, and the relay, none when no
    /// server needs one.
    pub(in crate::agents) fn guarded(
        mut self,
        reach: Option<&mut Reach>,
    ) -> (Self, Option<ServerRelay>) {
        let mut behind = Vec::new();
        for server in std::mem::take(&mut self.guarded) {
            if !self.given.iter().any(|entry| entry.name == server.name) {
                continue;
            }
            let name = server.name.clone();
            match Behind::of(server) {
                Ok(server) => behind.push(server),
                Err(why) => self.leave_out(&name, why),
            }
        }
        if behind.is_empty() {
            return (self, None);
        }
        let names: Vec<String> = behind.iter().map(|one| one.name().to_owned()).collect();
        let full = |reach: &Reach| matches!(&reach.network, SandboxNetwork::Only(remotes) if remotes.len() >= REMOTES_MAX);
        let relay = match reach.as_deref().is_some_and(full) {
            true => Err("too many ports of this computer are open already"),
            false => ServerRelay::start(behind)
                .map_err(|_| "its keys can't be kept outside the agent on this computer now"),
        };
        let relay = match relay {
            Ok(relay) => relay,
            Err(why) => {
                names.iter().for_each(|name| self.leave_out(name, why));
                return (self, None);
            }
        };
        if let Some(reach) = reach {
            if let SandboxNetwork::Only(remotes) = &mut reach.network {
                remotes.push(SandboxRemote::Loopback(relay.port()));
            }
            reach.direct = true;
        }
        for (name, address, token) in relay.given() {
            let entry = self.given.iter_mut().find(|entry| entry.name == name);
            let entry = entry.expect("a server behind the relay is given");
            *entry = Entry::of(&Server {
                id: name.to_owned(),
                name: name.to_owned(),
                runs: Runs::Url(address),
                secrets: Vec::new(),
            });
            let token = SecretString::new(token.as_bytes().to_vec());
            let token = token.expect("a token is visible text");
            self.keys.push(Keyed {
                server: name.to_owned(),
                under: Under::Headers,
                values: vec![(TOKEN_HEADER.to_owned(), token)],
            });
        }
        (self, Some(relay))
    }

    fn leave_out(&mut self, name: &str, why: &'static str) {
        self.given.retain(|entry| entry.name != name);
        self.left_out.push((name.to_owned(), why));
    }
}
