//! pulsar-agents without its window: everything the window decides that
//! can be said over plain data, so the tests run with no display. The
//! window (src/app/) builds the widgets and applies these.
//!
//! (Port of scripts/pulsar-agents' pure parts and the decisions inside its
//! window: the connecting and listing rules, the wheel, the Inbox's views,
//! the launcher's naming, the status bar's fit, a row's marks.)

pub mod app;
pub mod logic;
pub mod model;

pub use pulsar_gui as gui;
