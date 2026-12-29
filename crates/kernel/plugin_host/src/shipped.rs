pub(crate) const BUNDLED: [(&str, &str); 3] = [
    ("openai", include_str!("../bundled/openai/plugin.toml")),
    ("voyage", include_str!("../bundled/voyage/plugin.toml")),
    ("ollama", include_str!("../bundled/ollama/plugin.toml")),
];

/// The plugins that ship with the app, in screen order, as (name, plugin.toml text) pairs.
/// They are trusted by shipping, start off, and turn on and off but are never removed.
pub fn bundled() -> &'static [(&'static str, &'static str)] {
    &BUNDLED
}
