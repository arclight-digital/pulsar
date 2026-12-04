//! The command line as the script's argparse read it (art::argparse, from
//! this table): --only (repeatable), --width and --height (int() of the
//! value), --preview, --sheet, --sheet-only, --uniforms FILE and -h. The
//! help and usage are argparse's own for an 80-column stream, under the
//! program's name, render-theme-wallpapers.

use pulsar_theme::art::argparse::{Kind, Opt, Parser, Ty};
use pulsar_theme::pystr::PyStr;

pub const USAGE: &str = "usage: render-theme-wallpapers [-h] [--only ONLY] [--width WIDTH]
                               [--height HEIGHT] [--preview] [--sheet]
                               [--sheet-only] [--uniforms FILE]
";

pub const HELP: &str = "
options:
  -h, --help       show this help message and exit
  --only ONLY
  --width WIDTH
  --height HEIGHT
  --preview        640x400 into .preview/themes/, for tuning
  --sheet          also write .preview/theme-wallpapers.png
  --sheet-only
  --uniforms FILE  write every theme's render uniforms as JSON (no GL needed)
                   and exit
";

#[derive(Debug, PartialEq)]
pub struct Args {
    pub only: Vec<String>,
    pub width: i64,
    pub height: i64,
    pub preview: bool,
    pub sheet: bool,
    pub sheet_only: bool,
    pub uniforms: Option<String>,
}

/// The parser's options, in the order argparse lists them
const OPTS: &[Opt] = &[
    Opt { strings: &["-h", "--help"], dest: "help", kind: Kind::Help, ty: Ty::Str },
    Opt { strings: &["--only"], dest: "only", kind: Kind::Append, ty: Ty::Str },
    Opt { strings: &["--width"], dest: "width", kind: Kind::Store, ty: Ty::Int },
    Opt { strings: &["--height"], dest: "height", kind: Kind::Store, ty: Ty::Int },
    Opt { strings: &["--preview"], dest: "preview", kind: Kind::Flag, ty: Ty::Str },
    Opt { strings: &["--sheet"], dest: "sheet", kind: Kind::Flag, ty: Ty::Str },
    Opt { strings: &["--sheet-only"], dest: "sheet_only", kind: Kind::Flag, ty: Ty::Str },
    Opt { strings: &["--uniforms"], dest: "uniforms", kind: Kind::Store, ty: Ty::Str },
];

const PARSER: Parser = Parser { prog: "render-theme-wallpapers", usage: USAGE, help: HELP, opts: OPTS, positionals: &[] };

pub fn parse(argv: &[PyStr]) -> Args {
    let p = PARSER.parse(argv);
    Args {
        only: p.list("only").iter().map(|s| s.lossy()).collect(),
        width: p.int("width").unwrap_or(2560),
        height: p.int("height").unwrap_or(1600),
        preview: p.flag("preview"),
        sheet: p.flag("sheet"),
        sheet_only: p.flag("sheet_only"),
        uniforms: p.str("uniforms").map(|s| s.lossy()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// argparse's namespace for each command line (Python 3.15's, recorded)
    #[test]
    fn command_lines_parse_as_argparse_parsed_them() {
        let d = || Args { only: vec![], width: 2560, height: 1600, preview: false, sheet: false, sheet_only: false, uniforms: None };
        let only = |l: &[&str]| Args { only: l.iter().map(|s| s.to_string()).collect(), ..d() };
        let width = |w| Args { width: w, ..d() };
        let cases: Vec<(&[&str], Args)> = vec![
            (&[], d()),
            (&["--width=12"], width(12)),
            (&["--wid", "5"], width(5)),
            (&["--sheet"], Args { sheet: true, ..d() }),
            (&["--sheet-o"], Args { sheet_only: true, ..d() }),
            (&["--only", "a", "--only", "b"], only(&["a", "b"])),
            (&["--uniforms", "f"], Args { uniforms: Some("f".into()), ..d() }),
            (&["--width", " 7 "], width(7)),
            (&["--width", "1_000"], width(1000)),
            (&["--width", "-5"], width(-5)),
            (&["--width", "5", "--width", "6"], width(6)),
            (&["--uni=f"], Args { uniforms: Some("f".into()), ..d() }),
            (&["--only=a"], only(&["a"])),
            (&["--preview", "--sheet-only", "--width", "+3"], Args { preview: true, sheet_only: true, width: 3, ..d() }),
            (&["--width", "\u{663}"], width(3)),
            (&["--only", "-5"], only(&["-5"])),
            (&["--only="], only(&[""])),
            (&["--preview", "--preview"], Args { preview: true, ..d() }),
            (&["--height", "9"], Args { height: 9, ..d() }),
        ];
        for (argv, want) in cases {
            let argv: Vec<PyStr> = argv.iter().map(|s| PyStr::from(*s)).collect();
            assert_eq!(parse(&argv), want, "{argv:?}");
        }
    }
}
