use super::*;
use crate::{DEFAULT, SETTINGS_KEY};
use alloc::collections::BTreeMap;
use alloc::vec;
use sdk::generated::installer::UpdateSettings;
use sdk::generated::programs::{Pin, Program};

#[derive(Default)]
pub(crate) struct Memory {
    pub(crate) owned: Option<&'static str>,
    pub(crate) records: BTreeMap<String, Vec<u8>>,
    pub(crate) writes: usize,
    pub(crate) queued: Vec<String>,
    pub(crate) ended: Vec<(QueueVerb, Ended)>,
    pub(crate) started: Vec<InstallRecipe>,
    pub(crate) answer: Option<Result<InstallResult, Refusal>>,
    pub(crate) pinned: bool,
}

impl Keep for Memory {
    fn get(&mut self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        Ok(self.records.get(key).cloned())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        self.writes += 1;
        self.records.insert(String::from(key), value);
        Ok(())
    }

    fn saved(&mut self, _: UpdateSettings) -> Result<(), Refusal> {
        unreachable!("the queue saves no settings")
    }
}

impl Runs for Memory {
    fn queued_event(&mut self, id: &str) -> Result<(), Refusal> {
        self.queued.push(String::from(id));
        Ok(())
    }

    fn setup_event(&mut self, id: &str) -> Result<(), Refusal> {
        self.queued.push(format!("setup:{id}"));
        Ok(())
    }

    fn found(&mut self, program: &str) -> Result<Vec<Program>, Refusal> {
        Ok((program == "git")
            .then(|| Program {
                path: String::from("/usr/bin/git"),
                version: None,
            })
            .into_iter()
            .collect())
    }

    fn elsewhere(&mut self, program: &str) -> Result<Option<String>, Refusal> {
        Ok((self.owned == Some(program)).then(|| format!("/home/me/.local/bin/{program}")))
    }

    fn pin(&mut self, program: &str) -> Result<Option<Pin>, Refusal> {
        Ok(self.pinned.then(|| Pin {
            version: format!("{program}-1"),
            target: String::from("aarch64-apple-darwin"),
            sha256: "a".repeat(64),
        }))
    }

    fn ended_event(&mut self, verb: QueueVerb, ended: &Ended) -> Result<(), Refusal> {
        self.ended.push((verb, ended.clone()));
        Ok(())
    }

    fn start(&mut self, recipe: InstallRecipe) -> Result<InstallResult, Refusal> {
        self.started.push(recipe);
        self.answer.clone().unwrap_or_else(|| {
            Ok(InstallResult {
                code: 0,
                output: b"added 1 package".to_vec(),
            })
        })
    }
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| String::from(*id)).collect()
}

fn with_settings(settings: UpdateSettings) -> Memory {
    let mut memory = Memory::default();
    memory.records.insert(
        String::from(SETTINGS_KEY),
        Vec::from(crate::encode(&settings)),
    );
    memory
}

pub(crate) fn drain_one(memory: &mut Memory) -> Ended {
    take(memory).expect("take").expect("a waiting install");
    let mut ended = run(memory).expect("run");
    ended.ended_ms = 7;
    finish(memory, ended.clone()).expect("finish");
    ended
}

#[test]
fn the_settings_gate_the_verb_they_name() {
    for mode in [UpdateMode::CheckOnly, UpdateMode::Off] {
        let mut memory = with_settings(UpdateSettings { mode, ..DEFAULT });
        assert_eq!(
            enqueue(
                &mut memory,
                &ids(&["codex"]),
                QueueVerb::Update,
                Kind::Harness
            ),
            Err(failed(UPDATE_OFF)),
            "{mode:?}"
        );
        assert!(
            enqueue(
                &mut memory,
                &ids(&["codex"]),
                QueueVerb::Install,
                Kind::Harness
            )
            .is_ok()
        );
    }
    let mut memory = with_settings(UpdateSettings {
        install: InstallFromApp::Off,
        ..DEFAULT
    });
    assert_eq!(
        enqueue(
            &mut memory,
            &ids(&["codex"]),
            QueueVerb::Install,
            Kind::Harness
        ),
        Err(failed(INSTALL_OFF))
    );
    assert!(
        enqueue(
            &mut memory,
            &ids(&["codex"]),
            QueueVerb::Update,
            Kind::Harness
        )
        .is_ok()
    );
}

#[test]
fn a_bad_or_repeated_id_queues_nothing() {
    for (list, code) in [
        (ids(&["pi"]), UNKNOWN),
        (ids(&["codex", "pi"]), UNKNOWN),
        (ids(&["codex", "codex"]), ALREADY_QUEUED),
    ] {
        let mut memory = Memory::default();
        assert_eq!(
            enqueue(&mut memory, &list, QueueVerb::Install, Kind::Harness),
            Err(failed(code)),
            "{list:?}"
        );
        assert_eq!(memory.writes, 0);
        assert!(memory.queued.is_empty());
    }
    let mut memory = Memory::default();
    enqueue(
        &mut memory,
        &ids(&["codex"]),
        QueueVerb::Install,
        Kind::Harness,
    )
    .unwrap();
    assert_eq!(
        enqueue(
            &mut memory,
            &ids(&["codex"]),
            QueueVerb::Update,
            Kind::Harness
        ),
        Err(failed(ALREADY_QUEUED))
    );
    take(&mut memory).unwrap();
    assert_eq!(
        enqueue(
            &mut memory,
            &ids(&["codex"]),
            QueueVerb::Install,
            Kind::Harness
        ),
        Err(failed(ALREADY_QUEUED)),
        "the started id is still taken"
    );
    assert!(memory.started.is_empty(), "no owner verb starts an install");
}

#[test]
fn installs_drain_in_the_given_order_one_at_a_time() {
    let mut memory = Memory::default();
    enqueue(
        &mut memory,
        &ids(&["codex", "claude-code"]),
        QueueVerb::Install,
        Kind::Harness,
    )
    .unwrap();
    assert_eq!(memory.queued, ids(&["codex", "claude-code"]));
    assert_eq!(
        waiting(&mut memory).unwrap(),
        ids(&["codex", "claude-code"])
    );
    let started = take(&mut memory).unwrap().unwrap();
    assert_eq!(
        (started.id.as_str(), started.verb),
        ("codex", QueueVerb::Install)
    );
    assert_eq!(waiting(&mut memory).unwrap(), ids(&["claude-code"]));
    let writes = memory.writes;
    let ended = run(&mut memory).unwrap();
    assert_eq!(memory.writes, writes, "run writes nothing");
    let recipe = &memory.started[0];
    assert_eq!(recipe.installer, Installer::NpmGlobal);
    assert_eq!(recipe.name, "@openai/codex");
    assert_eq!(recipe.verb, Some(InstallVerb::Install));
    assert!(recipe.flags.is_empty() && recipe.args.is_empty() && recipe.version.is_none());
    finish(&mut memory, ended.clone()).unwrap();
    assert_eq!(memory.ended, vec![(QueueVerb::Install, ended.clone())]);
    assert_eq!(last(&mut memory, "codex").unwrap(), Some(ended));
    assert_eq!(drain_one(&mut memory).id, "claude-code");
    assert_eq!(take(&mut memory).unwrap(), None);
    assert_eq!(run(&mut memory), Err(failed(NOT_RUNNING)));
    assert_eq!(memory.started.len(), 2);
}

#[test]
fn a_start_that_never_finished_is_taken_again() {
    let mut memory = Memory::default();
    enqueue(
        &mut memory,
        &ids(&["codex", "claude-code"]),
        QueueVerb::Update,
        Kind::Harness,
    )
    .unwrap();
    let first = take(&mut memory).unwrap();
    assert_eq!(take(&mut memory).unwrap(), first);
    assert_eq!(waiting(&mut memory).unwrap(), ids(&["claude-code"]));
}

#[test]
fn a_failed_or_refused_install_ends_with_its_code_and_frees_the_queue() {
    for (answer, code) in [
        (
            Ok(InstallResult {
                code: 1,
                output: b"ERR".to_vec(),
            }),
            "installer_exit_1",
        ),
        (Err(failed("install_node_missing")), "install_node_missing"),
    ] {
        let mut memory = Memory {
            answer: Some(answer),
            ..Memory::default()
        };
        enqueue(
            &mut memory,
            &ids(&["codex"]),
            QueueVerb::Update,
            Kind::Harness,
        )
        .unwrap();
        let ended = drain_one(&mut memory);
        assert_eq!((ended.ok, ended.code.as_deref()), (false, Some(code)));
        assert_eq!(memory.ended[0].0, QueueVerb::Update);
        assert_eq!(last(&mut memory, "codex").unwrap(), Some(ended));
        assert_eq!(take(&mut memory).unwrap(), None);
    }
}

#[test]
fn a_finish_for_another_id_is_refused_and_long_results_are_cut() {
    let mut memory = Memory::default();
    enqueue(
        &mut memory,
        &ids(&["codex"]),
        QueueVerb::Install,
        Kind::Harness,
    )
    .unwrap();
    take(&mut memory).unwrap();
    let ended = Ended {
        id: String::from("claude-code"),
        ok: false,
        code: Some("x".repeat(500)),
        output: vec![b'a'; OUTPUT_KEPT + 5],
        ended_ms: 9,
    };
    assert_eq!(finish(&mut memory, ended.clone()), Err(failed(NOT_RUNNING)));
    assert!(memory.ended.is_empty());
    let ended = Ended {
        id: String::from("codex"),
        ..ended
    };
    finish(&mut memory, ended).unwrap();
    let kept = last(&mut memory, "codex").unwrap().unwrap();
    assert_eq!(kept.output.len(), OUTPUT_KEPT);
    assert_eq!(kept.code.map(|code| code.len()), Some(128));
    assert_eq!(last(&mut memory, "claude-code").unwrap(), None);
    assert_eq!(last(&mut memory, "../codex"), Err(failed(UNKNOWN)));
}

#[test]
fn stored_bytes_this_plugin_did_not_write_are_refused() {
    let past = u8::try_from(PLACES).unwrap();
    for bytes in [
        vec![0u8],
        vec![past, 0],
        vec![0, 2],
        vec![0; 2 * PLACES + 2],
    ] {
        let mut memory = Memory::default();
        memory
            .records
            .insert(String::from(QUEUE_KEY), bytes.clone());
        assert_eq!(
            waiting(&mut memory),
            Err(failed(QUEUE_INVALID)),
            "{bytes:?}"
        );
    }
    let mut memory = Memory::default();
    memory.records.insert(result_key("codex"), vec![3, 0, 0]);
    assert_eq!(last(&mut memory, "codex"), Err(failed(QUEUE_INVALID)));
}
