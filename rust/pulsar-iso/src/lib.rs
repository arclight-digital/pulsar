//! pulsar-iso: the weekly ISO pipeline, the morning driver check and the
//! nvidia build's module signer, in Rust. Five programs, each under its
//! original's name: build-iso, build-installer-iso, driver-check,
//! driver-check-inner and sign-file-oracle. Each behaves as its bash
//! original did, down to bash's own semantics (src/sh.rs): the same
//! arguments, output, exit codes, files, the commands it runs with the same
//! arguments (the tests stand in for them on PATH), and the same
//! environment overrides. A program that found files from its own location
//! (`$(dirname "${BASH_SOURCE[0]}")/..`) still does, from the path it was
//! started by: scripts/build-iso.sh, build-installer-iso.sh and
//! driver-check.sh are entries that run the build of their checkout under
//! their own name. driver-check ships driver-check-inner, from beside
//! itself, into the base image; the nvidia build installs sign-file-oracle
//! as the kernel's scripts/sign-file.
//!
//! (Port of scripts/build-iso.sh, scripts/build-installer-iso.sh,
//! scripts/driver-check.sh, scripts/driver-check-inner.sh and
//! scripts/sign-file-oracle.)

pub mod build_installer_iso;
pub mod build_iso;
pub mod driver_check;
pub mod driver_check_inner;
pub mod run;
pub mod sh;
pub mod sign_file_oracle;
