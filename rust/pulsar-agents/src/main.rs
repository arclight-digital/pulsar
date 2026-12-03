//! pulsar-agents -- coding agents' sessions in one window.
//!
//! A front end over `pulsar agent`, not an agent of its own. Each session is
//! the agent's own terminal UI, attached here as it would be in a terminal
//! (`pulsar agent attach`), so every agent, sign-in, sandbox and the undo
//! snapshots work as they do there. Closing the window leaves the sessions
//! running in their tmux server; opening it again picks them up.
//!
//! What the CLI calls ending and forgetting, this calls stopping and
//! archiving: a stopped session continues when opened (on its conversation
//! where the agent can), and an archived one waits in Archived (a week, or
//! as Preferences says; `pulsar agent sessions --tidy`) before its
//! snapshots go. The agent's own terminal is the one place to type. Beside
//! it, what changed (`pulsar agent diff`), the snapshots (`pulsar agent
//! undo`) and messages from other sessions (`pulsar agent inbox`).
//!
//! `pulsar-agents [<session> | --new]` opens on that session, or on a new
//! one; a second launch raises the open window and turns to it. A
//! notification's Open lands here.
//!
//! (Port of scripts/pulsar-agents; the Changes rail's GtkSourceView is the
//! system library's, opened at run time: see src/app/sourceview.rs.)

fn main() -> glib::ExitCode {
    pulsar_agents::app::main()
}
