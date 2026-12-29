use super::held;
use std::net::{Shutdown, TcpStream};
use std::process::Child;
use std::sync::{Mutex, MutexGuard};

/// The most connections one model relay holds.
pub(super) const CONNECTIONS_MAX: usize = 16;

/// One harness connection the relay is serving: its accept number, a handle to shut it
/// down, whether its request carried the token, and the curl child carrying its provider
/// request while one runs.
pub(super) struct Open {
    id: u64,
    stream: TcpStream,
    pub(super) authorized: bool,
    upstream: Option<Child>,
}

/// The open connections of one relay, oldest first.
pub(super) struct Connections {
    open: Mutex<Vec<Open>>,
    most: usize,
}

impl Connections {
    /// No open connection yet. Input: the most there may be at once.
    pub(super) fn of(most: usize) -> Self {
        assert!(most > 0);
        Self {
            open: Mutex::default(),
            most,
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, Vec<Open>> {
        held(&self.open)
    }

    /// Takes a slot for a new connection. When all are taken, the oldest connection
    /// whose request has not shown the token is shut down to make room, so callers
    /// without the token cannot starve the agent's own requests.
    /// Output: false when every slot holds an authorized request.
    pub(super) fn admit(&self, id: u64, stream: TcpStream) -> bool {
        let mut open = self.lock();
        if open.len() == self.most {
            let Some(oldest) = open.iter().position(|one| !one.authorized) else {
                return false;
            };
            let evicted = open.remove(oldest);
            let _ = evicted.stream.shutdown(Shutdown::Both);
        }
        open.push(Open {
            id,
            stream,
            authorized: false,
            upstream: None,
        });
        assert!(open.len() <= self.most);
        true
    }

    fn with<T>(&self, id: u64, change: impl FnOnce(&mut Open) -> T) -> Option<T> {
        let mut open = self.lock();
        open.iter_mut().find(|one| one.id == id).map(change)
    }

    pub(super) fn authorize(&self, id: u64) {
        self.with(id, |one| one.authorized = true);
    }

    /// Records the curl child of a connection's provider request so stopping the relay can
    /// kill it, unless `stopping` already says so under the same lock.
    /// Output: the child back when the relay is stopping or the connection is gone.
    pub(super) fn attach(
        &self,
        id: u64,
        child: Child,
        stopping: impl FnOnce() -> bool,
    ) -> Result<(), Child> {
        let mut open = self.lock();
        let place = open.iter_mut().find(|one| one.id == id);
        match place {
            Some(one) if !stopping() => {
                assert!(one.authorized && one.upstream.is_none());
                one.upstream = Some(child);
                Ok(())
            }
            _ => Err(child),
        }
    }

    /// Ends the provider request of a connection, when one still runs.
    pub(super) fn finish(&self, id: u64) {
        let child = self.with(id, |one| one.upstream.take()).flatten();
        if let Some(child) = child {
            stop(child);
        }
    }

    /// Gives a connection's slot back, then ends its provider request if one is left.
    pub(super) fn release(&self, id: u64) {
        let left = {
            let mut open = self.lock();
            let place = open.iter().position(|one| one.id == id);
            place.and_then(|place| open.remove(place).upstream)
        };
        if let Some(child) = left {
            stop(child);
        }
    }

    /// Shuts every connection and kills every provider request.
    pub(super) fn cut_all(&self) {
        let mut running = Vec::new();
        for one in self.lock().iter_mut() {
            let _ = one.stream.shutdown(Shutdown::Both);
            running.extend(one.upstream.take());
        }
        running.into_iter().for_each(stop);
    }
}

/// Kills a child that still runs and reaps it.
pub(super) fn stop(mut child: Child) {
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
    }
    let _ = child.wait();
}
