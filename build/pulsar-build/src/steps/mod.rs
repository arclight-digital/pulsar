//! Every step, by the name the Containerfile calls it with.

use crate::common::StepResult;

mod os_release;
mod os_release_keys;

const STEPS: &[(&str, fn() -> StepResult)] = &[
    ("os-release", os_release::run),
    ("os-release-keys", os_release_keys::run),
];

pub fn find(name: &str) -> Option<fn() -> StepResult> {
    STEPS.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
}

pub fn names() -> Vec<&'static str> {
    STEPS.iter().map(|(n, _)| *n).collect()
}
