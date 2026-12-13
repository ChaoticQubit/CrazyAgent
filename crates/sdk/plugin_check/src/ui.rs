use std::path::{Path, PathBuf};

use kernel_plugin_host::manifest::{Bounded, read_bounded};

use crate::{Violation, entries, read_manifest, tree};

/// The manifest kind of a TypeScript UI plugin, built into one checked-in bundle.
pub const UI_KIND: &str = "ui";
/// The one tier folder a UI plugin may sit in.
pub const UI_TIER: &str = "t3";
/// The bundle every UI plugin carries, below its folder.
pub const UI_BUNDLE: &str = "dist/plugin.js";
/// The most bytes a UI plugin's bundle may hold.
pub const UI_BUNDLE_BYTES_MAX: usize = 1_048_576;
/// The most TypeScript source files a UI plugin's `src` folder may hold.
pub const UI_SOURCES_MAX: usize = 64;

/// The words a bundle may not hold as a whole identifier, with the refusal each gets: a
/// way to run text as code (`eval`, the `Function` constructor in any spacing, `new
/// Function` included) or to load another module (`import(` and an `import` statement).
const REFUSED_WORDS: [(&str, &str); 3] = [
    ("eval", "plugin_ui_eval"),
    ("Function", "plugin_ui_function"),
    ("import", "plugin_ui_import"),
];

/// Whether a plugin folder holds a UI plugin: it sits in the `t3` tier folder and its
/// `plugin.toml` reads with kind `ui` and tier `t3`. Inputs: the tier folder name and the plugin folder.
/// Output: the answer.
pub(crate) fn is_ui_plugin(tier: &str, dir: &Path) -> bool {
    assert!(!tier.is_empty());
    assert!(dir.file_name().is_some());
    tier == UI_TIER
        && read_manifest(dir)
            .is_ok_and(|manifest| manifest.kind == UI_KIND && manifest.tier == UI_TIER)
}

/// Checks one UI plugin folder: it holds only `plugin.toml`, `src/*.ts` and `dist/plugin.js`,
/// never a `Cargo.toml` (`plugin_ui_cargo`), a symlink (`plugin_ui_symlink`) or any other
/// entry (`plugin_tree_not_allowed`), and its bundle passes [`check_bundle`]. Input: the
/// plugin folder. Output: every violation, files relative to that folder.
pub(crate) fn check_ui(dir: &Path) -> Vec<Violation> {
    let mut out = Vec::new();
    for name in entries(dir, Path::new("."), &mut out) {
        if is_symlink(&dir.join(&name)) {
            out.push(at(name, "plugin_ui_symlink"));
            continue;
        }
        match name.to_str() {
            Some("plugin.toml") if dir.join(&name).is_file() => {}
            Some("Cargo.toml") => out.push(at(name, "plugin_ui_cargo")),
            Some("src") if dir.join(&name).is_dir() => sources(dir, &mut out),
            Some("dist") if dir.join(&name).is_dir() => dist(dir, &mut out),
            _ => out.push(tree(name)),
        }
    }
    let bundle = dir.join(UI_BUNDLE);
    if is_symlink(&bundle) || !bundle.is_file() {
        out.push(at(PathBuf::from(UI_BUNDLE), "plugin_ui_bundle_missing"));
    } else {
        check_bundle(&bundle, &mut out);
    }
    assert!(out.iter().all(|violation| violation.line >= 1));
    assert!(out.iter().all(|violation| violation.file.is_relative()));
    out
}

/// Refuses every `src` entry that is not a regular `.ts` file, and more than
/// [`UI_SOURCES_MAX`] of them. Inputs: the plugin folder and the violation list.
fn sources(dir: &Path, out: &mut Vec<Violation>) {
    let below = Path::new("src");
    let names = entries(&dir.join(below), below, out);
    if names.len() > UI_SOURCES_MAX {
        out.push(tree(below.to_path_buf()));
    }
    for name in names.iter().take(UI_SOURCES_MAX) {
        let file = below.join(name);
        let typescript = name.to_str().is_some_and(|text| {
            text.len() > ".ts".len() && text.ends_with(".ts") && !text.ends_with(".d.ts")
        });
        if is_symlink(&dir.join(&file)) {
            out.push(at(file, "plugin_ui_symlink"));
        } else if !typescript || !dir.join(&file).is_file() {
            out.push(tree(file));
        }
    }
    assert!(below.is_relative());
    assert!(names.windows(2).all(|pair| pair[0] < pair[1]));
}

/// Refuses every `dist` entry other than the regular file `plugin.js`. Inputs: the plugin
/// folder and the violation list.
fn dist(dir: &Path, out: &mut Vec<Violation>) {
    let below = Path::new("dist");
    let before = out.len();
    for name in entries(&dir.join(below), below, out) {
        let file = below.join(&name);
        if is_symlink(&dir.join(&file)) {
            out.push(at(file, "plugin_ui_symlink"));
        } else if name != Path::new("plugin.js") {
            out.push(tree(file));
        }
    }
    assert!(below.is_relative());
    assert!(out.len() >= before);
}

/// Checks the bundle's text: at most [`UI_BUNDLE_BYTES_MAX`] bytes of UTF-8
/// (`plugin_source_too_large`, `plugin_source_unparsed`), no `\u` escape, which could spell
/// a refused word inside an identifier (`plugin_ui_escape`), and none of the refused words
/// as a whole identifier. Inputs: the bundle path and the violation list.
fn check_bundle(bundle: &Path, out: &mut Vec<Violation>) {
    let file = PathBuf::from(UI_BUNDLE);
    let text = match read_bounded(bundle, UI_BUNDLE_BYTES_MAX) {
        Bounded::Text(text) => text,
        Bounded::TooLarge => {
            out.push(at(file, "plugin_source_too_large"));
            return;
        }
        Bounded::Unreadable => {
            out.push(at(file, "plugin_source_unparsed"));
            return;
        }
    };
    assert!(text.len() <= UI_BUNDLE_BYTES_MAX);
    if let Some(offset) = text.find("\\u") {
        out.push(at_line(&file, &text, offset, "plugin_ui_escape"));
    }
    let mut counted = Lines::default();
    for (offset, word) in words(&text) {
        if let Some((_, code)) = REFUSED_WORDS.iter().find(|(refused, _)| *refused == word) {
            let line = counted.at(&text, offset);
            out.push(Violation {
                line,
                ..at(file.clone(), code)
            });
        }
    }
    assert!(out.iter().all(|violation| violation.line >= 1));
    assert!(counted.offset <= text.len());
}

/// A line counter that moves forward through one text, so finding the lines of offsets in
/// increasing order reads each byte once.
#[derive(Default)]
struct Lines {
    offset: usize,
    newlines: usize,
}

impl Lines {
    /// The 1-based line of a byte offset at or past the last one asked. Inputs: the text and
    /// the offset. Output: the line, the same [`at_line`] gives.
    fn at(&mut self, text: &str, offset: usize) -> usize {
        assert!(offset >= self.offset);
        assert!(offset < text.len());
        let between = text.as_bytes()[self.offset..offset].iter();
        self.newlines += between.filter(|byte| **byte == b'\n').count();
        self.offset = offset;
        1 + self.newlines
    }
}

/// The identifier-like words of a text with their byte offsets: runs of ASCII letters,
/// digits, `_` and `$`. Any other character ends a word, so a refused word next to a
/// non-ASCII letter is still found. Input: the text. Output: the words in order.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$';
    let bytes = text.as_bytes();
    let mut at = 0;
    std::iter::from_fn(move || {
        while at < bytes.len() && !word(bytes[at]) {
            at += 1;
        }
        let start = at;
        while at < bytes.len() && word(bytes[at]) {
            at += 1;
        }
        assert!(at <= bytes.len());
        (start < at).then(|| (start, &text[start..at]))
    })
}

/// Whether a path is a symlink, read without following it. Input: the path. Output: the
/// answer; an unreadable path is not one.
fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// A violation naming a whole file. Inputs: the file and the code. Output: the violation.
fn at(file: PathBuf, code: &'static str) -> Violation {
    assert!(code.starts_with("plugin_"));
    assert!(file.is_relative());
    Violation {
        file,
        line: 1,
        code,
    }
}

/// A violation at the line of a byte offset. Inputs: the file, its text, the offset and
/// the code. Output: the violation.
fn at_line(file: &Path, text: &str, offset: usize, code: &'static str) -> Violation {
    assert!(offset < text.len());
    let line = 1 + text[..offset].bytes().filter(|byte| *byte == b'\n').count();
    Violation {
        line,
        ..at(file.to_path_buf(), code)
    }
}
