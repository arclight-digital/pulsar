//! safe_fs's own tests: every guard by the function that makes it. A case
//! that could hang on a FIFO runs in a thread with a deadline, so a hang
//! fails it. The refusals and their errors are the ones cli/lib/safe_fs.py
//! gave when it and this module were run side by side on 79 cases (as
//! root and as nobody, 2026-12-03); the script is gone since.

use super::*;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

/// `f`'s result, or a failed test when it takes over five seconds (a FIFO
/// opened blocking never returns).
fn within<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(5)).expect("safe_fs hung (a FIFO opened blocking?)")
}

/// What went wrong: the errno, or the refusal's own words.
#[derive(Debug, PartialEq)]
enum Why {
    Errno(i32),
    Said(String),
}

fn why<T>(r: io::Result<T>) -> Why {
    match r {
        Ok(_) => panic!("no error"),
        Err(e) => match e.raw_os_error() {
            Some(n) => Why::Errno(n),
            None => Why::Said(e.to_string()),
        },
    }
}

fn said(s: &str) -> Why {
    Why::Said(s.into())
}

fn mkfifo(p: &Path) {
    let c = CString::new(p.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn read_under_a_plain_file_under_the_folder_up_to_the_limit_never_through_a_link_at_any_depth_never_a_fifo_never_too_big() {
    let t = tempfile::Builder::new().prefix("safe-fs-read").tempdir().unwrap();
    let t = t.path().to_path_buf();
    fs::create_dir_all(t.join("home/.cfg")).unwrap();
    fs::create_dir_all(t.join("outside")).unwrap();
    fs::write(t.join("home/.cfg/login.json"), r#"{"token":"in"}"#).unwrap();
    fs::write(t.join("outside/login.json"), r#"{"token":"the host's"}"#).unwrap();
    let home = t.join("home");
    assert_eq!(read_under(&home, ".cfg/login.json", 1024).unwrap(), br#"{"token":"in"}"#);
    assert_eq!(why(read_under(&home, ".cfg/login.json", 5)), said("larger than 5 bytes"));
    // the folder swapped for a link to one outside: O_DIRECTORY |
    // O_NOFOLLOW on a link is ENOTDIR
    fs::rename(t.join("home/.cfg"), t.join("home/.cfg-was")).unwrap();
    symlink(t.join("outside"), t.join("home/.cfg")).unwrap();
    assert_eq!(why(read_under(&home, ".cfg/login.json", 1024)), Why::Errno(libc::ENOTDIR), "through a linked folder");
    // the file itself a link
    fs::remove_file(t.join("home/.cfg")).unwrap();
    fs::create_dir(t.join("home/.cfg")).unwrap();
    symlink(t.join("outside/login.json"), t.join("home/.cfg/login.json")).unwrap();
    assert_eq!(why(read_under(&home, ".cfg/login.json", 1024)), Why::Errno(libc::ELOOP), "through a linked file");
    // a FIFO: refused at once, not waited on
    fs::remove_file(t.join("home/.cfg/login.json")).unwrap();
    mkfifo(&t.join("home/.cfg/login.json"));
    let h = home.clone();
    assert_eq!(within(move || why(read_under(&h, ".cfg/login.json", 1024))), said("not a plain file"), "a FIFO");
    assert_eq!(why(read_under(&home, "../outside/login.json", 1024)), said("\"../outside/login.json\" is not a path inside the folder"));
    // the home itself a link
    symlink(t.join("outside"), t.join("home-link")).unwrap();
    assert_eq!(why(read_under(t.join("home-link"), "login.json", 1024)), Why::Errno(libc::ENOTDIR), "through a linked home");
}

#[test]
fn unlink_under_the_file_then_the_folders_it_leaves_empty_a_folder_swapped_for_a_link_deletes_nothing_outside() {
    let t = tempfile::Builder::new().prefix("safe-fs-unlink").tempdir().unwrap();
    let t = t.path();
    for d in ["p/a/b", "p/keep", "outside/b"] {
        fs::create_dir_all(t.join(d)).unwrap();
    }
    for f in ["p/a/b/f", "p/keep/f", "p/keep/g", "outside/b/f"] {
        fs::write(t.join(f), "").unwrap();
    }
    let p = t.join("p");
    for rel in ["a/b/f", "keep/f", "gone/f"] {
        unlink_under(&p, rel).unwrap();
    }
    assert!(!t.join("p/a").exists() && !t.join("p/keep/f").exists() && t.join("p/keep/g").exists());
    // a folder the agent made a link to one outside
    symlink(t.join("outside"), t.join("p/a")).unwrap();
    assert_eq!(why(unlink_under(&p, "a/b/f")), Why::Errno(libc::ENOTDIR));
    assert!(t.join("outside/b/f").exists(), "deleted through the link");
    assert!(t.join("p/a").is_symlink());
    // a link itself goes as a link
    unlink_under(&p, "a").unwrap();
    assert!(!t.join("p/a").is_symlink() && t.join("outside/b/f").exists());
}

#[test]
fn read_regular_copy_and_ident_a_plain_file_as_opened_a_fifo_answered_at_once_a_link_never_followed() {
    let td = tempfile::Builder::new().prefix("safe-fs-cat").tempdir().unwrap();
    let t = td.path().to_path_buf();
    fs::write(t.join("a"), "one\n").unwrap();
    fs::write(t.join("outside"), "secret\n").unwrap();
    mkfifo(&t.join("fifo"));
    symlink(t.join("outside"), t.join("link")).unwrap();
    let (a, fifo, link) = (t.join("a"), t.join("fifo"), t.join("link"));
    assert_eq!(read_regular(&a, None).unwrap(), b"one\n");
    assert_eq!(read_regular(&a, Some(2)).unwrap(), b"on", "at most that many bytes");
    assert_eq!(read_regular(&a, Some(0)).unwrap(), b"");
    let f = fifo.clone();
    assert_eq!(within(move || why(read_regular(&f, None))), said("not a plain file"));
    assert_eq!(why(read_regular(&link, None)), Why::Errno(libc::ELOOP));
    assert_eq!(why(read_regular(&t, None)), said("not a plain file"), "a folder");
    assert_eq!(why(read_regular(t.join("missing"), None)), Why::Errno(libc::ENOENT));

    copy(&a, t.join("copy")).unwrap();
    assert_eq!(fs::read(t.join("a")).unwrap(), fs::read(t.join("copy")).unwrap());
    let (f, to) = (fifo.clone(), t.join("copy2"));
    assert_eq!(within(move || why(copy(&f, &to))), said("not a plain file"), "copy of a FIFO");
    assert!(!t.join("copy2").exists(), "copy made the destination of a refused source");
    assert_eq!(why(copy(&link, t.join("copy3"))), Why::Errno(libc::ELOOP), "copy through a link");
    assert!(!t.join("copy3").exists());
    assert_eq!(why(copy(&a, &t)), Why::Errno(libc::EISDIR), "onto a folder");
    assert_eq!(why(copy(&a, t.join("nodir/dest"))), Why::Errno(libc::ENOENT));
    assert_eq!(why(copy(t.join("missing"), t.join("copy4"))), Why::Errno(libc::ENOENT));
    assert!(!t.join("copy4").exists());

    assert_eq!(ident(&a).unwrap(), sha256_hex(b"one\n"));
    let id = |p: &Path| {
        let m = fs::symlink_metadata(p).unwrap();
        format!("id {}:{}", m.dev(), m.ino())
    };
    let f = fifo.clone();
    assert_eq!(within(move || ident(&f).unwrap()), id(&fifo), "FIFO");
    assert_eq!(ident(&link).unwrap(), id(&link), "link");
}

#[test]
fn open_regular_opens_a_plain_file_and_refuses_a_link_a_fifo_and_a_folder() {
    let td = tempfile::Builder::new().prefix("safe-fs-open").tempdir().unwrap();
    let t = td.path();
    fs::write(t.join("f"), "x").unwrap();
    symlink(t.join("f"), t.join("l")).unwrap();
    mkfifo(&t.join("p"));
    let mut s = String::new();
    open_regular(t.join("f")).unwrap().read_to_string(&mut s).unwrap();
    assert_eq!(s, "x");
    assert_eq!(why(open_regular(t.join("l"))), Why::Errno(libc::ELOOP));
    let p = t.join("p");
    assert_eq!(within(move || why(open_regular(p))), said("not a plain file"));
    assert_eq!(why(open_regular(t)), said("not a plain file"));
    // what it opened blocks again: a read waits for data as a plain read does
    let f = open_regular(td.path().join("f")).unwrap();
    assert_eq!(unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETFL) } & libc::O_NONBLOCK, 0);
}

#[test]
fn regular_is_a_plain_file_now_not_a_link_or_a_fifo() {
    let td = tempfile::Builder::new().prefix("safe-fs-regular").tempdir().unwrap();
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
    let td = tempfile::Builder::new().prefix("safe-fs-read-under").tempdir().unwrap();
    let t = td.path();
    fs::create_dir_all(t.join("r/d")).unwrap();
    fs::write(t.join("r/d/f"), "12345").unwrap();
    assert_eq!(read_under(t.join("r"), "d/f", 5).unwrap(), b"12345");
    assert_eq!(read_under(t.join("r"), "//d//f", 5).unwrap(), b"12345");
    assert_eq!(why(read_under(t.join("r"), "d/f", 4)), said("larger than 4 bytes"));
    assert_eq!(why(read_under(t.join("r"), "d/f", 0)), said("larger than 0 bytes"));
    for bad in ["", "/", ".", "d/../d/f", "./d/f"] {
        let e = read_under(t.join("r"), bad, 9).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
        assert_eq!(e.to_string(), format!("{bad:?} is not a path inside the folder"));
    }
    assert_eq!(read_under(t.join("r"), "d/\0f", 9).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    symlink(t.join("r"), t.join("lr")).unwrap();
    assert_eq!(why(read_under(t.join("lr"), "d/f", 9)), Why::Errno(libc::ENOTDIR), "the root as a link");
    assert_eq!(why(read_under(t.join("r"), "d", 9)), said("not a plain file"), "a folder is not a plain file");
    assert_eq!(why(read_under(t.join("nowhere"), "d/f", 9)), Why::Errno(libc::ENOENT));
}

#[test]
fn unlink_under_missing_is_not_an_error_and_a_root_link_is_followed() {
    let td = tempfile::Builder::new().prefix("safe-fs-unlink-under").tempdir().unwrap();
    let t = td.path();
    fs::create_dir_all(t.join("r/a/b")).unwrap();
    fs::write(t.join("r/a/b/f"), "").unwrap();
    fs::write(t.join("r/a/keep"), "").unwrap();
    unlink_under(t.join("r"), "x/y/z").unwrap();
    unlink_under(t.join("r"), "a/b/missing").unwrap();
    unlink_under(t.join("nowhere"), "top").unwrap();
    // the empty b goes when what was in it does; a stays: keep is in it
    symlink(t.join("r"), t.join("lr")).unwrap();
    unlink_under(t.join("lr"), "a/b/f").unwrap();
    assert!(!t.join("r/a/b").exists() && t.join("r/a/keep").exists());
    // a folder named is not deleted as a file
    fs::create_dir(t.join("r/a/d")).unwrap();
    assert_eq!(why(unlink_under(t.join("r"), "a/d")), Why::Errno(libc::EISDIR));
    // a path that leaves the folder deletes nothing
    for bad in ["a/../a/keep", ".", ""] {
        assert_eq!(unlink_under(t.join("r"), bad).unwrap_err().kind(), io::ErrorKind::InvalidInput, "{bad:?}");
    }
    assert!(t.join("r/a/keep").exists());
    // nothing above the root is touched
    unlink_under(t.join("r"), "a/keep").unwrap();
    assert!(t.join("r").is_dir() && t.join("r/a/d").is_dir());
}

#[test]
fn ident_hashes_a_plain_file_and_names_anything_else_by_device_and_inode() {
    let td = tempfile::Builder::new().prefix("safe-fs-ident").tempdir().unwrap();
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
    assert_eq!(why(ident(t.join("missing"))), Why::Errno(libc::ENOENT));
}

/// The tree the script and this module were compared on: links out of the
/// root at two depths, a FIFO inside it, the root itself through a link.
#[test]
fn a_tree_with_links_out_of_it_gives_up_nothing_and_loses_nothing() {
    let t = tempfile::Builder::new().prefix("safe-fs-refusals").tempdir().unwrap();
    let d = t.path().to_path_buf();
    fs::create_dir_all(d.join("root/a/b")).unwrap();
    fs::create_dir_all(d.join("root/empty/deep")).unwrap();
    fs::create_dir_all(d.join("outside")).unwrap();
    fs::write(d.join("outside/secret"), "secret\n").unwrap();
    fs::write(d.join("root/a/b/f"), "inner\n").unwrap();
    fs::write(d.join("root/top"), "top\n").unwrap();
    mkfifo(&d.join("root/a/fifo"));
    symlink("../outside", d.join("root/a/out")).unwrap();
    symlink("root", d.join("rootlink")).unwrap();
    symlink("../../outside/secret", d.join("root/a/lsecret")).unwrap();
    let (root, rootlink) = (d.join("root"), d.join("rootlink"));
    assert_eq!(why(read_under(&root, "top", 2)), said("larger than 2 bytes"));
    assert_eq!(read_under(&root, "top", 4).unwrap(), b"top\n");
    assert_eq!(why(read_under(&root, "a/out/secret", 100)), Why::Errno(libc::ENOTDIR));
    assert_eq!(why(read_under(&root, "a/lsecret", 100)), Why::Errno(libc::ELOOP));
    assert_eq!(why(read_under(&rootlink, "top", 100)), Why::Errno(libc::ENOTDIR));
    let r = root.clone();
    assert_eq!(within(move || why(read_under(&r, "a/fifo", 100))), said("not a plain file"));
    assert_eq!(why(read_under(&root, "./top", 100)), said("\"./top\" is not a path inside the folder"));
    assert_eq!(read_under(&root, "//a//b/f", 100).unwrap(), b"inner\n");
    assert_eq!(why(unlink_under(&root, "empty/deep")), Why::Errno(libc::EISDIR));
    assert_eq!(why(unlink_under(&root, "a/out/secret")), Why::Errno(libc::ENOTDIR));
    unlink_under(&root, "nope/x").unwrap();
    // what they left: the link and the secret behind it
    assert!(fs::symlink_metadata(d.join("root/a/out")).unwrap().file_type().is_symlink());
    assert_eq!(fs::read_to_string(d.join("outside/secret")).unwrap(), "secret\n");
    assert!(d.join("root/empty/deep").is_dir());
    // an unlink through the root's own link is followed (a project in a
    // linked folder), and a link is deleted as a link
    unlink_under(&rootlink, "a/out").unwrap();
    assert!(fs::symlink_metadata(d.join("root/a/out")).is_err());
    assert_eq!(fs::read_to_string(d.join("outside/secret")).unwrap(), "secret\n");
}
