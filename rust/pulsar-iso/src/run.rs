//! Running the commands these programs are made of (podman, skopeo, curl,
//! image-builder, ...), and stopping: one line on stderr, `<program>: <why>`,
//! and an exit status.
//!
//! A program with something to put back (build-installer-iso's SELinux
//! mode, a scratch folder) asks for `Runner::watching`: SIGTERM, SIGHUP and
//! SIGINT are then blocked and taken with sigwait while a command runs, so
//! a wait ends at once with `Stop::Signal`, the caller cleans up, and
//! `die_of` ends the program by that signal. A signal that was ignored when
//! the program started (nohup, a service) is left ignored. The others keep
//! the default action: the signal ends them where they stand. The commands
//! themselves start with none of these blocked (`cmd`).

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use nix::sys::signal::{raise, SigSet, Signal};

/// Why a run ends early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// with this exit status; why has been said
    Status(i32),
    /// a signal arrived while a command ran
    Signal(Signal),
}

pub type Res<T> = Result<T, Stop>;

fn ignored(sig: libc::c_int) -> bool {
    // SAFETY: a query (no new action) into a zeroed struct of our own.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN
    }
}

/// Whether SIGPIPE was ignored when the program started. Rust's runtime
/// ignores it before main and gives every command it starts the default
/// action, so this is read before the runtime (.init_array) and put back in
/// each command: a service started with SIGPIPE ignored runs podman with it
/// ignored, as it would from any shell.
static PIPE_IGNORED: AtomicBool = AtomicBool::new(false);

extern "C" fn note_sigpipe() {
    PIPE_IGNORED.store(ignored(libc::SIGPIPE), Ordering::Relaxed);
}

#[used]
#[link_section = ".init_array"]
static NOTE_SIGPIPE: extern "C" fn() = note_sigpipe;

pub struct Runner {
    /// the program's name, which starts every line it writes to stderr
    pub name: &'static str,
    /// the exit status when a command can't be started at all
    pub cannot_run: i32,
    /// the signals that end a wait, with SIGCHLD; none when nothing needs
    /// putting back
    watch: Option<SigSet>,
}

impl Runner {
    pub fn new(name: &'static str, cannot_run: i32) -> Runner {
        // keeps the constructor in the link
        std::hint::black_box(&NOTE_SIGPIPE);
        Runner { name, cannot_run, watch: None }
    }

    /// Call before any thread is started: the mask is the thread's.
    pub fn watching(name: &'static str, cannot_run: i32) -> Runner {
        let mut r = Runner::new(name, cannot_run);
        let mut set = SigSet::empty();
        for sig in [Signal::SIGTERM, Signal::SIGHUP, Signal::SIGINT] {
            if !ignored(sig as libc::c_int) {
                set.add(sig);
            }
        }
        set.add(Signal::SIGCHLD);
        if set.thread_block().is_ok() {
            r.watch = Some(set);
        }
        r
    }

    /// `<program>: <why>` on stderr.
    pub fn say(&self, why: impl std::fmt::Display) {
        let _ = writeln!(std::io::stderr(), "{}: {why}", self.name);
    }

    /// `<program>: <why>` on stderr, and the status to end with.
    pub fn fail(&self, status: i32, why: impl std::fmt::Display) -> Stop {
        self.say(why);
        Stop::Status(status)
    }

    /// A line on stdout. One that can't be written ends the run.
    pub fn out(&self, line: impl std::fmt::Display) -> Res<()> {
        let mut o = std::io::stdout().lock();
        writeln!(o, "{line}").and_then(|()| o.flush()).map_err(|e| self.fail(1, format_args!("cannot write to stdout: {e}")))
    }

    /// A command, to be given its arguments and run with the methods below.
    /// The standard library starts it with this thread's signal mask: the
    /// signals `watching` blocked to wait on are let through again, so a
    /// TERM ends the command. One that was ignored stays ignored.
    pub fn cmd(&self, program: impl AsRef<OsStr>) -> Command {
        self.command(program, self.watch)
    }

    /// A command for `status_to_the_end` (setenforce): it keeps the mask, so
    /// a TERM, HUP or INT sent to the whole group cannot stop it half way
    /// and leave the host permissive.
    pub fn cmd_to_the_end(&self, program: impl AsRef<OsStr>) -> Command {
        self.command(program, None)
    }

    fn command(&self, program: impl AsRef<OsStr>, watch: Option<SigSet>) -> Command {
        let mut c = Command::new(program);
        let pipe_ignored = PIPE_IGNORED.load(Ordering::Relaxed);
        if watch.is_some() || pipe_ignored {
            // SAFETY: sigprocmask(2) and signal(2) alone between fork and
            // exec, both async-signal-safe, as pre_exec requires.
            unsafe {
                c.pre_exec(move || {
                    if let Some(watch) = watch {
                        watch.thread_unblock().map_err(std::io::Error::from)?;
                    }
                    if pipe_ignored {
                        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                    }
                    Ok(())
                });
            }
        }
        c
    }

    /// A watched signal that has arrived and not yet been acted on.
    fn pending(&self) -> Option<Signal> {
        let watch = self.watch.as_ref()?;
        // SAFETY: sigpending fills a set of our own, which sigismember reads.
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigpending(&mut set);
            [Signal::SIGTERM, Signal::SIGHUP, Signal::SIGINT]
                .into_iter()
                .find(|&s| watch.contains(s) && libc::sigismember(&set, s as libc::c_int) == 1)
        }
    }

    pub fn spawn(&self, c: &mut Command) -> Res<Child> {
        if let Some(sig) = self.pending() {
            return Err(Stop::Signal(sig));
        }
        c.spawn().map_err(|e| self.fail(self.cannot_run, format_args!("cannot run {}: {e}", c.get_program().to_string_lossy())))
    }

    /// Wait for a command; a watched signal ends the wait and leaves the
    /// command running.
    pub fn wait(&self, child: &mut Child) -> Res<i32> {
        let Some(watch) = &self.watch else {
            return self.settle(child);
        };
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Ok(code(status)),
                Ok(None) => {}
                Err(e) => return Err(self.fail(self.cannot_run, format_args!("cannot wait for a command: {e}"))),
            }
            match watch.wait() {
                Ok(Signal::SIGCHLD) | Err(_) => {}
                Ok(sig) => return Err(Stop::Signal(sig)),
            }
        }
    }

    /// Wait for a command to its end, whatever signal arrives.
    fn settle(&self, child: &mut Child) -> Res<i32> {
        child.wait().map(code).map_err(|e| self.fail(self.cannot_run, format_args!("cannot wait for a command: {e}")))
    }

    /// Run a command; its exit status.
    pub fn status(&self, c: &mut Command) -> Res<i32> {
        let mut child = self.spawn(c)?;
        self.wait(&mut child)
    }

    /// Run a command that must not be left half done (setenforce, cleaning
    /// up): started whatever signal is pending, and waited for to its end.
    pub fn status_to_the_end(&self, c: &mut Command) -> Res<i32> {
        let mut child = c
            .spawn()
            .map_err(|e| self.fail(self.cannot_run, format_args!("cannot run {}: {e}", c.get_program().to_string_lossy())))?;
        self.settle(&mut child)
    }

    /// Run a command that has to succeed: a failure ends the run with the
    /// command's status.
    pub fn must(&self, c: &mut Command) -> Res<()> {
        match self.status(c)? {
            0 => Ok(()),
            s => Err(self.fail(s, format_args!("{} failed (status {s})", describe(c)))),
        }
    }

    /// Run a command; its exit status and what it wrote to stdout.
    pub fn output(&self, c: &mut Command) -> Res<(i32, Vec<u8>)> {
        self.output_given(c, None)
    }

    /// The same, with `input` on the command's stdin (a secret that must
    /// not be on a command line or in a file): no more than a pipe holds.
    pub fn output_given(&self, c: &mut Command, input: Option<&[u8]>) -> Res<(i32, Vec<u8>)> {
        if input.is_some() {
            c.stdin(Stdio::piped());
        }
        let mut child = self.spawn(c.stdout(Stdio::piped()))?;
        if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
            // a command that doesn't read it says so with its status
            let _ = stdin.write_all(input);
        }
        let mut pipe = child.stdout.take().expect("stdout was piped");
        // read on a thread, so a signal still ends the wait at once
        let reader = std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = pipe.read_to_end(&mut v);
            v
        });
        let status = self.wait(&mut child)?;
        Ok((status, reader.join().unwrap_or_default()))
    }

    /// The stdout of a command that has to succeed, as text.
    pub fn text(&self, c: &mut Command) -> Res<String> {
        let (status, out) = self.output(c)?;
        if status != 0 {
            return Err(self.fail(status, format_args!("{} failed (status {status})", describe(c))));
        }
        String::from_utf8(out).map_err(|_| self.fail(1, format_args!("{} did not answer in UTF-8", describe(c))))
    }

    /// `a | b`: both exit statuses.
    pub fn pipe(&self, a: &mut Command, b: &mut Command) -> Res<(i32, i32)> {
        let mut first = self.spawn(a.stdout(Stdio::piped()))?;
        let between = first.stdout.take().expect("stdout was piped");
        let mut second = self.spawn(b.stdin(between))?;
        let sa = self.wait(&mut first)?;
        let sb = self.wait(&mut second)?;
        Ok((sa, sb))
    }
}

/// A command for a message: its name and first argument (`podman pull`).
pub fn describe(c: &Command) -> String {
    let name = std::path::Path::new(c.get_program()).file_name().unwrap_or(c.get_program()).to_string_lossy().into_owned();
    match c.get_args().next() {
        Some(a) if !a.as_encoded_bytes().starts_with(b"-") => format!("{name} {}", a.to_string_lossy()),
        _ => name,
    }
}

/// An exit status as one number: the code, or 128 + the signal that ended
/// the command.
pub fn code(status: ExitStatus) -> i32 {
    status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

/// End the program by `sig`, as it would have ended had nothing needed
/// putting back first.
pub fn die_of(sig: Signal) -> ! {
    let mut set = SigSet::empty();
    set.add(sig);
    let _ = raise(sig);
    let _ = set.thread_unblock();
    std::process::exit(128 + sig as i32)
}

/// End the program as `result` says.
pub fn finish(result: Res<()>) -> ! {
    match result {
        Ok(()) => std::process::exit(0),
        Err(Stop::Status(s)) => std::process::exit(s),
        Err(Stop::Signal(sig)) => die_of(sig),
    }
}

/// The folder above the one the program was started from, by the path it
/// was started with: the entry scripts start each program under the
/// script's own path (scripts/build-iso.sh), so this is the checkout. A
/// link to the program counts where the link is.
pub fn checkout() -> std::io::Result<std::path::PathBuf> {
    let me = std::path::PathBuf::from(std::env::args_os().next().unwrap_or_default());
    // started by a bare name found on PATH: the system knows which file
    let me = if me.components().count() > 1 { std::path::absolute(me)? } else { std::env::current_exe()? };
    match me.parent().and_then(|d| d.parent()) {
        Some(d) => Ok(d.to_path_buf()),
        None => Err(std::io::Error::other("the program's path has no folder above it")),
    }
}

/// Whether a command of this name can be run from PATH: asked before a long
/// build starts, so a missing tool stops it at the start and not an hour in.
pub fn on_path(name: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|d| {
        let p = d.join(name);
        p.is_file() && nix::unistd::access(&p, nix::unistd::AccessFlags::X_OK).is_ok()
    })
}
