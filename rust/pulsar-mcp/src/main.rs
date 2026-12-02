//! pulsar-mcp: the MCP server `pulsar mcp` runs (src/lib.rs says what it is).
//! A C main rather than Rust's: Rust's start-up opens /dev/null on a closed
//! stdin or stdout, where the original saw it closed and failed.
//! (Port of scripts/pulsar-mcp; same tools, same protocol, same replies.)
#![no_main]

#[no_mangle]
pub extern "C" fn main(_argc: libc::c_int, _argv: *const *const libc::c_char) -> libc::c_int {
    pulsar_mcp::main()
}
