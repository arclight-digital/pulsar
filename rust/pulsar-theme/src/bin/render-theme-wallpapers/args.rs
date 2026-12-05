//! The command line, through clap.

use clap::Parser;

/// Render each theme's wallpapers from its shader settings.
#[derive(Parser, Debug, PartialEq)]
#[command(name = "render-theme-wallpapers")]
pub struct Args {
    /// only this theme (repeatable)
    #[arg(long)]
    pub only: Vec<String>,
    #[arg(long, default_value_t = 2560, allow_negative_numbers = true)]
    pub width: i64,
    #[arg(long, default_value_t = 1600, allow_negative_numbers = true)]
    pub height: i64,
    /// 640x400 into .preview/themes/, for tuning
    #[arg(long)]
    pub preview: bool,
    /// also write .preview/theme-wallpapers.png
    #[arg(long)]
    pub sheet: bool,
    #[arg(long)]
    pub sheet_only: bool,
    /// write every theme's render uniforms as JSON (no GL needed) and exit
    #[arg(long, value_name = "FILE")]
    pub uniforms: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_is_read_by_clap() {
        use clap::CommandFactory;
        Args::command().debug_assert();
        let d = || Args { only: vec![], width: 2560, height: 1600, preview: false, sheet: false, sheet_only: false, uniforms: None };
        let p = |l: &[&str]| Args::try_parse_from(std::iter::once("render-theme-wallpapers").chain(l.iter().copied()));
        assert_eq!(p(&[]).unwrap(), d());
        assert_eq!(p(&["--width=12", "--height", "9"]).unwrap(), Args { width: 12, height: 9, ..d() });
        assert_eq!(p(&["--only", "a", "--only=b"]).unwrap(), Args { only: vec!["a".into(), "b".into()], ..d() });
        assert_eq!(p(&["--preview", "--sheet", "--sheet-only"]).unwrap(), Args { preview: true, sheet: true, sheet_only: true, ..d() });
        assert_eq!(p(&["--uniforms", "f"]).unwrap(), Args { uniforms: Some("f".into()), ..d() });
        assert_eq!(p(&["--width", "-5"]).unwrap(), Args { width: -5, ..d() });
        assert!(p(&["--width", "wide"]).is_err());
        assert!(p(&["extra"]).is_err());
    }
}
