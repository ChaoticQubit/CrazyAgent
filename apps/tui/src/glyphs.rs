/// One glyph set: Unicode, or ASCII of the same width so layouts never shift.
/// Input: chosen once from the locale by `Glyphs::detect`. Output: every glyph
/// a widget draws; widgets never use glyph string literals.
#[derive(Debug, PartialEq, Eq)]
pub struct Glyphs {
    pub ascii: bool,
    pub active: &'static str,
    pub hline: &'static str,
    pub vline: &'static str,
    pub tee: &'static str,
    pub heavy: &'static str,
    pub top_left: &'static str,
    pub top_right: &'static str,
    pub bottom_left: &'static str,
    pub bottom_right: &'static str,
    pub dot: &'static str,
    pub bar: &'static str,
    pub thumb: &'static str,
    pub ellipsis: &'static str,
    pub left: &'static str,
    pub right: &'static str,
    pub up: &'static str,
    pub down: &'static str,
}

/// The Unicode glyph set, every glyph one cell wide.
pub static UNICODE: Glyphs = Glyphs {
    ascii: false,
    active: "▸",
    hline: "─",
    vline: "│",
    tee: "├",
    heavy: "━",
    top_left: "┌",
    top_right: "┐",
    bottom_left: "└",
    bottom_right: "┘",
    dot: "•",
    bar: "▌",
    thumb: "█",
    ellipsis: "…",
    left: "←",
    right: "→",
    up: "↑",
    down: "↓",
};

/// The ASCII fallback set for terminals without a UTF-8 locale.
pub static ASCII: Glyphs = Glyphs {
    ascii: true,
    active: ">",
    hline: "-",
    vline: "|",
    tee: "+",
    heavy: "=",
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    dot: "*",
    bar: "|",
    thumb: "#",
    ellipsis: ".",
    left: "<",
    right: ">",
    up: "^",
    down: "v",
};

/// Says whether the locale is UTF-8, from LC_ALL, then LC_CTYPE, then LANG.
/// Input: an environment lookup. Output: true when the first set value names
/// UTF-8; false when none is set.
pub fn unicode_locale(var: impl Fn(&str) -> Option<String>) -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|name| var(name).filter(|value| !value.is_empty()))
        .is_some_and(|value| {
            let value = value.to_ascii_lowercase();
            value.contains("utf-8") || value.contains("utf8")
        })
}

impl Glyphs {
    /// Picks the glyph set for this terminal's locale.
    /// Input: an environment lookup. Output: Unicode for UTF-8, else ASCII.
    pub fn detect(var: impl Fn(&str) -> Option<String>) -> &'static Glyphs {
        if unicode_locale(var) {
            &UNICODE
        } else {
            &ASCII
        }
    }
}

#[cfg(test)]
mod tests;
