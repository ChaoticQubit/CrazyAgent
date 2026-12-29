use alloc::vec::Vec;

use sdk::Refusal;
use sdk::launch::{Asked, Bundle, Key, Runs, Server};

use crate::servers::{Store, approved, records};
use crate::tools;

/// The owner's servers one launch is given. Inputs: the plugin's store and the launch.
/// Output: every server that is approved as it is now, on, and on in the launch's project;
/// one that is not is left out, and only the store's refusal stops a launch.
pub(crate) fn given(store: &dyn Store, asked: &Asked<'_>) -> Result<Bundle, Refusal> {
    let servers: Vec<Server> = records(store)?
        .into_iter()
        .filter(|(_, record)| record.reaches(asked.project) && approved(record))
        .filter_map(|(id, record)| {
            let secrets = record
                .form
                .keys
                .iter()
                .map(|name| Key {
                    name: name.clone(),
                    kept: record.kept(name),
                })
                .collect();
            let runs = match (record.form.runs, record.form.url) {
                (Some(words), None) => {
                    let mut words = words.into_iter();
                    Runs::Command {
                        program: words.next()?,
                        args: words.collect(),
                    }
                }
                (None, Some(url)) => Runs::Url(url),
                _ => return None,
            };
            Some(Server {
                id: id.clone(),
                name: id,
                runs,
                secrets,
            })
        })
        .collect();
    let names = servers.iter().map(|server| server.name.as_str());
    let off = tools::off(store, names, asked.project)?;
    Ok(Bundle {
        servers,
        off,
        ..Bundle::default()
    })
}
