use super::{CONTEXT_PLUGIN, GivenEntry, TextsProvider, given_with};
use crate::agent_home::{AgentHomeError, AgentProject, Given, Repeated};
use crate::instruction_files::Mode;
use crate::protocol::ProjectId;
use crate::sdk_slice::{EngineRefusals, bundled_grants};
use bus_gateway::{AllOn, Grants, Switches};
use crazyagent_plugin_context::{CHUNK_BYTES_MAX, CHUNKS_MAX, chunks};
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use sdk::Refusal;
use sdk::Tier;
use sdk::generated::context_rows::{self, Provide};
use std::fs;
use std::path::Path;

/// A project with an app folder and a project folder under `root`, both texts empty, mode
/// both and repeated lines left out. Input: the root. Output: the project.
fn project(root: &Path) -> AgentProject {
    let data = root.join("data");
    let folder = root.join("project");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(folder.join(".crazyagent")).unwrap();
    AgentProject {
        data,
        id: ProjectId::new("process").unwrap(),
        folder: Some(folder),
        mode: Mode::Both,
        repeated: Repeated::LeaveOut,
    }
}

/// Writes the app text of a project. Inputs: the project and the bytes.
fn put_app(project: &AgentProject, bytes: &[u8]) {
    fs::write(project.data.join(crate::agent_home::APP_FILE), bytes).unwrap();
}

/// Writes the project text of a project. Inputs: the project and the bytes.
fn put_project(project: &AgentProject, bytes: &[u8]) {
    let folder = project.folder.as_ref().unwrap().join(".crazyagent");
    fs::write(folder.join(crate::agent_home::PROJECT_FILE), bytes).unwrap();
}

/// Builds the launch text through a plugin entry with the bundled grants and every plugin
/// on, keeping the provider for the caller to read its counts. Inputs: the entry and the
/// project. Output: the provider's counts and the text or its error.
fn through(
    entry: GivenEntry,
    project: &AgentProject,
) -> ((u32, u32, u32), Result<Given, AgentHomeError>) {
    let provider = TextsProvider::new(project);
    let given = given_with(
        entry,
        bundled_grants(),
        &AllOn,
        &EngineRefusals::new(),
        &provider,
    );
    (provider.counts(), given)
}

/// The error code of a launch text that must fail. Input: the result. Output: the code.
fn code(given: Result<Given, AgentHomeError>) -> String {
    match given {
        Err(AgentHomeError(code)) => code,
        Ok(given) => panic!("given as {given:?}"),
    }
}

/// Checks every chunk bound on one text: the chunks join back to it, none is empty or over
/// `CHUNK_BYTES_MAX`, any two in a row hold more than it, and there are at most
/// `CHUNKS_MAX`. Input: the text. Output: the chunk count.
fn checked(text: &str) -> usize {
    let found = chunks(text);
    assert_eq!(found.concat(), text);
    assert!(
        found
            .iter()
            .all(|chunk| !chunk.is_empty() && chunk.len() <= CHUNK_BYTES_MAX)
    );
    assert!(
        found
            .windows(2)
            .all(|pair| pair[0].len() + pair[1].len() > CHUNK_BYTES_MAX)
    );
    assert!(found.len() <= CHUNKS_MAX, "{} chunks", found.len());
    found.len()
}

/// Repeats lines until the next would pass 64 KiB. Input: the lines, cycled. Output: the
/// text, at most 64 KiB.
fn filled(lines: &[&str]) -> String {
    let mut text = String::new();
    for line in lines.iter().cycle() {
        if text.len() + line.len() > crate::agent_home::TEXT_BYTES_MAX {
            break;
        }
        text.push_str(line);
    }
    assert!(text.len() <= crate::agent_home::TEXT_BYTES_MAX);
    text
}

#[test]
fn chunks_concat_is_the_text_at_64_kib() {
    let long = "a".repeat(9 * 1024);
    let two_byte = ["a", &"é".repeat(4_096), "\n"].concat();
    let four_byte = ["ab", &"😀".repeat(2_048), "\n"].concat();
    let texts = [
        String::new(),
        "one line".to_owned(),
        filled(&["## Style\n", "Use tabs in every file.\n", "\n"]),
        filled(&["## Style\r\n", "Use tabs in every file.\r\n", "\r\n"]),
        filled(&["no final newline here "]),
        ["head\n", &long, "\ntail"].concat(),
        long.clone(),
        filled(&[&two_byte]),
        filled(&[&four_byte]),
        filled(&["x\n", &two_byte, &four_byte]),
    ];
    for text in &texts {
        checked(text);
    }
    assert_eq!(chunks("").len(), 0);
    assert_eq!(chunks(&long).len(), 2);
}

#[test]
fn no_chunk_is_over_8_kib() {
    assert_eq!(CHUNK_BYTES_MAX, sdk::TEXT_BYTES_MAX);
    for size in [1, 8_191, 8_192, 8_193, 16_384, 16_385, 65_536] {
        let text = "b".repeat(size);
        let found = chunks(&text);
        assert!(found.iter().all(|chunk| chunk.len() <= CHUNK_BYTES_MAX));
        assert_eq!(found.len(), size.div_ceil(CHUNK_BYTES_MAX));
    }
    let edge = ["c".repeat(8_191), "é".to_owned()].concat();
    assert_eq!(chunks(&edge), ["c".repeat(8_191), "é".to_owned()]);
}

#[test]
fn worst_case_lines_stay_under_17_chunks() {
    let line = |size: usize| ["d".repeat(size - 1), "\n".to_owned()].concat();
    let cases = [
        filled(&[&line(4_100)]),
        filled(&[&line(4_097)]),
        filled(&[&line(8_193)]),
        filled(&["\n", &line(8_191)]),
        filled(&["\n", &line(8_192)]),
        filled(&["\n", &["e".repeat(8_190), "é\n".to_owned()].concat()]),
    ];
    for text in &cases {
        assert!(checked(text) <= CHUNKS_MAX);
    }
    assert_eq!(CHUNKS_MAX, 17);
}

/// A change to a project's files that makes its launch read fail.
type Break = fn(&AgentProject);

#[test]
fn every_read_error_reaches_the_caller_byte_equal() {
    let mut seen = Vec::new();
    let cases: [(&str, Break); 7] = [
        ("app folder entry", |p| {
            fs::create_dir(p.data.join(crate::agent_home::APP_FILE)).unwrap()
        }),
        ("app over the bound", |p| {
            put_app(p, &vec![b'a'; crate::agent_home::TEXT_BYTES_MAX + 1])
        }),
        ("app not utf-8", |p| put_app(p, &[0xff, 0xfe])),
        ("app with a NUL", |p| put_app(p, b"a\0b")),
        ("project state is a file", |p| {
            let state = p.folder.as_ref().unwrap().join(".crazyagent");
            fs::remove_dir_all(&state).unwrap();
            fs::write(state, b"").unwrap();
        }),
        ("project over the bound", |p| {
            put_project(p, &vec![b'p'; crate::agent_home::TEXT_BYTES_MAX + 1])
        }),
        ("project not utf-8", |p| put_project(p, &[0xc3])),
    ];
    for (name, break_it) in cases {
        let root = tempfile::tempdir().unwrap();
        let project = project(root.path());
        break_it(&project);
        let direct = crate::agent_home::read_app(&project.data)
            .and_then(|_| {
                crate::agent_home::given_project(&project.data, project.folder.as_ref().unwrap())
            })
            .expect_err(name);
        let ((calls, app_reads, project_reads), given) =
            through(crazyagent_plugin_context::given, &project);
        assert_eq!(code(given), direct.0, "{name}");
        assert_eq!(calls, 1, "{name}");
        assert!(app_reads == 1 && project_reads <= 1, "{name}");
        seen.push(direct.0);
    }
    seen.sort();
    seen.dedup();
    assert_eq!(
        seen,
        [
            "process_text_invalid",
            "process_text_too_large",
            "process_text_unsafe"
        ]
    );
}

#[cfg(unix)]
#[test]
fn an_unreadable_file_reaches_the_caller_byte_equal() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let project = project(root.path());
    put_app(&project, b"## App\n");
    let file = project.data.join(crate::agent_home::APP_FILE);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    let held = fs::File::open(&file).is_ok();
    let (_, given) = through(crazyagent_plugin_context::given, &project);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    if !held {
        assert_eq!(code(given), "process_text_unreadable");
    }
}

/// Switches with only the context plugin turned off, as an Advanced unlock leaves them.
struct ContextOff;

impl Switches for ContextOff {
    fn is_on(&self, plugin: &str) -> bool {
        plugin != CONTEXT_PLUGIN
    }
}

#[test]
fn context_switched_off_refuses_the_launch() {
    let root = tempfile::tempdir().unwrap();
    let project = project(root.path());
    put_app(&project, b"## App\n\nUse tabs.\n");
    let provider = TextsProvider::new(&project);
    let refusals = EngineRefusals::new();
    let given = given_with(
        crazyagent_plugin_context::given,
        bundled_grants(),
        &ContextOff,
        &refusals,
        &provider,
    );
    assert_eq!(code(given), "plugin_call_refused");
    assert_eq!(provider.counts(), (0, 0, 0));
    assert_eq!(refusals.count(CONTEXT_PLUGIN), 1);
}

#[test]
fn over_64_kib_refuses_with_the_2_4_4_code_app() {
    let root = tempfile::tempdir().unwrap();
    let mut project = project(root.path());
    project.repeated = Repeated::Keep;
    put_app(&project, filled(&["## App\n", "an app line\n"]).as_bytes());
    put_project(&project, b"## Project\n\nOne line.\n");
    let (_, given) = through(crazyagent_plugin_context::given, &project);
    assert_eq!(code(given), "agent_instructions_too_large_app");
}

#[test]
fn over_64_kib_refuses_with_the_2_4_4_code_project() {
    let root = tempfile::tempdir().unwrap();
    let mut project = project(root.path());
    project.repeated = Repeated::Keep;
    put_app(&project, b"## App\n\nOne line.\n");
    put_project(
        &project,
        filled(&["## Project\n", "a project line\n"]).as_bytes(),
    );
    let (_, given) = through(crazyagent_plugin_context::given, &project);
    assert_eq!(code(given), "agent_instructions_too_large_project");
}

/// A launch entry that asks for another project's texts. Inputs: as the plugin's entry.
/// Output: the texts it read, never joined.
fn other_project(host: &dyn sdk::Host, _: String) -> Result<String, Refusal> {
    context_rows::texts(host, "other".to_owned(), None).map(|_| String::new())
}

/// A launch entry that reads the texts twice for one launch. Inputs: as the plugin's entry.
/// Output: the plugin's text from the second read.
fn twice(host: &dyn sdk::Host, project: String) -> Result<String, Refusal> {
    context_rows::texts(host, project.clone(), None)?;
    crazyagent_plugin_context::given(host, project)
}

#[test]
fn another_project_id_is_context_rows_request() {
    let root = tempfile::tempdir().unwrap();
    let project = project(root.path());
    let provider = TextsProvider::new(&project);
    assert_eq!(
        provider.texts(CONTEXT_PLUGIN, "other".to_owned(), None),
        Err(Refusal::Rejected {
            code: "context_rows_request".to_owned()
        })
    );
    assert_eq!(
        provider.texts("projects", "process".to_owned(), None),
        Err(Refusal::Rejected {
            code: "context_rows_caller".to_owned()
        })
    );
    assert_eq!(provider.counts(), (0, 0, 0));
    let ((calls, app_reads, project_reads), given) = through(other_project, &project);
    assert_eq!(code(given), "plugin_call_invalid");
    assert_eq!((calls, app_reads, project_reads), (0, 0, 0));
}

#[test]
fn context_rows_without_the_grant_is_refused() {
    let holders: Vec<&str> = BUNDLED_GRANTS
        .iter()
        .filter(|grant| grant.permissions.contains(&"context_rows.read"))
        .map(|grant| grant.plugin)
        .collect();
    assert_eq!(holders, [CONTEXT_PLUGIN]);
    let root = tempfile::tempdir().unwrap();
    let project = project(root.path());
    let grants = Grants::new(&[(CONTEXT_PLUGIN, Tier::T1, &[])]).unwrap();
    let provider = TextsProvider::new(&project);
    let given = given_with(
        crazyagent_plugin_context::given,
        &grants,
        &AllOn,
        &EngineRefusals::new(),
        &provider,
    );
    assert_eq!(code(given), "plugin_call_refused");
    assert_eq!(provider.counts(), (0, 0, 0));
}

#[test]
fn a_launch_reads_each_file_once() {
    let root = tempfile::tempdir().unwrap();
    let mut project = project(root.path());
    put_app(&project, b"## App\n\nUse tabs.\n");
    put_project(&project, b"## Project\n\nUse tabs.\nWrite tests.\n");
    let (counts, given) = through(crazyagent_plugin_context::given, &project);
    assert_eq!(counts, (1, 1, 1));
    assert!(given.unwrap().text.contains("Write tests."));
    for (mode, reads) in [(Mode::AppOnly, (1, 1, 0)), (Mode::ProjectOnly, (1, 0, 1))] {
        project.mode = mode;
        assert_eq!(through(crazyagent_plugin_context::given, &project).0, reads);
    }
    project.mode = Mode::Both;
    project.folder = None;
    assert_eq!(
        through(crazyagent_plugin_context::given, &project).0,
        (1, 1, 0)
    );
    let (counts, given) = through(twice, &project);
    assert_eq!(code(given), "plugin_call_invalid");
    assert_eq!(counts.0, 2);
}

/// A launch entry that asks for an agent's text, which only a served bundle asks for.
/// Inputs: as the plugin's entry. Output: the texts it read, never joined.
fn agent_asked(host: &dyn sdk::Host, project: String) -> Result<String, Refusal> {
    context_rows::texts(host, project, Some(1)).map(|_| String::new())
}

/// A launch asks the context plugin once and the plugin asks `context_rows.texts` once with
/// no agent: the engine adds the agent text itself, so a launch makes no second plugin hop.
#[test]
fn a_launch_makes_one_texts_call_and_asks_no_agent() {
    let root = tempfile::tempdir().unwrap();
    let project = project(root.path());
    put_app(&project, b"App rule.\n");
    let (counts, given) = through(crazyagent_plugin_context::given, &project);
    assert_eq!(counts.0, 1);
    assert!(given.unwrap().text.contains("App rule."));
    let provider = TextsProvider::new(&project);
    assert_eq!(
        provider.texts(CONTEXT_PLUGIN, project.id.as_str().to_owned(), Some(1)),
        Err(Refusal::Rejected {
            code: "context_rows_request".to_owned()
        })
    );
    assert_eq!(provider.counts().0, 0);
    let (counts, given) = through(agent_asked, &project);
    assert_eq!(code(given), "plugin_call_invalid");
    assert_eq!(counts.0, 0);
}

/// A `context_rows` provider that answers the launch's texts with an agent text the launch
/// never asked for.
struct AgentAnswered;

impl context_rows::Provide for AgentAnswered {
    fn texts(
        &self,
        _: &'static str,
        _: String,
        _: Option<u64>,
    ) -> Result<context_rows::Texts, Refusal> {
        Ok(context_rows::Texts {
            app: vec!["App rule.\n".to_owned()],
            project: Vec::new(),
            agent: vec!["Agent rule.\n".to_owned()],
            mode: context_rows::Mode::Both,
            repeated: context_rows::Repeated::LeaveOut,
        })
    }

    fn settings(&self, _: &'static str, _: String) -> Result<context_rows::StoredOrder, Refusal> {
        unreachable!("a launch reads no settings")
    }

    fn save_settings(
        &self,
        _: &'static str,
        _: String,
        _: context_rows::Order,
        _: Option<u64>,
    ) -> Result<(), Refusal> {
        unreachable!("a launch saves no settings")
    }
}

/// The launch text refuses texts that carry an agent text, since the engine adds the
/// agent's own text itself: `context_texts_invalid`, never a text with it joined.
#[test]
fn a_launch_given_an_agent_text_is_context_texts_invalid() {
    let refusals = EngineRefusals::new();
    let gateway = bus_gateway::Gateway::new(bundled_grants(), &refusals, &AllOn);
    let providers = sdk_host::Providers {
        context_rows: &AgentAnswered,
        editor: &crate::security_caps::Absent,
        events: &crate::security_caps::Absent,
        fs: &crate::security_caps::Absent,
        message_rows: &crate::security_caps::Absent,
        model_rows: &crate::security_caps::Absent,
        net: &crate::security_caps::Absent,
        process: &crate::security_caps::Absent,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        storage: &crate::security_caps::Absent,
        update: &crate::security_caps::Absent,
        workflow_graphs: &crate::security_caps::Absent,
    };
    let host = sdk_host::Bound::new(gateway.bind(CONTEXT_PLUGIN), &providers);
    assert_eq!(
        crazyagent_plugin_context::given(&host, "process".to_owned()),
        Err(Refusal::Failed {
            code: "context_texts_invalid".to_owned()
        })
    );
}
