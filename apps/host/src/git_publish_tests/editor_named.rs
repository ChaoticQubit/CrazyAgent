use std::fs;
use std::process::Command;

use super::Case;
use super::editor_reach::taken;

/// What the owner reads of a name that does not say where its file is.
const SHORT: &str = "without its whole path";

/// The settings of a list that are used, or refused for another reason than their short name.
/// Inputs: the list and what says why one is refused.
fn not_short<'c>(cases: &[&'c str], refused: impl Fn(&str) -> Option<String>) -> Vec<&'c str> {
    let short = |case: &str| refused(case).is_some_and(|why| why.contains(SHORT));
    cases.iter().copied().filter(|case| !short(case)).collect()
}

impl Case {
    /// Has the owner's git start their ssh with more options.
    fn ssh_with(&self, options: &str) {
        let ssh = self.home().join("ssh").display().to_string();
        let text = format!("[core]\n\tsshCommand = {ssh} {options}\n[ssh]\n\tvariant = ssh\n");
        fs::write(self.home().join(".gitconfig"), text).unwrap();
    }

    /// The sentence a fetch is refused with once `.ssh/config` holds a text, or none when the
    /// text is used.
    pub(super) fn with_ssh_settings(&self, text: &str) -> Option<String> {
        let (folder, log) = (self.home().join(".ssh"), self.home().join("ssh.log"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("config"), text).unwrap();
        let _none_yet = fs::remove_file(log);
        let refused = self.reaches("fetch").0.err();
        assert_eq!(self.went_out(), refused.is_none(), "{text}");
        refused
    }
}

#[test]
fn a_file_of_ssh_settings_is_used_by_its_whole_path_alone() {
    let case = Case::following();
    fs::write(case.home().join("conf"), "User o\n").unwrap();
    let whole = case.home().join("conf").display().to_string();
    let short = [
        "-F ./conf",
        "-F conf",
        "-F sub/conf",
        "-Fconf",
        "-vF conf",
        "-F 'conf'",
        "-F \\\"./conf\\\"",
        "-F  conf",
        "-F~/conf",
        "-F '~/conf'",
        "-F ''",
        "-o 'ProxyCommand ssh -F conf far.invalid'",
    ];
    let refused = |options: &str| {
        case.ssh_with(options);
        let refused = case.reaches("fetch").0.err();
        let named = |why: &String| {
            why.starts_with("Your git setting `core.sshcommand`")
                && why.contains("your own terminal")
        };
        refused.filter(named)
    };
    assert_eq!(not_short(&short, refused), [""; 0]);
    assert!(!case.went_out());
    for options in ["-F ~user/conf", "-F '$HOME/conf'"] {
        case.ssh_with(options);
        let refused = case.reaches("fetch").0.expect_err(options);
        assert!(refused.contains("one plain command"), "{refused}");
        assert!(!case.went_out());
    }
    for options in [
        "-F none",
        "-F NONE",
        "-F ~/conf",
        "-F  ~/conf",
        "-F $HOME/conf",
        &format!("-F {whole}"),
        &format!("-F{whole}"),
        &format!("-vF '{whole}'"),
    ] {
        case.ssh_with(options);
        assert_eq!(case.reaches("fetch").0.unwrap().code, 0, "{options}");
    }
    fs::write(case.home().join("conf"), "\nInclude %d/own\n").unwrap();
    for options in ["-F  ~/conf", &format!("-F\\t{whole}")] {
        case.ssh_with(options);
        let refused = case.reaches("fetch").0.expect_err(options);
        assert!(refused.starts_with("Line 2 of `~/conf`"), "{refused}");
    }
}

#[test]
fn ssh_reads_a_short_name_from_the_folder_it_runs_in() {
    let case = Case::new();
    let (home, folder) = (case.home(), case.home().join("folder"));
    fs::create_dir_all(folder.join("~")).unwrap();
    fs::write(home.join("conf"), "User home\n").unwrap();
    fs::write(folder.join("conf"), "User folder\n").unwrap();
    fs::write(folder.join("~/conf"), "User tilde\n").unwrap();
    for (options, user) in [
        ("-F conf", "folder"),
        ("-F ./conf", "folder"),
        ("-F~/conf", "tilde"),
        ("-F '~/conf'", "tilde"),
        ("-F ~/conf", "home"),
    ] {
        let out = Command::new("/bin/sh")
            .args(["-c", &format!("/usr/bin/ssh -G {options} host.invalid")])
            .current_dir(&folder)
            .env_clear()
            .env("HOME", &home)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        let read = said.lines().find_map(|line| line.strip_prefix("user "));
        assert_eq!(read, Some(user), "{options}: {out:?}");
    }
}

#[test]
fn a_command_that_names_a_file_or_program_by_a_short_name_is_not_used() {
    let ssh = [
        "./ssh",
        "bin/ssh -4",
        "'~/bin/ssh'",
        "ssh -i key",
        "ssh -i ./key",
        "ssh -vi sub/key",
        "ssh -S control",
        "ssh -E log",
        "ssh -E '~/log'",
        "ssh -E none",
        "ssh -I library.so",
        "ssh -o IdentityFile=key",
        "ssh -oIdentityFile=sub/key",
        "ssh -o 'IdentityFile key'",
        "ssh -o 'userknownhostsfile = ~/.ssh/known hosts'",
        "ssh -o CertificateFile=none",
        "ssh -o ControlPath=control",
        "ssh -o ProxyCommand=./connect",
        "ssh -o 'ProxyCommand ./connect %h'",
        "ssh -o 'ProxyCommand sh -c \"ssh -F conf a.invalid\"'",
        "env -C . ssh",
        "ssh 2>log",
        "ssh 2> log",
    ];
    let helpers = [
        "bin/helper",
        "./helper",
        "~/bin/helper",
        "!./helper",
        "!bin/helper --all",
        "!sh ./helper",
        "store --file creds",
        "store --file=creds",
        "store --file=~/creds",
        "store --file '~/creds'",
        "store --fi creds",
        "store --file",
    ];
    let left = [
        ("core.sshcommand", &ssh[..]),
        ("credential.helper", &helpers),
    ]
    .map(|(key, values)| not_short(values, |value| taken(key, value).err()));
    assert_eq!(left, [[""; 0]; 2]);
}

#[test]
fn a_file_for_https_is_used_by_its_whole_path_alone() {
    for name in [
        "sslcainfo",
        "sslcapath",
        "sslcert",
        "sslkey",
        "cookiefile",
        "pinnedpubkey",
        "proxysslcert",
        "proxysslkey",
        "proxysslcainfo",
    ] {
        for key in [
            format!("http.{name}"),
            format!("http.https://a.invalid/.{name}"),
        ] {
            for value in ["ca", "./ca", "sub/ca"] {
                let refused = taken(&key, value).expect_err(value);
                assert!(refused.contains(SHORT), "{key} {value}: {refused}");
            }
            for value in ["", "/etc/ca"] {
                taken(&key, value).expect(&key);
            }
            let expanded = !name.starts_with("proxy");
            assert_eq!(taken(&key, "~/ca").is_ok(), expanded, "{key}");
            assert!(taken(&key, ":(optional)ca").is_err(), "{key}");
        }
    }
    taken("http.pinnedpubkey", "sha256//YWJj/ZGVm=;sha256//Z2hp").unwrap();
    taken("http.sslcainfo", ":(optional)~/ca").unwrap();
    taken("http.version", "HTTP/1.1").unwrap();
    taken("http.proxy", "proxy.invalid:80/").unwrap();
}

#[test]
fn the_owners_usual_commands_are_used() {
    for value in [
        "ssh -i ~/.ssh/key -o UserKnownHostsFile=~/.ssh/known -S none",
        "ssh -i '~/.ssh/key' -oUserKnownHostsFile=/dev/null -o IdentityAgent=none",
        "ssh  -4  -o 'ProxyCommand ssh -W %h:%p o@jump.invalid'",
        "ssh -o 'ControlPath ~/.ssh/%C' -p 22 -l o -J o@jump.invalid",
        "ssh -E /dev/null",
        "/usr/bin/ssh -o 'ProxyCommand nc -X 5 -x proxy.invalid:1080 %h %p'",
        "ssh -o 'ProxyCommand /opt/bin/connect ssh --url https://a.invalid/x'",
    ] {
        taken("core.sshcommand", value).expect(value);
    }
    for value in [
        "/opt/bin/helper",
        "!'/opt/My Tools/helper' get",
        "!~/bin/helper get",
        "!helper --url https://a.invalid/x --file /etc/creds",
        "store --file ~/creds",
        "store --file=/home/o/creds",
    ] {
        taken("credential.helper", value).expect(value);
    }
}

#[test]
fn a_file_a_line_of_the_ssh_settings_names_is_used_by_its_whole_path_alone() {
    let case = Case::following();
    let lines = [
        "IdentityFile key",
        "IdentityFile ./key",
        "IdentityFile = \"sub/key\"",
        "  identityfile2 key",
        "CertificateFile key-cert.pub",
        "CertificateFile none",
        "UserKnownHostsFile ~/.ssh/known known",
        "UserKnownHostsFile ~o/known",
        "GlobalKnownHostsFile ~/.ssh/known",
        "RevokedHostKeys revoked",
        "ControlPath cm-%r@%h:%p",
        "ControlPath %h/control",
        "IdentityAgent agent.sock",
        "PKCS11Provider library.so",
        "SmartcardDevice library.so",
        "SecurityKeyProvider library.so",
        "XAuthLocation xauth",
        "ForwardAgent agent.sock",
        "LocalForward ./near.sock a.invalid:80",
        "LocalForward 8080 ~/far.sock",
        "RemoteForward 8080 sub/near.sock",
        "ProxyCommand ./connect %h %p",
        "ProxyCommand = bin/connect %h",
        "ProxyCommand ssh -F conf -W %h:%p jump.invalid",
        "ProxyCommand ssh -i key -W %h:%p jump.invalid",
        "LocalCommand ./done",
        "KnownHostsCommand ./known %H",
        "Match host far.invalid exec ./check",
        "Match host far.invalid exec=\"bin/check %h\"",
        "Match !exec ./check",
        "Match exec \"ssh -F conf -G %h\"",
    ];
    let refused = |line: &str| {
        let refused = case.with_ssh_settings(&format!("Host *\n {line}\n"));
        refused.filter(|why| why.starts_with("Line 2 of `~/.ssh/config`"))
    };
    assert_eq!(not_short(&lines, refused), [""; 0]);
}

#[test]
fn a_file_a_line_of_the_ssh_settings_names_is_none_an_agent_writes() {
    let case = Case::following();
    let theirs = case.project.join("theirs").display().to_string();
    let keys = case.home().join("keys");
    fs::create_dir(&keys).unwrap();
    std::os::unix::fs::symlink(&theirs, keys.join("far.invalid")).unwrap();
    std::os::unix::fs::symlink(&case.project, case.home().join("away")).unwrap();
    for line in [
        format!("IdentityFile {theirs}"),
        "IdentityFile ~/away/key".to_owned(),
        "IdentityFile %d/away/key".to_owned(),
        "IdentityFile ~/keys/%h".to_owned(),
        "ControlPath ~/away/%C".to_owned(),
        format!("UserKnownHostsFile /dev/null {theirs}"),
        format!("IdentityAgent {theirs}"),
        format!("ForwardAgent {theirs}"),
        format!("RemoteForward /run/far.sock {theirs}"),
        format!("ProxyCommand {theirs} %h"),
        "ProxyCommand sh -c '~/away/connect %h'".to_owned(),
        "Match exec ~/away/check".to_owned(),
    ] {
        let refused = case.with_ssh_settings(&format!("\n{line}\n")).expect(&line);
        assert!(refused.contains("an agent may change it"), "{refused}");
        assert!(refused.contains("ine 2 of `~/.ssh/config`"), "{refused}");
    }
    fs::write(case.home().join("jump"), "\nIdentityFile key\n").unwrap();
    let nested = "ProxyCommand ssh -F ~/jump -W %h:%p jump.invalid\n";
    let refused = case.with_ssh_settings(nested).unwrap();
    assert!(refused.starts_with("Line 2 of `~/jump`"), "{refused}");
}

#[test]
fn a_line_of_the_ssh_settings_that_is_not_certain_is_refused() {
    let case = Case::following();
    for line in [
        "IdentityFile ~/%k",
        "IdentityFile ${PLACE}/key",
        "IdentityFile ~/${PLACE}/key",
        "IdentityFile ~/[a]%h",
        "IdentityFile \"~/key",
        "IdentityFile ~/\u{fffd}",
        "ProxyCommand sh -c \"$(cat place)\"",
        "ProxyCommand ~/%h/connect",
        "Match exec \"check | grep x\"",
        "Match exec",
    ] {
        let refused = case.with_ssh_settings(&format!("\n{line}\n")).expect(line);
        let certain = refused.contains(SHORT) || refused.contains("cannot be sure");
        assert!(certain, "{line}: {refused}");
        assert!(
            refused.starts_with("Line 2 of `~/.ssh/config`"),
            "{refused}"
        );
    }
}

#[test]
fn the_owners_usual_ssh_settings_are_used() {
    let case = Case::following();
    let home = case.home();
    let text = format!(
        "# IdentityFile key\nHost *\n  AddKeysToAgent yes\n  UseKeychain yes\n\
         IdentityFile ~/.ssh/id_ed25519\n  IdentityFile \"{0}/a key\" # key\n\
         IdentityFile %d/.ssh/%h-%r\n  IdentityFile none\n  IdentityFile ${{HOME}}/.ssh/key\n\
         CertificateFile ~/.ssh/100%%\n\
         IdentityAgent \"~/Library/Group Containers/x/agent.sock\"\nIdentityAgent SSH_AUTH_SOCK\n\
         IdentityAgent $SSH_AUTH_SOCK\nIdentityAgent none\n\
         ControlPath ~/.ssh/cm-%r@%h:%p\nControlPath none\nUserKnownHostsFile /dev/null\n\
         UserKnownHostsFile ~/.ssh/known_hosts ~/.ssh/known_hosts2\nRevokedHostKeys none\n\
         PKCS11Provider /usr/lib/ssh-keychain.dylib\nSecurityKeyProvider internal\n\
         ForwardAgent Yes\nForwardAgent no\n\
         ForwardAgent $SSH_AUTH_SOCK\nForwardAgent ~/agent.sock\nLocalForward 8080 a.invalid:80\n\
         RemoteForward {0}/project/far.sock %d/near.sock\nProxyJump o@jump.invalid:22\nProxyCommand none\n\
         ProxyCommand ssh -W %h:%p jump.invalid 2>/dev/null\n\
         ProxyCommand ssh -F ~/.ssh/config -W %h:%p jump.invalid\n\
         ProxyCommand '{0}/My App/helper' connect 501\n\
         ProxyCommand sh -c \"aws ssm start-session --target %h --parameters 'portNumber=%p'\"\n\
         HostName far.invalid\nRemoteCommand cd sub/folder\nSetEnv PLACE=sub/folder\n\
         Match host far.invalid,near.invalid exec \"nc -z %h 22 2>/dev/null\"\n\
         User o\nMatch all\n",
        home.display()
    );
    assert_eq!(case.with_ssh_settings(&text), None);
}

#[test]
fn the_git_that_signs_in_hears_of_no_program_from_the_hosts_variables() {
    let case = Case::following();
    assert_eq!(case.reaches("fetch").0.unwrap().code, 0);
    let env = fs::read_to_string(case.home().join("ssh.env")).unwrap();
    let named = |start: &str| env.lines().find(|line| line.starts_with(start));
    assert_eq!(named("GIT_ASKPASS="), Some("GIT_ASKPASS="));
    for name in ["GIT_SSH", "SSH_ASKPASS=", "GIT_PROXY", "GIT_SSL", "SHELL="] {
        assert_eq!(named(name), None);
    }
}
