use super::job::Job;
use super::launch::{self, Screen};
use super::{BoundaryError, Words, windows};
use crate::frames::{self, Frame, Size};
use crate::opening::{ANSWER, Opening};
use crate::request::Request;
use std::fs::File;
use std::io::{PipeReader, PipeWriter, Read, Write};
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::Builder;
use std::time::Duration;
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};

/// Keeps a program on the terminal from starting a program of the same name planted in its
/// folder ahead of `PATH`, such as a project's `git.bat` when it runs `git`.
const NO_FOLDER_SEARCH: (&str, &str) = ("NoDefaultCurrentDirectoryInExePath", "1");
/// The console takes nothing over from the helper: no cursor to ask for, no other option.
const NO_OPTIONS: u32 = 0;
/// The most output passed to the host in one write.
const OUTPUT_BYTES: usize = 16 * 1024;
/// How long the console may take to draw its last lines and end. What is still there then ends
/// with the host's job once the helper exits.
const CLOSE_TIME: Duration = Duration::from_secs(5);
/// The console's own host process ended while the agent still ran.
const CONSOLE_LOST: &str = "its terminal ended before it did";
/// Nothing listens to the host's frames.
const INPUT_LOST: &str = "its input could not be heard";

/// A pseudo console until it is closed, once. The lock is held for a size change or to take
/// the console out for closing, never while input or output is written.
struct Console {
    handle: Mutex<Option<HPCON>>,
}

impl Console {
    /// Makes a console. Its host process is a child of the helper, so it joins every job the
    /// helper is in. Input: the size. Output: the console, the end its input is written to and
    /// the end its output is read from, or the failed step.
    fn open(size: Size) -> Result<(Self, PipeWriter, PipeReader), BoundaryError> {
        let pipe = || {
            std::io::pipe().map_err(|error| BoundaryError::Windows {
                step: "make the terminal's pipes",
                code: error.raw_os_error().map_or(0, |code| code as u32),
            })
        };
        let (typed, input) = pipe()?;
        let (output, drawn) = pipe()?;
        let mut handle: HPCON = 0;
        // SAFETY: both pipe ends are live for the call, which duplicates them for the console's
        // host, and the handle's place outlives the call.
        let made = unsafe {
            CreatePseudoConsole(
                cells(size),
                typed.as_raw_handle(),
                drawn.as_raw_handle(),
                NO_OPTIONS,
                &mut handle,
            )
        };
        if made < 0 {
            return Err(windows("make the agent's terminal")(made as u32));
        }
        assert_ne!(handle, 0);
        let handle = Mutex::new(Some(handle));
        Ok((Self { handle }, input, output))
    }

    /// Changes the size, which the programs on the console are told. A closed console is left
    /// alone; so is one whose host is gone, as its end is noticed by its output.
    fn resize(&self, size: Size) {
        let held = self.handle.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(handle) = *held {
            // SAFETY: the console is live: closing it first takes it out under this lock.
            unsafe { ResizePseudoConsole(handle, cells(size)) };
        }
    }

    /// Closes the console, which waits until its host drew the last lines and ended, so its
    /// output must be read meanwhile. Closing again does nothing.
    fn close(&self) {
        let taken = self
            .handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(handle) = taken {
            // SAFETY: the console was live and, taken out under the lock, is used by nobody else.
            unsafe { ClosePseudoConsole(handle) };
        }
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        self.close();
    }
}

fn cells(size: Size) -> COORD {
    COORD {
        X: size.cols() as i16,
        Y: size.rows() as i16,
    }
}

/// Runs the program on a terminal of its own: what the terminal draws goes to the helper's
/// output as it is, and the host's frames on the helper's input become typed bytes and size
/// changes. The program gets the console and none of the helper's handles. Ends the whole job
/// when the program exits, when a frame is broken or when the console is lost. One end of the
/// console's input stays open to the last, as some Windows versions end a console whose input
/// ended. Inputs: the request, the size, the container and capability SIDs and the job. Output:
/// the exit code, or why the program did not start or was ended.
pub(super) fn start(
    request: &Request,
    size: Size,
    container: &Words,
    capabilities: &[Words],
    job: Job,
) -> Result<u32, BoundaryError> {
    launch::keep_standard_handles().map_err(windows("keep the host's pipes to itself"))?;
    let host_says = own_file(std::io::stdin().as_handle())?;
    let host_sees = own_file(std::io::stdout().as_handle())?;
    // SAFETY: Windows guards its environment itself, so setting a variable is always sound there.
    unsafe { std::env::set_var(NO_FOLDER_SEARCH.0, NO_FOLDER_SEARCH.1) };
    let (console, input, output) = Console::open(size)?;
    let handle = *console
        .handle
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let screen = Screen::Terminal(handle.expect("a new console is open"));
    let run = Arc::new(Run {
        console,
        job,
        broken: OnceLock::new(),
    });
    let answers = input.try_clone().map_err(pipe_failed)?;
    let kept = input.try_clone().map_err(pipe_failed)?;
    let drawn = shown(&run, output, host_sees, answers)?;
    let process = launch::begin(request, container, capabilities, &run.job, screen)?;
    let hearing = run.clone();
    let heard = Builder::new()
        .name("terminal-input".into())
        .spawn(move || hear(&hearing, host_says, input));
    if heard.is_err() {
        run.end(INPUT_LOST);
    }
    if run.broken.get().is_some() {
        let _ = run.job.end();
    }
    let code = launch::finish(&process);
    let broken = run.broken.get().copied();
    let _ = run.job.end();
    let closing = run.clone();
    let _ = Builder::new()
        .name("terminal-close".into())
        .spawn(move || closing.console.close());
    let _ = drawn.recv_timeout(CLOSE_TIME);
    drop(kept);
    match broken {
        Some(reason) => Err(BoundaryError::Ended(reason.into())),
        None => code,
    }
}

/// What the helper's threads share about one program on a terminal.
struct Run {
    console: Console,
    job: Job,
    broken: OnceLock<&'static str>,
}

impl Run {
    /// Ends the program and all it started, for the first reason given.
    fn end(&self, reason: &'static str) {
        let _ = self.broken.set(reason);
        let _ = self.job.end();
    }
}

/// A handle of the helper's own to one of its standard pipes, which no child inherits.
fn own_file(handle: BorrowedHandle<'_>) -> Result<File, BoundaryError> {
    let owned = handle.try_clone_to_owned().map_err(pipe_failed)?;
    Ok(File::from(owned))
}

fn pipe_failed(error: std::io::Error) -> BoundaryError {
    BoundaryError::Windows {
        step: "open the terminal's pipes",
        code: error.raw_os_error().map_or(0, |code| code as u32),
    }
}

/// Starts the thread that passes the console's output on until the console ends, answering its
/// first cursor question. It reads on when the host stopped listening, since a console nobody
/// reads never closes. Inputs: the run, the output, the host's pipe and the console's input.
/// Output: what tells that all was passed on.
fn shown(
    run: &Arc<Run>,
    mut output: PipeReader,
    mut host: File,
    answers: PipeWriter,
) -> Result<Receiver<()>, BoundaryError> {
    let (told, drawn) = channel();
    let run = Arc::downgrade(run);
    Builder::new()
        .name("terminal-output".into())
        .spawn(move || {
            let mut piece = vec![0u8; OUTPUT_BYTES];
            let mut opening = Opening::default();
            let mut answers = Some(answers);
            let mut listening = true;
            while let Ok(count @ 1..) = output.read(&mut piece) {
                let (show, asked) = opening.pass(&piece[..count]);
                if asked && let Some(mut input) = answers.take() {
                    let _ = input.write_all(ANSWER);
                }
                if opening.over() {
                    answers = None;
                }
                listening = listening && host.write_all(&show).is_ok();
            }
            if listening {
                let _ = host.write_all(opening.held());
            }
            if let Some(run) = run.upgrade() {
                run.end(CONSOLE_LOST);
            }
            let _ = told.send(());
        })
        .map_err(pipe_failed)?;
    Ok(drawn)
}

/// Does what the host's frames say until its input ends between two frames, which leaves the
/// program running without further input, or a frame is broken, which ends the run. No lock is
/// held while typed bytes are written, so a console that takes none delays nothing else.
fn hear(run: &Run, mut host: File, mut input: PipeWriter) {
    loop {
        match frames::next(&mut host) {
            Ok(Some(Frame::Input(typed))) => {
                if input.write_all(&typed).is_err() {
                    return;
                }
            }
            Ok(Some(Frame::Resize(size))) => run.console.resize(size),
            Ok(None) => return,
            Err(reason) => return run.end(reason),
        }
    }
}
