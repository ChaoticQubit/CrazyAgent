//! The window follows the theme picked in Settings, so its bar and system menus match the
//! page.

use serde::Deserialize;
use tauri::{Runtime, Theme, Webview};

/// What the owner picked: the system's setting, or light or dark held.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    System,
    Light,
    Dark,
}

impl Choice {
    /// The theme the window is held to; none for System, which leaves it to the computer.
    fn held(self) -> Option<Theme> {
        match self {
            Choice::System => None,
            Choice::Light => Some(Theme::Light),
            Choice::Dark => Some(Theme::Dark),
        }
    }
}

/// Holds the calling window to a choice.
///
/// # Errors
///
/// `window_theme_failed` when the system refuses.
#[tauri::command]
pub fn window_theme<R: Runtime>(window: Webview<R>, choice: Choice) -> Result<(), String> {
    window
        .window()
        .set_theme(choice.held())
        .map_err(|_| "window_theme_failed".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_are_held_and_system_holds_neither() {
        let read = |word: &str| {
            serde_json::from_value::<Choice>(serde_json::json!(word)).map(Choice::held)
        };
        assert_eq!(read("dark").expect("a choice"), Some(Theme::Dark));
        assert_eq!(read("light").expect("a choice"), Some(Theme::Light));
        assert_eq!(read("system").expect("a choice"), None);
        assert!(read("neon").is_err());
    }
}
