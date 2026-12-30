use crate::frames::Size;
use crate::profile::check_path;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// The flag before the boundary profile path.
pub const PROFILE_FLAG: &str = "--profile";
/// The flag before the size of the terminal the agent gets, such as `80x25`. Without it the
/// agent's input and output are the helper's own pipes.
pub const TERMINAL_FLAG: &str = "--terminal";
/// The flag that says programs in a box made a pipe on this computer since the host started and no
/// start failed after it. Without it a start first has a program of ours make one in the box.
pub const PIPES_FLAG: &str = "--pipes-checked";
/// The marker between the helper's own arguments and the agent's program.
pub const SEPARATOR: &str = "--";
/// The only argument of the second helper, which the first one starts in a logon of its own. What
/// it starts comes in its variables ([`crate::handover`]).
pub const LOGON_FLAG: &str = "--in-its-own-logon";
/// The only argument of the helper's program in the box, which makes one pipe there and ends.
pub const PIPE_FLAG: &str = "--make-a-pipe";
/// The exit code the helper returns when it refuses to start the agent.
pub const REFUSED_EXIT: u8 = 125;
/// The exit code the helper returns when it ended a started agent because its terminal or what
/// the host said to it broke.
pub const BROKEN_EXIT: u8 = 124;
/// The most arguments the helper passes to the agent.
pub const ARGS_MAX: usize = 1024;
/// How the helper is called, shown when its arguments are wrong.
pub const USAGE: &str = "usage: crazyagent-win-boundary --profile <file> [--terminal <columns>x<rows>] [--pipes-checked] -- <program> [arguments]";

/// One launch the helper was asked for: the profile file, the size of the agent's terminal or
/// none for a pipe run, whether pipes are known to work in a box, the agent's program as a plain
/// drive path, and the program's arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub profile: PathBuf,
    pub terminal: Option<Size>,
    pub pipes_checked: bool,
    pub program: String,
    pub args: Vec<OsString>,
}

/// What the helper is asked to do: start an agent for the host; as the second helper, start the
/// agent's box in the logon it runs in; or, in the box, make a pipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    Start(Request),
    Box,
    Pipe,
}

/// Reads the helper's arguments, without the helper's own name. Output: what to do, or the plain
/// reason it was refused.
pub fn order(args: Vec<OsString>) -> Result<Order, &'static str> {
    match args.as_slice() {
        [flag] if flag == LOGON_FLAG => Ok(Order::Box),
        [flag] if flag == PIPE_FLAG => Ok(Order::Pipe),
        _ => parse(args).map(Order::Start),
    }
}

impl Request {
    /// A start of the helper's own program in a box. Inputs: its path and its only argument.
    pub(crate) fn of_our_own(program: String, flag: &str) -> Self {
        Self {
            profile: PathBuf::new(),
            terminal: None,
            pipes_checked: true,
            program,
            args: vec![flag.into()],
        }
    }

    /// The arguments [`parse`] reads this request from.
    pub(crate) fn words(&self) -> Vec<OsString> {
        let mut words = vec![PROFILE_FLAG.into(), self.profile.clone().into()];
        if let Some(size) = self.terminal {
            words.extend([TERMINAL_FLAG.into(), size.to_string().into()]);
        }
        if self.pipes_checked {
            words.push(PIPES_FLAG.into());
        }
        words.extend([SEPARATOR.into(), self.program.clone().into()]);
        words.extend(self.args.iter().cloned());
        words
    }
}

/// Reads a request to start an agent, without the helper's own name: `--profile <file> [--terminal
/// <columns>x<rows>] [--pipes-checked] -- <program> [arguments]`. The profile and program must be plain drive paths, and batch files are refused
/// because Windows runs them through `cmd.exe` with its own parsing. Input: the arguments.
/// Output: the request, or the plain reason it was refused.
pub fn parse(args: Vec<OsString>) -> Result<Request, &'static str> {
    let mut args = args.into_iter();
    if args.next().as_deref() != Some(OsStr::new(PROFILE_FLAG)) {
        return Err(USAGE);
    }
    let profile = args.next().ok_or(USAGE)?;
    let mut marker = args.next();
    let size = if marker.as_deref() == Some(OsStr::new(TERMINAL_FLAG)) {
        let size = args.next().ok_or(USAGE)?;
        marker = args.next();
        Some(size)
    } else {
        None
    };
    let pipes_checked = marker.as_deref() == Some(OsStr::new(PIPES_FLAG));
    if pipes_checked {
        marker = args.next();
    }
    if marker.as_deref() != Some(OsStr::new(SEPARATOR)) {
        return Err(USAGE);
    }
    let program = args.next().ok_or(USAGE)?;
    let rest: Vec<OsString> = args.collect();
    if rest.len() > ARGS_MAX {
        return Err("the agent has more than 1024 arguments");
    }
    let terminal = size
        .map(|size| Size::parse(size.to_str().unwrap_or_default()))
        .transpose()?;
    let profile = profile
        .into_string()
        .map_err(|_| "the profile path is not Unicode text")?;
    check_path(&profile)?;
    let program = program
        .into_string()
        .map_err(|_| "the program path is not Unicode text")?;
    check_path(&program)?;
    let lower = program.to_ascii_lowercase();
    if lower.ends_with(".bat") || lower.ends_with(".cmd") {
        return Err("batch files are refused; start cmd.exe with /C instead");
    }
    Ok(Request {
        profile: PathBuf::from(profile),
        terminal,
        pipes_checked,
        program,
        args: rest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_well_formed_call_names_the_profile_program_and_arguments() {
        let request = parse(args(&[
            "--profile",
            r"C:\Users\mira\AppData\Local\CrazyAgent\profiles\a1.profile",
            "--",
            r"C:\Windows\System32\cmd.exe",
            "/C",
            "echo hi",
            "",
        ]))
        .unwrap();
        assert_eq!(
            request.profile,
            PathBuf::from(r"C:\Users\mira\AppData\Local\CrazyAgent\profiles\a1.profile")
        );
        assert_eq!(request.program, r"C:\Windows\System32\cmd.exe");
        assert_eq!(request.args, args(&["/C", "echo hi", ""]));
        let bare = parse(args(&[
            "--profile",
            r"C:\p\a.profile",
            "--",
            r"C:\bin\tool.exe",
        ]))
        .unwrap();
        assert!(bare.args.is_empty());
    }

    #[test]
    fn missing_pieces_relative_paths_and_batch_files_are_refused() {
        let profile = r"C:\p\a.profile";
        let program = r"C:\bin\tool.exe";
        assert_eq!(parse(args(&[])), Err(USAGE));
        assert_eq!(parse(args(&["--profile"])), Err(USAGE));
        assert_eq!(parse(args(&["--profile", profile, program])), Err(USAGE));
        assert_eq!(parse(args(&["--profile", profile, "--"])), Err(USAGE));
        assert_eq!(
            parse(args(&["--policy", profile, "--", program])),
            Err(USAGE)
        );
        assert!(parse(args(&["--profile", "a.profile", "--", program])).is_err());
        assert!(parse(args(&["--profile", profile, "--", "tool.exe"])).is_err());
        assert!(
            parse(args(&[
                "--profile",
                profile,
                "--",
                r"\\server\share\tool.exe"
            ]))
            .is_err()
        );
        for batch in [r"C:\bin\run.bat", r"C:\bin\RUN.CMD"] {
            assert_eq!(
                parse(args(&["--profile", profile, "--", batch])),
                Err("batch files are refused; start cmd.exe with /C instead")
            );
        }
        for spelled in [
            r"C:\bin\run.cmd.",
            r"C:\bin\run.cmd ",
            r"C:\bin\run.bat. .",
            r"C:\bin\tool.exe:x.cmd",
            r"C:\bin\tool.exe:stream",
        ] {
            assert!(
                parse(args(&["--profile", profile, "--", spelled])).is_err(),
                "{spelled}: Windows drops trailing dots and spaces and reads a colon as a stream"
            );
        }
        let mut many = args(&["--profile", profile, "--", program]);
        many.extend((0..=ARGS_MAX).map(|n| OsString::from(n.to_string())));
        assert_eq!(parse(many), Err("the agent has more than 1024 arguments"));
    }

    #[test]
    fn a_terminal_is_asked_for_by_its_size_before_the_program_and_refused_otherwise() {
        let profile = r"C:\p\a.profile";
        let program = r"C:\bin\tool.exe";
        let asked = |words: &[&str]| {
            let mut list = args(&["--profile", profile]);
            list.extend(args(words));
            parse(list)
        };
        let request = asked(&["--terminal", "80x25", "--", program, "--terminal", "1x1"]).unwrap();
        assert_eq!(request.terminal, Size::new(80, 25).ok());
        assert_eq!(request.args, args(&["--terminal", "1x1"]));
        assert_eq!(asked(&["--", program]).unwrap().terminal, None);
        for words in [
            &["--terminal"][..],
            &["--terminal", "80x25"],
            &["--terminal", "80x25", program],
            &["--terminal", "80x25", "--"],
            &["--terminal", "80x25", "--terminal", "80x25", "--", program],
        ] {
            assert_eq!(asked(words), Err(USAGE), "{words:?}");
        }
        for size in ["", "80", "0x25", "80x1001", "80x25 ", "--"] {
            assert_eq!(
                asked(&["--terminal", size, "--", program]),
                Err(crate::frames::WRONG_SIZE),
                "{size:?}"
            );
        }
        for batch in [r"C:\bin\run.bat", r"C:\bin\RUN.CMD"] {
            assert_eq!(
                asked(&["--terminal", "80x25", "--", batch]),
                Err("batch files are refused; start cmd.exe with /C instead")
            );
        }
    }

    #[test]
    fn a_host_says_that_pipes_were_checked_before_the_program_only() {
        let (profile, program) = (r"C:\p\a.profile", r"C:\bin\tool.exe");
        let asked = |words: &[&str]| parse(args(&[&["--profile", profile], words].concat()));
        for (words, checked) in [
            (&["--", program][..], false),
            (&["--", program, PIPES_FLAG], false),
            (&[PIPES_FLAG, "--", program], true),
            (&["--terminal", "80x25", PIPES_FLAG, "--", program], true),
        ] {
            let request = asked(words).unwrap();
            assert_eq!(request.pipes_checked, checked, "{words:?}");
            assert_eq!(parse(request.words()), Ok(request));
        }
        for words in [
            &[PIPES_FLAG, PIPES_FLAG, "--", program][..],
            &[PIPES_FLAG, "--terminal", "80x25", "--", program],
            &[PIPES_FLAG, program],
        ] {
            assert_eq!(asked(words), Err(USAGE), "{words:?}");
        }
    }

    #[test]
    fn the_second_helper_is_called_by_its_flag_alone() {
        assert_eq!(order(args(&[LOGON_FLAG])), Ok(Order::Box));
        assert_eq!(order(args(&[PIPE_FLAG])), Ok(Order::Pipe));
        for more in [&[][..], &[LOGON_FLAG, "x"], &["x", LOGON_FLAG]] {
            assert_eq!(order(args(more)), Err(USAGE), "{more:?}");
        }
        let words = args(&[
            "--profile",
            r"C:\p\a.profile",
            "--",
            r"C:\b\t.exe",
            LOGON_FLAG,
        ]);
        let request = parse(words.clone()).unwrap();
        assert_eq!(request.words(), words);
        assert_eq!(order(words), Ok(Order::Start(request)));
    }

    #[cfg(unix)]
    #[test]
    fn a_program_path_that_is_not_unicode_is_refused() {
        use std::os::unix::ffi::OsStringExt;
        let mut list = args(&["--profile", r"C:\p\a.profile", "--"]);
        list.push(OsString::from_vec(vec![b'C', b':', b'\\', 0xff]));
        assert_eq!(parse(list), Err("the program path is not Unicode text"));
    }

    #[cfg(windows)]
    #[test]
    fn a_program_path_that_is_not_unicode_is_refused() {
        use std::os::windows::ffi::OsStringExt;
        let mut list = args(&["--profile", r"C:\p\a.profile", "--"]);
        list.push(OsString::from_wide(&[
            b'C' as u16,
            b':' as u16,
            b'\\' as u16,
            0xd800,
        ]));
        assert_eq!(parse(list), Err("the program path is not Unicode text"));
    }
}
