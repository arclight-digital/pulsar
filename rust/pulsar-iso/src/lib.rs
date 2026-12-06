//! pulsar-iso: the weekly ISO pipeline, the morning driver check and the
//! nvidia build's module signer. Five programs: build-iso,
//! build-installer-iso, driver-check, driver-check-inner and
//! sign-file-oracle. Each runs its commands (podman, skopeo, cosign, curl,
//! image-builder, ...) through src/run.rs and says why it stopped in one
//! line, `<program>: <why>`.
//!
//! build-iso, build-installer-iso and driver-check find the checkout from
//! the path they were started by: scripts/build-iso.sh,
//! build-installer-iso.sh and driver-check.sh are entries that run the
//! build of their checkout under their own name. driver-check ships
//! driver-check-inner, from beside itself, into the base image; the nvidia
//! build installs sign-file-oracle as the kernel's scripts/sign-file.

pub mod build_installer_iso;
pub mod build_iso;
pub mod driver_check;
pub mod driver_check_inner;
pub mod run;
pub mod sign_file_oracle;
