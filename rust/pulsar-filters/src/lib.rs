//! The text filters Pulsar's tools used to start as commands, run in the
//! process: `run("awk", args, io)` does what `awk args` did, on the stdin,
//! stdout and stderr it is given.

pub mod awk;
pub mod grep;
pub mod posix;
pub mod sed;
pub mod small;

use std::io::{BufRead, Read, Write};

/// Where a filter reads and writes.
pub struct Io<'a> {
    pub stdin: &'a mut dyn BufRead,
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
}

/// What a filter did, when run on bytes.
pub struct Ran {
    pub status: i32,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
}

/// The tools this crate is.
pub const TOOLS: &[&str] = &["awk", "grep", "sed", "tr", "cut", "sort", "uniq", "head", "tail", "wc", "tac", "paste", "od"];

/// `tool args`: its exit status. An output that can't be written (the
/// reader went away) ends the run quietly with 141, a SIGPIPE's status.
pub fn run(tool: &str, args: &[Vec<u8>], io: &mut Io) -> i32 {
    match try_run(tool, args, io) {
        Ok(st) => st,
        Err(msg) => {
            let _ = io.out.flush();
            let _ = io.err.write_all(msg.as_bytes());
            2
        }
    }
}

/// run, but something this crate's tool doesn't do (an option, a command,
/// a construct Pulsar never used) is Err with the refusal's text, for the
/// caller to hand the work to the real tool.
pub fn try_run(tool: &str, args: &[Vec<u8>], io: &mut Io) -> Result<i32, String> {
    let r = match tool {
        "awk" => awk::main(args, io),
        "grep" => grep::main(args, io),
        "sed" => sed::main(args, io),
        "tr" | "cut" | "sort" | "uniq" | "head" | "tail" | "wc" | "tac" | "paste" | "od" => small::main(tool, args, io),
        _ => {
            let _ = writeln!(io.err, "pulsar-filters: no such tool: {tool}");
            return Ok(127);
        }
    };
    Ok(match r {
        Ok(st) => match io.out.flush() {
            Ok(()) => st,
            Err(_) => 141,
        },
        Err(Stop::Pipe) => 141,
        Err(Stop::Fatal(st, msg)) => {
            let _ = io.out.flush();
            let _ = io.err.write_all(msg.as_bytes());
            st
        }
        Err(Stop::Refused(msg)) => return Err(msg),
    })
}

/// Counts what passes, to know whether a refused run had touched anything.
struct Tap<T> {
    inner: T,
    n: u64,
}

impl<T: Read> Read for Tap<T> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(b)?;
        self.n += n as u64;
        Ok(n)
    }
}

impl<T: BufRead> BufRead for Tap<T> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        let b = self.inner.fill_buf()?;
        // read from the descriptor, whether or not it is consumed
        self.n += b.len() as u64;
        Ok(b)
    }
    fn consume(&mut self, n: usize) {
        self.inner.consume(n)
    }
}

impl<T: Write> Write for Tap<T> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(b)?;
        self.n += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// `tool args` with `stdin` as its input; Err is a refusal (see try_run),
/// with nothing of the run kept.
pub fn try_bytes(tool: &str, args: &[&[u8]], stdin: &[u8]) -> Result<Ran, String> {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut input = stdin;
    let args: Vec<Vec<u8>> = args.iter().map(|a| a.to_vec()).collect();
    let status = try_run(tool, &args, &mut Io { stdin: &mut input, out: &mut out, err: &mut err })?;
    Ok(Ran { status, out, err })
}

/// `tool args` with `stdin` as its input.
pub fn run_bytes(tool: &str, args: &[&[u8]], stdin: &[u8]) -> Ran {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut input = stdin;
    let args: Vec<Vec<u8>> = args.iter().map(|a| a.to_vec()).collect();
    let status = run(tool, &args, &mut Io { stdin: &mut input, out: &mut out, err: &mut err });
    Ran { status, out, err }
}

/// `tool args` on this process's own stdin, stdout and stderr: what a
/// program run in the tool's place does. Its status is the tool's; a
/// reader that went away ends it as SIGPIPE ends the tool.
pub fn run_std(tool: &str, args: &[Vec<u8>]) -> i32 {
    let stdin = std::io::stdin();
    let mut input = Tap { inner: stdin.lock(), n: 0 };
    let mut out = Tap { inner: std::io::BufWriter::with_capacity(1 << 16, std::io::stdout().lock()), n: 0 };
    let mut err = Tap { inner: std::io::stderr().lock(), n: 0 };
    let r = try_run(tool, args, &mut Io { stdin: &mut input, out: &mut out, err: &mut err });
    let st = match r {
        Ok(st) => st,
        Err(msg) => {
            if input.n == 0 && out.n == 0 && err.n == 0 {
                // nothing read, nothing written: the real tool does it all
                use std::os::unix::ffi::OsStrExt;
                use std::os::unix::process::CommandExt;
                let e = std::process::Command::new(tool).args(args.iter().map(|a| std::ffi::OsStr::from_bytes(a))).exec();
                eprintln!("pulsar: {tool}: {}", strerror(&e));
                return 127;
            }
            let _ = out.flush();
            let _ = err.write_all(msg.as_bytes());
            2
        }
    };
    if st == 141 {
        // SAFETY: the default action for SIGPIPE, then the signal itself
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            libc::raise(libc::SIGPIPE);
        }
    }
    st
}

/// Why a run ended early.
pub enum Stop {
    /// stdout's reader is gone
    Pipe,
    /// the tool's own complaint and status
    Fatal(i32, String),
    /// something this crate's tool doesn't do, said in a line
    Refused(String),
}

impl From<std::io::Error> for Stop {
    fn from(_: std::io::Error) -> Stop {
        Stop::Pipe
    }
}

pub(crate) fn refuse<T>(msg: impl Into<String>) -> Result<T, Stop> {
    Err(Stop::Refused(msg.into()))
}

pub(crate) fn fatal<T>(status: i32, msg: impl Into<String>) -> Result<T, Stop> {
    Err(Stop::Fatal(status, msg.into()))
}

/// A file operand's bytes as a reader (`-` is stdin's, read whole).
pub(crate) fn path_of(arg: &[u8]) -> &std::path::Path {
    use std::os::unix::ffi::OsStrExt;
    std::path::Path::new(std::ffi::OsStr::from_bytes(arg))
}

/// errno's text as the C library gives it ("No such file or directory").
pub(crate) fn strerror(e: &std::io::Error) -> String {
    let s = e.to_string();
    match s.find(" (os error") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

#[allow(dead_code)]
pub(crate) fn read_all(r: &mut dyn Read) -> Vec<u8> {
    let mut b = Vec::new();
    let _ = r.read_to_end(&mut b);
    b
}
