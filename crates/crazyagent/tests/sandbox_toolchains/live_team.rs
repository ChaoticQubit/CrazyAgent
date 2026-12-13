use super::*;

/// One native lead's two sandboxes from the production grant set
/// (`ProjectSandbox::native_team`) with the lead's own tmux server and its teammates' server
/// live, each started inside its own installed profile as the engine starts them, and the
/// engine's caller socket path still free. Dropping it ends every tmux server at its paths
/// and removes the temp folder.
pub(super) struct LiveTeam {
    pub(super) case: Case,
    pub(super) tmux: PathBuf,
    pub(super) own: PathBuf,
    pub(super) mates: PathBuf,
    pub(super) callers: PathBuf,
    pub(super) other: PathBuf,
    lead: ProjectSandbox,
    teammates: ProjectSandbox,
}

impl LiveTeam {
    /// Builds both sandboxes, installs the teammates' profile and then the lead's once, as
    /// the engine does before any server starts, and starts the lead's `lead` session and
    /// the teammates' `mates` session. Takes nothing. Returns the live team, panicking when an
    /// install fails or a server does not start.
    pub(super) fn start() -> Self {
        let case = case();
        let tmux = crazyagent::terminal::tmux::installed(&case.project).expect("tmux is installed");
        let tmp = toolchains::make_tmp(&crazyagent::sandbox::TOOLCHAIN_HOOKS, &case.home).unwrap();
        let own = tmp.join("tmux.sock");
        let mates = tmp.join("teammates-0123456789abcdef.sock");
        let callers = tmp.join(crazyagent::team::caller::CALLER_SOCKET);
        let mates_home = team_homes(&case.home);
        let mailbox = case.tmp.join(crazyagent::team::tool::MAILBOX_FOLDER);
        fs::create_dir(&mailbox).unwrap();
        fs::set_permissions(&mailbox, fs::Permissions::from_mode(0o700)).unwrap();
        let (lead, teammates) = ProjectSandbox::new(
            &crazyagent::sandbox::PROFILE_HOOKS,
            &case.project,
            &case.home,
            &case.tmp,
            SandboxNetwork::Only(Vec::new()),
        )
        .unwrap()
        .allow_scratch(&tmp)
        .unwrap()
        .native_team(&own, &mates, &callers, &tmux, &mates_home)
        .unwrap();
        teammates
            .install(&case.profiles.join("teammates.sb"))
            .unwrap();
        lead.install(&case.profiles.join("lead.sb")).unwrap();
        let team = Self {
            case,
            tmux,
            own,
            mates,
            callers,
            other: tmp.join("other.sock"),
            lead,
            teammates,
        };
        for (output, server) in [
            (team.as_lead(&team.session(&team.own, "lead")), "lead"),
            (team.teammate(&team.session(&team.mates, "mates")), "mates"),
        ] {
            assert!(
                output.status.success(),
                "the {server} server did not start: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        team
    }

    /// The script line that starts one detached tmux session at a socket. Takes the socket
    /// and the session name. Returns the line.
    pub(super) fn session(&self, socket: &Path, name: &str) -> String {
        format!(
            "{} -S {} new-session -d -s {name} 'sleep 120'",
            quoted(&self.tmux),
            quoted(socket)
        )
    }

    /// Runs a script the way a native lead runs, in the lead's profile as [`LiveTeam::start`]
    /// installed it, never installing it again. Takes the script. Returns its output.
    pub(super) fn as_lead(&self, script: &str) -> Output {
        run_installed(
            &self.lead,
            &self.case.profiles.join("lead.sb"),
            Path::new("/bin/sh"),
            script,
        )
    }

    /// Runs a script the way a teammate pane runs, in the teammates' profile as
    /// [`LiveTeam::start`] installed it, never installing it again. Takes the script. Returns
    /// its output.
    pub(super) fn teammate(&self, script: &str) -> Output {
        run_installed(
            &self.teammates,
            &self.case.profiles.join("teammates.sb"),
            Path::new("/bin/sh"),
            script,
        )
    }

    /// Starts a tmux server outside any sandbox at a socket, standing for a listener the
    /// engine or another process holds there. Takes the socket and the session name.
    pub(super) fn listen(&self, socket: &Path, name: &str) {
        let started = tmux_at(
            &self.tmux,
            socket,
            &["new-session", "-d", "-s", name, "sleep 120"],
        );
        assert!(
            started.status.success(),
            "{}",
            String::from_utf8_lossy(&started.stderr)
        );
    }

    /// The session names the tmux server at a socket lists, asked from outside any sandbox.
    /// Takes the socket. Returns the listing, or the client's error text.
    pub(super) fn sessions(&self, socket: &Path) -> String {
        let listed = tmux_at(
            &self.tmux,
            socket,
            &["list-sessions", "-F", "#{session_name}"],
        );
        if listed.status.success() {
            String::from_utf8_lossy(&listed.stdout).into_owned()
        } else {
            String::from_utf8_lossy(&listed.stderr).into_owned()
        }
    }
}

impl Drop for LiveTeam {
    fn drop(&mut self) {
        for socket in [&self.own, &self.mates, &self.callers, &self.other] {
            let _ = tmux_at(&self.tmux, socket, &["kill-server"]);
        }
        let _ = toolchains::remove_tmp(&crazyagent::sandbox::TOOLCHAIN_HOOKS, &self.case.home);
    }
}
