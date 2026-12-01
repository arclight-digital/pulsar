//! Every step, by the name the Containerfile calls it with.

use crate::common::StepResult;

mod os_release;

const STEPS: &[(&str, fn() -> StepResult)] = &[("os-release", os_release::run)];

pub fn find(name: &str) -> Option<fn() -> StepResult> {
    STEPS.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
}

pub fn names() -> Vec<&'static str> {
    STEPS.iter().map(|(n, _)| *n).collect()
}
