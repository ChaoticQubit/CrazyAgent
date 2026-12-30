use serde_json::{Value, json};

use super::{Phase, Session};

#[cfg(test)]
#[path = "skills_tests.rs"]
mod tests;

/// The call that copies the owner's own skills, all of whose files the owner's answer covers.
pub(super) const IMPORT: &str = "packs.import_skills";

/// The call that has the host look at those files without copying any.
const LOOK: &str = "packs.look_skills";

/// The code of a skill the host had no time to look at.
pub(super) const LATER: &str = "folders_later";

impl Session {
    /// Has the host look at the skills of an import, so the owner's answer holds only for the
    /// files that are there now. Each skill of the input gets the digest of them, whatever the
    /// page sent, and none when the host could not read it, which the host then does not import.
    /// Inputs: the plugin and the input the owner is asked to confirm. Output: that input as the
    /// sheet draws it, each skill with its real place when a link leads there, or why it could
    /// not be read.
    pub(super) async fn look_at_skills(&self, plugin: &str, input: &mut Value) -> Value {
        let sent = input["skills"].as_array_mut().into_iter().flatten();
        for skill in sent.filter_map(Value::as_object_mut) {
            skill.insert("digest".to_owned(), Value::Null);
        }
        let asked = json!({ "skills": input["skills"] });
        let looked = Box::pin(self.call(plugin, Phase::Act, LOOK, &asked)).await;
        let looked = looked["reply"]["ok"].as_array();
        let mut shown = input.clone();
        if let Some(fields) = shown.as_object_mut() {
            fields.entry("project").or_insert(Value::Null);
        }
        let skills = input["skills"].as_array_mut().into_iter().flatten();
        let drawn = shown["skills"].as_array_mut().into_iter().flatten();
        for (at, (skill, drawn)) in skills.zip(drawn).enumerate() {
            let seen = looked.and_then(|all| all.get(at)).unwrap_or(&Value::Null);
            let (Some(skill), Some(drawn)) = (skill.as_object_mut(), drawn.as_object_mut()) else {
                continue;
            };
            let digest = seen["digest"].as_str().map_or(Value::Null, Value::from);
            for field in ["place", "problem"] {
                drawn.insert(field.to_owned(), seen[field].clone());
            }
            drawn.insert("digest".to_owned(), digest.clone());
            skill.insert("digest".to_owned(), digest);
        }
        shown
    }
}
