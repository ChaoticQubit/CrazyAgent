//! How the owner chose the native terminals to look: the font, its size and the colours. The
//! page names a choice from closed lists and every view draws it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use native_terminal::host;
use native_terminal::style::{
    FONT_PX_MAX, FONT_PX_MIN, Style, Theme, families, font_for, light_theme,
};
use tauri::{AppHandle, State};

/// One checked choice. The default is what a new install draws.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Chosen {
    font: &'static str,
    size: f64,
    light: bool,
}

impl Default for Chosen {
    fn default() -> Chosen {
        Chosen {
            font: "JetBrains Mono",
            size: 13.0,
            light: false,
        }
    }
}

/// Checks a choice the page names. A font this system does not list, as one uninstalled since it
/// was chosen, is drawn in the default font, with the size and colours kept.
///
/// # Errors
///
/// `native_terminal_style_invalid` for a size out of bounds or another word for the colours.
fn checked(font: &str, size: f64, colours: &str) -> Result<Chosen, &'static str> {
    let refused = "native_terminal_style_invalid";
    let font = families()
        .into_iter()
        .find(|family| *family == font)
        .unwrap_or(Chosen::default().font);
    if !(FONT_PX_MIN..=FONT_PX_MAX).contains(&size) {
        return Err(refused);
    }
    let light = match colours {
        "light" => true,
        "dark" => false,
        _ => return Err(refused),
    };
    Ok(Chosen { font, size, light })
}

impl Chosen {
    /// The style the renderer takes for this choice.
    fn style(self) -> Result<Style, &'static str> {
        let (family, source) = font_for(self.font).or_else(|_| font_for(Chosen::default().font))?;
        let theme = if self.light {
            light_theme()
        } else {
            Theme::default()
        };
        Ok(Style {
            family,
            source,
            font_px: self.size,
            blink: true,
            theme,
        })
    }
}

/// What every terminal of this run of the app is drawn with, and whether typing in one reaches
/// its program.
#[derive(Default)]
pub struct Look(Mutex<Chosen>, AtomicBool);

impl Look {
    /// Whether the owner's keys and paste in a view reach its program.
    pub fn typing(&self) -> bool {
        !self.1.load(Ordering::Acquire)
    }

    fn chosen(&self) -> Chosen {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The style a view opens with.
    ///
    /// # Errors
    ///
    /// `native_terminal_style_invalid` when the chosen font can no longer be read.
    pub fn style(&self) -> Result<Style, &'static str> {
        self.chosen().style()
    }
}

/// The fonts a terminal can be drawn with on this system.
#[tauri::command]
pub fn terminal_fonts() -> Vec<&'static str> {
    families()
}

/// Says whether typing in a view opened later reaches its program, or only the message box
/// does.
#[tauri::command]
pub fn terminal_input(look: State<'_, Look>, typing: bool) {
    look.1.store(!typing, Ordering::Release);
}

/// Keeps a choice for every view opened later and redraws the open ones with it. Output: the
/// font they are drawn with.
///
/// # Errors
///
/// `native_terminal_style_invalid` for a choice outside the lists, or the views' own code,
/// with the earlier choice kept.
#[tauri::command]
pub async fn terminal_style(
    app: AppHandle,
    look: State<'_, Look>,
    font: String,
    size: f64,
    colours: String,
) -> Result<&'static str, String> {
    let chosen = checked(&font, size, &colours)?;
    let style = chosen.style()?;
    host::on_main(&app, move |_| host::style(style))
        .await
        .and_then(|done| done)?;
    *look.0.lock().unwrap_or_else(PoisonError::into_inner) = chosen;
    Ok(chosen.font)
}

#[cfg(test)]
mod tests {
    use super::*;
    use native_terminal::style::css_color;

    #[test]
    fn a_new_install_draws_the_bundled_font_dark_at_thirteen() {
        let style = Look::default().style().expect("a style");
        assert_eq!(style.family, "JetBrains Mono");
        assert_eq!(style.font_px, 13.0);
        assert_eq!(style.theme, Theme::default());
        assert!(Look::default().typing());
    }

    #[test]
    fn a_choice_from_the_lists_is_drawn() {
        let style = checked("JetBrains Mono", 16.0, "light")
            .expect("a choice")
            .style()
            .expect("a style");
        assert_eq!((style.font_px, style.theme), (16.0, light_theme()));
        for family in families() {
            assert!(checked(family, 12.0, "dark").is_ok(), "{family}");
        }
    }

    #[test]
    fn a_font_this_system_does_not_list_keeps_the_size_and_colours() {
        for font in ["Comic Sans MS", "jetbrains mono, menlo", ""] {
            let chosen = checked(font, 16.0, "light").expect(font);
            assert_eq!(chosen.font, "JetBrains Mono", "{font}");
            assert_eq!((chosen.size, chosen.light), (16.0, true), "{font}");
        }
    }

    #[test]
    fn a_choice_outside_the_lists_is_refused() {
        for (font, size, colours) in [
            ("JetBrains Mono", 5.0, "dark"),
            ("JetBrains Mono", 73.0, "dark"),
            ("JetBrains Mono", f64::NAN, "dark"),
            ("JetBrains Mono", 13.0, "app"),
            ("JetBrains Mono", 13.0, "#ffffff"),
        ] {
            assert_eq!(
                checked(font, size, colours),
                Err("native_terminal_style_invalid"),
                "{font} {size} {colours}"
            );
        }
    }

    #[test]
    fn the_terminal_colours_are_the_page_tokens() {
        let css = include_str!("../frontend/page.css");
        let light = css
            .find(":root[data-terminal=\"light\"]")
            .expect("the light block");
        for (block, theme) in [(css, Theme::default()), (&css[light..], light_theme())] {
            let token = |name: &str| {
                let from = block
                    .find(&format!("--terminal-{name}:"))
                    .expect("the token");
                let value = block[from..]
                    .split([':', ';'])
                    .nth(1)
                    .expect("a value")
                    .trim();
                css_color(value).expect("a colour").0
            };
            assert_eq!(theme.background, token("bg"));
            assert_eq!(theme.foreground, token("fg"));
            assert_eq!(theme.cursor, token("cursor"));
        }
        assert_eq!(
            Theme::default().background,
            css_color("#161513").expect("a colour").0
        );
    }
}
