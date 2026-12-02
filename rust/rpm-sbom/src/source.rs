//! `. /usr/lib/os-release`, as bash runs it inside the original's `$(...)`,
//! for the one thing the original takes from it: the PRETTY_NAME it leaves,
//! and whether `.` returned 0. The file is read, never run.
//!
//! What bash does with it, and so what this does: the file is commands.
//! A line of assignments alone (`NAME=value`, `NAME+=value`, several on a
//! line) sets them. A line with a command word after its assignments
//! (`PRETTY_NAME=Fedora Linux`, an unquoted tab, `PRETTY_NAME=a\ b c`) runs
//! that command with the assignments for it alone, so they don't stay. A
//! pipeline's parts (`PRETTY_NAME=a|cat`) and a list run with `&` happen in
//! a subshell, so theirs don't stay either. `;`, `&&` and `||` run as bash
//! runs them, `set -o pipefail` (the original's, inherited) makes a
//! pipeline's status its rightmost failure, and `.` returns the status of
//! the last command it ran: 0 for assignments, 127 for a command that
//! isn't there. A syntax error (an unterminated quote, a `)`, `;;`, an
//! operator with nothing before or after it) ends `.` with status 2.
//!
//! What it doesn't do, where bash would:
//! - run a command. One that bash would find (a program on PATH, a builtin
//!   such as `export` or `true`, a reserved word such as `{`, `if` or `!`)
//!   counts as succeeding (status 0; `false` as 1) and has no effect, so
//!   `export PRETTY_NAME=x`, `{ PRETTY_NAME=x; }`, `if ...; fi` and
//!   `! PRETTY_NAME=x` leave PRETTY_NAME as it was, and `exit` and `return`
//!   don't end the file. A file found but not executable is 126, as in bash.
//! - expand: `$NAME`, `${...}`, `$'...'`, `~` and a `$(` or backquote inside
//!   double quotes stay as written (bash expands them, and with the
//!   original's `set -u` an unset `$NAME` ends `.` with status 1); a `$(` or
//!   a backquote outside quotes is refused as a syntax error (status 2).
//! - take `(`: an array assignment `NAME=(a b)` (bash: its first element),
//!   a subshell and a function definition are refused as a syntax error.
//!   `NAME[0]=x` is a command word here.
//! - make a redirection: `>file`, `<file` and the like are skipped (bash
//!   opens or creates the file, and a redirection that fails fails its
//!   command), and a here-document's lines are read as commands.
//! - follow other variables: an assignment to PATH doesn't change where a
//!   later command word is looked for.
//!
//! os-release(5) allows none of these: a file it describes is assignments,
//! comments and blank lines, which this reads exactly as bash does.

/// How `.` went: Ok(the PRETTY_NAME it left, None if unset) when it
/// returned 0, Err(its status) otherwise. `env` is PRETTY_NAME in our
/// environment; `command` gives the status a command word would have
/// (0 when bash would run it, 126 or 127 when it can't).
pub fn source(text: &[u8], env: Option<Vec<u8>>, command: &dyn Fn(&[u8]) -> i32) -> Result<Option<Vec<u8>>, i32> {
    let tokens = tokenize(text)?;
    let program = Parser { tokens, at: 0 }.program()?;
    let mut var = env;
    let mut status = 0;
    for list in &program {
        if list.background {
            // run in a subshell, not waited for: nothing stays, and $? is 0
            status = 0;
            continue;
        }
        let mut s = run_pipeline(&list.first, &mut var, command);
        for (and, p) in &list.rest {
            if (*and && s == 0) || (!*and && s != 0) {
                s = run_pipeline(p, &mut var, command);
            }
        }
        status = s;
    }
    if status == 0 { Ok(var) } else { Err(status) }
}

const NAME: &[u8] = b"PRETTY_NAME";

/// One simple command: its assignments, and its command word if it has
/// one (the words after it are its arguments, assignment-shaped or not).
#[derive(Debug, Default)]
struct Simple {
    assigns: Vec<Assign>,
    command: Option<Vec<u8>>,
}

#[derive(Debug)]
struct Assign {
    name: Vec<u8>,
    append: bool,
    value: Vec<u8>,
}

type Pipeline = Vec<Simple>;

/// Pipelines joined by && (true) and || (false), run in the background
/// when `&` ends them.
#[derive(Debug)]
struct AndOr {
    first: Pipeline,
    rest: Vec<(bool, Pipeline)>,
    background: bool,
}

fn run_pipeline(p: &Pipeline, var: &mut Option<Vec<u8>>, command: &dyn Fn(&[u8]) -> i32) -> i32 {
    if let [only] = p.as_slice() {
        return run_simple(only, Some(var), command);
    }
    // each part in a subshell; pipefail: the rightmost failure
    let statuses: Vec<i32> = p.iter().map(|s| run_simple(s, None, command)).collect();
    statuses.iter().rev().copied().find(|&s| s != 0).unwrap_or(0)
}

/// Its status; its assignments kept in `var` when it has no command word
/// and runs in this shell (`var` given).
fn run_simple(s: &Simple, var: Option<&mut Option<Vec<u8>>>, command: &dyn Fn(&[u8]) -> i32) -> i32 {
    if let Some(word) = &s.command {
        return command(word);
    }
    if let Some(var) = var {
        for a in s.assigns.iter().filter(|a| a.name == NAME) {
            let mut v = if a.append { var.take().unwrap_or_default() } else { Vec::new() };
            v.extend_from_slice(&a.value);
            *var = Some(v);
        }
    }
    0
}

#[derive(Debug, PartialEq)]
enum Tok {
    Word(Word),
    Op(&'static str),
    Newline,
}

#[derive(Debug, PartialEq)]
struct Word {
    /// the word with its quoting taken off
    text: Vec<u8>,
    /// `NAME=` or `NAME+=` at its start, unquoted: the name, whether it
    /// appends, and where the value starts in `text`
    assign: Option<(usize, bool, usize)>,
}

/// The operators, longest first.
const OPS: [&str; 20] = [
    "&>>", "<<<", "<<-", ";;", "&&", "||", "|&", "&>", "<<", "<>", "<&", ">>", ">|", ">&", ";", "&", "|", "<", ">", "(",
];

fn is_redirect(op: &str) -> bool {
    op.contains('<') || op.contains('>')
}

fn blank(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

/// A byte that ends an unquoted word.
fn ends_word(b: u8) -> bool {
    blank(b) || matches!(b, b'\n' | b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')')
}

fn name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The file as words and operators, with bash's quoting: '...' as is,
/// "..." with \ before $ ` " \ and newline, \ on its own before any byte;
/// a backslash-newline joins lines outside '...'; # starts a comment at
/// the start of a word. Err(2) for an unterminated quote, a `)`, and a `$(`
/// or a backquote outside quotes.
fn tokenize(text: &[u8]) -> Result<Vec<Tok>, i32> {
    let n = text.len();
    let mut i = 0;
    let mut out = Vec::new();
    'outer: while i < n {
        let b = text[i];
        if blank(b) {
            i += 1;
            continue;
        }
        if b == b'\\' && text.get(i + 1) == Some(&b'\n') {
            i += 2;
            continue;
        }
        if b == b'\n' {
            out.push(Tok::Newline);
            i += 1;
            continue;
        }
        if b == b'#' {
            while i < n && text[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b')' {
            return Err(2);
        }
        for op in OPS {
            if text[i..].starts_with(op.as_bytes()) {
                out.push(Tok::Op(op));
                i += op.len();
                continue 'outer;
            }
        }
        // a word
        let start = i;
        let mut w = Vec::new();
        // the unquoted name at its start, while it lasts
        let mut name_len = 0;
        let mut in_name = name_start(b);
        let mut assign = None;
        while i < n && !ends_word(text[i]) {
            let c = text[i];
            if in_name && assign.is_none() {
                if name_byte(c) {
                    name_len += 1;
                } else if c == b'=' {
                    assign = Some((name_len, false, name_len + 1));
                    in_name = false;
                } else if c == b'+' && text.get(i + 1) == Some(&b'=') {
                    assign = Some((name_len, true, name_len + 2));
                    w.extend_from_slice(b"+=");
                    i += 2;
                    in_name = false;
                    continue;
                } else {
                    in_name = false;
                }
            }
            match c {
                b'\\' => match text.get(i + 1) {
                    Some(b'\n') => i += 2,
                    Some(&next) => {
                        w.push(next);
                        i += 2;
                    }
                    None => {
                        w.push(b'\\');
                        i += 1;
                    }
                },
                b'\'' => {
                    i += 1;
                    while i < n && text[i] != b'\'' {
                        w.push(text[i]);
                        i += 1;
                    }
                    if i >= n {
                        return Err(2);
                    }
                    i += 1;
                }
                b'"' => {
                    i += 1;
                    while i < n && text[i] != b'"' {
                        if text[i] == b'\\' && i + 1 < n && matches!(text[i + 1], b'$' | b'`' | b'"' | b'\\' | b'\n') {
                            if text[i + 1] != b'\n' {
                                w.push(text[i + 1]);
                            }
                            i += 2;
                        } else {
                            w.push(text[i]);
                            i += 1;
                        }
                    }
                    if i >= n {
                        return Err(2);
                    }
                    i += 1;
                }
                // a command substitution, not taken (see the top); `$(`
                // ends the word at its `(`, which is refused
                b'`' => return Err(2),
                c => {
                    w.push(c);
                    i += 1;
                }
            }
        }
        // digits right before < or > are the redirection's fd, not a word
        let fd = i < n && matches!(text[i], b'<' | b'>') && text[start..i].iter().all(u8::is_ascii_digit);
        if !fd {
            out.push(Tok::Word(Word { text: w, assign }));
        }
    }
    Ok(out)
}

struct Parser {
    tokens: Vec<Tok>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.at)
    }

    fn skip_newlines(&mut self) {
        while self.peek() == Some(&Tok::Newline) {
            self.at += 1;
        }
    }

    /// Lists, each ended by ;, & or a newline (or the end).
    fn program(mut self) -> Result<Vec<AndOr>, i32> {
        let mut out = Vec::new();
        loop {
            self.skip_newlines();
            if self.peek().is_none() {
                return Ok(out);
            }
            let mut list = self.and_or()?;
            match self.peek() {
                None | Some(Tok::Newline) => {}
                Some(Tok::Op(";")) => self.at += 1,
                Some(Tok::Op("&")) => {
                    self.at += 1;
                    list.background = true;
                }
                _ => return Err(2),
            }
            out.push(list);
        }
    }

    fn and_or(&mut self) -> Result<AndOr, i32> {
        let first = self.pipeline()?;
        let mut rest = Vec::new();
        loop {
            let and = match self.peek() {
                Some(Tok::Op("&&")) => true,
                Some(Tok::Op("||")) => false,
                _ => break,
            };
            self.at += 1;
            self.skip_newlines();
            rest.push((and, self.pipeline()?));
        }
        Ok(AndOr { first, rest, background: false })
    }

    fn pipeline(&mut self) -> Result<Pipeline, i32> {
        let mut p = vec![self.simple()?];
        while matches!(self.peek(), Some(Tok::Op("|" | "|&"))) {
            self.at += 1;
            self.skip_newlines();
            p.push(self.simple()?);
        }
        Ok(p)
    }

    /// Words and redirections, at least one.
    fn simple(&mut self) -> Result<Simple, i32> {
        let mut s = Simple::default();
        let mut any = false;
        loop {
            match self.peek() {
                Some(Tok::Word(_)) => {
                    let Some(Tok::Word(w)) = self.tokens.get(self.at) else { unreachable!() };
                    self.at += 1;
                    any = true;
                    if s.command.is_some() {
                        continue;
                    }
                    match w.assign {
                        Some((name_len, append, value_at)) => s.assigns.push(Assign {
                            name: w.text[..name_len].to_vec(),
                            append,
                            value: w.text[value_at..].to_vec(),
                        }),
                        None => s.command = Some(w.text.clone()),
                    }
                }
                Some(Tok::Op(op)) if is_redirect(op) => {
                    // the redirection and its word, not made
                    self.at += 1;
                    match self.peek() {
                        Some(Tok::Word(_)) => self.at += 1,
                        _ => return Err(2),
                    }
                    any = true;
                }
                _ => break,
            }
        }
        if any { Ok(s) } else { Err(2) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command word is not there (127) unless it is `there` (0).
    fn lookup(word: &[u8]) -> i32 {
        if word == b"there" { 0 } else { 127 }
    }

    fn pn(text: &str) -> Result<Option<String>, i32> {
        source(text.as_bytes(), None, &lookup).map(|v| v.map(|v| String::from_utf8(v).unwrap()))
    }

    fn set(v: &str) -> Result<Option<String>, i32> {
        Ok(Some(v.to_string()))
    }

    #[test]
    fn fedora_os_release() {
        let text = "NAME=\"Fedora Linux\"\nVERSION=\"44 (Container Image)\"\nID=fedora\n\
                    PRETTY_NAME=\"Fedora Linux 44 (Container Image)\"\nANSI_COLOR=\"0;38;2;60;110;180\"\n";
        assert_eq!(pn(text), set("Fedora Linux 44 (Container Image)"));
    }

    #[test]
    fn shell_quoting() {
        assert_eq!(pn("PRETTY_NAME='a \"b\" \\c'"), set("a \"b\" \\c"));
        assert_eq!(pn("PRETTY_NAME=\"a \\\"b\\\" \\c \\$x\""), set("a \"b\" \\c $x"));
        assert_eq!(pn("PRETTY_NAME=a\\ b"), set("a b"));
        assert_eq!(pn("PRETTY_NAME=\"one\ntwo\""), set("one\ntwo"));
        assert_eq!(pn("PRETTY_NAME=\"one\\\ntwo\""), set("onetwo"));
        assert_eq!(pn("PRETTY_NAME=x\\\ny"), set("xy"));
        assert_eq!(pn("PRETTY_NAME=a#b # c"), set("a#b"));
        assert_eq!(pn("PRETTY_NAME=x\r"), set("x\r"));
        assert_eq!(pn("PRETTY_NAME="), set(""));
        assert_eq!(pn("PRETTY_NAME=a\nPRETTY_NAME+=b"), set("ab"));
        assert_eq!(source(b"PRETTY_NAME+=b", Some(b"a".to_vec()), &lookup), Ok(Some(b"ab".to_vec())));
    }

    #[test]
    fn last_assignment_wins_and_others_are_skipped() {
        let text = "# PRETTY_NAME=comment\nPRETTY_NAME=first\n  A=1 PRETTY_NAME=second; B=2\nXPRETTY_NAME=no\n";
        assert_eq!(pn(text), set("second"));
        assert_eq!(pn("NAME=x\nID=y\n"), Ok(None));
        assert_eq!(pn(""), Ok(None));
        assert_eq!(source(b"ID=y\n", Some(b"env".to_vec()), &lookup), Ok(Some(b"env".to_vec())));
    }

    /// The shapes bash runs as a command with the assignments for it alone:
    /// PRETTY_NAME stays as it was, and as the last line, `.` returns the
    /// command's status (127: not there).
    #[test]
    fn assignments_before_a_command_word_do_not_stay() {
        for line in ["PRETTY_NAME=a b", "PRETTY_NAME=a\\ b c", "PRETTY_NAME=a\tb", "PRETTY_NAME=a \"b c\"", "A=1 PRETTY_NAME=a b"] {
            assert_eq!(pn(&format!("{line}\nID=x\n")), Ok(None), "{line}");
            assert_eq!(pn(&format!("{line}\n")), Err(127), "{line}");
            assert_eq!(pn(&format!("{line}\n# c\n\n")), Err(127), "{line}");
            assert_eq!(
                source(format!("{line}\nID=x\n").as_bytes(), Some(b"env".to_vec()), &lookup),
                Ok(Some(b"env".to_vec())),
                "{line}"
            );
        }
        assert_eq!(pn("PRETTY_NAME=a there"), Ok(None));
        // the words after the command word are its arguments
        assert_eq!(pn("there nosuch PRETTY_NAME=x"), Ok(None));
        assert_eq!(pn("nosuch there"), Err(127));
        // a backslash-newline joins the words of one command
        assert_eq!(pn("A=1 \\\nPRETTY_NAME=x"), set("x"));
        assert_eq!(pn("PRETTY_NAME=x\nnosuch\n"), Err(127));
        assert_eq!(pn("PRETTY_NAME=x \\\nnosuch\nID=x"), Ok(None));
        assert_eq!(pn("\u{feff}PRETTY_NAME=bom"), Err(127));
        assert_eq!(pn("1A=x"), Err(127));
    }

    #[test]
    fn a_pipeline_and_a_background_list_run_in_a_subshell() {
        assert_eq!(pn("PRETTY_NAME=a|there"), Ok(None));
        assert_eq!(pn("PRETTY_NAME=a | there\nID=x"), Ok(None));
        assert_eq!(pn("PRETTY_NAME=a |\nthere"), Ok(None));
        // pipefail: the rightmost failure
        assert_eq!(pn("PRETTY_NAME=a|nosuch"), Err(127));
        assert_eq!(pn("nosuch|PRETTY_NAME=a"), Err(127));
        assert_eq!(pn("nosuch|PRETTY_NAME=a\nID=x"), Ok(None));
        assert_eq!(pn("PRETTY_NAME=x &"), Ok(None));
        assert_eq!(pn("PRETTY_NAME=x & ID=y"), Ok(None));
        assert_eq!(pn("nosuch &"), Ok(None));
    }

    #[test]
    fn lists_run_as_bash_runs_them() {
        assert_eq!(pn("PRETTY_NAME=x; ID=y"), set("x"));
        assert_eq!(pn("PRETTY_NAME=x;"), set("x"));
        assert_eq!(pn("PRETTY_NAME=x; nosuch"), Err(127));
        assert_eq!(pn("nosuch; PRETTY_NAME=x"), set("x"));
        assert_eq!(pn("PRETTY_NAME=x&&ID=y"), set("x"));
        assert_eq!(pn("PRETTY_NAME=x &&\nID=y"), set("x"));
        assert_eq!(pn("nosuch && PRETTY_NAME=x"), Err(127));
        assert_eq!(pn("nosuch && PRETTY_NAME=x\nID=y"), Ok(None));
        assert_eq!(pn("nosuch || PRETTY_NAME=x"), set("x"));
        assert_eq!(pn("A=1 || PRETTY_NAME=x"), Ok(None));
        assert_eq!(pn("there && PRETTY_NAME=x"), set("x"));
    }

    #[test]
    fn redirections_are_skipped() {
        assert_eq!(pn("PRETTY_NAME=x >/dev/null"), set("x"));
        assert_eq!(pn("PRETTY_NAME=x </dev/null"), set("x"));
        assert_eq!(pn("PRETTY_NAME=x 2>&1"), set("x"));
        assert_eq!(pn("PRETTY_NAME=x >"), Err(2));
    }

    #[test]
    fn syntax_errors_end_it_with_2() {
        for text in [
            "PRETTY_NAME=\"a",
            "PRETTY_NAME='a",
            "PRETTY_NAME=a)",
            "PRETTY_NAME=(a b)",
            "(PRETTY_NAME=x)",
            ";",
            "PRETTY_NAME=x;;",
            "| PRETTY_NAME=x",
            "&& PRETTY_NAME=x",
            "PRETTY_NAME=x & ;",
            "PRETTY_NAME=x$(echo y)",
            "PRETTY_NAME=`echo y`",
            "PRETTY_NAME=x\nID=\"y",
        ] {
            assert_eq!(pn(&format!("{text}\nID=x\n")), Err(2), "{text}");
        }
        // an operator that wants more at the end of the file
        for text in ["PRETTY_NAME=x |", "PRETTY_NAME=x &&", "PRETTY_NAME=x ||", "PRETTY_NAME=x >"] {
            assert_eq!(pn(&format!("{text}\n")), Err(2), "{text}");
        }
        // and a backslash at the very end is itself
        assert_eq!(pn("PRETTY_NAME=x\\"), set("x\\"));
    }
}
