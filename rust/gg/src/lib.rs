//! gg and ggm, the Steam launch options:  gg [gamescale flags] %command%
//!
//! gamescale outermost on purpose. It ends in `exec "$@"`, replacing itself
//! with what it launches, and its restore hangs off FD 9 -- a lock the game
//! inherits and the kernel releases however the game dies. The exec chain
//! gg -> gamescale -> gamemoderun -> game passes that fd straight through.
//!
//! The other order sets LD_PRELOAD before gamescale runs, so gamescale's bash
//! and every gdctl/gsettings/flatpak-spawn helper it shells out to registers
//! with gamemode on the way past. It works; it is churn.
//!
//! Both are static binaries. Flatpak Steam and Faugus run them inside their
//! own runtime (/usr/lib/pulsar/sandbox-bin links to /usr/bin/gg), whose
//! glibc is older than the image's, so a dynamically linked build would not
//! start there.
//!
//! Each program is an exec and nothing else, as the scripts were: the
//! environment, the open file descriptors (FD 9 among them), the ignored
//! signals and the signal mask reach the next program as they arrived. That
//! is why the binaries have no Rust `main`: the standard library's startup
//! ignores SIGPIPE, and std's `Command::exec` resets SIGPIPE and the signal
//! mask; a C `main` that calls execvp does neither. These pass the
//! environment on exactly as it came. bash differed in its own variables
//! only: it dropped an inherited `_`, and added PWD and SHLVL to an
//! environment that had none.
//!
//! (Port of scripts/gg and scripts/ggm; the bats cases are in tests/gg.bats,
//! which runs against the binaries through PULSAR_GG and PULSAR_GGM.)

use std::ffi::CStr;
use std::os::raw::{c_char, c_int};

/// The arguments after argv[0], as C strings.
///
/// # Safety
/// `argv` is main's: `argc` valid pointers to NUL-terminated strings.
pub unsafe fn args<'a>(argc: c_int, argv: *const *const c_char) -> Vec<&'a CStr> {
    (1..argc.max(1) as isize).map(|i| CStr::from_ptr(*argv.offset(i))).collect()
}

/// Splits gg's arguments into gamescale's leading flags and the command:
/// the flags, and the index the command starts at.
///
/// LEADING FLAGS ARE FORWARDED TO GAMESCALE, which is the whole reason this
/// is not a one-liner. `exec gamescale gamemoderun "$@"` hands -x to
/// GAMEMODERUN, which tries to execute it and dies with "env: '-x': No such
/// file or directory" -- so a flag typo would stop the game from starting at
/// all. That is the one thing a launch wrapper must never do.
///
/// -s/--scale and -e/--env carry a value; everything else is a bare flag, and
/// short flags combine (-wn, -xm). In a combined one, the first s or e takes
/// the rest of it as its value (-s1.5), or the next word when it is the last
/// letter (-fs 1.5). Parsing stops at the first non-flag or --, matching
/// gamescale's own parser. A value flag with nothing after it ends the flags
/// (it goes on to gamemoderun) instead of being taken alone.
pub fn split<'a>(args: &[&'a [u8]]) -> (Vec<&'a [u8]>, usize) {
    let mut opts = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i];
        let left = args.len() - i;
        if a == b"--" {
            i += 1;
            break;
        }
        if matches!(a, b"-s" | b"--scale" | b"-e" | b"--env") {
            if left < 2 {
                break;
            }
            opts.extend_from_slice(&args[i..i + 2]);
            i += 2;
        } else if a.len() >= 2 && a[0] == b'-' && a[1] != b'-' {
            // short flags, alone or combined: -[!-]*
            if takes_next(a) && left >= 2 {
                opts.extend_from_slice(&args[i..i + 2]);
                i += 2;
            } else {
                opts.push(a);
                i += 1;
            }
        } else if a.len() >= 2 && a[0] == b'-' {
            // any other long flag is bare: -?*
            opts.push(a);
            i += 1;
        } else {
            break;
        }
    }
    (opts, i)
}

/// A combined short flag whose first s or e is its last letter, so its value
/// is the next word: ^-[^se-]*[se]$
fn takes_next(a: &[u8]) -> bool {
    let body = &a[1..];
    match body.split_last() {
        Some((last, rest)) => matches!(last, b's' | b'e') && !rest.iter().any(|c| matches!(c, b's' | b'e' | b'-')),
        None => false,
    }
}

/// execvp(prog, argv), as bash's `exec` runs a command: found on PATH, with
/// argv[0] the name as written. It returns only when that fails: then the
/// exit status bash's `exec` gives, 127 for a command that isn't there and
/// 126 for one that can't run, after a line on stderr.
pub fn exec(me: &str, prog: &CStr, rest: &[&CStr]) -> c_int {
    let mut argv: Vec<*const c_char> = Vec::with_capacity(rest.len() + 2);
    argv.push(prog.as_ptr());
    argv.extend(rest.iter().map(|a| a.as_ptr()));
    argv.push(std::ptr::null());
    // SAFETY: argv is NULL-terminated and its strings outlive the call.
    unsafe { libc::execvp(prog.as_ptr(), argv.as_ptr()) };
    let err = std::io::Error::last_os_error();
    let name = prog.to_string_lossy();
    let (code, why) = match err.raw_os_error() {
        Some(libc::ENOENT) | Some(libc::ENOTDIR) => (127, "not found".to_string()),
        _ => (126, format!("cannot execute: {}", strerror(&err))),
    };
    eprintln!("{me}: exec: {name}: {why}");
    code
}

/// The error's text without std's " (os error N)".
fn strerror(err: &std::io::Error) -> String {
    let s = err.to_string();
    match s.rfind(" (os error ") {
        Some(at) => s[..at].to_string(),
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::split;

    fn run(args: &[&str]) -> (Vec<String>, Vec<String>) {
        let b: Vec<&[u8]> = args.iter().map(|a| a.as_bytes()).collect();
        let (opts, at) = split(&b);
        let s = |v: &[&[u8]]| v.iter().map(|a| String::from_utf8(a.to_vec()).unwrap()).collect();
        (s(&opts), s(&b[at..]))
    }

    #[test]
    fn short_and_long_forms() {
        assert_eq!(run(&["-x", "/g"]), (vec!["-x".into()], vec!["/g".into()]));
        assert_eq!(run(&["--foo=1", "/g"]), (vec!["--foo=1".into()], vec!["/g".into()]));
        assert_eq!(run(&["-", "/g"]), (vec![], vec!["-".into(), "/g".into()]));
        assert_eq!(run(&["---", "/g"]), (vec!["---".into()], vec!["/g".into()]));
        assert_eq!(run(&["-xse", "1", "/g"]), (vec!["-xse".into()], vec!["1".into(), "/g".into()]));
        assert_eq!(run(&["-ax-s", "1", "/g"]), (vec!["-ax-s".into()], vec!["1".into(), "/g".into()]));
    }

    #[test]
    fn a_value_flag_at_the_end() {
        // -s alone at the end goes to gamemoderun; a combined -fs is a flag
        assert_eq!(run(&["-s"]), (vec![], vec!["-s".into()]));
        assert_eq!(run(&["--env"]), (vec![], vec!["--env".into()]));
        assert_eq!(run(&["-fs"]), (vec!["-fs".into()], vec![]));
        assert_eq!(run(&[]), (vec![], vec![]));
    }
}
