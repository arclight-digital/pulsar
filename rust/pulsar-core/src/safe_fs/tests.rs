//! safe_fs's own tests: tests/pulsar.bats's three safe_fs cases, run
//! against this module (the program's `main`, as the bats cases run the
//! script), and the functions the apps import (pulsar_gui.py:
//! open_regular, regular), each by its name. A case that could hang on a
//! FIFO runs in a thread with a deadline, so a hang fails it.

use super::*;
use crate::TempDir;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

struct Run {
    status: i32,
    out: Vec<u8>,
    err: String,
}

impl Run {
    /// what bats' `run` keeps in $output: stdout and stderr, the trailing
    /// newlines gone
    fn output(&self) -> String {
        let mut s = String::from_utf8_lossy(&self.out).into_owned();
        s.push_str(&self.err);
        s.trim_end_matches('\n').to_string()
    }
}

fn run(args: &[&str]) -> Run {
    let argv: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let status = main(&argv, &mut out, &mut err);
        // std's words for an errno end in " (os error N)": the cases below
        // give the words alone
        let mut err = String::from_utf8_lossy(&err).into_owned();
        while let Some(i) = err.find(" (os error ") {
            let j = i + err[i..].find(')').unwrap() + 1;
            err.replace_range(i..j, "");
        }
        let _ = tx.send(Run { status, out, err });
    });
    rx.recv_timeout(Duration::from_secs(5)).expect("safe_fs hung (a FIFO opened blocking?)")
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn mkfifo(p: &Path) {
    let c = CString::new(p.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn safe_fs_read_a_plain_file_under_the_folder_up_to_the_limit_never_through_a_link_at_any_depth_never_a_fifo_never_too_big() {
    let t = TempDir::new("safe-fs-read").unwrap();
    let t = t.path();
    fs::create_dir_all(t.join("home/.cfg")).unwrap();
    fs::create_dir_all(t.join("outside")).unwrap();
    fs::write(t.join("home/.cfg/login.json"), r#"{"token":"in"}"#).unwrap();
    fs::write(t.join("outside/login.json"), r#"{"token":"the host's"}"#).unwrap();
    let home = s(&t.join("home"));
    let r = run(&["read", &home, ".cfg/login.json", "1024"]);
    assert_eq!((r.status, r.output()), (0, r#"{"token":"in"}"#.to_string()));
    let r = run(&["read", &home, ".cfg/login.json", "5"]);
    assert_eq!(r.status, 1, "over the limit: {}", r.output());
    assert_eq!(r.err, "safe_fs: .cfg/login.json: larger than 5 bytes\n");
    // the folder swapped for a link to one outside
    fs::rename(t.join("home/.cfg"), t.join("home/.cfg-was")).unwrap();
    symlink(t.join("outside"), t.join("home/.cfg")).unwrap();
    let r = run(&["read", &home, ".cfg/login.json", "1024"]);
    assert!(r.status == 1 && !r.output().contains("the host"), "through a linked folder: {}", r.output());
    // O_DIRECTORY | O_NOFOLLOW on a link: ENOTDIR, as the original gets it
    assert_eq!(r.err, format!("safe_fs: .cfg/login.json: {}\n", "Not a directory"));
    // the file itself a link
    fs::remove_file(t.join("home/.cfg")).unwrap();
    fs::create_dir(t.join("home/.cfg")).unwrap();
    symlink(t.join("outside/login.json"), t.join("home/.cfg/login.json")).unwrap();
    let r = run(&["read", &home, ".cfg/login.json", "1024"]);
    assert!(r.status == 1 && !r.output().contains("the host"), "through a linked file: {}", r.output());
    // a FIFO: refused at once, not waited on
    fs::remove_file(t.join("home/.cfg/login.json")).unwrap();
    mkfifo(&t.join("home/.cfg/login.json"));
    let r = run(&["read", &home, ".cfg/login.json", "1024"]);
    assert_eq!(r.status, 1, "a FIFO: {}", r.output());
    assert_eq!(r.err, "safe_fs: .cfg/login.json: not a plain file\n");
    let r = run(&["read", &home, "../outside/login.json", "1024"]);
    assert_eq!(r.status, 1, "..: {}", r.output());
    assert_eq!(r.err, "safe_fs: ../outside/login.json: '../outside/login.json' is not a path inside the folder\n");
    // the home itself a link
    symlink(t.join("outside"), t.join("home-link")).unwrap();
    let r = run(&["read", &s(&t.join("home-link")), "login.json", "1024"]);
    assert!(r.status == 1 && !r.output().contains("the host"), "through a linked home: {}", r.output());
}

#[test]
fn safe_fs_unlink_the_file_then_the_folders_it_leaves_empty_a_folder_swapped_for_a_link_deletes_nothing_outside() {
    let t = TempDir::new("safe-fs-unlink").unwrap();
    let t = t.path();
    for d in ["p/a/b", "p/keep", "outside/b"] {
        fs::create_dir_all(t.join(d)).unwrap();
    }
    for f in ["p/a/b/f", "p/keep/f", "p/keep/g", "outside/b/f"] {
        fs::write(t.join(f), "").unwrap();
    }
    let p = s(&t.join("p"));
    let r = run(&["unlink", &p, "a/b/f", "keep/f", "gone/f"]);
    assert_eq!(r.status, 0, "{}", r.output());
    assert!(!t.join("p/a").exists() && !t.join("p/keep/f").exists() && t.join("p/keep/g").exists());
    // a folder the agent made a link to one outside
    symlink(t.join("outside"), t.join("p/a")).unwrap();
    let r = run(&["unlink", &p, "a/b/f"]);
    assert_eq!(r.status, 1, "{}", r.output());
    assert_eq!(r.err, format!("could not delete a/b/f: {}\n", "Not a directory"));
    assert!(t.join("outside/b/f").exists(), "deleted through the link");
    assert!(t.join("p/a").is_symlink());
    // a link itself goes as a link
    let r = run(&["unlink", &p, "a"]);
    assert!(r.status == 0 && !t.join("p/a").is_symlink() && t.join("outside/b/f").exists(), "{}", r.output());
}

#[test]
fn safe_fs_cat_copy_and_ident_a_plain_file_as_opened_a_fifo_answered_at_once_a_link_never_followed() {
    let td = TempDir::new("safe-fs-cat").unwrap();
    let t = td.path();
    fs::write(t.join("a"), "one\n").unwrap();
    fs::write(t.join("b"), "two\n").unwrap();
    fs::write(t.join("outside"), "secret\n").unwrap();
    mkfifo(&t.join("fifo"));
    symlink(t.join("outside"), t.join("link")).unwrap();
    let (a, b, fifo, link) = (s(&t.join("a")), s(&t.join("b")), s(&t.join("fifo")), s(&t.join("link")));
    let r = run(&["cat", &a, &b]);
    assert_eq!((r.status, r.output()), (0, "one\ntwo".to_string()));
    let r = run(&["cat", "--max", "2", "--", &a]);
    assert_eq!(r.output(), "on", "--max");
    let r = run(&["cat", &a, &fifo, &link, &b]);
    assert!(r.status == 1 && r.output().contains("one") && r.output().contains("two") && !r.output().contains("secret"), "{} {}", r.status, r.output());
    assert_eq!(r.err, format!("safe_fs: {fifo}: not a plain file\nsafe_fs: {link}: {}\n", "Too many levels of symbolic links"));
    let r = run(&["cat", "--skip", &fifo, &link, &a]);
    assert_eq!((r.status, r.output()), (0, "one".to_string()), "--skip");
    let copy = s(&t.join("copy"));
    let r = run(&["copy", &a, &copy]);
    assert_eq!(r.status, 0);
    assert_eq!(fs::read(t.join("a")).unwrap(), fs::read(t.join("copy")).unwrap());
    let r = run(&["copy", &fifo, &s(&t.join("copy2"))]);
    assert_eq!(r.status, 1, "copy of a FIFO");
    assert!(!t.join("copy2").exists(), "copy made the destination of a refused source");
    let r = run(&["copy", &link, &s(&t.join("copy3"))]);
    assert!(r.status == 1 && fs::read_to_string(t.join("copy3")).map_or(true, |c| !c.contains("secret")), "copy through a link");
    let r = run(&["ident", &a]);
    assert_eq!(r.output(), sha256_hex(b"one\n"));
    let id = |p: &Path| {
        let m = fs::symlink_metadata(p).unwrap();
        format!("id {}:{}", m.dev(), m.ino())
    };
    let r = run(&["ident", &fifo]);
    assert_eq!((r.status, r.output()), (0, id(&t.join("fifo"))), "FIFO");
    let r = run(&["ident", &link]);
    assert_eq!(r.output(), id(&t.join("link")), "link");
}

// The functions by name, as the apps call them.

#[test]
fn open_regular_opens_a_plain_file_and_refuses_a_link_a_fifo_and_a_folder() {
    let td = TempDir::new("safe-fs-open").unwrap();
    let t = td.path();
    fs::write(t.join("f"), "x").unwrap();
    symlink(t.join("f"), t.join("l")).unwrap();
    mkfifo(&t.join("p"));
    let mut s = String::new();
    open_regular(t.join("f")).unwrap().read_to_string(&mut s).unwrap();
    assert_eq!(s, "x");
    assert_eq!(open_regular(t.join("l")).unwrap_err().raw_os_error(), Some(libc::ELOOP));
    let (tx, rx) = mpsc::channel();
    let p = t.join("p");
    std::thread::spawn(move || {
        let _ = tx.send(open_regular(p).map(|_| ()).map_err(|e| error_text(&e)));
    });
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).expect("hung on a FIFO"), Err("not a plain file".into()));
    assert_eq!(error_text(&open_regular(t).unwrap_err()), "not a plain file");
    // what it opened blocks again: a read waits for data as a plain read does
    let f = open_regular(td.path().join("f")).unwrap();
    assert_eq!(unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETFL) } & libc::O_NONBLOCK, 0);
}

#[test]
fn regular_is_a_plain_file_now_not_a_link_or_a_fifo() {
    let td = TempDir::new("safe-fs-regular").unwrap();
    let t = td.path();
    fs::write(t.join("f"), "x").unwrap();
    symlink(t.join("f"), t.join("l")).unwrap();
    mkfifo(&t.join("p"));
    assert!(regular(t.join("f")));
    assert!(!regular(t.join("l")));
    assert!(!regular(t.join("p")));
    assert!(!regular(t));
    assert!(!regular(t.join("missing")));
}

#[test]
fn read_under_refuses_the_root_as_a_link_and_paths_that_leave_it() {
    let td = TempDir::new("safe-fs-read-under").unwrap();
    let t = td.path();
    fs::create_dir_all(t.join("r/d")).unwrap();
    fs::write(t.join("r/d/f"), "12345").unwrap();
    assert_eq!(read_under(t.join("r"), "d/f", 5).unwrap(), b"12345");
    assert_eq!(read_under(t.join("r"), "//d//f", 5).unwrap(), b"12345");
    assert_eq!(error_text(&read_under(t.join("r"), "d/f", 4).unwrap_err()), "larger than 4 bytes");
    assert_eq!(error_text(&read_under(t.join("r"), "d/f", -1).unwrap_err()), "larger than -1 bytes");
    for bad in ["", "/", ".", "d/../d/f", "./d/f"] {
        let e = read_under(t.join("r"), bad, 9).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
        assert_eq!(error_text(&e), format!("{} is not a path inside the folder", py_repr(bad.as_bytes())));
    }
    symlink(t.join("r"), t.join("lr")).unwrap();
    assert!(read_under(t.join("lr"), "d/f", 9).is_err(), "the root as a link");
    assert_eq!(read_under(t.join("r"), "d", 9).unwrap_err().raw_os_error(), None, "a folder is not a plain file");
}

#[test]
fn unlink_under_missing_is_not_an_error_and_a_root_link_is_followed() {
    let td = TempDir::new("safe-fs-unlink-under").unwrap();
    let t = td.path();
    fs::create_dir_all(t.join("r/a/b")).unwrap();
    fs::write(t.join("r/a/b/f"), "").unwrap();
    fs::write(t.join("r/a/keep"), "").unwrap();
    unlink_under(t.join("r"), "x/y/z").unwrap();
    unlink_under(t.join("r"), "a/b/missing").unwrap();
    // the empty b goes when what was in it does; a stays: keep is in it
    symlink(t.join("r"), t.join("lr")).unwrap();
    unlink_under(t.join("lr"), "a/b/f").unwrap();
    assert!(!t.join("r/a/b").exists() && t.join("r/a/keep").exists());
    // a folder named is not deleted as a file
    fs::create_dir(t.join("r/a/d")).unwrap();
    assert_eq!(unlink_under(t.join("r"), "a/d").unwrap_err().raw_os_error(), Some(libc::EISDIR));
    // nothing above the root is touched
    unlink_under(t.join("r"), "a/keep").unwrap();
    assert!(t.join("r").is_dir() && t.join("r/a/d").is_dir());
}

#[test]
fn ident_hashes_a_plain_file_and_names_anything_else_by_device_and_inode() {
    let td = TempDir::new("safe-fs-ident").unwrap();
    let t = td.path();
    fs::write(t.join("f"), "").unwrap();
    assert_eq!(ident(t.join("f")).unwrap(), sha256_hex(b""));
    let big: Vec<u8> = (0..(3 << 20)).map(|i| (i % 251) as u8).collect();
    fs::write(t.join("big"), &big).unwrap();
    assert_eq!(ident(t.join("big")).unwrap(), sha256_hex(&big));
    let m = fs::metadata(t).unwrap();
    assert_eq!(ident(t).unwrap(), format!("id {}:{}", m.dev(), m.ino()));
    symlink(t.join("missing"), t.join("dangling")).unwrap();
    let m = fs::symlink_metadata(t.join("dangling")).unwrap();
    assert_eq!(ident(t.join("dangling")).unwrap(), format!("id {}:{}", m.dev(), m.ino()));
    assert_eq!(ident(t.join("missing")).unwrap_err().raw_os_error(), Some(libc::ENOENT));
}

#[test]
fn the_program_says_what_it_takes_and_refuses_what_it_does_not() {
    let r = run(&[]);
    assert_eq!((r.status, r.err.as_str()), (2, USAGE));
    for args in [&["read", "a", "b"][..], &["copy", "a"], &["ident"], &["ident", "a", "b"], &["unlink"], &["nope", "x"]] {
        assert_eq!(run(args).status, 2, "{args:?}");
    }
    assert_eq!(run(&["unlink", "/nonexistent-root"]).status, 0);
    let r = run(&["cat", "--max"]);
    assert_eq!((r.status, r.err.as_str()), (2, "safe_fs: cat: --max?\n"));
    let r = run(&["cat", "--max", "x", "f"]);
    assert_eq!((r.status, r.err.as_str()), (2, "safe_fs: invalid literal for int() with base 10: 'x'\n"));
    let r = run(&["cat", "--bogus"]);
    assert_eq!((r.status, r.err.as_str()), (2, "safe_fs: cat: --bogus?\n"));
    let r = run(&["read", "/r", "f", "1e3"]);
    assert_eq!((r.status, r.err.as_str()), (1, "safe_fs: f: invalid literal for int() with base 10: '1e3'\n"));
    let r = run(&["cat", "/nonexistent/x"]);
    assert_eq!((r.status, r.err.as_str()), (1, "safe_fs: /nonexistent/x: No such file or directory\n"));
    let r = run(&["ident", "/nonexistent/x"]);
    assert_eq!((r.status, r.err.as_str()), (1, "safe_fs: /nonexistent/x: No such file or directory\n"));
    let r = run(&["copy", "/nonexistent/x", "/nonexistent/y"]);
    assert_eq!((r.status, r.err.as_str()), (1, "safe_fs: /nonexistent/x: No such file or directory\n"));
    let r = run(&["unlink", "/", "a/../b", "."]);
    assert_eq!(r.status, 1);
    assert_eq!(r.err, "could not delete a/../b: 'a/../b' is not a path inside the folder\ncould not delete .: '.' is not a path inside the folder\n");
}

#[test]
fn numbers_and_names_read_as_python_reads_them() {
    let n = |s: &str| py_int(OsStr::new(s)).map_err(|e| error_text(&e));
    assert_eq!(n(" 12 "), Ok(12));
    assert_eq!(n("+1_000"), Ok(1000));
    assert_eq!(n("-5"), Ok(-5));
    assert_eq!(n("1__0"), Err("invalid literal for int() with base 10: '1__0'".into()));
    assert_eq!(n("_1"), Err("invalid literal for int() with base 10: '_1'".into()));
    assert_eq!(n(""), Err("invalid literal for int() with base 10: ''".into()));
    assert_eq!(py_repr(b"it's"), r#""it's""#);
    assert_eq!(py_repr(b"a'b\"c"), r#"'a\'b"c'"#);
    assert_eq!(py_repr(b"t\tn\n\x01\\"), r"'t\tn\n\x01\\'");
    assert_eq!(py_repr(b"\xff/\xc3\xa9"), r"'\udcff/é'");
    assert_eq!(py_repr("\u{a0}\u{200b}".as_bytes()), "'\\xa0\\u200b'");
    assert_eq!(py_str(b"a\xffb"), r"a\udcffb");
}

/// cli/lib/safe_fs.py's answers, written down as they were on 2026-12-03,
/// when the script and this module were run side by side on 79 cases (as
/// root and as nobody) and gave the same stdout, stderr, status and files
/// left on each: the script is gone since, and these keep its refusals.
#[test]
fn safe_fs_py_s_refusals_word_for_word() {
    let t = TempDir::new("safe-fs-refusals").unwrap();
    let d = t.path();
    fs::create_dir_all(d.join("root/a/b")).unwrap();
    fs::create_dir_all(d.join("root/empty/deep")).unwrap();
    fs::create_dir_all(d.join("outside")).unwrap();
    fs::write(d.join("plain"), "hello\n").unwrap();
    fs::write(d.join("outside/secret"), "secret\n").unwrap();
    fs::write(d.join("root/a/b/f"), "inner\n").unwrap();
    fs::write(d.join("root/top"), "top\n").unwrap();
    mkfifo(&d.join("fifo"));
    mkfifo(&d.join("root/a/fifo"));
    symlink("plain", d.join("link")).unwrap();
    symlink("../outside", d.join("root/a/out")).unwrap();
    symlink("root", d.join("rootlink")).unwrap();
    symlink("../../outside/secret", d.join("root/a/lsecret")).unwrap();
    let p = |r: &str| s(&d.join(r));
    let (plain, link, fifo, root, rootlink) = (p("plain"), p("link"), p("fifo"), p("root"), p("rootlink"));
    let cases: Vec<(Vec<String>, i32, &str, String)> = vec![
        // (arguments, status, stdout, stderr)
        (vec!["cat".into(), link.clone()], 1, "", format!("safe_fs: {link}: Too many levels of symbolic links\n")),
        (vec!["cat".into(), fifo.clone()], 1, "", format!("safe_fs: {fifo}: not a plain file\n")),
        (vec!["cat".into(), root.clone()], 1, "", format!("safe_fs: {root}: not a plain file\n")),
        (vec!["cat".into(), "--max".into(), "3".into(), plain.clone()], 0, "hel", String::new()),
        (vec!["cat".into(), "--max".into(), "-1".into(), plain.clone()], 0, "", String::new()),
        (vec!["cat".into(), "--max".into(), " 4 ".into(), plain.clone()], 0, "hell", String::new()),
        (vec!["cat".into(), "--skip".into(), link.clone(), plain.clone(), fifo.clone()], 0, "hello\n", String::new()),
        (vec!["cat".into(), "--".into(), "--max".into()], 1, "", "safe_fs: --max: No such file or directory\n".into()),
        (vec!["cat".into()], 0, "", String::new()),
        (vec!["copy".into(), plain.clone(), root.clone()], 1, "", format!("safe_fs: {plain}: Is a directory\n")),
        (vec!["copy".into(), plain.clone(), p("nodir/dest")], 1, "", format!("safe_fs: {plain}: No such file or directory\n")),
        (vec!["copy".into(), link.clone(), p("dest")], 1, "", format!("safe_fs: {link}: Too many levels of symbolic links\n")),
        (vec!["read".into(), root.clone(), "top".into(), "2".into()], 1, "", "safe_fs: top: larger than 2 bytes\n".into()),
        (vec!["read".into(), root.clone(), "top".into(), "4".into()], 0, "top\n", String::new()),
        (vec!["read".into(), root.clone(), "a/out/secret".into(), "100".into()], 1, "", "safe_fs: a/out/secret: Not a directory\n".into()),
        (vec!["read".into(), root.clone(), "a/lsecret".into(), "100".into()], 1, "", "safe_fs: a/lsecret: Too many levels of symbolic links\n".into()),
        (vec!["read".into(), rootlink.clone(), "top".into(), "100".into()], 1, "", "safe_fs: top: Not a directory\n".into()),
        (vec!["read".into(), root.clone(), "a/fifo".into(), "100".into()], 1, "", "safe_fs: a/fifo: not a plain file\n".into()),
        (vec!["read".into(), root.clone(), "./top".into(), "100".into()], 1, "", "safe_fs: ./top: './top' is not a path inside the folder\n".into()),
        (vec!["read".into(), root.clone(), "".into(), "100".into()], 1, "", "safe_fs: : '' is not a path inside the folder\n".into()),
        (vec!["read".into(), root.clone(), "//a//b/f".into(), "100".into()], 0, "inner\n", String::new()),
        (vec!["read".into(), p("nowhere"), "top".into(), "100".into()], 1, "", "safe_fs: top: No such file or directory\n".into()),
        (vec!["unlink".into(), root.clone(), "empty/deep".into()], 1, "", "could not delete empty/deep: Is a directory\n".into()),
        (vec!["unlink".into(), root.clone(), "a/out/secret".into()], 1, "", "could not delete a/out/secret: Not a directory\n".into()),
        (vec!["unlink".into(), root.clone(), "nope/x".into()], 0, "", String::new()),
        (vec!["unlink".into(), p("nowhere"), "top".into()], 0, "", String::new()),
    ];
    for (args, status, out, err) in cases {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let r = run(&a);
        assert_eq!((r.status, String::from_utf8_lossy(&r.out).as_ref(), r.err.as_str()), (status, out, err.as_str()), "{args:?}");
    }
    // what they left: the link and the secret behind it, the copy never made
    assert!(fs::symlink_metadata(d.join("root/a/out")).unwrap().file_type().is_symlink());
    assert_eq!(fs::read_to_string(d.join("outside/secret")).unwrap(), "secret\n");
    assert!(!d.join("dest").exists() && d.join("root/empty/deep").is_dir());
    // an unlink through the root's own link is followed (a project in a
    // linked folder), and a link is deleted as a link
    assert_eq!(run(&["unlink", &rootlink, "a/out"]).status, 0);
    assert!(fs::symlink_metadata(d.join("root/a/out")).is_err());
    assert_eq!(fs::read_to_string(d.join("outside/secret")).unwrap(), "secret\n");
}
