//! pulsar-build: the steps that make Pulsar's image, one command each.
//!
//!     pulsar-build step <name>
//!
//! The Containerfile runs each step from its own RUN (the binary is mounted
//! from the pulsar-build stage and never ships). A step reads its inputs from
//! the image and from the build's ARGs in its environment, checks what it
//! made, and exits non-zero with a FATAL line when something is wrong.
//! Each step is one file under src/steps/, named for the step, so the gate
//! (scripts/changed-steps) can tell which RUN a change to it touches.

mod common;
mod json;
mod steps;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [cmd, name] if cmd == "step" => match steps::find(name) {
            Some(step) => step(),
            None => Err(format!("no step named {name}; steps: {}", steps::names().join(", "))),
        },
        [cmd] if cmd == "steps" => {
            println!("{}", steps::names().join("\n"));
            Ok(())
        }
        _ => Err("usage: pulsar-build step <name> | pulsar-build steps".to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("FATAL: {e}");
            ExitCode::FAILURE
        }
    }
}
