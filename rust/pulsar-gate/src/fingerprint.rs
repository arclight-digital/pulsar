//! userland-fingerprint -- what Pulsar's own files are, as one hash.
//!
//!   pulsar-gate userland-fingerprint [--repo DIR]
//!
//! Builds the Containerfile's userland stage (Pulsar's own files, nothing
//! else) from DIR and prints one sha256 over every path in it: its type, its
//! executable bit, and its content's hash or its link's target. Timestamps,
//! owners and the checkout's umask don't count, so the gate and the nightly
//! get the same answer from the same commit, and a different one from any
//! change to a file that ships. Files git ignores (the wallpapers the build
//! renders into system_files/ before it runs) are left out: they are build
//! output, made on the builder, not part of the commit.
//!
//! The gate records it on the commit (git notes, refs/notes/pulsar-userland);
//! the nightly builds the same stage, computes it again, and won't publish
//! unless they match: what ships is what was checked. The hash is the
//! original's, byte for byte. (Port of scripts/userland-fingerprint.)

use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::Read;
use std::process::Stdio;

use crate::args::{opt, Parser};
use crate::tar::Reader;
use crate::{proc, py, Fail, R};

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// The fingerprint of a tar stream, and how many entries it counts.
pub fn fingerprint(r: impl Read, ignored: &HashSet<Vec<u8>>) -> R<(String, usize)> {
    let mut tar = Reader::new(r);
    let mut lines: Vec<Vec<u8>> = Vec::new();
    loop {
        let next = tar.next().map_err(|e| Fail::Crash(format!("tarfile.ReadError: {e}")))?;
        let Some((m, content)) = next else { break };
        // m.name.lstrip("./"): every leading dot and slash
        let start = m.name.iter().position(|&c| c != b'.' && c != b'/').unwrap_or(m.name.len());
        let name = &m.name[start..];
        if name.is_empty() || ignored.contains(name) {
            continue;
        }
        let mut line = Vec::new();
        if m.is_dir() {
            line.extend_from_slice(b"d ");
            line.extend_from_slice(name);
        } else if m.is_sym() {
            line.extend_from_slice(b"l ");
            line.extend_from_slice(name);
            line.extend_from_slice(b" -> ");
            line.extend_from_slice(&m.linkname);
        } else if m.is_file() {
            let h = hex(&Sha256::digest(content.unwrap_or_default()));
            line.extend_from_slice(if m.mode & 0o111 != 0 { b"fx " } else { b"f- " });
            line.extend_from_slice(name);
            line.push(b' ');
            line.extend_from_slice(h.as_bytes());
        } else {
            line.extend_from_slice(b"? ");
            line.extend_from_slice(name);
        }
        lines.push(line);
    }
    // the lines are str in the original, encoded to UTF-8 at the end: a name
    // that isn't UTF-8 can't be
    for l in &lines {
        if std::str::from_utf8(l).is_err() {
            return Err(Fail::Crash(
                "UnicodeEncodeError: 'utf-8' codec can't encode characters: surrogates not allowed".into(),
            ));
        }
    }
    lines.sort();
    let joined = lines.join(&b"\n"[..]);
    Ok((hex(&Sha256::digest(&joined)), lines.len()))
}

pub fn parser() -> Parser {
    Parser { prog: "userland-fingerprint", specs: vec![opt("--repo")] }
}

pub fn main(argv: &[String]) -> R<i32> {
    proc::catch(libc::SIGINT);
    let a = crate::args::parse_or_exit(&parser(), argv);
    let repo = a.get("repo").map(str::to_string).unwrap_or_else(crate::default_repo);
    let tag = format!("localhost/pulsar-userland-fp:{}", proc::pid());
    let mut cid: Option<String> = None;
    let r = body(&repo, &tag, &mut cid);
    if let Some(c) = &cid {
        proc::quiet(&["podman", "rm", "-f", c]);
    }
    proc::quiet(&["podman", "rmi", "-f", &tag]);
    r
}

fn body(repo: &str, tag: &str, cid: &mut Option<String>) -> R<i32> {
    proc::run(
        &["podman", "build", "-q", "--target", "userland", "-t", tag, "-f", &py::path_join(repo, "Containerfile"), repo],
        proc::Sink::Null,
    )?;
    *cid = Some(py::strip(&proc::capture(&["podman", "create", tag, "true"])?).to_string());
    let c = cid.clone().unwrap_or_default();
    // installed paths whose source git ignores: system_files/ maps to /
    let listing = proc::capture(&[
        "git",
        "-C",
        repo,
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--",
        "system_files/",
    ])?;
    let ignored: HashSet<Vec<u8>> = py::splitlines(&listing)
        .into_iter()
        .map(|f| py::from_char(f, "system_files/".len()).as_bytes().to_vec())
        .collect();
    let argv = ["podman", "export", &c];
    let mut cmd = proc::command(&argv);
    cmd.stdout(Stdio::piped());
    crate::flush();
    let mut exp = proc::spawn(&argv, cmd)?;
    let out = exp.stdout.take().expect("piped");
    // the pipe stays open until podman has exited, as the original's does
    let mut held = out;
    let r = fingerprint(&mut held, &ignored);
    let (fp, n) = match r {
        Ok(v) => v,
        Err(e) => {
            let _ = exp.kill();
            let _ = exp.wait();
            return Err(e);
        }
    };
    let code = proc::wait(&mut exp)?;
    drop(held);
    if code != 0 {
        return Err(Fail::Msg("userland-fingerprint: podman export failed".into()));
    }
    let summary = format!("userland-fingerprint: {n} entries ({} ignored build outputs left out)", ignored.len());
    // Python's stdout is line-buffered on a terminal and held until exit
    // otherwise, so on a pipe the summary on stderr comes out first
    // SAFETY: isatty only looks at the descriptor
    if unsafe { libc::isatty(1) } == 1 {
        crate::say_out(&fp);
        crate::say_err(&summary);
    } else {
        crate::say_err(&summary);
        crate::say_out(&fp);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tar::tests::{header, pad};

    /// One line per member as the original writes them (a hard link as ?,
    /// an ignored output left out), sorted and hashed as it hashes them.
    #[test]
    fn fingerprint_lines() {
        let mut t = Vec::new();
        t.extend(header(b"./", b'5', 0, 0o755, b"", b""));
        t.extend(header(b"usr/", b'5', 0, 0o755, b"", b""));
        t.extend(header(b"usr/bin/tool", b'0', 3, 0o755, b"", b""));
        t.extend(pad(b"abc".to_vec()));
        t.extend(header(b"usr/share/x.toml", b'0', 2, 0o644, b"", b""));
        t.extend(pad(b"x\n".to_vec()));
        // executable by its group only: still x, as mode & 0o111 has it
        t.extend(header(b"usr/bin/grp", b'0', 0, 0o610, b"", b""));
        t.extend(header(b"usr/bin/link", b'2', 0, 0o777, b"tool", b""));
        t.extend(header(b"usr/bin/hard", b'1', 0, 0o755, b"usr/bin/tool", b""));
        t.extend(header(b".hidden", b'0', 0, 0o644, b"", b""));
        t.extend(header(b"usr/share/wall.png", b'0', 1, 0o644, b"", b""));
        t.extend(pad(b"p".to_vec()));
        t.extend(vec![0u8; 1024]);
        let ignored: HashSet<Vec<u8>> = [b"usr/share/wall.png".to_vec()].into();
        let (fp, n) = fingerprint(&t[..], &ignored).unwrap();
        // "? usr/bin/hard", "d usr", "f- hidden e3b0...", "f- usr/share/x.toml ...",
        // "fx usr/bin/tool ba78...", "l usr/bin/link -> tool"
        let lines = [
            "? usr/bin/hard".to_string(),
            "d usr".to_string(),
            format!("f- hidden {}", hex(&Sha256::digest(b""))),
            format!("f- usr/share/x.toml {}", hex(&Sha256::digest(b"x\n"))),
            format!("fx usr/bin/grp {}", hex(&Sha256::digest(b""))),
            format!("fx usr/bin/tool {}", hex(&Sha256::digest(b"abc"))),
            "l usr/bin/link -> tool".to_string(),
        ];
        assert_eq!(n, 7);
        assert_eq!(fp, hex(&Sha256::digest(lines.join("\n").as_bytes())));
    }
}
