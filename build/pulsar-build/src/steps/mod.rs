//! Every step, by the name the Containerfile calls it with.

use crate::common::StepResult;

mod os_release;
mod os_release_keys;
mod plymouth_frames;
mod logo_icon;
mod sandbox_bin;
mod scx_support;
mod cli;
mod finish;
mod cleanup;
mod login_css;
mod theme;
mod background_logo;
mod packages;
mod dev_tools;
mod mesa_va;
mod rpmfusion;
mod copr_scx;
mod mise;
mod gamescale;

const STEPS: &[(&str, fn() -> StepResult)] = &[
    ("os-release", os_release::run),
    ("os-release-keys", os_release_keys::run),
    ("plymouth-frames", plymouth_frames::run),
    ("logo-icon", logo_icon::run),
    ("sandbox-bin", sandbox_bin::run),
    ("scx-support", scx_support::run),
    ("cli", cli::run),
    ("finish", finish::run),
    ("cleanup", cleanup::run),
    ("login-css", login_css::run),
    ("theme", theme::run),
    ("background-logo", background_logo::run),
    ("packages", packages::run),
    ("dev-tools", dev_tools::run),
    ("mesa-va", mesa_va::run),
    ("rpmfusion", rpmfusion::run),
    ("copr-scx", copr_scx::run),
    ("mise", mise::run),
    ("gamescale", gamescale::run),
];

pub fn find(name: &str) -> Option<fn() -> StepResult> {
    STEPS.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
}

pub fn names() -> Vec<&'static str> {
    STEPS.iter().map(|(n, _)| *n).collect()
}
