use alacritty_terminal::vte::ansi::Rgb;
use std::path::PathBuf;

/// The longest font list a style may carry, in bytes.
pub const FONT_LIST_BYTES_MAX: usize = 256;

/// The font size bounds, in CSS pixels.
pub const FONT_PX_MIN: f64 = 6.0;
pub const FONT_PX_MAX: f64 = 72.0;

/// The longest colour string accepted, in bytes.
const COLOR_BYTES_MAX: usize = 64;

/// Where a family's faces come from: a system font file at a fixed path, a file named in
/// the Windows fonts folder, or faces built into the app.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FontSource {
    #[cfg(not(windows))]
    File(&'static str),
    #[cfg(windows)]
    Fonts(&'static str),
    Built(&'static [&'static [u8]]),
}

impl FontSource {
    /// The file a system source names: its fixed path, or the named file in the Windows
    /// fonts folder. Output: the path, or none for faces built into the app or a fonts
    /// folder the shell does not name.
    pub fn file(&self) -> Option<PathBuf> {
        match self {
            #[cfg(not(windows))]
            FontSource::File(path) => Some(PathBuf::from(path)),
            #[cfg(windows)]
            FontSource::Fonts(name) => {
                assert!(!name.is_empty() && !name.contains(['/', '\\']));
                fonts_folder().map(|folder| folder.join(name))
            }
            FontSource::Built(_) => None,
        }
    }
}

/// The longest path a Windows known folder may have, in UTF-16 units.
#[cfg(windows)]
const PATH_UNITS_MAX: usize = 32_767;

/// The Windows fonts folder (FOLDERID_Fonts), asked of the shell once. Output: the
/// absolute folder, or none when the shell does not name one.
#[cfg(windows)]
pub fn fonts_folder() -> Option<PathBuf> {
    static FOLDER: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOLDER.get_or_init(known_fonts_folder).clone()
}

/// Asks the shell for FOLDERID_Fonts and frees the string it returns, on success or not.
/// Output: the absolute folder, or none on a failed call or an unterminated string.
#[cfg(windows)]
fn known_fonts_folder() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Fonts, SHGetKnownFolderPath};
    let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
    let result =
        unsafe { SHGetKnownFolderPath(&FOLDERID_Fonts, 0, std::ptr::null_mut(), &mut text) };
    let folder = if result >= 0 && !text.is_null() {
        let units = (0..PATH_UNITS_MAX)
            .take_while(|&at| unsafe { *text.add(at) } != 0)
            .count();
        (units < PATH_UNITS_MAX).then(|| {
            let wide = unsafe { std::slice::from_raw_parts(text, units) };
            PathBuf::from(std::ffi::OsString::from_wide(wide))
        })
    } else {
        None
    };
    unsafe { CoTaskMemFree(text.cast_const().cast()) };
    folder.filter(|path| path.is_absolute())
}

/// JetBrains Mono 2.304 (regular, bold, italic, bold italic), the first font of the panel's
/// list, built into the app. Its metrics equal the webview's woff2 (2.305): 1000 units per
/// em, ascent 1020, descent 300, no line gap, advance 600.
pub const JETBRAINS_MONO: [&[u8]; 4] = [
    include_bytes!("../fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../fonts/JetBrainsMono-Bold.ttf"),
    include_bytes!("../fonts/JetBrainsMono-Italic.ttf"),
    include_bytes!("../fonts/JetBrainsMono-BoldItalic.ttf"),
];

#[cfg(target_os = "macos")]
const MENLO: FontSource = FontSource::File("/System/Library/Fonts/Menlo.ttc");

/// The monospace families the native view can draw with, by the names a CSS font list uses,
/// and where the faces of each come from, in the order a list is matched against. The
/// system SF Mono file is left out: its default instance is Light (weight class 295), not
/// the Regular that `ui-monospace` gives in the webview, so `ui-monospace` draws with Menlo.
#[cfg(target_os = "macos")]
const FAMILIES: [(&str, &str, FontSource); 4] = [
    (
        "jetbrains mono",
        "JetBrains Mono",
        FontSource::Built(&JETBRAINS_MONO),
    ),
    ("menlo", "Menlo", MENLO),
    ("ui-monospace", "Menlo", MENLO),
    ("monospace", "Menlo", MENLO),
];

/// DejaVu Sans Mono's regular face where Debian and Ubuntu, Fedora and Arch install it.
#[cfg(target_os = "linux")]
const DEJAVU_SANS_MONO: [FontSource; 3] = [
    FontSource::File("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
    FontSource::File("/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf"),
    FontSource::File("/usr/share/fonts/TTF/DejaVuSansMono.ttf"),
];

/// The monospace families the native view can draw with on Linux, by the names a CSS font
/// list uses, in the order a list is matched against: the built-in JetBrains Mono, and
/// DejaVu Sans Mono, which `ui-monospace` and `monospace` also draw with where it is
/// installed, else the built-in font.
#[cfg(target_os = "linux")]
const FAMILIES: [(&str, &str, FontSource); 12] = [
    (
        "jetbrains mono",
        "JetBrains Mono",
        FontSource::Built(&JETBRAINS_MONO),
    ),
    ("dejavu sans mono", "DejaVu Sans Mono", DEJAVU_SANS_MONO[0]),
    ("dejavu sans mono", "DejaVu Sans Mono", DEJAVU_SANS_MONO[1]),
    ("dejavu sans mono", "DejaVu Sans Mono", DEJAVU_SANS_MONO[2]),
    ("ui-monospace", "DejaVu Sans Mono", DEJAVU_SANS_MONO[0]),
    ("ui-monospace", "DejaVu Sans Mono", DEJAVU_SANS_MONO[1]),
    ("ui-monospace", "DejaVu Sans Mono", DEJAVU_SANS_MONO[2]),
    (
        "ui-monospace",
        "JetBrains Mono",
        FontSource::Built(&JETBRAINS_MONO),
    ),
    ("monospace", "DejaVu Sans Mono", DEJAVU_SANS_MONO[0]),
    ("monospace", "DejaVu Sans Mono", DEJAVU_SANS_MONO[1]),
    ("monospace", "DejaVu Sans Mono", DEJAVU_SANS_MONO[2]),
    (
        "monospace",
        "JetBrains Mono",
        FontSource::Built(&JETBRAINS_MONO),
    ),
];

#[cfg(windows)]
const CASCADIA_MONO: FontSource = FontSource::Fonts("CascadiaMono.ttf");

#[cfg(windows)]
const CONSOLAS: FontSource = FontSource::Fonts("consola.ttf");

/// The monospace families the native view can draw with on Windows, by the names a CSS
/// font list uses, in the order a list is matched against: the built-in JetBrains Mono,
/// Cascadia Mono and Consolas from the fonts folder, and `ui-monospace` and `monospace` as
/// Cascadia Mono, else Consolas, else the built-in font.
#[cfg(windows)]
const FAMILIES: [(&str, &str, FontSource); 9] = [
    (
        "jetbrains mono",
        "JetBrains Mono",
        FontSource::Built(&JETBRAINS_MONO),
    ),
    ("cascadia mono", "Cascadia Mono", CASCADIA_MONO),
    ("consolas", "Consolas", CONSOLAS),
    ("ui-monospace", "Cascadia Mono", CASCADIA_MONO),
    ("ui-monospace", "Consolas", CONSOLAS),
    (
        "ui-monospace",
        "JetBrains Mono",
        FontSource::Built(&JETBRAINS_MONO),
    ),
    ("monospace", "Cascadia Mono", CASCADIA_MONO),
    ("monospace", "Consolas", CONSOLAS),
    (
        "monospace",
        "JetBrains Mono",
        FontSource::Built(&JETBRAINS_MONO),
    ),
];

/// The colours a native view draws with, as the panel's `--terminal-*` tokens give them:
/// the selection is an overlay of `selection` at `selection_alpha` over the cell background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub background: Rgb,
    pub foreground: Rgb,
    pub cursor: Rgb,
    pub cursor_accent: Rgb,
    pub selection: Rgb,
    pub selection_alpha: f32,
    pub ansi: [Rgb; 16],
}

const fn hex(value: u32) -> Rgb {
    Rgb {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    }
}

impl Default for Theme {
    fn default() -> Theme {
        let ansi = [
            0x2a2723, 0xf2867e, 0x6cc08e, 0xe3b45e, 0x8fb3d9, 0xd4a0c8, 0x7fc4bd, 0xd8d2c6,
            0x8a8477, 0xff9d94, 0x8fd6aa, 0xf0c77a, 0xa9c6e6, 0xe2b8d8, 0x9dd6cf, 0xf6f2ea,
        ];
        Theme {
            background: hex(0x161513),
            foreground: hex(0xeeeae2),
            cursor: hex(0xff6a45),
            cursor_accent: hex(0x161513),
            selection: hex(0xff6a45),
            selection_alpha: 0.32,
            ansi: ansi.map(hex),
        }
    }
}

/// The colours for a light terminal, each readable on its white background.
pub fn light_theme() -> Theme {
    let ansi = [
        0x1b1a17, 0xb3261e, 0x286b43, 0x7d4b00, 0x1f5fa8, 0x8a3a7c, 0x16696e, 0x6b665c, 0x625e55,
        0xc23a20, 0x1f7a48, 0x8f5a00, 0x2a6fc0, 0xa04a92, 0x1d7a80, 0x45423b,
    ];
    Theme {
        background: hex(0xffffff),
        foreground: hex(0x1b1a17),
        cursor: hex(0xc23a20),
        cursor_accent: hex(0xffffff),
        selection: hex(0xc23a20),
        selection_alpha: 0.22,
        ansi: ansi.map(hex),
    }
}

/// The theme as the page sends it: one CSS colour string per field, named as xterm names
/// them.
#[derive(serde::Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThemeText {
    pub background: String,
    pub foreground: String,
    pub cursor: String,
    pub cursor_accent: String,
    pub selection_background: String,
    pub black: String,
    pub red: String,
    pub green: String,
    pub yellow: String,
    pub blue: String,
    pub magenta: String,
    pub cyan: String,
    pub white: String,
    pub bright_black: String,
    pub bright_red: String,
    pub bright_green: String,
    pub bright_yellow: String,
    pub bright_blue: String,
    pub bright_magenta: String,
    pub bright_cyan: String,
    pub bright_white: String,
}

fn channel(text: &str) -> Option<u8> {
    let value: f64 = text.trim().parse().ok()?;
    (0.0..=255.0).contains(&value).then(|| value.round() as u8)
}

/// Parses a CSS colour the theme tokens use: `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb()` or
/// `rgba()`. Input: the text. Output: the colour and its alpha (0 to 1), or none.
pub fn css_color(text: &str) -> Option<(Rgb, f32)> {
    let text = text.trim();
    if text.len() > COLOR_BYTES_MAX || !text.is_ascii() {
        return None;
    }
    if let Some(digits) = text.strip_prefix('#') {
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let wide = |n: usize| u8::from_str_radix(digits.get(n..n + 2)?, 16).ok();
        let short = |n: usize| Some(u8::from_str_radix(digits.get(n..=n)?, 16).ok()? * 17);
        let (r, g, b, a) = match digits.len() {
            3 => (short(0)?, short(1)?, short(2)?, 255),
            6 => (wide(0)?, wide(2)?, wide(4)?, 255),
            8 => (wide(0)?, wide(2)?, wide(4)?, wide(6)?),
            _ => return None,
        };
        return Some((Rgb { r, g, b }, f32::from(a) / 255.0));
    }
    let inner = text
        .strip_prefix("rgba(")
        .or_else(|| text.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(',').collect();
    let alpha = match parts.len() {
        3 => 1.0,
        4 => parts[3]
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|a| (0.0..=1.0).contains(a))?,
        _ => return None,
    };
    let color = Rgb {
        r: channel(parts[0])?,
        g: channel(parts[1])?,
        b: channel(parts[2])?,
    };
    assert!((0.0..=1.0).contains(&alpha));
    Some((color, alpha))
}

/// One colour drawn at an alpha over another. Inputs: the top colour, its alpha and the
/// colour under it. Output: the colour shown.
pub fn blend(top: Rgb, alpha: f32, under: Rgb) -> Rgb {
    assert!((0.0..=1.0).contains(&alpha));
    let mix = |a: u8, b: u8| (f32::from(a) * alpha + f32::from(b) * (1.0 - alpha)).round() as u8;
    let shown = Rgb {
        r: mix(top.r, under.r),
        g: mix(top.g, under.g),
        b: mix(top.b, under.b),
    };
    assert!(alpha < 1.0 || shown == top);
    shown
}

impl Theme {
    /// The theme from the page's colour strings; every colour but the selection must be
    /// opaque. Input: the strings. Output: the theme, or `native_terminal_style_invalid`.
    pub fn from_text(text: &ThemeText) -> Result<Theme, &'static str> {
        let solid = |field: &str| match css_color(field) {
            Some((color, alpha)) if alpha >= 1.0 => Ok(color),
            _ => Err("native_terminal_style_invalid"),
        };
        let ansi = [
            &text.black,
            &text.red,
            &text.green,
            &text.yellow,
            &text.blue,
            &text.magenta,
            &text.cyan,
            &text.white,
            &text.bright_black,
            &text.bright_red,
            &text.bright_green,
            &text.bright_yellow,
            &text.bright_blue,
            &text.bright_magenta,
            &text.bright_cyan,
            &text.bright_white,
        ];
        let mut colors = [Rgb::default(); 16];
        for (slot, field) in colors.iter_mut().zip(ansi) {
            *slot = solid(field)?;
        }
        let (selection, selection_alpha) =
            css_color(&text.selection_background).ok_or("native_terminal_style_invalid")?;
        let theme = Theme {
            background: solid(&text.background)?,
            foreground: solid(&text.foreground)?,
            cursor: solid(&text.cursor)?,
            cursor_accent: solid(&text.cursor_accent)?,
            selection,
            selection_alpha,
            ansi: colors,
        };
        assert!((0.0..=1.0).contains(&theme.selection_alpha));
        Ok(theme)
    }
}

/// How every native view draws, as the panel's style command gives it: the font list, its
/// size in CSS pixels, whether the cursor blinks and the theme.
#[derive(serde::Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StyleText {
    pub font_family: String,
    pub font_size: f64,
    pub cursor_blink: bool,
    pub theme: ThemeText,
}

/// A checked style: the font family drawn with and where its faces come from, the size in
/// CSS pixels, the cursor blink and the colours.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub family: &'static str,
    pub source: FontSource,
    pub font_px: f64,
    pub blink: bool,
    pub theme: Theme,
}

impl Style {
    /// The style from the page's text. Input: the text. Output: the style, or
    /// `native_terminal_style_invalid` for a size out of bounds, no usable font or a bad
    /// colour.
    pub fn from_text(text: &StyleText) -> Result<Style, &'static str> {
        let size = text.font_size;
        if !(FONT_PX_MIN..=FONT_PX_MAX).contains(&size) {
            return Err("native_terminal_style_invalid");
        }
        let (family, source) = font_for(&text.font_family)?;
        let style = Style {
            family,
            source,
            font_px: size,
            blink: text.cursor_blink,
            theme: Theme::from_text(&text.theme)?,
        };
        assert!(style.font_px.is_finite());
        Ok(style)
    }
}

/// A font's metrics in em: the advance of one cell and the ascent and descent of a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceEm {
    pub advance: f64,
    pub ascent: f64,
    pub descent: f64,
}

/// The cell size in device pixels by the xterm panel's WebGL rule (letter spacing 0, line
/// height 1): the advance at the device scale, floored, by WebKit's font box (ascent and
/// descent each rounded to CSS pixels) at the device scale, ceiled, so one rect gives one
/// grid. Inputs: the font metrics, the CSS size and the backing scale. Output: (width,
/// height) in device pixels.
pub fn cell_px(face: FaceEm, font_px: f64, scale: f64) -> (f64, f64) {
    assert!((FONT_PX_MIN..=FONT_PX_MAX).contains(&font_px));
    assert!((1.0..=4.0).contains(&scale));
    assert!(face.advance > 0.0 && face.ascent > 0.0 && face.descent >= 0.0);
    let width = (face.advance * font_px * scale).floor();
    let line = (face.ascent * font_px).round() + (face.descent * font_px).round();
    let height = (line * scale).ceil();
    assert!(width >= 1.0 && height >= 1.0);
    (width, height)
}

/// The families this system can draw with, by the names [`font_for`] takes, each once and in
/// the list's order.
pub fn families() -> Vec<&'static str> {
    let mut found = Vec::new();
    for (css, family, _) in FAMILIES {
        if !found.contains(&family) && font_for(css).is_ok() {
            found.push(family);
        }
    }
    found
}

/// The first family of a CSS font list the native view can draw with and whose faces are
/// present: built in, or an installed system file. Families it does not know count as not
/// installed. Input: the list. Output: (family, source), or `native_terminal_style_invalid`.
pub fn font_for(list: &str) -> Result<(&'static str, FontSource), &'static str> {
    if list.len() > FONT_LIST_BYTES_MAX {
        return Err("native_terminal_style_invalid");
    }
    let present = |source: &FontSource| match source.file() {
        Some(path) => path.is_file(),
        None => matches!(source, FontSource::Built(faces) if !faces.is_empty()),
    };
    let found = list
        .split(',')
        .map(|name| {
            name.trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .to_ascii_lowercase()
        })
        .find_map(|name| {
            FAMILIES
                .iter()
                .find(|(css, _, source)| *css == name && present(source))
                .map(|(_, family, source)| (*family, *source))
        });
    let (family, source) = found.ok_or("native_terminal_style_invalid")?;
    assert!(present(&source));
    assert!(!family.is_empty());
    Ok((family, source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_colors_parse_the_token_forms() {
        let rgb = |r, g, b| Rgb { r, g, b };
        assert_eq!(css_color("#161513"), Some((rgb(0x16, 0x15, 0x13), 1.0)));
        assert_eq!(css_color("#fff"), Some((rgb(255, 255, 255), 1.0)));
        assert_eq!(css_color("#ff000080").map(|c| c.0), Some(rgb(255, 0, 0)));
        assert_eq!(
            css_color("rgba(255, 106, 69, 0.32)"),
            Some((rgb(255, 106, 69), 0.32))
        );
        assert_eq!(css_color(" rgb(1,2,3) "), Some((rgb(1, 2, 3), 1.0)));
        assert_eq!(css_color("rgba(1, 2, 3, 2)"), None);
        assert_eq!(css_color("rgb(256, 0, 0)"), None);
        assert_eq!(css_color("#12345"), None);
        assert_eq!(css_color("red"), None);
        assert_eq!(css_color("#+f+f+f"), None);
        assert_eq!(css_color("#+1+2+3+4"), None);
        assert_eq!(css_color(&"#".repeat(COLOR_BYTES_MAX + 1)), None);
    }

    #[test]
    fn the_selection_blends_over_the_cell_background() {
        let under = Rgb {
            r: 0x16,
            g: 0x15,
            b: 0x13,
        };
        let top = Rgb {
            r: 255,
            g: 106,
            b: 69,
        };
        assert_eq!(
            blend(top, 0.32, under),
            Rgb {
                r: 97,
                g: 48,
                b: 35
            }
        );
        assert_eq!(blend(top, 1.0, under), top);
        assert_eq!(blend(top, 0.0, under), under);
    }

    #[test]
    fn the_page_theme_matches_the_defaults_and_refuses_bad_colours() {
        let json = r##"{"background":"#161513","foreground":"#eeeae2","cursor":"#ff6a45",
            "cursorAccent":"#161513","selectionBackground":"rgba(255, 106, 69, 0.32)",
            "black":"#2a2723","red":"#f2867e","green":"#6cc08e","yellow":"#e3b45e",
            "blue":"#8fb3d9","magenta":"#d4a0c8","cyan":"#7fc4bd","white":"#d8d2c6",
            "brightBlack":"#8a8477","brightRed":"#ff9d94","brightGreen":"#8fd6aa",
            "brightYellow":"#f0c77a","brightBlue":"#a9c6e6","brightMagenta":"#e2b8d8",
            "brightCyan":"#9dd6cf","brightWhite":"#f6f2ea"}"##;
        let mut text: ThemeText = serde_json::from_str(json).expect("page theme");
        assert_eq!(Theme::from_text(&text), Ok(Theme::default()));
        text.cursor = "rgba(1, 2, 3, 0.5)".into();
        assert_eq!(
            Theme::from_text(&text),
            Err("native_terminal_style_invalid")
        );
        let extra = json.replace("\"brightWhite\"", "\"other\":\"#000\",\"brightWhite\"");
        assert!(serde_json::from_str::<ThemeText>(&extra).is_err());
    }

    #[test]
    fn cells_follow_the_xterm_rounding() {
        let jet = FaceEm {
            advance: 0.6,
            ascent: 1.02,
            descent: 0.3,
        };
        assert_eq!(cell_px(jet, 13.0, 1.0), (7.0, 17.0));
        assert_eq!(cell_px(jet, 13.0, 2.0), (15.0, 34.0));
        let menlo = FaceEm {
            advance: 1233.0 / 2048.0,
            ascent: 1901.0 / 2048.0,
            descent: 483.0 / 2048.0,
        };
        assert_eq!(cell_px(menlo, 13.0, 2.0), (15.0, 30.0));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn every_listed_family_is_drawn_and_listed_once() {
        let listed = families();
        assert_eq!(listed.first(), Some(&"JetBrains Mono"));
        for (at, family) in listed.iter().enumerate() {
            assert_eq!(font_for(family).expect("a font").0, *family);
            assert!(!listed[..at].contains(family), "{family}");
        }
    }

    #[test]
    fn every_light_colour_reads_on_the_light_background() {
        let light = |c: Rgb| {
            let part = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b)
        };
        let theme = light_theme();
        for color in theme
            .ansi
            .into_iter()
            .chain([theme.foreground, theme.cursor])
        {
            let ratio = (light(theme.background) + 0.05) / (light(color) + 0.05);
            assert!(ratio >= 4.5, "{color:?} {ratio}");
        }
    }

    #[test]
    fn a_style_checks_its_size_and_font() {
        let theme = Theme::default();
        let text = |size: f64, family: &str| StyleText {
            font_family: family.into(),
            font_size: size,
            cursor_blink: true,
            theme: ThemeText {
                background: "#161513".into(),
                foreground: "#eeeae2".into(),
                cursor: "#ff6a45".into(),
                cursor_accent: "#161513".into(),
                selection_background: "rgba(255, 106, 69, 0.32)".into(),
                black: "#2a2723".into(),
                red: "#f2867e".into(),
                green: "#6cc08e".into(),
                yellow: "#e3b45e".into(),
                blue: "#8fb3d9".into(),
                magenta: "#d4a0c8".into(),
                cyan: "#7fc4bd".into(),
                white: "#d8d2c6".into(),
                bright_black: "#8a8477".into(),
                bright_red: "#ff9d94".into(),
                bright_green: "#8fd6aa".into(),
                bright_yellow: "#f0c77a".into(),
                bright_blue: "#a9c6e6".into(),
                bright_magenta: "#e2b8d8".into(),
                bright_cyan: "#9dd6cf".into(),
                bright_white: "#f6f2ea".into(),
            },
        };
        #[cfg(target_os = "macos")]
        let (family, source) = ("Menlo", MENLO);
        #[cfg(not(target_os = "macos"))]
        let (family, source) = ("JetBrains Mono", FontSource::Built(&JETBRAINS_MONO));
        let style = Style::from_text(&text(13.0, family)).expect("a known family");
        assert_eq!(
            (style.family, style.font_px, style.blink),
            (family, 13.0, true)
        );
        assert_eq!(style.source, source);
        assert_eq!(style.theme, theme);
        for size in [5.9, 72.1, f64::NAN, f64::INFINITY] {
            assert_eq!(
                Style::from_text(&text(size, family)),
                Err("native_terminal_style_invalid")
            );
        }
        assert_eq!(
            Style::from_text(&text(13.0, "Courier")),
            Err("native_terminal_style_invalid")
        );
    }

    #[test]
    fn the_built_in_faces_are_truetype_files() {
        for face in JETBRAINS_MONO {
            assert_eq!(face[..4], [0, 1, 0, 0]);
            assert!(face.len() > 200_000 && face.len() < 300_000);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_first_known_installed_family_is_used() {
        let list = "\"JetBrains Mono\", ui-monospace, \"SF Mono\", Menlo, monospace";
        assert_eq!(font_for(list).map(|f| f.0), Ok("JetBrains Mono"));
        assert_eq!(
            font_for(list).map(|f| f.1),
            Ok(FontSource::Built(&JETBRAINS_MONO))
        );
        assert_eq!(font_for("ui-monospace").map(|f| f.0), Ok("Menlo"));
        assert_eq!(
            font_for("\"SF Mono\""),
            Err("native_terminal_style_invalid")
        );
        assert_eq!(font_for("Courier, Menlo").map(|f| f.0), Ok("Menlo"));
        assert_eq!(font_for("Courier"), Err("native_terminal_style_invalid"));
        let long = "x,".repeat(FONT_LIST_BYTES_MAX);
        assert_eq!(font_for(&long), Err("native_terminal_style_invalid"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn on_linux_monospace_is_dejavu_sans_mono_else_the_built_in_font() {
        let dejavu = DEJAVU_SANS_MONO
            .iter()
            .any(|source| source.file().is_some_and(|path| path.is_file()));
        let want = if dejavu {
            "DejaVu Sans Mono"
        } else {
            "JetBrains Mono"
        };
        for list in [
            "monospace",
            "ui-monospace",
            "Courier, monospace",
            "Menlo, ui-monospace",
        ] {
            assert_eq!(font_for(list).map(|f| f.0), Ok(want), "{list}");
        }
        let panel = "\"JetBrains Mono\", ui-monospace, \"SF Mono\", Menlo, monospace";
        assert_eq!(font_for(panel).map(|f| f.0), Ok("JetBrains Mono"));
        assert_eq!(font_for("Menlo"), Err("native_terminal_style_invalid"));
    }

    #[cfg(windows)]
    #[test]
    fn on_windows_ui_monospace_is_cascadia_mono_then_consolas_then_the_built_in_font() {
        let folder = fonts_folder().expect("the fonts folder");
        assert!(folder.is_absolute() && folder.is_dir());
        let present = |source: FontSource| source.file().is_some_and(|path| path.is_file());
        let want = if present(CASCADIA_MONO) {
            "Cascadia Mono"
        } else if present(CONSOLAS) {
            "Consolas"
        } else {
            "JetBrains Mono"
        };
        for list in [
            "ui-monospace",
            "monospace",
            "Courier, monospace",
            "Menlo, ui-monospace",
        ] {
            assert_eq!(font_for(list).map(|f| f.0), Ok(want), "{list}");
        }
        let panel = "\"JetBrains Mono\", ui-monospace, \"SF Mono\", Menlo, monospace";
        assert_eq!(font_for(panel).map(|f| f.0), Ok("JetBrains Mono"));
        assert_eq!(font_for("Menlo"), Err("native_terminal_style_invalid"));
    }
}
