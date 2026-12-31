use super::*;

/// The server that listened at a host's socket before a connect: the device and inode of the
/// file it bound, and its pid, none when it closed the connection before the kernel named it.
pub(super) struct Listener {
    file: (u64, u64),
    pid: Option<rustix::process::Pid>,
}

/// Why one connect gave no control: the plain code its caller gets, and whether the client
/// lost its server, as an ending one closes it, rather than being refused, left without an
/// answer or unable to run.
pub(super) struct Refused {
    pub(super) error: HostError,
    ended: bool,
}

impl From<HostError> for Refused {
    fn from(error: HostError) -> Self {
        Self {
            error,
            ended: false,
        }
    }
}

/// Names the code a connect step fails with. Takes the client and the code. Returns the map
/// from the step's own error, which keeps whether the client lost its server.
pub(super) fn refused_as(
    control: &Control,
    code: &'static str,
) -> impl FnOnce(HostError) -> Refused {
    move |error| Refused {
        ended: error == closed() && control.left(),
        error: failure(code),
    }
}

impl Listener {
    /// Whether a later look at the socket found this same server: the file it bound and,
    /// where both looks read one, its pid. Takes the later look.
    fn is(&self, now: &Self) -> bool {
        self.file == now.file && (self.pid.is_none() || now.pid.is_none() || self.pid == now.pid)
    }
}

impl Tmux {
    /// Connects a control client as [`Tmux::connect_once`] does. A server that is ending still
    /// takes a connection and closes it, so when a start is allowed and the server that
    /// listened before closed the client, waits for that server's end and connects once more,
    /// which starts a new server or reaches one started meanwhile. Takes whether it may start
    /// one. Output: the control, or the code the last connect failed with.
    pub(super) fn connect(&self, may_start: bool) -> Result<Control, HostError> {
        let before = (may_start && self.confined.is_none())
            .then(|| self.listener())
            .flatten();
        self.connect_once(may_start)
            .or_else(|refused| match before {
                Some(server) if refused.ended && self.ended(&server) => {
                    self.connect_once(true).map_err(|again| again.error)
                }
                _ => Err(refused.error),
            })
    }

    /// The server listening at this host's socket, read from a raw connection. Output: the
    /// server, or none when the path holds no socket of this user or nothing takes a
    /// connection there.
    pub(super) fn listener(&self) -> Option<Listener> {
        let socket = self.address().ok()?;
        let metadata = std::fs::symlink_metadata(&socket)
            .ok()
            .filter(|metadata| metadata.file_type().is_socket() && metadata.uid() == user())?;
        let stream = crate::spawn_gate::connect_unix_std(&socket).ok()?;
        let pid = (self.hooks.peer_pid)(&stream)
            .and_then(|pid| i32::try_from(pid).ok())
            .filter(|pid| *pid > 1)
            .and_then(rustix::process::Pid::from_raw);
        Some(Listener {
            file: (metadata.dev(), metadata.ino()),
            pid,
        })
    }

    /// Waits until a server that closed its client is gone, looking every 10 ms for at most
    /// `CLOSE_TIME`: an ending server waits only for its clients, and a host gives its own
    /// client that long. The process itself must be gone, since a live server with a full
    /// accept queue refuses a connect too; one whose pid is unread is gone once its socket
    /// refuses or another server bound the path. Takes the server. Returns whether it is gone.
    fn ended(&self, server: &Listener) -> bool {
        assert!(
            self.confined.is_none(),
            "a confined host never starts a server"
        );
        let deadline = Instant::now() + CLOSE_TIME;
        let mut pid = server.pid;
        loop {
            if pid.is_none() {
                match self.listener() {
                    Some(now) if server.is(&now) => pid = now.pid,
                    _ => return true,
                }
            }
            if pid.is_some_and(|pid| {
                rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH)
            }) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits until the server a kill-server told to end no longer listens, then removes the
    /// socket file tmux leaves behind, so `running` reports no server and a later `alive`
    /// starts none. A server started at the path meanwhile is neither waited on nor cut off
    /// from its socket. Takes the server that listened before the kill. Output: Ok once it is
    /// gone, or `terminal_not_answering` when it still listens at the deadline.
    pub(super) fn forget_server(&self, ending: Option<&Listener>) -> Result<(), HostError> {
        let deadline = Instant::now() + REPLY_TIME;
        while let (Some(server), Some(now)) = (ending, self.listener())
            && server.is(&now)
        {
            if Instant::now() >= deadline {
                return Err(failure("terminal_not_answering"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.listening().map(drop)
    }

    /// The held or a new control and the live agents it lists. A held control may not have
    /// seen its server end yet, so when it closes under the question it is stopped and the
    /// agents are asked once more through a new one. Output: the control and the names in
    /// order, or the code the connect or the last listing failed with.
    pub(super) fn listed(&self) -> Result<(Arc<Control>, Vec<AgentId>), HostError> {
        let held = self.control()?;
        match windows(&held) {
            Err(error) if error == closed() && self.confined.is_none() => {
                held.stop();
                let control = self.control()?;
                let agents = windows(&control)?;
                Ok((control, agents))
            }
            listed => Ok((held, listed?)),
        }
    }
}
