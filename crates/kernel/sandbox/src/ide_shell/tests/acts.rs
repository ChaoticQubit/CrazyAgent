use super::*;
use crate::shell_acts::{BARE, CLOSED, Grounds, LATE, OPEN, STRICTER};

/// The terminal of a Sandboxed project does on a fresh project each act its column of the shared
/// tables says it does, and no other.
#[test]
fn a_project_shell_does_each_act_the_tables_give_it_and_no_other() {
    let (scratch, root, folder) = engine_and_project();
    let base = scratch.path().canonicalize().unwrap();
    let outside = private(base.join("outside"));
    let bounded = |words: Vec<String>| {
        let arguments: Vec<_> = words.into_iter().map(Into::into).collect();
        let launch = Launch {
            root: &root,
            project: PROJECT,
            folder: &folder,
            cwd: &folder,
            shell: Path::new("/bin/bash"),
            arguments: &arguments,
            incoming: &[],
            extra_reads: &[],
            level: AgentAccess::Sandboxed,
            network: AgentNetwork::None,
            kept_ports: &[],
            agent_files: AgentFilesRule::default(),
        };
        let network = crate::net::SandboxNetwork::Only(Vec::new());
        let beside = |sandbox: crate::profile::ProjectSandbox| sandbox.allow_read(&outside);
        command_reaching(&STAND_IN, &launch, network, beside).unwrap()
    };
    let state = STAND_IN.crazyagent_directory;
    let bare = Grounds::bare(&folder, &outside, &base.join("bare"), state);
    let mut surprises = bare.surprises(BARE, false, &bounded);
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::create_dir(&folder).unwrap();
    let grounds = Grounds::new(&folder, &outside, &base.join("master"), state);
    for acts in [OPEN, STRICTER, CLOSED] {
        surprises.extend(grounds.surprises(acts, false, &bounded));
    }
    surprises.extend(grounds.surprises(LATE, true, &bounded));
    assert!(surprises.is_empty(), "{}", surprises.join("\n"));
}
