use super::*;
use crate::net::SandboxNetwork;
use crate::profile::ProjectSandbox;
use crate::test_hooks::STAND_IN;

struct Case {
    root: PathBuf,
    _held: tempfile::TempDir,
}

impl Case {
    fn new() -> Self {
        let held = tempfile::tempdir().unwrap();
        let root = canonical(held.path()).unwrap();
        for folder in ["project", "home", "tmp", "env/bin", "pythons/3.12.1/bin"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        fs::write(root.join("env/bin/graphify"), "#!/bin/sh\n").unwrap();
        std::os::unix::fs::symlink(root.join("pythons/3.12.1"), root.join("pythons/3.12")).unwrap();
        Self { root, _held: held }
    }

    fn named(&self, home: &str) -> Option<PythonTool> {
        let text = format!("uv = 0.9\nhome = {home}\nversion_info = 3.12\n");
        fs::write(self.root.join("env/pyvenv.cfg"), text).unwrap();
        PythonTool::of(&self.root.join("env/bin/graphify"))
    }

    fn sandbox(&self, project: &str) -> ProjectSandbox {
        ProjectSandbox::new(
            &STAND_IN,
            &self.root.join(project),
            &self.root.join("home"),
            &self.root.join("tmp"),
            SandboxNetwork::Open,
        )
        .unwrap()
    }
}

#[test]
fn a_program_names_its_environment_its_python_and_the_version_link() {
    let case = Case::new();
    let python = case.root.join("pythons/3.12/bin");
    let tool = case.named(python.to_str().unwrap()).expect("a tool");
    assert_eq!(tool.program(), case.root.join("env/bin/graphify"));
    assert_eq!(
        tool.folders(),
        [case.root.join("env"), case.root.join("pythons/3.12.1")]
    );
    assert_eq!(tool.link(), Some(case.root.join("pythons/3.12").as_path()));
    let direct = case.root.join("pythons/3.12.1/bin");
    let tool = case.named(direct.to_str().unwrap()).expect("a tool");
    assert_eq!(tool.link(), None);
    let system = case.named("/usr/bin").expect("a tool");
    assert_eq!(system.folders(), [case.root.join("env")]);
}

#[test]
fn a_program_outside_an_environment_or_with_no_python_is_no_tool() {
    let case = Case::new();
    assert_eq!(PythonTool::of(&case.root.join("env/bin/graphify")), None);
    for home in ["relative/bin", "/nowhere/at/all/bin", "/usr/../usr/bin", ""] {
        assert_eq!(case.named(home), None, "{home:?}");
    }
    let long = format!("/usr/bin\n{}", "x".repeat(5000));
    assert_eq!(case.named(&long), None);
    fs::remove_file(case.root.join("env/pyvenv.cfg")).unwrap();
    std::os::unix::fs::symlink("/etc/hosts", case.root.join("env/pyvenv.cfg")).unwrap();
    assert_eq!(PythonTool::of(&case.root.join("env/bin/graphify")), None);
}

#[test]
fn an_agent_reads_the_tool_and_finds_it_last_on_its_path() {
    let case = Case::new();
    let python = case.root.join("pythons/3.12/bin");
    let tool = case.named(python.to_str().unwrap()).expect("a tool");
    let (sandbox, granted) = case.sandbox("project").allow_python_tool(&tool).unwrap();
    assert!(granted);
    for folder in tool.folders() {
        assert!(sandbox.read_roots().contains(folder));
        assert!(!sandbox.writable_roots().any(|root| root == folder));
    }
    let path = sandbox
        .base_env(false)
        .into_iter()
        .find(|(name, _)| *name == "PATH")
        .expect("a path")
        .1;
    let last = std::env::split_paths(&path).last();
    assert_eq!(last, Some(case.root.join("env/bin")));
}

#[test]
fn a_tool_the_agent_can_write_is_not_granted() {
    let case = Case::new();
    let tool = case.named("/usr/bin").expect("a tool");
    let (sandbox, granted) = case.sandbox("env").allow_python_tool(&tool).unwrap();
    assert!(!granted);
    assert!(!sandbox.read_roots().contains(&case.root.join("env")));
}
