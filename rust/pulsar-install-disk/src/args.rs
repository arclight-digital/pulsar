//! The command line, through clap:
//! `pulsar-install-disk plan|apply --mode erase|alongside [options] DISK`.

use clap::{Parser, ValueEnum};

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// print what would be written; write nothing
    Plan,
    /// plan again, check the plan, then write it
    Apply,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// everything on DISK goes
    Erase,
    /// DISK keeps every partition it has; Pulsar takes the free space
    Alongside,
}

impl Mode {
    /// The layout folder's name, and the word in a message.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Erase => "erase",
            Mode::Alongside => "alongside",
        }
    }
}

/// Lay out a disk for Pulsar: an EFI system partition, /boot and a btrfs root.
#[derive(Parser, Debug)]
#[command(name = "pulsar-install-disk")]
pub struct Cli {
    #[arg(value_enum)]
    pub action: Action,
    #[arg(long, value_enum)]
    pub mode: Mode,
    /// encrypt the root with the passphrase in FILE
    #[arg(long, value_name = "FILE", conflicts_with = "no_encrypt")]
    pub key_file: Option<String>,
    /// a plain, unencrypted root
    #[arg(long)]
    pub no_encrypt: bool,
    /// refuse unless DISK is this many bytes
    #[arg(long, value_name = "BYTES")]
    pub expect_size: Option<u64>,
    /// refuse unless DISK has this serial number (may be empty: a drive with none)
    #[arg(long, value_name = "SERIAL")]
    pub expect_serial: Option<String>,
    pub disk: String,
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
