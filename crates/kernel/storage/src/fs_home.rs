/// The folders a projects home move holds for the whole call and the scope check on them,
/// the kernel side of the `fs.move_home` capability's guard.
pub mod held;
pub mod home;
/// The one-rename move of a project folder into the projects home, the kernel side of the
/// `fs.move_project` capability.
pub mod move_dir;
/// The owner picks the kernel holds for plugins, which get only an id, the kernel side of
/// the `fs.move_home` capability's target.
pub mod pick;
/// The live watch of the projects home's top-level folders, the kernel side of the
/// `fs.watch` capability.
pub mod watch;
