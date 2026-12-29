//! What pages asked the client to remember, for as long as it runs.

/// The most pages whose text is held.
const KEPT_MAX: usize = 64;

#[derive(PartialEq, Eq)]
struct Id {
    plugin: String,
    page: String,
    target: Option<String>,
}

/// One text by plugin, page and project, the one changed longest ago first.
#[derive(Default)]
pub(crate) struct Kept {
    held: Vec<(Id, String)>,
}

fn id(plugin: &str, page: &str, target: Option<&str>) -> Id {
    Id {
        plugin: plugin.to_owned(),
        page: page.to_owned(),
        target: target.map(str::to_owned),
    }
}

impl Kept {
    pub(crate) fn read(&self, plugin: &str, page: &str, target: Option<&str>) -> Option<String> {
        let wanted = id(plugin, page, target);
        let found = self.held.iter().find(|(held, _)| *held == wanted);
        found.map(|(_, text)| text.clone())
    }

    /// Holds a page's text. No text changes nothing and an empty one forgets the page.
    pub(crate) fn write(
        &mut self,
        plugin: &str,
        page: &str,
        target: Option<&str>,
        text: Option<String>,
    ) {
        let Some(text) = text else {
            return;
        };
        let wanted = id(plugin, page, target);
        if self
            .held
            .iter()
            .any(|(held, old)| *held == wanted && *old == text)
        {
            return;
        }
        self.held.retain(|(held, _)| *held != wanted);
        if !text.is_empty() {
            self.held.push((wanted, text));
        }
        if self.held.len() > KEPT_MAX {
            self.held.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sixty_fifth_page_forgets_the_one_changed_longest_ago() {
        let mut kept = Kept::default();
        for at in 0..KEPT_MAX {
            kept.write("p", &at.to_string(), None, Some("x".into()));
        }
        kept.write("p", "0", None, Some("y".into()));
        kept.write("p", "new", None, Some("z".into()));
        assert_eq!(kept.read("p", "0", None).as_deref(), Some("y"));
        assert_eq!(kept.read("p", "1", None), None);
        kept.write("p", "0", None, None);
        assert_eq!(kept.read("p", "0", None).as_deref(), Some("y"));
        kept.write("p", "0", None, Some(String::new()));
        assert_eq!(kept.read("p", "0", None), None);
    }
}
