use ratatui::style::{Color, Modifier, Style};

use super::*;

const ROLES: [Role; 7] = [
    Role::Heading,
    Role::Muted,
    Role::Accent,
    Role::Success,
    Role::Warning,
    Role::Error,
    Role::Running,
];

const CHOICES: [Colors; 4] = [
    Colors::FollowSystem,
    Colors::Dark,
    Colors::Light,
    Colors::Terminal,
];

fn seen(term: &str, no_color: &str, colorterm: &str) -> Option<Depth> {
    depth(|name| {
        let value = match name {
            "TERM" => term,
            "NO_COLOR" => no_color,
            "COLORTERM" => colorterm,
            _ => "-",
        };
        (value != "-").then(|| value.to_owned())
    })
}

#[test]
fn the_environment_decides_how_many_colors_are_used() {
    for (term, no_color, colorterm, wanted) in [
        ("dumb", "1", "truecolor", None),
        ("xterm-256color", "1", "truecolor", Some(Depth::NoColor)),
        ("xterm", "0", "-", Some(Depth::NoColor)),
        ("xterm", "", "TRUECOLOR", Some(Depth::TrueColor)),
        ("-", "-", "24Bit", Some(Depth::TrueColor)),
        ("tmux-256color", "-", "yes", Some(Depth::Ansi256)),
        ("xterm-256COLOR", "-", "-", Some(Depth::Ansi16)),
        ("DUMB", "-", " truecolor", Some(Depth::Ansi16)),
        ("-", "-", "-", Some(Depth::Ansi16)),
    ] {
        let found = seen(term, no_color, colorterm);
        assert_eq!(found, wanted, "{term} {no_color} {colorterm}");
    }
}

fn inks(theme: &Theme) -> [Option<Color>; 14] {
    [
        theme.paint.and_then(|style| style.fg),
        theme.paint.and_then(|style| style.bg),
        theme.text.fg,
        theme.heading.fg,
        theme.muted.fg,
        theme.accent.fg,
        theme.mark.fg,
        theme.success.fg,
        theme.warning.fg,
        theme.error.fg,
        theme.running.fg,
        theme.selection.fg,
        theme.selection.bg,
        theme.backdrop.fg,
    ]
}

fn full(hex: [u32; 14]) -> [Option<Color>; 14] {
    hex.map(|value| {
        let [_, red, green, blue] = value.to_be_bytes();
        Some(Color::Rgb(red, green, blue))
    })
}

fn indexed(numbers: [u8; 14]) -> [Option<Color>; 14] {
    numbers.map(|number| Some(Color::Indexed(number)))
}

#[test]
fn the_painted_themes_carry_the_signal_workshop_colors() {
    let dark = full([
        0xECE7DD, 0x161513, 0xECE7DD, 0xECE7DD, 0x9A958A, 0xFF6A45, 0xFF6A45, 0x4DB27A, 0xD9A033,
        0xF0607E, 0x4FB0D1, 0x161513, 0xFF6A45, 0x55514A,
    ]);
    let light = full([
        0x1B1A17, 0xF2EEE6, 0x1B1A17, 0x1B1A17, 0x6E6A60, 0xB9381C, 0xE5482D, 0x2D784C, 0x8F620D,
        0xB0244E, 0x1B7390, 0xFFFFFF, 0xC23A1E, 0xB9B3A7,
    ]);
    let dark_numbers = indexed([
        254, 233, 254, 254, 246, 209, 209, 72, 178, 204, 74, 233, 209, 239,
    ]);
    let light_numbers = indexed([
        234, 255, 234, 234, 242, 124, 160, 22, 94, 125, 24, 231, 124, 249,
    ]);
    for (depth, when_dark, when_light) in [
        (Depth::TrueColor, dark, light),
        (Depth::Ansi256, dark_numbers, light_numbers),
    ] {
        for (colors, system, wanted) in [
            (Colors::Dark, Appearance::Light, when_dark),
            (Colors::Light, Appearance::Dark, when_light),
            (Colors::FollowSystem, Appearance::Dark, when_dark),
            (Colors::FollowSystem, Appearance::Light, when_light),
        ] {
            let theme = Theme::new(depth, colors, system);
            assert_eq!(inks(&theme), wanted, "{depth:?} {colors:?} {system:?}");
            let page = theme.paint.and_then(|style| style.bg);
            assert_eq!(theme.backdrop.bg, page);
        }
    }
}

#[test]
fn painted_themes_weigh_headings_errors_and_the_selection() {
    let dark = Theme::new(Depth::TrueColor, Colors::Dark, Appearance::Dark);
    let weighted = |style: Style| style.add_modifier.contains(Modifier::BOLD);
    assert!(weighted(dark.heading) && weighted(dark.error) && weighted(dark.selection));
    for style in [
        dark.text,
        dark.muted,
        dark.accent,
        dark.selection_dim,
        dark.backdrop,
    ] {
        assert_eq!(style.add_modifier, Modifier::empty());
    }
    assert_eq!(dark.selection_dim.fg, Some(Color::Rgb(0xEC, 0xE7, 0xDD)));
    assert_eq!(dark.selection_dim.bg, Some(Color::Rgb(0x2E, 0x2B, 0x27)));
}

#[test]
fn sixteen_colors_leave_the_page_to_the_terminal() {
    let theme = Theme::new(Depth::Ansi16, Colors::Light, Appearance::Dark);
    for (colors, system) in [
        (Colors::Dark, Appearance::Light),
        (Colors::Terminal, Appearance::Dark),
    ] {
        assert_eq!(Theme::new(Depth::Ansi16, colors, system), theme);
    }
    for depth in [Depth::TrueColor, Depth::Ansi256] {
        assert_eq!(
            Theme::new(depth, Colors::Terminal, Appearance::Light),
            theme
        );
    }
    let bold = Style::new().add_modifier(Modifier::BOLD);
    let ink = |color| Style::new().fg(color);
    let wanted = Theme {
        paint: None,
        text: ink(Color::Reset),
        heading: bold,
        muted: ink(Color::DarkGray),
        accent: ink(Color::Red).add_modifier(Modifier::BOLD),
        mark: ink(Color::Red),
        success: ink(Color::Green),
        warning: ink(Color::Yellow),
        error: ink(Color::Magenta).add_modifier(Modifier::BOLD),
        running: ink(Color::Cyan),
        selection: bold.add_modifier(Modifier::REVERSED),
        selection_dim: Style::new().add_modifier(Modifier::UNDERLINED),
        backdrop: ink(Color::DarkGray),
    };
    assert_eq!(theme, wanted);
}

#[test]
fn no_color_tells_roles_apart_by_weight_alone() {
    let bare = Style::new();
    let bold = bare.add_modifier(Modifier::BOLD);
    let dim = bare.add_modifier(Modifier::DIM);
    let wanted = Theme {
        paint: None,
        text: bare,
        heading: bold,
        muted: dim,
        accent: bold,
        mark: bare,
        success: bare,
        warning: bare,
        error: bold,
        running: bare,
        selection: bold.add_modifier(Modifier::REVERSED),
        selection_dim: bare.add_modifier(Modifier::UNDERLINED),
        backdrop: dim,
    };
    for colors in CHOICES {
        assert_eq!(
            Theme::new(Depth::NoColor, colors, Appearance::Light),
            wanted
        );
    }
}

#[test]
fn each_role_reads_its_own_style() {
    let theme = Theme::new(Depth::TrueColor, Colors::Dark, Appearance::Dark);
    let wanted = [
        theme.heading,
        theme.muted,
        theme.accent,
        theme.success,
        theme.warning,
        theme.error,
        theme.running,
    ];
    assert_eq!(ROLES.map(|role| theme.style(role)), wanted);
}

#[test]
fn the_colors_choices_are_listed_with_their_labels_in_order() {
    let follow = if cfg!(target_os = "macos") {
        "Follow macOS"
    } else {
        "Follow system"
    };
    assert_eq!(Colors::default(), Colors::FollowSystem);
    assert_eq!(Colors::ALL.map(|(colors, _)| colors), CHOICES);
    let labels = Colors::ALL.map(|(_, label)| label);
    assert_eq!(labels, [follow, "Dark", "Light", "Terminal colors"]);
}
