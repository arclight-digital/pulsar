//! The command line, through clap.

use clap::Parser;

/// Install Pulsar onto a disk. Root only; the live installer runs it with
/// pkexec.
#[derive(Parser, Debug, Clone)]
// an option given twice is its last value
#[command(name = "pulsar-install-system", args_override_self = true)]
pub struct Args {
    #[arg(long, value_parser = ["erase", "alongside"])]
    pub mode: String,
    /// print the disk plan; write nothing
    #[arg(long)]
    pub plan_only: bool,
    /// encrypt the root with the passphrase in FILE
    #[arg(long, value_name = "FILE", conflicts_with = "no_encrypt")]
    pub key_file: Option<String>,
    /// a plain, unencrypted root
    #[arg(long)]
    pub no_encrypt: bool,
    #[arg(long)]
    pub source_imgref: Option<String>,
    #[arg(long)]
    pub target_imgref: Option<String>,
    /// a kernel argument for the installed system (may be given more than once)
    #[arg(long)]
    pub karg: Vec<String>,
    /// the payload's unpacked size, for progress
    #[arg(long, value_name = "BYTES")]
    pub expected_bytes: Option<u64>,
    /// the installed system's LANG (default: the live system's)
    #[arg(long)]
    pub lang: Option<String>,
    /// its console keymap (default: the live system's)
    #[arg(long)]
    pub keymap: Option<String>,
    /// its desktop keyboard layout (GNOME's), e.g. de
    #[arg(long)]
    pub xkb_layout: Option<String>,
    /// and variant, e.g. nodeadkeys
    #[arg(long, default_value = "")]
    pub xkb_variant: String,
    /// the chosen disk's size in bytes: refuse any other
    #[arg(long, value_name = "BYTES")]
    pub expect_size: Option<u64>,
    /// the chosen disk's serial number (may be empty): refuse any other
    #[arg(long, value_name = "SERIAL")]
    pub expect_serial: Option<String>,
    /// skip installing online Flatpak apps during install (core seed still unpacks)
    #[arg(long)]
    pub skip_online_apps: bool,
    pub disk: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_definition_is_consistent() {
        use clap::CommandFactory;
        Args::command().debug_assert();
    }
}
