use std::fs;
use std::sync::{Arc, Mutex, PoisonError};

use kernel_storage::questions::{ClosedBy, NewQuestion};

use sdk::Refusal;
use sdk::generated::agents::Provide as _;
use sdk::generated::context_rows::Edits;

use super::*;
use crate::agents::desk::{Briefing, Desk, Outcome};
use crate::agents::tests::Case;

const PLUGIN: &str = "agents";

const CLAUDE: &str = "#!/bin/sh\n\
prev=\n\
for word in \"$@\"; do\n\
  if [ \"$prev\" = --append-system-prompt-file ]; then echo BEGIN; /bin/cat \"$word\"; echo END; fi\n\
  prev=$word\n\
done\n\
while read -r line; do printf 'got %s\\n' \"$line\"; done\n";

const CODEX: &str = "#!/bin/sh\n\
echo BEGIN; /bin/cat \"$CODEX_HOME/config.toml\"; /bin/cat \"$CODEX_HOME/AGENTS.md\"; echo END\n\
while read -r line; do :; done\n";

#[derive(Clone)]
struct Words(Arc<Mutex<(String, Edits)>>);

impl Words {
    fn of(owner: &str) -> Self {
        Self(Arc::new(Mutex::new((owner.to_owned(), Edits::NextMessage))))
    }

    fn set(&self, owner: &str, edits: Edits) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = (owner.to_owned(), edits);
    }
}

impl Desk for Words {
    fn briefing(&self, _: &str) -> Result<Briefing, Refusal> {
        let held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Briefing {
            owner: held.0.clone(),
            edits: held.1,
        })
    }

    fn ask(&self, _: &str, _: &NewQuestion) -> Result<u64, Refusal> {
        Err(Refusal::Failed {
            code: "no_questions".to_owned(),
        })
    }

    fn outcome(&self, _: u64) -> Result<Outcome, Refusal> {
        Ok(Outcome::Dismissed)
    }

    fn close(&self, _: u64, _: ClosedBy) -> Result<(), Refusal> {
        Ok(())
    }

    fn end(&self, _: Option<&str>) -> Result<(), Refusal> {
        Ok(())
    }
}

fn briefed(words: &Words) -> Case {
    let mut case = Case::new();
    case.fake("claude", CLAUDE);
    case.fake("codex", CODEX);
    case.caps = case.restarted().with_desk(Arc::new(words.clone()));
    case
}

fn kept(case: &Case, agent: &str) -> String {
    fs::read_to_string(kept_file(&case.state_root(), agent)).expect("kept")
}

#[test]
fn a_claude_launch_and_restart_get_the_set_then_the_owners_text() {
    let words = Words::of("# Owner\n\nUse tabs.\n");
    let case = briefed(&words);
    let agent = case.start().expect("started");
    case.printed(&agent, "END");
    let given = kept(&case, &agent.id);
    case.printed(&agent, &format!("BEGIN\n{given}END"));
    let landing = given.find("## How your work lands").expect("landing");
    assert!(landing < given.find("Use tabs.").expect("owner"));

    words.set("# Owner\n\nUse spaces.\n", Edits::NextMessage);
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("restarted");
    case.printed(&agent, "END");
    case.printed(&agent, "Use spaces.");
    assert!(kept(&case, &agent.id).contains("Use spaces."));
}

#[test]
fn a_follow_up_carries_an_edit_once_and_only_when_edits_go_with_messages() {
    let words = Words::of("# Owner\n\nUse tabs.\n");
    let case = briefed(&words);
    let agent = case.start().expect("started");
    case.printed(&agent, "END");

    words.set("# Owner\n\nUse spaces.\n", Edits::Restart);
    case.caps
        .send(PLUGIN, agent.id.clone(), "first".into())
        .expect("sent");
    case.printed(&agent, "\"content\":\"first\"");

    words.set("# Owner\n\nUse spaces.\n", Edits::NextMessage);
    case.caps
        .send(PLUGIN, agent.id.clone(), "second".into())
        .expect("sent");
    case.printed(&agent, "second");
    case.caps
        .send(PLUGIN, agent.id.clone(), "third".into())
        .expect("sent");
    case.printed(&agent, "\"content\":\"third\"");
    assert_eq!(kept(&case, &agent.id).matches("Use spaces.").count(), 1);
    let given = case.caps.given(PLUGIN, agent.id.clone()).expect("read");
    assert_eq!(given.chunks.concat(), kept(&case, &agent.id));
    assert!(!given.more);
    assert!(case.caps.given(PLUGIN, "../../etc".into()).is_err());
}

#[test]
fn a_codex_launch_gets_the_set_as_developer_instructions_and_the_owners_text_as_agents_md() {
    let words = Words::of("# Owner\n\nSay \"hi\" \u{7f}\\ once.\n");
    let case = briefed(&words);
    let agent = case
        .caps
        .start(PLUGIN, "p1".into(), "codex".into(), "fix the thing".into())
        .expect("started");
    case.printed(&agent, "END");
    let home = case.agent_homes().pop().expect("a home");
    let config = fs::read_to_string(home.join("config.toml")).expect("config");
    let table: toml::Table = toml::from_str(&config).expect("toml");
    let set = table["developer_instructions"].as_str().expect("set");
    let owner = fs::read_to_string(home.join("AGENTS.md")).expect("owner");
    assert_eq!(owner, "# Owner\n\nSay \"hi\" \u{7f}\\ once.\n");
    assert_eq!(kept(&case, &agent.id), format!("{set}\n{owner}"));
}
