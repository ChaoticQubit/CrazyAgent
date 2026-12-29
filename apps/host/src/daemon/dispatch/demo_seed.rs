use std::io::Write;
use std::path::Path;

/// The demo project's folder name inside the projects folder.
pub(super) const FOLDER: &str = "CrazyAgent demo";

/// The demo's files, each path relative to its folder, with its contents.
const FILES: [(&str, &str); 5] = [
    ("README.md", include_str!("demo_seed/readme.txt")),
    ("app.js", include_str!("demo_seed/app.js")),
    ("index.html", include_str!("demo_seed/index.html")),
    ("style.css", include_str!("demo_seed/style.css")),
    (
        "test/app.test.js",
        include_str!("demo_seed/test/app.test.js"),
    ),
];

/// Writes the demo's files into the folder just made for them. Each file is created new, so
/// nothing already there is replaced. Input: the folder. Output: nothing, or
/// `home_folder_failed`.
pub(super) fn write(folder: &Path) -> Result<(), &'static str> {
    std::fs::create_dir(folder.join("test")).map_err(|_| "home_folder_failed")?;
    for (path, body) in FILES {
        std::fs::File::create_new(folder.join(path))
            .and_then(|mut file| file.write_all(body.as_bytes()))
            .map_err(|_| "home_folder_failed")?;
    }
    Ok(())
}
