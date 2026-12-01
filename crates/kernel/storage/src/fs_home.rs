/// The one-rename move of a project folder into the projects home, the kernel side of the
/// `fs.move_project` capability.
pub mod move_dir;
/// The live watch of the projects home's top-level folders, the kernel side of the
/// `fs.watch` capability.
pub mod watch;
