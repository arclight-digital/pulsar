//! gg -- Steam launch option:  gg [gamescale flags] %command%
//!
//! Runs `gamescale [its flags] gamemoderun <command>`: the leading flags go
//! to gamescale (gg::split says how they are told apart), the rest to
//! gamemoderun. The order, and why it is an exec: the crate's top comment.
//! (Port of scripts/gg; see src/lib.rs.)
#![no_main]

use std::os::raw::{c_char, c_int};

#[no_mangle]
pub extern "C" fn main(argc: c_int, argv: *const *const c_char) -> c_int {
    // SAFETY: argc and argv are the C runtime's.
    let args = unsafe { gg::args(argc, argv) };
    let bytes: Vec<&[u8]> = args.iter().map(|a| a.to_bytes()).collect();
    // the flags are the leading arguments, less a -- that ended them
    let (opts, at) = gg::split(&bytes);
    let mut rest = Vec::with_capacity(args.len() + 1);
    rest.extend_from_slice(&args[..opts.len()]);
    rest.push(c"gamemoderun");
    rest.extend_from_slice(&args[at..]);
    gg::exec("gg", c"gamescale", &rest)
}
