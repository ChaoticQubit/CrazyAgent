# Exec runs: processes that outlive a run's leader

A run started through the exec capability runs in a process group its leader leads. When the leader exits, or the run is stopped, every process still in that group is killed before the leader is reaped, so the run never reports ended while one of them runs.

A process can leave that group by moving to a group or a session of its own. Each platform ends such a process as follows:

- **Linux:** the launch runs in its own pid namespace (`bwrap --unshare-pid`). Every process in it ends when the namespace's first process exits.
- **Windows:** the launch runs in a kill-on-close job that no process can leave, and the job is ended with the run.
- **macOS:** at the same two points, before the group is killed, the kernel also kills the processes of the user the engine runs as whose forking-parent chain reaches the leader. Only processes whose chain reaches the leader are signalled; the system refuses a signal to another user's process. The chain is read from each process's unique id and its forking parent's unique id, which stay the same when the process is moved to launchd.

## What is not ended on macOS

Two kinds of process are not ended:

- **A process whose chain to the leader is broken.** That happens when a process between it and the leader exited before the run ended: the leader forks A, A forks B, A exits, and B left the run's group.
- **A process started in the moment between the sweep and the group kill** that leaves the group in that moment. The sweep has already listed the processes, and the group kill no longer reaches it.

Such a process still runs inside the run's sandbox:
- it has no network;
- it can write only the worktree, the run's home and the run's tmp;
- it can signal only processes in the same sandbox.

It can keep changing the worktree after the run has reported ended.
