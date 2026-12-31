use serde_json::{Value, json};

use super::{Phase, Session};

#[cfg(all(test, unix))]
#[path = "skills_tests.rs"]
mod tests;

/// The call that copies the owner's own skills, all of whose files the owner's answer covers.
pub(super) const IMPORT: &str = "packs.import_skills";

/// The call that has the host look at those files without copying any.
const LOOK: &str = "packs.look_skills";

/// What the sheet says for a skill the host did not read.
const UNREAD: &str = "Its files could not be read.";

/// Why a skill will not be imported, for its row of the sheet. Input: the code the host's look
/// gave, or none when the look itself failed. Output: the sentence.
pub(super) fn why(problem: &Value) -> &'static str {
    let Some(code) = problem.as_str() else {
        return UNREAD;
    };
    match code {
        "folders_changed" => "A file changed while it was read.",
        "folders_empty" => "That folder has no files to keep.",
        "folders_failed" => UNREAD,
        "folders_gone" => "It is no longer there.",
        "folders_later" => "There was no time left to look at its files.",
        "folders_left_out" => {
            "Every file there is hidden, or it or its folder has a name that looks like a key."
        }
        "folders_link" => "That folder holds a link or a second name of a file.",
        "folders_name" => "A file name in that folder hides characters.",
        "folders_special" => "That folder holds something that is not a plain file.",
        "folders_too_large" => "A folder can be up to 200 files, 8 MB and 8 folders deep.",
        "folders_unsafe" => {
            "It leads to your home folder, the app's data or a place with your keys or sign-ins."
        }
        "folders_unsupported" => "Skills and hooks can't be added on Windows yet.",
        _ => "The app can't use it.",
    }
}

impl Session {
    /// Has the host look at the skills of an import, so the owner's answer holds only for the
    /// files that are there now. Each skill of the input gets the digest of them and the look's
    /// reason when it was not read, whatever the page sent. The host does not import one with no
    /// digest and reports that reason.
    /// Inputs: the plugin and the input the owner is asked to confirm. Output: that input as the
    /// sheet draws it, each skill with its real place when a link leads there, or why it could
    /// not be read.
    pub(super) async fn look_at_skills(&self, plugin: &str, input: &mut Value) -> Value {
        let sent = input["skills"].as_array_mut().into_iter().flatten();
        for skill in sent.filter_map(Value::as_object_mut) {
            for field in ["digest", "problem"] {
                skill.insert(field.to_owned(), Value::Null);
            }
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
            let problem = seen["problem"].as_str().map_or(Value::Null, Value::from);
            skill.insert("problem".to_owned(), problem);
        }
        shown
    }
}
