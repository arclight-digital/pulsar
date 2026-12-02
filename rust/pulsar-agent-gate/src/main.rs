//! pulsar-agent-gate: git push for a sandboxed agent, without its credentials.
//!
//! A sandboxed agent (`pulsar agent sandbox`) holds no SSH key, no token and
//! no credential helper. Its git rewrites each of the project's remotes to
//! this gate, through git's ext:: transport:
//!
//!   sandbox:  git push origin  ->  pulsar-agent-gate connect <socket> ...
//!   host:     pulsar-agent-gate serve <socket> <mirror>
//!               -> git receive-pack <mirror>
//!                    -> pre-receive: pulsar-agent-gate hook
//!                         policy, then `git push <pinned remote>` as the user
//!
//! The mirror is a bare repository on the host, one per project, that the
//! sandbox cannot see. It holds:
//!
//!   remote.<name>.url     each remote's URL, PINNED when the mirror was made.
//!                         Never re-read from the project, whose .git/config
//!                         the agent could otherwise point at another
//!                         repository and have the gate push there with the
//!                         user's credentials.
//!   pulsar.push           on | branches | off
//!   pulsar.defaultBranch  per remote: what `branches` protects
//!
//! Policy, whatever the setting: branches only (no tags), no deletes, no
//! force-push; the upstream push never passes --force, so a remote that
//! moved rejects a non-fast-forward itself. `branches` also refuses the
//! default branch. Fetches go through the same gate, refreshed from the real
//! remote first, so the agent can pull without credentials too.
//!
//! Where the original raised an exception nothing caught, this prints the
//! last line of Python's traceback ("FileNotFoundError: [Errno 2] ...") on
//! stderr and exits 1, as Python did; the frames above that line, which
//! named the script's own lines, are not reproduced. Inside a serving child,
//! which the original ended with os._exit(0) whatever happened, the child
//! ends with 0 and the connection closes.
//! (Port of scripts/pulsar-agent-gate; same commands, refusals and lines.
//! GitHub's API is reached through ureq with native-tls: the system's
//! OpenSSL and certificate store, as Python's ssl used them.)

mod host;
mod http;
mod proc;
mod py;
mod sandbox;
mod sock;

use std::ffi::OsString;

fn main() {
    let argv: Vec<OsString> = std::env::args_os().collect();
    let cmd = argv.get(1).and_then(|c| c.to_str()).unwrap_or("");
    let n = argv.len();
    let r = match cmd {
        "serve" if n == 4 => host::serve(&argv[2], &argv[3]),
        "connect" if n == 5 => sandbox::connect(&argv[2], &argv[3], &argv[4]),
        "hook" => host::hook(),
        "gh" if n >= 3 => sandbox::gh(&argv[2], &argv[3..]),
        "setup" if n == 5 => host::setup(&argv[2], &argv[3], &argv[4]),
        _ => {
            proc::say(
                "usage: pulsar-agent-gate serve <socket> <mirror> | connect <socket> <service> <remote> | setup <mirror> <project> <hook-cmd> | hook",
            )
            .map(|_| 2)
        }
    };
    let code = match r {
        Ok(c) => c,
        Err(proc::Raised(msg)) => {
            let _ = proc::say(&msg);
            1
        }
    };
    std::process::exit(code);
}
