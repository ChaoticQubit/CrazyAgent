use std::fs;
use std::sync::{Arc, Mutex, PoisonError};

use kernel_storage::questions::{ClosedBy, NewQuestion};

use sdk::Refusal;
use sdk::generated::agents::Provide as _;
use sdk::generated::context_rows::Edits;

use super::*;
use crate::agents::desk::{Briefing, Desk, Outcome};
use crate::agents::tests::Case;
#[cfg(target_os = "macos")]
use crate::agents::tests::policy::under;
#[cfg(target_os = "macos")]
use crate::project_policy::new_project_policy;
#[cfg(target_os = "macos")]
use kernel_sandbox::policy::AgentPolicy;
#[cfg(target_os = "macos")]
use kernel_sandbox::shared_folders::{SharedAccess, SharedFolders, SharedScope};

const PLUGIN: &str = "agents";

const CLAUDE: &str = "#!/bin/sh\n\
prev=\n\
for word in \"$@\"; do\n\
  if [ \"$prev\" = --append-system-prompt-file ]; then echo BEGIN; /bin/cat \"$word\"; echo END; fi\n\
  prev=$word\n\
done\n\
while read -r line; do printf 'got %s\\n' \"$line\"; done\n";

const CODEX: &str = "#!/bin/sh\n\
echo BEGIN\n\
prev=\n\
for word in \"$@\"; do\n\
  [ \"$prev\" = -c ] && case $word in developer_instructions=*) printf '%s\\n' \"$word\" | /usr/bin/tee \"$CODEX_HOME/told\";; esac\n\
  prev=$word\n\
done\n\
/bin/cat \"$CODEX_HOME/AGENTS.md\"; echo END\n\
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
    let told = match given.split_once("\n## Given at launch\n") {
        Some((told, listed)) => {
            assert_eq!(listed, "\n- crazyagent-team: ask, remember, recall\n");
            told
        }
        None => given.as_str(),
    };
    assert_eq!(given != told, cfg!(target_os = "macos"));
    case.printed(&agent, &format!("BEGIN\n{told}END"));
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
    assert!(!home.join("config.toml").exists());
    let told = fs::read_to_string(home.join("told")).expect("told in a word");
    let table: toml::Table = toml::from_str(&told).expect("toml");
    let set = table["developer_instructions"].as_str().expect("set");
    let owner = fs::read_to_string(home.join("AGENTS.md")).expect("owner");
    assert_eq!(owner, "# Owner\n\nSay \"hi\" \u{7f}\\ once.\n");
    let listed = match cfg!(target_os = "macos") {
        true => "\n## Given at launch\n\n- crazyagent-team: ask, remember, recall\n",
        false => "",
    };
    assert_eq!(kept(&case, &agent.id), format!("{set}\n{owner}{listed}"));
}

#[test]
fn instructions_too_long_for_one_word_are_refused_and_never_cut() {
    let home = tempfile::tempdir().expect("a folder");
    let told = Given {
        note: "",
        set: "x".repeat(WORD_BYTES_MAX),
        owner: "mine".to_owned(),
        added: String::new(),
        listed: String::new(),
    };
    let mut words = vec!["app-server".to_owned()];
    let refused = told.hand_over(true, home.path(), &mut words);
    assert_eq!(
        refused.map_err(|error| error.kind()),
        Err(std::io::ErrorKind::ArgumentListTooLong)
    );
    assert_eq!(words, ["app-server"]);
    assert!(!home.path().join("AGENTS.md").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn an_agent_reaches_and_is_told_the_shared_folders_saved_when_it_starts() {
    let shared = |scope, name: &str| AgentPolicy {
        shared_folders: SharedFolders {
            scope,
            chosen: vec![name.to_owned()],
            ..SharedFolders::default()
        },
        ..new_project_policy()
    };
    let (mut case, saved) = under(shared(SharedScope::None, "data"));
    let mut caps = case.restarted().with_desk(Arc::new(Words::of("")));
    std::mem::swap(&mut caps.projects, &mut case.caps.projects);
    case.caps = caps;
    fs::create_dir(case.project.join("data")).expect("a folder");
    fs::write(case.project.join("data/x"), "held\n").expect("a file");
    let file = case.project.join("data/x");
    let script = CLAUDE.replace(
        "while read",
        &format!(
            "/bin/cat '{}'\necho tried-$((1+1))\nwhile read",
            file.display()
        ),
    );
    case.fake("claude", &script);
    let printed = |case: &Case| {
        let agent = case.start().expect("started");
        case.printed(&agent, "tried-2");
        let page = case.caps.output(PLUGIN, agent.id, 0).expect("output");
        String::from_utf8_lossy(&page.data).into_owned()
    };

    let kept_out = printed(&case);
    assert!(!kept_out.contains("held"), "{kept_out}");
    assert!(kept_out.contains("are not shared with you"), "{kept_out}");

    *saved.lock().expect("policy") = shared(SharedScope::Chosen, "data");
    let chosen = printed(&case);
    assert!(chosen.contains("held"), "{chosen}");
    assert!(chosen.contains("shared with you: `data`"), "{chosen}");

    *saved.lock().expect("policy") = shared(SharedScope::Chosen, "gone");
    let gone = printed(&case);
    assert!(!gone.contains("held"), "{gone}");

    *saved.lock().expect("policy") = shared(SharedScope::Chosen, "Data");
    let refused = case.start().expect_err("a folder spelled otherwise");
    let code = "shared_folders_missing".into();
    assert_eq!(refused, Refusal::Failed { code });
}

#[cfg(target_os = "macos")]
#[test]
fn an_agent_held_read_only_is_told_so_and_the_owner_reads_why() {
    let (mut case, _) = under(AgentPolicy {
        shared_folders: SharedFolders {
            access: SharedAccess::ReadWrite,
            ..SharedFolders::default()
        },
        ..new_project_policy()
    });
    let mut caps = case.restarted().with_desk(Arc::new(Words::of("mine")));
    std::mem::swap(&mut caps.projects, &mut case.caps.projects);
    case.caps = caps;
    case.fake("claude", CLAUDE);
    fs::create_dir_all(case.project.join("data")).expect("a folder");
    fs::write(case.project.join("data/x"), "x").expect("a file");
    fs::write(case.project.join(".git/config.worktree"), "[core\n").expect("junk");

    let agent = case.start().expect("started");
    case.printed(&agent, "END");

    let given = kept(&case, &agent.id);
    assert!(given.starts_with(HELD_READ_ONLY_LINE), "{given}");
    assert!(given.contains("They are read-only to you."), "{given}");
    let shown = case.caps.given(PLUGIN, agent.id).expect("given");
    let first = shown.chunks.first().expect("a first part");
    assert!(format!("{first:?}").contains("not Read-write"), "{first:?}");
}
