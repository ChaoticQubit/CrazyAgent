use super::*;
use alloc::vec;

#[derive(Default)]
struct Memory {
    stored: Option<Vec<u8>>,
    emitted: Vec<UpdateSettings>,
    put_fails: bool,
    emit_fails: bool,
}

fn refused() -> Refusal {
    Refusal::Failed {
        code: String::from("test_refused"),
    }
}

impl Keep for Memory {
    fn get(&mut self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        assert_eq!(key, SETTINGS_KEY);
        Ok(self.stored.clone())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        assert_eq!(key, SETTINGS_KEY);
        if self.put_fails {
            return Err(refused());
        }
        self.stored = Some(value);
        Ok(())
    }

    fn saved(&mut self, settings: UpdateSettings) -> Result<(), Refusal> {
        if self.emit_fails {
            return Err(refused());
        }
        self.emitted.push(settings);
        Ok(())
    }
}

fn every_setting() -> Vec<UpdateSettings> {
    let mut all = Vec::new();
    for mode in [
        UpdateMode::CheckAndUpdate,
        UpdateMode::CheckOnly,
        UpdateMode::Off,
    ] {
        for when in [CheckWhen::OnButton, CheckWhen::OnOpen] {
            for online in [OnlineLookup::On, OnlineLookup::Off] {
                for install in [InstallFromApp::On, InstallFromApp::Off] {
                    all.push(UpdateSettings {
                        mode,
                        when,
                        online,
                        install,
                    });
                }
            }
        }
    }
    all
}

/// RN7: with nothing saved, every field reads as its first option.
#[test]
fn settings_default_to_the_first_option_of_each_field() {
    let mut memory = Memory::default();
    let settings = read(&mut memory).unwrap();
    assert_eq!(settings.mode, UpdateMode::CheckAndUpdate);
    assert_eq!(settings.when, CheckWhen::OnButton);
    assert_eq!(settings.online, OnlineLookup::On);
    assert_eq!(settings.install, InstallFromApp::On);
    assert!(memory.stored.is_none());
}

/// RN7: every one of the 24 combinations saves, reads back equal, and emits once.
#[test]
fn a_save_round_trips_and_emits_the_saved_settings() {
    let all = every_setting();
    assert_eq!(all.len(), 24);
    for settings in all {
        let mut memory = Memory::default();
        save(&mut memory, settings).unwrap();
        assert_eq!(read(&mut memory).unwrap(), settings);
        assert_eq!(memory.emitted, vec![settings]);
    }
}

/// RN7: a second save replaces the first and each save emits its own event.
#[test]
fn a_later_save_replaces_an_earlier_one() {
    let mut memory = Memory::default();
    let first = UpdateSettings {
        mode: UpdateMode::Off,
        ..DEFAULT
    };
    let second = UpdateSettings {
        when: CheckWhen::OnOpen,
        ..first
    };
    save(&mut memory, first).unwrap();
    save(&mut memory, second).unwrap();
    assert_eq!(read(&mut memory).unwrap(), second);
    assert_eq!(memory.emitted, vec![first, second]);
}

/// A refused write stores and emits nothing; a refused emit is the call's refusal.
#[test]
fn a_refused_write_emits_nothing_and_a_refused_emit_is_reported() {
    let mut memory = Memory {
        put_fails: true,
        ..Memory::default()
    };
    assert_eq!(save(&mut memory, DEFAULT), Err(refused()));
    assert!(memory.emitted.is_empty());
    assert!(memory.stored.is_none());
    let mut memory = Memory {
        emit_fails: true,
        ..Memory::default()
    };
    assert_eq!(save(&mut memory, DEFAULT), Err(refused()));
}

/// Bytes this plugin did not write are a failure, never the defaults.
#[test]
fn malformed_stored_bytes_are_refused_not_defaulted() {
    let bad: [&[u8]; 6] = [
        &[],
        &[0, 0, 0],
        &[0, 0, 0, 0, 0],
        &[3, 0, 0, 0],
        &[0, 2, 0, 0],
        &[0, 0, 0, 2],
    ];
    for bytes in bad {
        let mut memory = Memory {
            stored: Some(bytes.to_vec()),
            ..Memory::default()
        };
        assert_eq!(read(&mut memory), Err(invalid()), "{bytes:?}");
    }
}

/// The catalog holds exactly the two harnesses with their npm packages and no version.
#[test]
fn the_table_names_the_two_harness_packages() {
    assert_eq!(package("claude-code"), Some("@anthropic-ai/claude-code"));
    assert_eq!(package("codex"), Some("@openai/codex"));
    assert_eq!(package("pi"), None);
    assert_eq!(package(""), None);
    assert_eq!(TARGETS.len(), 2);
}
