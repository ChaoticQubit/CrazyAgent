//! Where the terminal client is: home, the clone or metrics page, one project's tab or a Settings area. The rules of
//! the desktop shell's `route.js` and `go.js`.

const ID_BYTES_MAX: usize = 256;
const SEGMENT_BYTES_MAX: usize = 64;

/// The Settings area opened when none is asked for.
pub const DEFAULT_AREA: &str = "accounts";

/// One place in the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Home,
    Clone,
    Metrics,
    Project { id: String, tab: String },
    Settings { area: String },
}

fn is_segment(word: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    (1..=SEGMENT_BYTES_MAX).contains(&word.len())
        && word.bytes().all(|byte| plain(byte) || byte == b'-')
        && word.bytes().next().is_some_and(plain)
}

impl Route {
    /// The route an action id asks for. Input: the id. Output: the route of a `go:home`,
    /// `go:clone`, `go:metrics`, `go:settings:<area>` or `go:project:<tab>:<id>` id, none for any other id.
    pub fn of_action(id: &str) -> Option<Self> {
        let asked = id.strip_prefix("go:")?;
        let mut parts = asked.splitn(3, ':');
        let name = parts.next()?;
        let segment = parts.next().filter(|segment| !segment.is_empty());
        let rest = parts.next();
        match (name, segment, rest) {
            ("home", None, None) => Some(Self::Home),
            ("clone", None, None) => Some(Self::Clone),
            ("metrics", None, None) => Some(Self::Metrics),
            ("settings", Some(area), None) if is_segment(area) => {
                Some(Self::Settings { area: area.into() })
            }
            ("project", Some(tab), Some(project)) if is_segment(tab) => {
                let named = (1..=ID_BYTES_MAX).contains(&project.len())
                    && !project.chars().any(|c| c.is_control());
                named.then(|| Self::Project {
                    id: project.into(),
                    tab: tab.into(),
                })
            }
            _ => None,
        }
    }

    /// The key a placement row's route is matched against. Output: the key.
    pub fn key(&self) -> String {
        match self {
            Self::Home => "home".into(),
            Self::Clone => "clone".into(),
            Self::Metrics => "metrics".into(),
            Self::Project { tab, .. } => format!("project/{tab}"),
            Self::Settings { area } => format!("settings/{area}"),
        }
    }

    /// Whether a placement row's route covers this place. Input: the row's pattern. Output:
    /// the answer.
    pub fn matches(&self, pattern: &str) -> bool {
        pattern == "*" || pattern == self.key()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_go_action_names_its_route_and_anything_else_names_none() {
        assert_eq!(Route::of_action("go:home"), Some(Route::Home));
        assert_eq!(Route::of_action("go:clone"), Some(Route::Clone));
        assert_eq!(
            Route::of_action("go:metrics").map(|route| route.key()),
            Some("metrics".to_owned())
        );
        assert!(Route::Clone.matches("clone") && !Route::Clone.matches("home"));
        assert_eq!(
            Route::of_action("go:settings:github"),
            Some(Route::Settings {
                area: "github".into()
            })
        );
        assert_eq!(
            Route::of_action("go:project:questions:p:1"),
            Some(Route::Project {
                id: "p:1".into(),
                tab: "questions".into()
            })
        );
        for refused in [
            "go:home:x",
            "go:clone:x",
            "go:metrics:x",
            "go:settings",
            "go:settings:Bad",
            "go:settings:-a",
            "go:project:questions",
            "go:project:questions:",
            "go:project:questions:a\u{1b}[2J",
            "go:elsewhere",
            "answer:1",
        ] {
            assert_eq!(Route::of_action(refused), None, "{refused}");
        }
    }
}
