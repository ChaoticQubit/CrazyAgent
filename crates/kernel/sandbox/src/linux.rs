/// The control group that ends every process of a run under the Landlock helper alone, and only
/// those: how it is made, joined, ended and watched over.
pub(crate) mod cgroup;
/// The Linux sandbox helper that runs inside each sandboxed launch: its request parse,
/// its Landlock and seccomp rules, its bridge and its egress.
pub mod helper;
/// The Linux sandbox as the engine launches it: the backend, the launch command, the
/// helper lookup and the host read.
pub mod launch;
/// What confirms the end of a run nested in bubblewrap: the first process of its process namespace,
/// handed to the engine before the harness starts, and the wait for its exit.
pub(crate) mod nest_life;
/// How the engine and the helper open a granted folder part by part without following a
/// link, and which fixed system places keep following theirs.
pub mod places;
