//! The command line, through clap: `pulsar theme <command> [options]`.

use clap::{Parser, Subcommand};
use std::ffi::OsString;
use std::path::PathBuf;

/// Apply a theme's colors to apps, the terminal, the editor, the top bar
/// and the wallpaper.
#[derive(Parser, Debug)]
#[command(name = "pulsar theme", bin_name = "pulsar theme", disable_help_subcommand = true)]
pub struct Cli {
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Apply a theme: its name, or a folder that holds a theme.toml
    Set {
        theme: OsString,
        #[arg(long, value_parser = ["both", "dark", "light"], default_value = "both")]
        variant: String,
        /// comma-separated targets
        #[arg(long)]
        only: Option<String>,
        /// also apply these targets, and turn back on any turned off with --without
        #[arg(long = "with", value_name = "TARGETS")]
        extra: Option<String>,
        /// leave these targets out of this and every later set, until --with
        #[arg(long, value_name = "TARGETS")]
        without: Option<String>,
        /// say what it would write; write nothing
        #[arg(long)]
        dry_run: bool,
        /// without asking, quit open GTK apps as Ctrl+Q does and reopen the ones that quit
        #[arg(long, conflicts_with = "no_restart")]
        restart: bool,
        /// never ask; print the note
        #[arg(long)]
        no_restart: bool,
    },
    /// List the themes
    List {
        /// include hidden and out-of-season themes
        #[arg(long)]
        all: bool,
    },
    /// List open GTK apps, which show new colors only once reopened (with
    /// --yes, quit them as Ctrl+Q does and reopen the ones that quit)
    RestartApps {
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
        /// only these app ids, comma-separated (the picker passes what the user confirmed)
        #[arg(long)]
        ids: Option<String>,
    },
    /// Show or change preferences (~/.config/pulsar/theme.conf)
    Config { key: Option<String>, value: Option<String> },
    /// WCAG contrast checks for themes (exit 1 on failure)
    Audit { themes: Vec<String> },
    /// Deliver the notification init queued (pulsar-theme-notice.service)
    Notice,
    /// First login: apply the Pulsar theme once, unless the look is already customized
    Init {
        #[arg(long, default_value = "pulsar")]
        theme: OsString,
        #[arg(long)]
        force: bool,
    },
    /// Apply the next theme
    Next,
    /// Apply the previous theme
    Prev,
    /// Show the theme's next wallpaper
    BgNext,
    /// Exit 0 for a person's account, 1 for the login screen's own
    /// (ExecCondition of pulsar-welcome and pulsar-whats-new)
    LoginAccount,
    /// Re-apply the GTK3 half after a Dark Style flip (the Shell extension calls this)
    FollowScheme,
    /// Re-apply the GTK4 half after the Glass windows switch (the Shell extension calls this)
    WindowGlass {
        /// only when it was written for the other glass state
        #[arg(long)]
        if_stale: bool,
        /// --if-stale once the Shell has loaded the extension (pulsar-theme-guard.service)
        #[arg(long)]
        login: bool,
    },
    /// Print what is applied, as JSON
    Current,
    /// Take the theme back off
    Revert {
        /// stock: upstream GNOME; image: Pulsar's image defaults
        #[arg(long, value_parser = ["stock", "image"], default_value = "stock")]
        to: String,
    },
    /// List the targets a theme is applied to
    Targets,
    /// Write everything a theme would apply into a folder
    Render { theme: OsString, out: PathBuf },
    /// Make a theme from a scheme file or URL
    Import {
        #[arg(value_parser = ["base16"])]
        kind: String,
        src: OsString,
        #[arg(long)]
        name: Option<String>,
        /// palette key or hex to use as accent
        #[arg(long)]
        accent: Option<String>,
        /// themes root to write into (default: the user's themes folder)
        #[arg(long)]
        into: Option<PathBuf>,
        /// override a palette key: red=#f7768e
        #[arg(long, value_name = "KEY=COLOR")]
        set: Vec<String>,
    },
}

/// The command line read, or clap's own error or help printed and the
/// process ended with clap's status (2 for a usage error, 0 for --help).
pub fn parse() -> Cli {
    Cli::parse_from(std::iter::once(OsString::from("pulsar theme")).chain(std::env::args_os().skip(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_definition_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
