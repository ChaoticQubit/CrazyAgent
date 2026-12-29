use ratatui::style::{Color, Modifier, Style};

mod appearance;

pub use appearance::system_appearance;

/// How many colors the terminal shows, read once at start.
/// Input: environment variables through `depth`. Output: one of four depths;
/// a dumb terminal has no depth and the TUI does not start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    TrueColor,
    Ansi256,
    Ansi16,
    NoColor,
}

/// The follow choice's label on macOS.
#[cfg(target_os = "macos")]
const FOLLOW_LABEL: &str = "Follow macOS";
/// The follow choice's label on Windows and Linux.
#[cfg(not(target_os = "macos"))]
const FOLLOW_LABEL: &str = "Follow system";

/// The owner's "Colors" choice in Profile.
/// Input: the saved choice. Output: which palette the theme uses; the follow
/// choice takes this computer's light or dark setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Colors {
    #[default]
    FollowSystem,
    Dark,
    Light,
    Terminal,
}

impl Colors {
    /// Every choice in display order with its label, for the Profile radio row.
    /// Input: none. Output: the four choices and their plain labels.
    pub const ALL: [(Colors, &'static str); 4] = [
        (Colors::FollowSystem, FOLLOW_LABEL),
        (Colors::Dark, "Dark"),
        (Colors::Light, "Light"),
        (Colors::Terminal, "Terminal colors"),
    ];
}

/// Light or dark appearance, from the choice or from the system setting.
/// Input: none. Output: which half of the Signal workshop palette applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    Dark,
    Light,
}

/// Every color role a widget can ask the theme for.
/// Input: none. Output: a role name; `Theme::style` maps it to a style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Heading,
    Muted,
    Accent,
    Success,
    Warning,
    Error,
    Running,
}

/// Reads how many colors the terminal shows from TERM, NO_COLOR and COLORTERM.
/// Input: an environment lookup. Output: the depth, or none for a dumb terminal,
/// where the TUI does not start.
pub fn depth(var: impl Fn(&str) -> Option<String>) -> Option<Depth> {
    let read = |name| var(name).unwrap_or_default();
    let term = read("TERM");
    (term != "dumb").then(|| {
        if !read("NO_COLOR").is_empty() {
            return Depth::NoColor;
        }
        let claimed = read("COLORTERM");
        let full = ["truecolor", "24bit"]
            .iter()
            .any(|word| claimed.eq_ignore_ascii_case(word));
        match full {
            true => Depth::TrueColor,
            false if term.contains("256color") => Depth::Ansi256,
            false => Depth::Ansi16,
        }
    })
}

/// The resolved palette: one style per role, plus the background to paint.
/// Input: built by `Theme::new` from depth, choice and appearance. Output:
/// styles every widget uses; no widget names a color directly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub paint: Option<Style>,
    pub text: Style,
    pub heading: Style,
    pub muted: Style,
    pub accent: Style,
    pub mark: Style,
    pub success: Style,
    pub warning: Style,
    pub error: Style,
    pub running: Style,
    pub selection: Style,
    pub selection_dim: Style,
    pub backdrop: Style,
}

struct Palette<C> {
    bg: C,
    fg: C,
    muted: C,
    accent: C,
    mark: C,
    success: C,
    warning: C,
    error: C,
    running: C,
    selection: (C, C),
    selection_dim: (C, C),
    backdrop: C,
}

const fn rgb(hex: u32) -> Color {
    let [_, red, green, blue] = hex.to_be_bytes();
    Color::Rgb(red, green, blue)
}

const DARK_RGB: Palette<u32> = Palette {
    bg: 0x161513,
    fg: 0xECE7DD,
    muted: 0x9A958A,
    accent: 0xFF6A45,
    mark: 0xFF6A45,
    success: 0x4DB27A,
    warning: 0xD9A033,
    error: 0xF0607E,
    running: 0x4FB0D1,
    selection: (0x161513, 0xFF6A45),
    selection_dim: (0xECE7DD, 0x2E2B27),
    backdrop: 0x55514A,
};

const LIGHT_RGB: Palette<u32> = Palette {
    bg: 0xF2EEE6,
    fg: 0x1B1A17,
    muted: 0x6E6A60,
    accent: 0xB9381C,
    mark: 0xE5482D,
    success: 0x2D784C,
    warning: 0x8F620D,
    error: 0xB0244E,
    running: 0x1B7390,
    selection: (0xFFFFFF, 0xC23A1E),
    selection_dim: (0x1B1A17, 0xE1DACD),
    backdrop: 0xB9B3A7,
};

const DARK_256: Palette<u8> = Palette {
    bg: 233,
    fg: 254,
    muted: 246,
    accent: 209,
    mark: 209,
    success: 72,
    warning: 178,
    error: 204,
    running: 74,
    selection: (233, 209),
    selection_dim: (254, 236),
    backdrop: 239,
};

const LIGHT_256: Palette<u8> = Palette {
    bg: 255,
    fg: 234,
    muted: 242,
    accent: 124,
    mark: 160,
    success: 22,
    warning: 94,
    error: 125,
    running: 24,
    selection: (231, 124),
    selection_dim: (234, 253),
    backdrop: 249,
};

impl Theme {
    /// Picks the styles for one terminal and one Colors choice.
    /// Inputs: color depth, the owner's choice and the system appearance used by
    /// the follow choice. Output: painted Signal workshop roles in truecolor and 256,
    /// the terminal's own 16 colors, or modifiers only for NO_COLOR.
    pub fn new(depth: Depth, colors: Colors, system: Appearance) -> Self {
        let light = match colors {
            Colors::Light => true,
            Colors::Dark => false,
            Colors::FollowSystem | Colors::Terminal => system == Appearance::Light,
        };
        match depth {
            Depth::NoColor => Self::plain(),
            Depth::Ansi16 => Self::sixteen(),
            _ if colors == Colors::Terminal => Self::sixteen(),
            Depth::TrueColor => Self::painted(if light { &LIGHT_RGB } else { &DARK_RGB }, rgb),
            Depth::Ansi256 => {
                Self::painted(if light { &LIGHT_256 } else { &DARK_256 }, Color::Indexed)
            }
        }
    }

    /// Returns the style for one role.
    /// Input: the role. Output: its style in this theme.
    pub fn style(&self, role: Role) -> Style {
        match role {
            Role::Heading => self.heading,
            Role::Muted => self.muted,
            Role::Accent => self.accent,
            Role::Success => self.success,
            Role::Warning => self.warning,
            Role::Error => self.error,
            Role::Running => self.running,
        }
    }

    fn painted<C: Copy>(palette: &Palette<C>, color: impl Fn(C) -> Color) -> Self {
        let ink = |one: C| Style::new().fg(color(one));
        let band = |(over, under): (C, C)| ink(over).bg(color(under));
        let bold = Modifier::BOLD;
        Self {
            paint: Some(band((palette.fg, palette.bg))),
            backdrop: band((palette.backdrop, palette.bg)),
            selection: band(palette.selection).add_modifier(bold),
            selection_dim: band(palette.selection_dim),
            text: ink(palette.fg),
            heading: ink(palette.fg).add_modifier(bold),
            muted: ink(palette.muted),
            accent: ink(palette.accent),
            mark: ink(palette.mark),
            success: ink(palette.success),
            warning: ink(palette.warning),
            error: ink(palette.error).add_modifier(bold),
            running: ink(palette.running),
        }
    }

    fn plain() -> Self {
        let bare = Style::new();
        let bold = bare.add_modifier(Modifier::BOLD);
        let dim = bare.add_modifier(Modifier::DIM);
        Self {
            paint: None,
            backdrop: dim,
            selection: bold.add_modifier(Modifier::REVERSED),
            selection_dim: bare.add_modifier(Modifier::UNDERLINED),
            text: bare,
            heading: bold,
            muted: dim,
            accent: bold,
            mark: bare,
            success: bare,
            warning: bare,
            error: bold,
            running: bare,
        }
    }

    fn sixteen() -> Self {
        let ink = |color| Style::new().fg(color);
        let strong = |color| ink(color).add_modifier(Modifier::BOLD);
        Self {
            text: ink(Color::Reset),
            muted: ink(Color::DarkGray),
            backdrop: ink(Color::DarkGray),
            accent: strong(Color::Red),
            mark: ink(Color::Red),
            success: ink(Color::Green),
            warning: ink(Color::Yellow),
            error: strong(Color::Magenta),
            running: ink(Color::Cyan),
            ..Self::plain()
        }
    }
}

#[cfg(test)]
mod tests;
