//! The helpers' cases: tests/repo-key.bats and tests/sbom-changelog.bats
//! by their own names, and cases of the same kind for diff-chunk-metadata,
//! rechunk-selftest and sync-branding, which have no bats file. Each runs
//! the binary under the script's name, from a copy in the test's tree, with
//! stand-ins for every command it runs (curl, gpg, rpm, podman, skopeo,
//! magick, fc-scan, rpmdev-vercmp and the sibling script) in a temp PATH
//! folder, beside a folder of links to exactly the harmless tools the
//! stand-ins and the program need (bash, coreutils, tar, sort, join). No jq:
//! the program runs none. Nothing from the host: no podman, no
//! rpm, no network. Each test's files live in a temp folder removed at its
//! end.

use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar-release");

/// `c.output()`, again while the copy of the binary is "text file busy":
/// another test's fork can hold the copy open for writing for an instant
/// (it inherited the fd while this test was copying), and exec(2) refuses a
/// file open for writing with ETXTBSY until that child has exec'd too.
fn output_of(c: &mut Command) -> std::process::Output {
    for _ in 0..200 {
        match c.output() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => std::thread::sleep(std::time::Duration::from_millis(10)),
            r => return r.unwrap(),
        }
    }
    c.output().unwrap()
}

const HARMLESS: &[&str] = &[
    "bash", "cat", "mkdir", "mktemp", "tar", "cut", "grep", "sed", "rm", "cp", "ln", "chmod", "touch", "head", "tail",
    "seq", "date", "sort", "join", "tr", "wc", "dirname", "basename", "env", "ls", "find", "nproc",
    "timeout", "sleep", "printf", "gzip", "sha256sum",
];

/// A stand-in: logs its words (and GNUPGHOME and CHUNK_TIMEOUT, when set) in
/// one line, then does what the test's answer file says.
const STAND: &str = r#"#!/usr/bin/env bash
n="${0##*/}"
l=$( printf '%s' "${n}"; for a in "$@"; do printf ' [%s]' "${a}"; done
  [ -n "${GNUPGHOME:-}" ] && printf ' GNUPGHOME=%s' "$([ -d "${GNUPGHOME}" ] && echo dir || echo none)"
  [ -n "${CHUNK_TIMEOUT+x}" ] && printf ' CHUNK_TIMEOUT=%s' "${CHUNK_TIMEOUT}"; echo .)
printf '%s\n' "${l%.}" >> "${CALLS}"
[ -f "${ANS}/${n}" ] && . "${ANS}/${n}"
exit 0
"#;

struct Sb {
    dir: PathBuf,
    bin: PathBuf,
    only: PathBuf,
    ans: PathBuf,
    tree: PathBuf,
    calls: PathBuf,
    tmp: PathBuf,
    env: Vec<(String, String)>,
}

struct Out {
    status: i32,
    out: String,
    err: String,
}

impl Drop for Sb {
    fn drop(&mut self) {
        // every case: the logging jq on PATH never ran
        let jq = std::fs::read_to_string(&self.calls).unwrap_or_default().lines().any(|l| l == "jq" || l.starts_with("jq "));
        let _ = std::fs::remove_dir_all(&self.dir);
        if !std::thread::panicking() {
            assert!(!jq, "the program ran jq");
        }
    }
}

fn write_exec(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn mode(p: &Path) -> u32 {
    std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777
}

impl Sb {
    fn new(name: &str) -> Sb {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let k = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("pulsar-release-helpers-{name}-{}-{k}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sb = Sb {
            bin: dir.join("bin"),
            only: dir.join("only"),
            ans: dir.join("ans"),
            tree: dir.join("tree"),
            calls: dir.join("calls"),
            tmp: dir.join("tmp"),
            dir,
            env: Vec::new(),
        };
        for d in [&sb.bin, &sb.only, &sb.ans, &sb.tree.join("scripts"), &sb.tmp] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(&sb.calls, "").unwrap();
        for t in HARMLESS {
            for d in ["/usr/bin", "/bin"] {
                let p = Path::new(d).join(t);
                if p.exists() {
                    let _ = symlink(&p, sb.only.join(t));
                    break;
                }
            }
        }
        // the program under test: a copy of the binary where the switch-over
        // puts it, the scripts' names linked to it
        std::fs::copy(BIN, sb.tree.join("scripts/pulsar-release")).unwrap();
        for s in ["repo-key", "sbom-changelog", "diff-chunk-metadata", "rechunk-selftest", "sync-branding"] {
            symlink("pulsar-release", sb.tree.join(format!("scripts/{s}.sh"))).unwrap();
        }
        // a jq that only logs: the program must never run it
        write_exec(&sb.bin.join("jq"), STAND);
        sb
    }

    fn stand(&self, names: &[&str]) {
        for n in names {
            write_exec(&self.bin.join(n), STAND);
        }
    }

    fn ans(&self, name: &str, body: &str) {
        std::fs::write(self.ans.join(name), body).unwrap();
    }

    fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(x, _)| x != k);
        self.env.push((k.into(), v.into()));
    }

    fn path(&self) -> String {
        format!("{}:{}", self.bin.display(), self.only.display())
    }

    fn run(&self, script: &str, args: &[&str]) -> Out {
        self.run_with(Command::new(self.tree.join(format!("scripts/{script}.sh"))), args)
    }

    fn run_with(&self, mut c: Command, args: &[&str]) -> Out {
        c.args(args)
            .env_clear()
            .env("PATH", self.path())
            .env("HOME", self.dir.join("home"))
            .env("TMPDIR", &self.tmp)
            .env("CALLS", &self.calls)
            .env("ANS", &self.ans)
            .env("S", &self.dir)
            .env("LC_ALL", "C")
            .current_dir(&self.dir)
            .stdin(Stdio::null());
        for (k, v) in &self.env {
            c.env(k, v);
        }
        let o = output_of(&mut c);
        Out {
            status: o.status.code().unwrap_or(128),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(&self.calls).unwrap_or_default()
    }

    fn p(&self, rel: &str) -> String {
        self.dir.join(rel).to_string_lossy().into_owned()
    }

    /// The temp folder the program was given, empty again: every temp file
    /// and folder it made went with its EXIT trap.
    fn tmp_is_empty(&self) -> bool {
        std::fs::read_dir(&self.tmp).unwrap().next().is_none()
    }

    /// The harness's own tar (not the program's), for fixtures.
    fn tar(&self, args: &[&str]) {
        let st = Command::new(self.only.join("tar")).args(args).env_clear().status().unwrap();
        assert!(st.success(), "tar {args:?}");
    }
}

// ================================================================ repo-key

const FPR: &str = "0123456789ABCDEF0123456789ABCDEF01234567";

/// gpg --with-colons of one key: a primary key with FPR, and a subkey.
fn colons(fpr: &str) -> String {
    format!(
        "pub:u:255:22:AAAA:1700000000:::u:::scESC:::::ed25519:::0:\nfpr:::::::::{}:\nuid:u::::1700000000::H::right <right@example.test>::::::::::0:\nsub:u:255:18:BBBB:1700000000::::::e:::::cv25519::\nfpr:::::::::FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF:\n",
        fpr.to_lowercase()
    )
}

/// curl fetches file:// URLs (a missing file fails, as curl -f does); gpg
/// lists the key file's own text, which the test wrote as colon lines; rpm
/// records the import.
fn rk() -> Sb {
    let mut sb = Sb::new("rk");
    sb.stand(&["curl", "gpg", "rpm", "sleep"]);
    sb.ans(
        "curl",
        "o=; u=; while [ $# -gt 0 ]; do case \"$1\" in -o) o=$2; shift ;; -*) ;; *) u=$1 ;; esac; shift; done\n\
         f=${u#file://}; [ -f \"$f\" ] || { echo \"curl: (37) Couldn't open file $f\" >&2; exit 37; }\n\
         cat \"$f\" > \"$o\"\n",
    );
    sb.ans("gpg", "[ -n \"${GNUPGHOME:-}\" ] || exit 9\ngrep -q '^pub:' \"${@: -1}\" || exit 2\ncat \"${@: -1}\"\n");
    std::fs::write(sb.dir.join("right.asc"), colons(FPR)).unwrap();
    std::fs::write(sb.dir.join("other.asc"), colons("9999999999999999999999999999999999999999")).unwrap();
    std::fs::write(sb.dir.join("bundle.asc"), format!("{}{}", colons(FPR), colons("9999999999999999999999999999999999999999"))).unwrap();
    let keys = sb.p("rpm-gpg");
    sb.set("REPO_KEY_DIR", &keys);
    sb.set("REPO_KEY_RETRY_S", "0");
    sb
}

fn url(sb: &Sb, f: &str) -> String {
    format!("file://{}", sb.p(f))
}

#[test]
fn the_pinned_key_alone_is_installed_and_imported_and_its_path_printed() {
    let sb = rk();
    let o = sb.run("repo-key", &[&url(&sb, "right.asc"), FPR, "mise"]);
    assert_eq!(o.status, 0, "{}", o.err);
    let dest = sb.p("rpm-gpg/RPM-GPG-KEY-mise");
    assert_eq!(o.out, format!("{dest}\n"));
    assert_eq!(std::fs::read(&dest).unwrap(), std::fs::read(sb.dir.join("right.asc")).unwrap());
    assert_eq!(mode(Path::new(&dest)), 0o644);
    let c = sb.calls();
    assert!(c.contains(&format!("rpm [--import] [{dest}]")), "{c}");
    // gpg read it in a fresh home of its own, gone afterwards
    assert!(c.contains("gpg [--batch] [--show-keys] [--with-colons] [") && c.contains("GNUPGHOME=dir"), "{c}");
    assert!(sb.tmp_is_empty());
}

#[test]
fn a_bundle_with_another_key_beside_the_pinned_one_or_another_key_is_refused_and_nothing_imported() {
    let sb = rk();
    let o = sb.run("repo-key", &[&url(&sb, "bundle.asc"), FPR, "mise"]);
    assert_eq!(o.status, 1);
    assert!(o.err.contains(&format!("is not just {FPR}")), "{}", o.err);
    assert!(o.err.ends_with(&format!("it holds: {FPR}, 9999999999999999999999999999999999999999\n")), "{}", o.err);
    assert_eq!(o.err.lines().count(), 1, "{}", o.err);
    assert_eq!(o.out, "");
    let o = sb.run("repo-key", &[&url(&sb, "other.asc"), FPR, "mise"]);
    assert_eq!(o.status, 1);
    assert!(!sb.calls().contains("rpm "));
    assert!(!Path::new(&sb.p("rpm-gpg/RPM-GPG-KEY-mise")).exists());
}

#[test]
fn a_key_that_cant_be_fetched_is_exit_2_worth_another_try_a_name_is_only_a_name() {
    let sb = rk();
    let o = sb.run("repo-key", &[&url(&sb, "nothing.asc"), FPR, "mise"]);
    assert_eq!(o.status, 2);
    for n in 1..=3 {
        assert!(o.err.contains(&format!("repo-key: attempt {n} to fetch {} failed", url(&sb, "nothing.asc"))));
    }
    assert!(o.err.ends_with(&format!("repo-key: could not fetch the mise key from {}\n", url(&sb, "nothing.asc"))));
    assert_eq!(o.out, "");
    let o = sb.run("repo-key", &[&url(&sb, "right.asc"), FPR, "../x"]);
    assert_eq!((o.status, o.err.as_str()), (1, "repo-key: a name is letters, digits, . _ and -\n"));
}

#[test]
fn repo_key_waits_longer_each_try_and_a_lower_case_fingerprint_is_the_same() {
    let mut sb = rk();
    sb.set("REPO_KEY_RETRY_S", "7");
    let o = sb.run("repo-key", &[&url(&sb, "nothing.asc"), FPR, "mise"]);
    assert_eq!(o.status, 2);
    let calls = sb.calls();
    let sleeps: Vec<&str> = calls.lines().filter(|l| l.starts_with("sleep")).map(|l| l.split(' ').nth(1).unwrap()).collect();
    assert_eq!(sleeps, ["[7]", "[14]"]);
    let o = sb.run("repo-key", &[&url(&sb, "right.asc"), &FPR.to_lowercase(), "mise"]);
    assert_eq!(o.status, 0, "{}", o.err);
}

#[test]
fn repo_key_arguments_and_what_is_not_a_key() {
    let sb = rk();
    for args in [&[&url(&sb, "right.asc"), FPR][..], &[&url(&sb, "right.asc"), FPR, ""], &[&url(&sb, "right.asc"), FPR, "mise", "more"]] {
        let o = sb.run("repo-key", args);
        assert_eq!((o.status, o.out.as_str(), o.err.as_str()), (1, "", "repo-key: usage: repo-key.sh <url> <fingerprint> <name>\n"));
    }
    assert_eq!(sb.calls(), "");
    std::fs::write(sb.dir.join("junk.asc"), "not a key\n").unwrap();
    let o = sb.run("repo-key", &[&url(&sb, "junk.asc"), FPR, "mise"]);
    assert_eq!((o.status, o.err.clone()), (1, format!("repo-key: {} is not an OpenPGP key\n", url(&sb, "junk.asc"))));
    std::fs::write(sb.dir.join("sub.asc"), "pub:u\nsub:u\nfpr:::::::::AB:\n").unwrap();
    let o = sb.run("repo-key", &[&url(&sb, "sub.asc"), FPR, "mise"]);
    assert_eq!(o.status, 1);
    assert!(o.err.ends_with("it holds: no primary key\n"), "{}", o.err);
    assert!(sb.tmp_is_empty());
}

// ========================================================== sbom-changelog

/// rpmdev-vercmp with the real one's exit codes (12 when the second version
/// is newer, 11 when older), comparing only the number after the last dot.
fn sb_new() -> Sb {
    let mut sb = Sb::new("sbom");
    sb.stand(&["rpmdev-vercmp"]);
    sb.ans("rpmdev-vercmp", "a=${1##*.}; b=${2##*.}\n[ \"$a\" = \"$b\" ] && exit 0\n[ \"$a\" -lt \"$b\" ] && exit 12\nexit 11\n");
    sb.set("GENERATED", "2026-11-03T04:00:00Z");
    sb
}

fn sbom(p: &str, pkgs: &[(&str, &str)]) {
    let list: Vec<String> =
        pkgs.iter().map(|(n, v)| format!("{{\"name\": \"{n}\", \"versionInfo\": \"{v}\"}}")).collect();
    std::fs::write(p, format!("{{\"spdxVersion\": \"SPDX-2.3\", \"packages\": [{}]}}", list.join(", "))).unwrap();
}

fn json(s: &str) -> String {
    // the stand-in's output, re-read: one comparable form
    s.split_whitespace().collect::<Vec<_>>().join("")
}

#[test]
fn a_small_diff_added_removed_upgraded_and_downgraded_each_where_it_belongs() {
    let sb = sb_new();
    let (old, new) = (sb.p("old.json"), sb.p("new.json"));
    sbom(&old, &[("bash", "5.3-1.1"), ("gone", "1.0-1.1"), ("up", "2.0-1.1"), ("down", "3.0-1.5")]);
    sbom(&new, &[("bash", "5.3-1.1"), ("new", "0.1-1.1"), ("up", "2.0-1.2"), ("down", "3.0-1.4")]);
    let o = sb.run("sbom-changelog", &[&old, &new]);
    assert_eq!(o.status, 0, "{}", o.err);
    let j = json(&o.out);
    assert!(j.contains(r#""generated":"2026-11-03T04:00:00Z""#), "{j}");
    assert!(j.contains(r#""added":[{"name":"new","version":"0.1-1.1"}]"#), "{j}");
    assert!(j.contains(r#""removed":[{"name":"gone","version":"1.0-1.1"}]"#), "{j}");
    assert!(j.contains(r#""changed":[{"name":"down","from":"3.0-1.5","to":"3.0-1.4","direction":"downgraded"},{"name":"up","from":"2.0-1.1","to":"2.0-1.2","direction":"upgraded"}]"#), "{j}");
    assert!(j.contains(r#""summary":{"added":1,"removed":1,"upgraded":1,"downgraded":1,"changed":0}"#), "{j}");
    assert!(sb.calls().contains("rpmdev-vercmp [3.0-1.5] [3.0-1.4]"));
    assert!(sb.tmp_is_empty());
}

#[test]
fn regression_a_new_fedora_releases_diff_thousands_of_packages_is_not_one_argument() {
    let sb = sb_new();
    let n = 4000;
    let names: Vec<String> = (0..n).map(|i| format!("package-with-a-long-enough-name-{i:04}")).collect();
    let old: Vec<(&str, &str)> = names.iter().map(|s| (s.as_str(), "1.0.0-1.fc44.1")).collect();
    let new: Vec<(&str, &str)> = names.iter().map(|s| (s.as_str(), "1.0.0-1.fc45.2")).collect();
    sbom(&sb.p("old.json"), &old);
    sbom(&sb.p("new.json"), &new);
    let o = sb.run("sbom-changelog", &[&sb.p("old.json"), &sb.p("new.json")]);
    assert_eq!(o.status, 0, "{}", o.err);
    // the diff really is past the per-argument limit, or this proves nothing
    let changed = o.out.split("\"changed\": [").nth(1).unwrap_or("");
    assert!(changed.len() > 131072, "{}", changed.len());
    assert!(json(&o.out).contains(&format!(r#""summary":{{"added":0,"removed":0,"upgraded":{n},"downgraded":0,"changed":0}}"#)));
    assert!(json(&o.out).contains(r#"{"name":"package-with-a-long-enough-name-0000","from":"1.0.0-1.fc44.1","to":"1.0.0-1.fc45.2","direction":"upgraded"}"#));
    // and no command got the diff as an argument
    for l in sb.calls().lines() {
        assert!(l.len() < 131072, "{}", &l[..80]);
    }
}

#[test]
fn sbom_changelog_usage_unreadable_and_no_vercmp() {
    let mut sb = sb_new();
    let o = sb.run("sbom-changelog", &[&sb.p("old.json")]);
    assert_eq!((o.status, o.err.as_str()), (2, "sbom-changelog: usage: sbom-changelog.sh OLD.spdx.json NEW.spdx.json\n"));
    sbom(&sb.p("old.json"), &[("a", "1.1")]);
    let o = sb.run("sbom-changelog", &[&sb.p("old.json"), &sb.p("nope.json")]);
    assert_eq!((o.status, o.err.clone()), (1, format!("sbom-changelog: cannot read SBOM: {}\n", sb.p("nope.json"))));
    // without rpmdev-vercmp a change is reported, as "changed"
    sbom(&sb.p("new.json"), &[("a", "1.2")]);
    std::fs::remove_file(sb.bin.join("rpmdev-vercmp")).unwrap();
    sb.set("FROM_REF", "ghcr.io/x@sha256:1");
    let o = sb.run("sbom-changelog", &[&sb.p("old.json"), &sb.p("new.json")]);
    assert_eq!(o.status, 0);
    assert_eq!(o.err, "warning: rpmdev-vercmp not found; changes reported without direction\n");
    assert_eq!(sb.calls(), "");
    assert!(json(&o.out).contains(r#""direction":"changed""#));
    assert!(json(&o.out).contains(r#""from":{"ref":"ghcr.io/x@sha256:1","digest":""}"#));
    // and no jq is needed: with none on PATH, the same document
    std::fs::remove_file(sb.bin.join("jq")).unwrap();
    let o2 = sb.run("sbom-changelog", &[&sb.p("old.json"), &sb.p("new.json")]);
    assert_eq!((o2.status, o2.out), (0, o.out));
}

#[test]
fn an_sbom_that_would_not_print_as_it_came_is_refused_and_nothing_is_written() {
    let sb = sb_new();
    let g = |f: &str| format!("{}/tests/golden/{f}", env!("CARGO_MANIFEST_DIR"));
    // tests/golden/old.json has versions that are numbers (1.10, 1e2) and
    // an object: rpm-sbom writes strings, so the SBOM is refused
    let o = sb.run("sbom-changelog", &[&g("old.json"), &g("new.json")]);
    assert_eq!(o.status, 5);
    assert!(o.err.starts_with(&format!("sbom-changelog: {}: not an SBOM: ", g("old.json"))) && o.err.lines().count() == 1, "{}", o.err);
    assert!(o.out.is_empty());
    // a name that is not a string
    std::fs::write(sb.p("bad.json"), r#"{"packages":[{"name":7,"versionInfo":"1"}]}"#).unwrap();
    let o = sb.run("sbom-changelog", &[&sb.p("bad.json"), &g("written/w-new.json")]);
    assert_eq!(o.status, 5);
    assert!(o.err.starts_with(&format!("sbom-changelog: {}: not an SBOM: ", sb.p("bad.json"))), "{}", o.err);
    assert!(o.out.is_empty());
    // DEL in a name, which the published files have as \u007f
    std::fs::write(sb.p("del.json"), "{\"packages\":[{\"name\":\"a\\u007f\",\"versionInfo\":\"1\"}]}").unwrap();
    let o = sb.run("sbom-changelog", &[&sb.p("del.json"), &g("written/w-new.json")]);
    assert_eq!((o.status, o.err.clone()), (5, format!("sbom-changelog: {}: the package \"a\\u{{7f}}\" (\"1\") has DEL in it\n", sb.p("del.json"))));
    assert!(o.out.is_empty());
    // a file that is not JSON: status 2
    std::fs::write(sb.p("cut.json"), "{\"packages\":[").unwrap();
    let o = sb.run("sbom-changelog", &[&g("written/w-old.json"), &sb.p("cut.json")]);
    assert_eq!(o.status, 2);
    assert!(o.err.starts_with(&format!("sbom-changelog: {}: not JSON: ", sb.p("cut.json"))) && o.err.lines().count() == 1, "{}", o.err);
    assert!(o.out.is_empty());
    // an empty file is not an SBOM either (a download that was cut short):
    // nothing is diffed against it
    std::fs::write(sb.p("empty.json"), "").unwrap();
    sbom(&sb.p("one.json"), &[("a", "1.1")]);
    let o = sb.run("sbom-changelog", &[&sb.p("empty.json"), &sb.p("one.json")]);
    assert_eq!(o.status, 2);
    assert!(o.err.starts_with(&format!("sbom-changelog: {}: not JSON: ", sb.p("empty.json"))), "{}", o.err);
    assert!(o.out.is_empty());
    assert_eq!(sb.calls(), "");
    assert!(sb.tmp_is_empty());
}

#[test]
fn the_changelog_document_is_byte_for_byte_what_it_was() {
    // tests/golden/written/w-changelog.json: what the program wrote for
    // this pair of SBOMs at a9e8b575, when it still printed JSON itself
    // (keys in order, controls escaped, the rest as UTF-8, two-space indent)
    let mut sb = sb_new();
    let g = |f: &str| format!("{}/tests/golden/written/{f}", env!("CARGO_MANIFEST_DIR"));
    sb.ans("rpmdev-vercmp", "case \"$1\" in 5.9-1) exit 12;; 3.0-1.5) exit 11;; '1:2.0~rc1^git-3') exit 12;; esac\nexit 0\n");
    for (k, v) in [("GENERATED", "G"), ("FROM_REF", "FR"), ("TO_REF", "TR"), ("FROM_DIGEST", "FD"), ("TO_DIGEST", "TD")] {
        sb.set(k, v);
    }
    let o = sb.run("sbom-changelog", &[&g("w-old.json"), &g("w-new.json")]);
    assert_eq!((o.status, o.err.as_str()), (0, ""));
    assert_eq!(o.out, std::fs::read_to_string(g("w-changelog.json")).unwrap());
}

// ===================================================== diff-chunk-metadata

/// One entry of a fixture rootfs.
enum K {
    Dir,
    File,
    Sym(&'static str),
    Hard(&'static str),
}

struct E {
    path: &'static str,
    k: K,
    mode: &'static str,
    uid: u32,
    gid: u32,
}

fn e(path: &'static str, k: K, mode: &'static str, uid: u32, gid: u32) -> E {
    E { path, k, mode, uid, gid }
}

/// The source image's tree: usr, etc, var.
fn base() -> Vec<E> {
    vec![
        e("usr", K::Dir, "755", 0, 0),
        e("usr/bin", K::Dir, "755", 0, 0),
        e("usr/bin/foo", K::File, "755", 0, 0),
        e("usr/bin/su", K::File, "4755", 0, 0),
        e("usr/bin/sg", K::File, "2755", 0, 0),
        e("usr/bin/link", K::Sym("foo"), "777", 0, 0),
        e("usr/bin/hard", K::Hard("usr/bin/foo"), "755", 0, 0),
        e("usr/share", K::Dir, "755", 0, 0),
        e("usr/share/a  b", K::File, "644", 0, 0),
        e("etc", K::Dir, "755", 0, 0),
        e("etc/pki", K::Dir, "755", 0, 0),
        e("etc/pki/key", K::File, "600", 0, 0),
        e("var", K::Dir, "755", 0, 0),
        e("var/log", K::File, "644", 0, 0),
    ]
}

/// A tar of `entries` (each with its mode and owner), names under `prefix`
/// ("" for podman export's, "./" for a layer's), paths optionally moved.
fn tarball(sb: &Sb, out: &str, entries: &[E], prefix: &str, map: &dyn Fn(&str) -> String) {
    let root = sb.dir.join(format!("{out}.d"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let tarf = sb.p(out);
    let _ = std::fs::remove_file(&tarf);
    sb.tar(&["-cf", &tarf, "--files-from", "/dev/null"]);
    for x in entries {
        let p = map(x.path);
        let fp = root.join(&p);
        if let Some(d) = fp.parent() {
            std::fs::create_dir_all(d).unwrap();
        }
        let mut names = vec![format!("{prefix}{p}")];
        // a hardlink goes in with its target, as its target is
        let x = match &x.k {
            K::Hard(t) => entries.iter().find(|y| y.path == *t).unwrap_or(x),
            _ => x,
        };
        let k = &entries.iter().find(|y| map(y.path) == p).unwrap().k;
        match k {
            K::Dir => std::fs::create_dir_all(&fp).unwrap(),
            K::File => std::fs::write(&fp, p.as_bytes()).unwrap(),
            K::Sym(t) => symlink(t, &fp).unwrap(),
            K::Hard(t) => {
                let t = map(t);
                std::fs::hard_link(root.join(&t), &fp).unwrap();
                // tar writes the link as a link only beside its target
                names.insert(0, format!("{prefix}{t}"));
            }
        }
        let (own, grp, m) = (format!("--owner={}", x.uid), format!("--group={}", x.gid), format!("--mode={}", x.mode));
        let mut a = vec!["-rf", &tarf, "--no-recursion", "--numeric-owner", &own, &grp, &m, "-C"];
        let r = root.to_string_lossy().into_owned();
        a.push(&r);
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        a.extend(refs);
        sb.tar(&a);
    }
}

/// ostree's layout: etc at usr/etc.
fn ostree(p: &str) -> String {
    if p == "etc" {
        "usr/etc".into()
    } else if let Some(r) = p.strip_prefix("etc/") {
        format!("usr/etc/{r}")
    } else {
        p.into()
    }
}

/// podman and skopeo answering for a source image and a layout whose
/// layers are the named tarballs, in that order.
fn dc(source: &[E], layers: &[&str]) -> Sb {
    let sb = Sb::new("dc");
    sb.stand(&["podman", "skopeo"]);
    tarball(&sb, "source.tar", source, "", &|p| p.to_string());
    std::fs::create_dir_all(sb.dir.join("layout/blobs/sha256")).unwrap();
    let mut digests = Vec::new();
    for (i, l) in layers.iter().enumerate() {
        let d = format!("{:064x}", i + 1);
        std::fs::rename(sb.dir.join(l), sb.dir.join(format!("layout/blobs/sha256/{d}"))).unwrap();
        digests.push(format!("{{\"digest\": \"sha256:{d}\"}}"));
    }
    std::fs::write(sb.dir.join("manifest.json"), format!("{{\"layers\": [{}]}}", digests.join(", "))).unwrap();
    sb.ans(
        "podman",
        "case \"$1\" in\n  create) [ -n \"${NOCID:-}\" ] || echo cid0123 ;;\n  export) [ -n \"${EXPORT_RC:-}\" ] && exit \"$EXPORT_RC\"; [ -n \"${EXPORT_SLOW:-}\" ] && exec sleep \"$EXPORT_SLOW\"; sleep \"${EXPORT_DELAY:-0}\"; [ -n \"${EXPORT_EMPTY:-}\" ] || cat \"$S/source.tar\" ;;\nesac\n",
    );
    sb.ans("skopeo", "[ -n \"${NOMANIFEST:-}\" ] || cat \"$S/manifest.json\"\n");
    sb
}

fn dcrun(sb: &Sb) -> Out {
    sb.run("diff-chunk-metadata", &["localhost/src:1", &sb.p("layout"), "build"])
}

/// The chunked side: the source's entries at ostree's paths, `edit`ed.
fn layer(sb: &Sb, name: &str, edit: &dyn Fn(&mut Vec<E>)) {
    let mut v = base();
    edit(&mut v);
    tarball(sb, name, &v, "./", &ostree);
}

fn set_mode(v: &mut [E], path: &str, m: &'static str) {
    v.iter_mut().find(|x| x.path == path).unwrap().mode = m;
}

#[test]
fn a_clean_rechunk_passes_and_cleans_up_after_itself() {
    let pre = Sb::new("dc-fixture");
    layer(&pre, "l0", &|_| {});
    let sb = dc(&base(), &[]);
    std::fs::rename(pre.dir.join("l0"), sb.dir.join("layout/blobs/sha256/".to_string() + &format!("{:064x}", 1))).unwrap();
    std::fs::write(sb.dir.join("manifest.json"), format!("{{\"layers\": [{{\"digest\": \"sha256:{:064x}\"}}]}}", 1)).unwrap();
    let o = dcrun(&sb);
    assert_eq!(o.status, 0, "{}{}", o.out, o.err);
    assert!(o.out.contains("] listing the source image (localhost/src:1)\n"), "{}", o.out);
    assert!(o.out.contains("] reading 1 chunked layers on "), "{}", o.out);
    assert!(o.out.contains("compared 1 chunked layers against localhost/src:1\n"));
    assert!(o.out.ends_with("no ownership, setuid/setgid, or world-writable changes across the rechunk\n"));
    assert_eq!(o.err, "");
    let c = sb.calls();
    assert!(c.contains("podman [create] [localhost/src:1] [/bin/true]\n"));
    assert!(c.contains("podman [export] [cid0123]\n"));
    assert!(c.contains(&format!("skopeo [inspect] [--raw] [oci:{}:build]\n", sb.p("layout"))));
    // removed once it is listed, and again by the EXIT trap
    assert_eq!(c.matches("podman [rm] [-f] [cid0123]\n").count(), 2, "{c}");
    assert!(sb.tmp_is_empty());
}

/// A layout of one layer from `edit`, and the run.
fn dc_one(edit: &dyn Fn(&mut Vec<E>)) -> (Sb, Out) {
    let pre = Sb::new("dc-fixture");
    layer(&pre, "l0", edit);
    let sb = dc(&base(), &[]);
    let d = format!("{:064x}", 1);
    std::fs::rename(pre.dir.join("l0"), sb.dir.join(format!("layout/blobs/sha256/{d}"))).unwrap();
    std::fs::write(sb.dir.join("manifest.json"), format!("{{\"layers\": [{{\"digest\": \"sha256:{d}\"}}]}}")).unwrap();
    let o = dcrun(&sb);
    (sb, o)
}

#[test]
fn ownership_setuid_and_world_writability_changes_fail_the_gate() {
    let (_sb, o) = dc_one(&|v| {
        v.iter_mut().find(|x| x.path == "usr/bin/foo").unwrap().uid = 1000;
        set_mode(v, "usr/bin/su", "755");
        set_mode(v, "usr/bin/sg", "755");
        set_mode(v, "etc/pki/key", "606");
    });
    assert_eq!(o.status, 1, "{}{}", o.out, o.err);
    assert!(o.err.contains("ownership or privilege-bit changes across the rechunk:\n"), "{}", o.err);
    assert!(o.err.contains("  usr/bin/foo  -rwxr-xr-x 0:0  ->  -rwxr-xr-x 1000:0\n"), "{}", o.err);
    // a hardlink takes its target's owner, on each side
    assert!(o.err.contains("  usr/bin/hard  -rwxr-xr-x 0:0  ->  -rwxr-xr-x 1000:0\n"), "{}", o.err);
    assert!(o.err.contains("  usr/bin/su  -rwsr-xr-x 0:0  ->  -rwxr-xr-x 0:0\n"), "{}", o.err);
    // a setgid bit lost is as critical as a setuid one
    assert!(o.err.contains("  usr/bin/sg  -rwxr-sr-x 0:0  ->  -rwxr-xr-x 0:0\n"), "{}", o.err);
    // usr/etc/pki/key is compared as etc/pki/key
    assert!(o.err.contains("  etc/pki/key  -rw------- 0:0  ->  -rw----rw- 0:0\n"), "{}", o.err);
    assert!(!o.out.contains("no ownership"));
}

#[test]
fn mode_drift_that_is_not_security_relevant_is_reported_and_passes() {
    let (_sb, o) = dc_one(&|v| {
        set_mode(v, "usr/share/a  b", "664");
        set_mode(v, "usr/bin", "700");
    });
    assert_eq!(o.status, 0, "{}{}", o.out, o.err);
    assert!(o.out.contains(
        "mode drift on 2 path(s), none security-relevant:\n  usr/bin  drwxr-xr-x 0:0  ->  drwx------ 0:0\n  usr/share/a b  -rw-r--r-- 0:0  ->  -rw-rw-r-- 0:0\n"
    ), "{}", o.out);
    assert!(o.out.ends_with("no ownership, setuid/setgid, or world-writable changes across the rechunk\n"));
}

#[test]
fn past_forty_lines_the_rest_is_counted() {
    let (_sb, o) = dc_one(&|v| {
        for i in 0..45 {
            let p: &'static str = Box::leak(format!("usr/share/f{i:02}").into_boxed_str());
            v.push(e(p, K::File, "664", 0, 0));
        }
    });
    // the source has none of them; the chunked side has 45 more paths, which
    // is not a failure
    assert_eq!(o.status, 0, "{}", o.err);
    let mut v = base();
    for i in 0..45 {
        let p: &'static str = Box::leak(format!("usr/share/f{i:02}").into_boxed_str());
        v.push(e(p, K::File, "644", 0, 0));
    }
    let pre = Sb::new("dc-fixture");
    let mut lv = base();
    for i in 0..45 {
        let p: &'static str = Box::leak(format!("usr/share/f{i:02}").into_boxed_str());
        lv.push(e(p, K::File, "664", 0, 0));
    }
    tarball(&pre, "l0", &lv, "./", &ostree);
    let sb = dc(&v, &[]);
    let d = format!("{:064x}", 1);
    std::fs::rename(pre.dir.join("l0"), sb.dir.join(format!("layout/blobs/sha256/{d}"))).unwrap();
    std::fs::write(sb.dir.join("manifest.json"), format!("{{\"layers\": [{{\"digest\": \"sha256:{d}\"}}]}}")).unwrap();
    let o = dcrun(&sb);
    assert_eq!(o.status, 0, "{}", o.err);
    assert!(o.out.contains("mode drift on 45 path(s), none security-relevant:\n"), "{}", o.out);
    assert!(o.out.contains("  usr/share/f39  -rw-r--r-- 0:0  ->  -rw-rw-r-- 0:0\n  ... and 5 more\n"), "{}", o.out);
    assert!(!o.out.contains("usr/share/f40"));
}

#[test]
fn a_path_the_chunked_image_lacks_fails_and_var_is_out_of_scope() {
    let (_sb, o) = dc_one(&|v| {
        v.retain(|x| x.path != "usr/bin/link" && !x.path.starts_with("var"));
    });
    assert_eq!(o.status, 1);
    assert_eq!(o.err, "paths in the source image that the chunked image does not have:\n  usr/bin/link\ndiff-chunk-metadata: the rechunk changed owner or privilege bits on 0 path(s) and lost 1\n");
}

#[test]
fn later_layers_win() {
    let pre = Sb::new("dc-fixture");
    layer(&pre, "l0", &|v| set_mode(v, "usr/bin/foo", "700"));
    tarball(&pre, "l1", &[e("usr/bin/foo", K::File, "755", 0, 0)], "./", &ostree);
    let sb = dc(&base(), &[]);
    let mut ds = Vec::new();
    for (i, l) in ["l0", "l1"].iter().enumerate() {
        let d = format!("{:064x}", i + 1);
        std::fs::rename(pre.dir.join(l), sb.dir.join(format!("layout/blobs/sha256/{d}"))).unwrap();
        ds.push(format!("{{\"digest\": \"sha256:{d}\"}}"));
    }
    std::fs::write(sb.dir.join("manifest.json"), format!("{{\"layers\": [{}]}}", ds.join(","))).unwrap();
    let o = dcrun(&sb);
    // l1 put foo back to 755; only the hardlink, last written by l0, drifts
    assert_eq!(o.status, 0, "{}{}", o.out, o.err);
    assert!(o.out.contains("compared 2 chunked layers"));
    assert!(!o.out.contains("usr/bin/foo  "), "{}", o.out);
}

#[test]
fn a_whiteout_in_a_composed_rootfs_cannot_be_judged() {
    let pre = Sb::new("dc-fixture");
    layer(&pre, "l0", &|v| v.push(e("usr/share/.wh.gone", K::File, "644", 0, 0)));
    let sb = dc(&base(), &[]);
    let d = format!("{:064x}", 1);
    std::fs::rename(pre.dir.join("l0"), sb.dir.join(format!("layout/blobs/sha256/{d}"))).unwrap();
    std::fs::write(sb.dir.join("manifest.json"), format!("{{\"layers\": [{{\"digest\": \"sha256:{d}\"}}]}}")).unwrap();
    let o = dcrun(&sb);
    assert_eq!(o.status, 2);
    assert_eq!(o.err, "  usr/share/.wh.gone\ndiff-chunk-metadata: whiteout entries in a freshly composed rootfs\n");
    assert!(sb.tmp_is_empty());
}

#[test]
fn what_cannot_be_determined_is_exit_2() {
    let mut sb = dc(&base(), &[]);
    let d = format!("{:064x}", 1);
    std::fs::write(sb.dir.join(format!("layout/blobs/sha256/{d}")), "not a tar\n").unwrap();
    std::fs::write(sb.dir.join("manifest.json"), format!("{{\"layers\": [{{\"digest\": \"sha256:{d}\"}}]}}")).unwrap();
    let o = dcrun(&sb);
    assert_eq!((o.status, o.err.as_str()), (2, "diff-chunk-metadata: could not read every chunked layer\n"));

    std::fs::write(sb.dir.join("manifest.json"), "{\"layers\": [{\"digest\": \"sha256:feed\"}]}").unwrap();
    let o = dcrun(&sb);
    assert_eq!((o.status, o.err.as_str()), (2, "diff-chunk-metadata: missing blob for sha256:feed\n"));
    // a digest that is not sha256's names no blob
    std::fs::write(sb.dir.join("manifest.json"), format!("{{\"layers\": [{{\"digest\": \"{d}\"}}]}}")).unwrap();
    let o = dcrun(&sb);
    assert_eq!((o.status, o.err.clone()), (2, format!("diff-chunk-metadata: missing blob for {d}\n")));
    // and a manifest that is not one is not "no layers"
    std::fs::write(sb.dir.join("manifest.json"), "{\"layers\": [{\"size\": 1}]}").unwrap();
    let o = dcrun(&sb);
    assert_eq!(o.status, 2);
    assert!(o.err.starts_with(&format!("diff-chunk-metadata: cannot read the layers in the manifest of oci:{}:build: ", sb.p("layout"))), "{}", o.err);

    std::fs::write(sb.dir.join("manifest.json"), "{\"layers\": []}").unwrap();
    let o = dcrun(&sb);
    assert_eq!((o.status, o.err.as_str()), (2, "diff-chunk-metadata: manifest lists no layers\n"));

    sb.set("NOMANIFEST", "1");
    let o = dcrun(&sb);
    assert_eq!((o.status, o.err.clone()), (2, format!("diff-chunk-metadata: cannot read a manifest from oci:{}:build\n", sb.p("layout"))));

    sb.set("NOCID", "1");
    std::fs::write(&sb.calls, "").unwrap();
    let o = dcrun(&sb);
    assert_eq!((o.status, o.err.as_str()), (2, "diff-chunk-metadata: cannot create a container from localhost/src:1\n"));
    assert!(!sb.calls().contains("[rm]"));
    assert!(sb.tmp_is_empty());
}

#[test]
fn a_source_listing_that_fails_or_is_empty_is_exit_2() {
    let pre = Sb::new("dc-fixture");
    layer(&pre, "l0", &|_| {});
    let mut sb = dc(&base(), &[]);
    let d = format!("{:064x}", 1);
    std::fs::rename(pre.dir.join("l0"), sb.dir.join(format!("layout/blobs/sha256/{d}"))).unwrap();
    std::fs::write(sb.dir.join("manifest.json"), format!("{{\"layers\": [{{\"digest\": \"sha256:{d}\"}}]}}")).unwrap();
    sb.set("EXPORT_RC", "1");
    let o = dcrun(&sb);
    assert_eq!((o.status, o.err.as_str()), (2, "diff-chunk-metadata: listing localhost/src:1 failed\n"));
    sb.env.retain(|(k, _)| k != "EXPORT_RC");
    sb.set("EXPORT_EMPTY", "1");
    let o = dcrun(&sb);
    assert_eq!(o.status, 2);
    assert_eq!(o.err, "diff-chunk-metadata: listing localhost/src:1 failed\n");
    assert!(sb.calls().lines().filter(|l| l.starts_with("podman [rm] [-f] [cid0123]")).count() >= 2, "{}", sb.calls());
}

#[test]
fn diff_chunk_metadata_needs_its_three_arguments() {
    let sb = dc(&base(), &[]);
    let o = sb.run("diff-chunk-metadata", &["a", "b"]);
    assert_eq!(o.status, 1);
    assert_eq!(o.err, "diff-chunk-metadata: usage: diff-chunk-metadata.sh <source-image> <layout-dir> <tag>\n");
    assert_eq!(sb.calls(), "");
}

// ======================================================== rechunk-selftest

/// podman answering the store questions and the three chunk runs, the
/// proof run writing two layers (the second with the marker unless
/// NOMARKER); skopeo counting them; diff-chunk-metadata.sh recording its
/// call.
fn rc() -> Sb {
    let sb = Sb::new("rc");
    // timeout records its words and runs the rest, as the real one would
    sb.stand(&["podman", "skopeo", "timeout"]);
    sb.ans("timeout", "shift; exec \"$@\"\n");
    // the link to the binary goes first: writing through it would write over
    // the program under test
    std::fs::remove_file(sb.tree.join("scripts/diff-chunk-metadata.sh")).unwrap();
    write_exec(&sb.tree.join("scripts/diff-chunk-metadata.sh"), STAND);
    sb.ans(
        "podman",
        r#"case "$1" in
  info) case "$3" in *GraphRoot*) echo "${GRAPHROOT-/var/lib/containers/storage}" ;; *RunRoot*) echo /run/containers/storage ;; *Driver*) echo overlay ;; esac ;;
  build) exit "${BUILD_RC:-0}" ;;
  image) exit "${EXISTS_RC:-0}" ;;
  run) out= prev=; for a in "$@"; do [ "$prev" = --output ] && out=$a; prev=$a; done
       case "$out" in
         *mismatch*) echo "Error: database configuration mismatch" ;;
         *resolve*) echo "${RESOLVE:-Generating commit}" ;;
         *absent*) echo "Trying to pull x" ;;
         *proof*) [ -n "${PROOF_RC:-}" ] && { seq 1 30; exit "$PROOF_RC"; }
                  d=${out#oci:}; d=${d%:build}; mkdir -p "$S/fx/usr/lib"
                  [ -n "${NOMARKER:-}" ] || echo SELFTEST > "$S/fx/usr/lib/pulsar-selftest-unowned"
                  tar -cf "$d/blobs/sha256/b0" -C "$S/fx" . ; echo Committing ;;
       esac ;;
esac
"#,
    );
    sb.ans("skopeo", "echo '{\"Layers\": [\"a\", \"b\"]}'\n");
    sb.ans("diff-chunk-metadata.sh", "exit \"${DIFF_RC:-0}\"\n");
    sb
}

fn rcrun(sb: &Sb, extra: &[&str]) -> Out {
    let w = sb.p("work");
    let mut a = vec!["--work", w.as_str()];
    a.extend(extra);
    sb.run("rechunk-selftest", &a)
}

#[test]
fn a_full_selftest_asks_all_three_questions_then_proves_the_marker() {
    let sb = rc();
    let o = rcrun(&sb, &[]);
    assert_eq!(o.status, 0, "{}{}", o.out, o.err);
    let w = sb.p("work");
    assert!(o.out.starts_with(&format!(
        "store:  /var/lib/containers/storage (overlay) mounted at /var/lib/containers/storage\nwork:   {w} mounted at {w}\n\n==> building the toy image\n\n==> checking whether --from reads local storage\n  ghcr.io/arclight-digital/pulsar-selftest:45: RESOLVED FROM LOCAL STORAGE\n"
    )), "{}", o.out);
    assert!(o.out.contains("  falls back to a registry pull silently (expected; this is why\n"));
    assert!(o.out.contains("  refused with a database configuration mismatch, loudly\n"));
    assert!(o.out.contains("chunked into 2 layers\nmarker present: the chunked output holds the image this script built\n"));
    assert!(o.out.ends_with(&format!("artifacts kept in {w} (rm -rf to reclaim the space)\n")));
    let c = sb.calls();
    // the first two chunk runs under a 120 s limit, in their environment too
    assert!(c.contains(&format!(
        "timeout [120] [podman] [run] [--rm] [--privileged] [-v] [/var/lib/containers/storage:/var/lib/containers/storage] [-v] [{w}:{w}] [-v] [{w}/storage.conf:/etc/containers/storage.conf:ro] [ghcr.io/arclight-digital/pulsar-selftest:45] [rpm-ostree] [compose] [build-chunked-oci] [--bootc] [--format-version] [1] [--max-layers] [200] [--from] [ghcr.io/arclight-digital/pulsar-selftest:45] [--output] [oci:{w}/resolve:build] CHUNK_TIMEOUT=120"
    )), "{c}");
    assert!(c.contains(&format!("podman [build] [--pull=newer] [-f] [{w}/Containerfile.toy] [-t] [ghcr.io/arclight-digital/pulsar-selftest:45] [{w}]")));
    assert!(c.contains(&format!("diff-chunk-metadata.sh [ghcr.io/arclight-digital/pulsar-selftest:45] [{w}/proof] [build]")));
    // the regression run: the store mounted where /mnt/podman resolves to,
    // a link away from the graphroot its database recorded
    assert!(c.contains(&format!(
        "podman [run] [--rm] [--privileged] [-v] [/var/lib/containers/storage:/var/mnt/podman] [-v] [{w}:{w}] [-v] [{w}/mismatch.conf:/etc/containers/storage.conf:ro] [ghcr.io/arclight-digital/pulsar-selftest:45] [rpm-ostree] [compose] [build-chunked-oci] [--bootc] [--format-version] [1] [--from] [ghcr.io/arclight-digital/pulsar-selftest:45] [--output] [oci:{w}/mismatch:build] CHUNK_TIMEOUT=120\n"
    )), "{c}");
    assert_eq!(
        std::fs::read_to_string(format!("{w}/storage.conf")).unwrap(),
        "[storage]\ndriver = \"overlay\"\ngraphroot = \"/var/lib/containers/storage\"\nrunroot = \"/run/containers/storage\"\n"
    );
    assert!(std::fs::read_to_string(format!("{w}/Containerfile.toy")).unwrap().starts_with("FROM quay.io/fedora-ostree-desktops/silverblue:45\nRUN sed -i"));
    assert_eq!(std::fs::read_to_string(format!("{w}/resolve/oci-layout")).unwrap(), r#"{"imageLayoutVersion":"1.0.0"}"#);
}

#[test]
fn quick_stops_after_resolution_and_help_prints_the_header() {
    let sb = rc();
    let o = rcrun(&sb, &["--quick", "--no-build"]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert!(!o.out.contains("building the toy image") && !o.out.contains("chunking for real"));
    let o = sb.run("rechunk-selftest", &["--help"]);
    assert_eq!(o.status, 0);
    assert!(o.out.starts_with("Exercise the full rechunk path against a toy image locally in minutes.\n"));
    assert!(o.out.ends_with("  rechunk-selftest.sh --quick          reference resolution only, no chunk\n"));
    let o = sb.run("rechunk-selftest", &["--bogus"]);
    assert_eq!((o.status, o.err.as_str()), (2, "rechunk-selftest: unknown argument: --bogus\n"));
    let before = sb.calls();
    let o = sb.run("rechunk-selftest", &["--work"]);
    assert_eq!(o.status, 1);
    assert_eq!(o.err, "rechunk-selftest: --work needs a directory\n");
    assert_eq!(sb.calls(), before);
}

#[test]
fn a_registry_fallback_fails_the_selftest() {
    let mut sb = rc();
    sb.set("RESOLVE", "Trying to pull ghcr.io/x");
    let o = rcrun(&sb, &[]);
    assert_eq!(o.status, 1);
    assert!(o.out.contains("  ghcr.io/arclight-digital/pulsar-selftest:45: FELL BACK TO REGISTRY PULL\n"));
    assert_eq!(o.err, format!("rechunk-selftest: reference resolution is not behaving; logs in {}\n", sb.p("work")));
    // and so does a run that says nothing it knows, or a mismatch that pulls
    sb.set("RESOLVE", "something else");
    let o = rcrun(&sb, &["--quick"]);
    assert_eq!(o.status, 1);
    assert!(o.out.contains("  ghcr.io/arclight-digital/pulsar-selftest:45: inconclusive\n      something else\n"), "{}", o.out);
}

#[test]
fn a_proof_without_the_marker_or_a_failed_chunk_fails() {
    let mut sb = rc();
    sb.set("NOMARKER", "1");
    let o = rcrun(&sb, &[]);
    assert_eq!((o.status, o.err.as_str()), (1, "rechunk-selftest: the chunked output does NOT contain this build's marker\n"));
    sb.set("PROOF_RC", "3");
    let o = rcrun(&sb, &[]);
    assert_eq!(o.status, 1);
    let mut want = String::new();
    for i in 11..=30 {
        want.push_str(&format!("{i}\n"));
    }
    want.push_str(&format!("rechunk-selftest: the winning reference failed a full chunk; see {}/proof.log\n", sb.p("work")));
    assert_eq!(o.err, want);
}

#[test]
fn the_metadata_diffs_status_is_the_selftests_and_missing_tools_are_exit_2() {
    let mut sb = rc();
    sb.set("DIFF_RC", "1");
    assert_eq!(rcrun(&sb, &[]).status, 1);
    sb.set("EXISTS_RC", "1");
    let o = rcrun(&sb, &["--no-build"]);
    assert_eq!((o.status, o.err.as_str()), (2, "rechunk-selftest: no toy image; drop --no-build\n"));
    std::fs::remove_file(sb.bin.join("skopeo")).unwrap();
    let o = rcrun(&sb, &[]);
    assert_eq!((o.status, o.err.as_str()), (2, "rechunk-selftest: missing: skopeo\n"));
}

// =========================================================== sync-branding

fn sy() -> Sb {
    let sb = Sb::new("sy");
    let b = sb.tree.join("assets/brand");
    for f in [
        "svg/pulsar-mark-small.svg",
        "svg/pulsar-tile-small.svg",
        "svg/pulsar-lockup-horizontal.svg",
        "svg/pulsar-lockup-horizontal-light.svg",
        "svg/pulsar-mark.svg",
        "svg/pulsar-mark-light.svg",
        "in-os/pulsar-logo-icon.svg",
        "in-os/pulsar-gdm-logo.png",
        "in-os/watermark.png",
    ] {
        std::fs::create_dir_all(b.join(f).parent().unwrap()).unwrap();
        std::fs::write(b.join(f), f).unwrap();
    }
    for (d, faces) in [
        ("Isophase_Sans", &["IsophaseSans-Bold.ttf", "IsophaseSans-Italic.ttf", "IsophaseSans-Regular.ttf"][..]),
        ("Host_Grotesk", &["HostGrotesk-Bold.ttf", "HostGrotesk-Regular.ttf"][..]),
        ("JetBrains_Mono", &["JetBrainsMono-Regular.ttf"][..]),
    ] {
        let st = sb.tree.join(format!("assets/fonts/{d}/static"));
        std::fs::create_dir_all(&st).unwrap();
        for f in faces {
            std::fs::write(st.join(f), f).unwrap();
        }
        std::fs::write(sb.tree.join(format!("assets/fonts/{d}/OFL.txt")), "OFL").unwrap();
    }
    sb.stand(&["magick", "fc-scan"]);
    // the checkout's render-ascii-logo entry, a stand-in here
    write_exec(&sb.tree.join("scripts/render-ascii-logo"), STAND);
    sb.ans(
        "magick",
        "case \"$1\" in\n  -list) echo \"     SVG  SVG  rw+   Scalable Vector Graphics (${RENDERER:-RSVG 2.58.0})\" ;;\n  identify) printf 320x88 ;;\n  *) echo \"$*\" > \"${@: -1}\" ;;\nesac\n",
    );
    sb.ans("fc-scan", "printf '  JetBrains Mono\\n  Isophase Sans\\n  Host Grotesk\\n  Isophase Sans\\n  Host Grotesk\\n'\n");
    sb
}

#[test]
fn sync_branding_derives_every_cut_and_installs_the_supplied_ones() {
    let sb = sy();
    let o = sb.run("sync-branding", &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    let s = sb.tree.join("system_files/usr/share");
    let sd = s.display();
    assert!(o.out.starts_with(&format!(
        "App icon (hicolor)        <- in-os/pulsar-logo-icon (>56px), svg/pulsar-tile-small (<=56px)\n  {sd}/icons/hicolor/scalable/apps/pulsar-logo-icon.svg\n  {sd}/icons/hicolor/512x512/apps/pulsar-logo-icon.png (512px)\n"
    )), "{}", o.out);
    assert!(o.out.contains(&format!("GDM login                 <- in-os/pulsar-gdm-logo.png\n  {sd}/pulsar/pulsar-gdm-logo.png (320x88, as supplied)\n")));
    assert!(o.out.contains(&format!("  {sd}/pixmaps/fedora_whitelogo_med.png (279x80)\n")));
    assert!(o.out.contains(&format!("  {sd}/fonts/pulsar/isophase-sans/ (3 faces + OFL)\n")));
    assert!(o.out.contains(&format!("  {sd}/fonts/pulsar/host-grotesk/ (2 faces + OFL)\n")));
    assert!(o.out.ends_with("family names in use (must match zz0-pulsar.gschema.override):\n  Host Grotesk\n  Isophase Sans\n  JetBrains Mono\n"), "{}", o.out);
    for f in ["pulsar/pulsar-gdm-logo.png", "pulsar/brand/pulsar-mark.svg", "fonts/pulsar/isophase-sans/OFL.txt", "fonts/pulsar/isophase-sans/IsophaseSans-Italic.ttf", "fonts/pulsar/host-grotesk/OFL.txt", "fonts/pulsar/jetbrains-mono/JetBrainsMono-Regular.ttf"] {
        assert_eq!(mode(&s.join(f)), 0o644, "{f}");
    }
    let c = sb.calls();
    // 48px from the small drawing, the rest from the large one, soft unsharp
    let w48 = c.lines().find(|l| l.contains("[48x48]")).unwrap();
    assert!(w48.contains("icon-small.png] [-colorspace] [RGB] [-filter] [Lanczos] [-resize] [48x48] [-colorspace] [sRGB] [-unsharp] [0x0.5+0.30+0.015] [-depth] [8] [-strip]"), "{w48}");
    assert!(c.contains(&format!("render-ascii-logo [{}/assets/brand/svg/pulsar-mark-small.svg] [--rows] [19] [-o] [{sd}/pulsar/logo.ansi]", sb.tree.display())), "{c}");
    assert!(c.contains("[-gravity] [center] [-extent] [279x80]"));
    assert!(sb.tmp_is_empty());
}

#[test]
fn sync_branding_refuses_without_magick_librsvg_or_an_asset() {
    let mut sb = sy();
    sb.set("SHARPEN", "none");
    let o = sb.run("sync-branding", &[]);
    assert_eq!(o.status, 0);
    assert!(!sb.calls().contains("-unsharp"));
    sb.set("RENDERER", "XML 2.9");
    let o = sb.run("sync-branding", &[]);
    assert_eq!(o.status, 1);
    assert_eq!(o.err, "sync-branding: needs an ImageMagick built against librsvg (its own MSVG renderer ignores <filter>, which silently drops the marks' glow)\n");
    std::fs::remove_file(sb.tree.join("assets/brand/in-os/watermark.png")).unwrap();
    sb.env.retain(|(k, _)| k != "RENDERER");
    let o = sb.run("sync-branding", &[]);
    assert_eq!((o.status, o.err.clone()), (1, format!("sync-branding: missing asset: {}/assets/brand/in-os/watermark.png\n", sb.tree.display())));
    std::fs::remove_file(sb.bin.join("magick")).unwrap();
    let o = sb.run("sync-branding", &[]);
    assert_eq!((o.status, o.err.as_str()), (1, "sync-branding: needs ImageMagick 7 (magick)\n"));
}

// ================================================================== entry

#[test]
fn the_helpers_answer_to_their_subcommands_too() {
    let sb = rk();
    let mut c = Command::new(sb.tree.join("scripts/pulsar-release"));
    c.arg("repo-key");
    let o = sb.run_with(c, &[&url(&sb, "right.asc"), FPR, "mise"]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert_eq!(o.out, format!("{}\n", sb.p("rpm-gpg/RPM-GPG-KEY-mise")));
}

// ================================================= signals and the EXIT trap

/// The program started under a script's name, its standard output and
/// error piped back, `prep` applied to the command first.
fn spawn_prep(sb: &Sb, script: &str, args: &[&str], prep: &dyn Fn(&mut Command)) -> std::process::Child {
    let mut c = Command::new(sb.tree.join(format!("scripts/{script}.sh")));
    c.args(args)
        .env_clear()
        .env("PATH", sb.path())
        .env("HOME", sb.dir.join("home"))
        .env("TMPDIR", &sb.tmp)
        .env("CALLS", &sb.calls)
        .env("ANS", &sb.ans)
        .env("S", &sb.dir)
        .env("LC_ALL", "C")
        .current_dir(&sb.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in &sb.env {
        c.env(k, v);
    }
    // the signals these tests send start at their defaults, whatever this
    // test run was started with (a job in the background has SIGINT
    // ignored, nohup SIGHUP), so a run ignoring them is the test's choice
    // SAFETY: signal(2) between fork and exec.
    unsafe {
        c.pre_exec(|| {
            for s in [libc::SIGHUP, libc::SIGINT, libc::SIGPIPE, libc::SIGALRM, libc::SIGTERM, libc::SIGUSR1, libc::SIGUSR2, libc::SIGVTALRM] {
                libc::signal(s, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    prep(&mut c);
    for _ in 0..200 {
        match c.spawn() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => std::thread::sleep(std::time::Duration::from_millis(10)),
            r => return r.unwrap(),
        }
    }
    c.spawn().unwrap()
}

/// Read the child's standard output up to a line holding `want` (what it
/// read so far, for a failure message).
fn read_until(child: &mut std::process::Child, want: &str) -> String {
    use std::io::BufRead;
    let out = child.stdout.as_mut().unwrap();
    let mut r = std::io::BufReader::new(out);
    let mut seen = String::new();
    loop {
        let mut l = String::new();
        if r.read_line(&mut l).unwrap() == 0 {
            panic!("no {want:?} in {seen:?}");
        }
        seen.push_str(&l);
        if l.contains(want) {
            return seen;
        }
    }
}

/// Wait until the stand-ins' log has a line starting `prefix`.
fn wait_for_call(sb: &Sb, prefix: &str) {
    for _ in 0..1000 {
        if sb.calls().lines().any(|l| l.starts_with(prefix)) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("no {prefix} call in {}", sb.calls());
}

/// The rest of its output, and how it ended: (exit code, signal).
fn finish(mut child: std::process::Child) -> (Option<i32>, Option<i32>, String, String) {
    use std::io::Read;
    use std::os::unix::process::ExitStatusExt;
    let mut out = String::new();
    let mut err = String::new();
    if let Some(mut o) = child.stdout.take() {
        let _ = o.read_to_string(&mut out);
    }
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut err);
    }
    let st = child.wait().unwrap();
    (st.code(), st.signal(), out, err)
}

/// A layout of one clean layer for the base source, not run yet.
fn dc_clean() -> Sb {
    let pre = Sb::new("dc-fixture");
    layer(&pre, "l0", &|_| {});
    let sb = dc(&base(), &[]);
    let d = format!("{:064x}", 1);
    std::fs::rename(pre.dir.join("l0"), sb.dir.join(format!("layout/blobs/sha256/{d}"))).unwrap();
    std::fs::write(sb.dir.join("manifest.json"), format!("{{\"layers\": [{{\"digest\": \"sha256:{d}\"}}]}}")).unwrap();
    sb
}

fn dc_args(sb: &Sb) -> [String; 3] {
    ["localhost/src:1".into(), sb.p("layout"), "build".into()]
}

#[test]
fn every_signal_bash_traps_runs_the_cleanup_and_then_ends_the_run_by_it() {
    // bash runs `trap cleanup EXIT` on HUP INT PIPE ALRM TERM USR1 USR2 and
    // VTALRM, then dies of the signal: TERM and HUP while the source listing
    // runs end it as the script ends, not with "listing ... failed" and 2
    for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGUSR1, libc::SIGALRM, libc::SIGUSR2, libc::SIGVTALRM] {
        let mut sb = dc_clean();
        // the listing waits until the cleanup stops it
        sb.set("EXPORT_SLOW", "600");
        let a = dc_args(&sb);
        let mut child = spawn_prep(&sb, "diff-chunk-metadata", &[&a[0], &a[1], &a[2]], &|_| {});
        // the layers read, the run now waits for the source listing
        read_until(&mut child, "] read 1 chunked layers");
        wait_for_call(&sb, "podman [export]");
        // SAFETY: a signal to the child this test started.
        unsafe { libc::kill(child.id() as i32, sig) };
        let (code, signal, _, err) = finish(child);
        assert_eq!((code, signal), (None, Some(sig)), "signal {sig}: {err}");
        assert_eq!(err, "", "signal {sig}");
        assert!(sb.calls().contains("podman [rm] [-f] [cid0123]\n"), "signal {sig}: {}", sb.calls());
        assert!(sb.tmp_is_empty(), "signal {sig}: the work folder is left");
    }
}

#[test]
fn a_closed_standard_output_is_sigpipe_after_the_cleanup() {
    // `diff-chunk-metadata.sh ... | head -1` with head gone: bash's printf
    // gets SIGPIPE, the trap removes the container and the folder, and the
    // run ends of SIGPIPE (141)
    let sb = dc_clean();
    let a = dc_args(&sb);
    let mut child = spawn_prep(&sb, "diff-chunk-metadata", &[&a[0], &a[1], &a[2]], &|_| {});
    drop(child.stdout.take());
    let (code, signal, _, err) = finish(child);
    assert_eq!((code, signal), (None, Some(libc::SIGPIPE)), "{err}");
    assert!(sb.calls().contains("podman [rm] [-f] [cid0123]\n"), "{}", sb.calls());
    assert!(sb.tmp_is_empty());
}

#[test]
fn a_signal_ignored_at_start_stays_ignored() {
    // under nohup (HUP ignored) or with USR1 ignored, bash can't trap them
    // and runs to the end; so do the commands it runs. SIGPIPE ignored at
    // the start (systemd's default for a service) stays ignored for them
    // too, though Rust's spawn resets it to the default.
    let mut sb = dc_clean();
    sb.set("EXPORT_DELAY", "1");
    sb.ans("skopeo", "grep '^SigIgn' /proc/self/status >> \"$CALLS\"; cat \"$S/manifest.json\"\n");
    let a = dc_args(&sb);
    let ignore = |c: &mut Command| {
        // SAFETY: signal(2) between fork and exec.
        unsafe {
            c.pre_exec(|| {
                libc::signal(libc::SIGHUP, libc::SIG_IGN);
                libc::signal(libc::SIGUSR1, libc::SIG_IGN);
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                Ok(())
            });
        }
    };
    let mut child = spawn_prep(&sb, "diff-chunk-metadata", &[&a[0], &a[1], &a[2]], &ignore);
    read_until(&mut child, "] listing the source image (localhost/src:1)");
    unsafe {
        libc::kill(child.id() as i32, libc::SIGHUP);
        libc::kill(child.id() as i32, libc::SIGUSR1);
    }
    let (code, signal, out, err) = finish(child);
    assert_eq!((code, signal), (Some(0), None), "{err}");
    assert!(out.ends_with("no ownership, setuid/setgid, or world-writable changes across the rechunk\n"), "{out}");
    // the commands it ran have all three ignored too (SigIgn bits 1, 10, 13)
    let ign = sb.calls().lines().find(|l| l.starts_with("SigIgn")).map(|l| u64::from_str_radix(l.split_whitespace().nth(1).unwrap(), 16).unwrap()).unwrap();
    let want: u64 = [libc::SIGHUP, libc::SIGUSR1, libc::SIGPIPE].iter().map(|s| 1u64 << (s - 1)).sum();
    assert_eq!(ign & want, want, "{ign:x}");
    assert!(sb.tmp_is_empty());
}

#[test]
fn an_early_exit_never_races_the_source_listing() {
    // skopeo failing at once, while the listing thread may only be starting
    let mut sb = dc_clean();
    sb.set("NOMANIFEST", "1");
    for i in 0..40 {
        let o = dcrun(&sb);
        assert_eq!((o.status, o.err.clone()), (2, format!("diff-chunk-metadata: cannot read a manifest from oci:{}:build\n", sb.p("layout"))), "run {i}");
        // the container it made is removed, whatever the listing was doing
        assert_eq!(sb.calls().lines().filter(|l| l.starts_with("podman [rm] [-f] [cid0123]")).count(), i + 1, "run {i}");
        assert!(sb.tmp_is_empty(), "run {i}");
    }
}

#[test]
fn diff_chunk_metadata_says_how_long_each_phase_took() {
    let mut sb = dc_clean();
    sb.set("EXPORT_DELAY", "2");
    let o = dcrun(&sb);
    assert_eq!(o.status, 0, "{}", o.err);
    let phases: Vec<&str> = o.out.lines().filter(|l| l.starts_with("  [")).collect();
    assert_eq!(phases.len(), 4, "{}", o.out);
    assert!(phases[0].starts_with("  [   0s] listing the source image (localhost/src:1)"), "{}", o.out);
    // the listing took the two seconds the export took
    let took: u64 = phases[3].strip_prefix("  [").and_then(|l| l.strip_suffix("s] source image listed")).unwrap().trim().parse().unwrap();
    assert!((2..10).contains(&took), "{}", o.out);
}

/// sbom-changelog over one upgraded package, rpmdev-vercmp taking its time.
fn sb_slow() -> Sb {
    let mut sb = sb_new();
    sb.ans("rpmdev-vercmp", "sleep \"${VERCMP_SLEEP:-0}\"\nexit 12\n");
    sb.set("VERCMP_SLEEP", "2");
    sbom(&sb.p("old.json"), &[("up", "2.0-1.1")]);
    sbom(&sb.p("new.json"), &[("up", "2.0-1.2")]);
    sb
}

#[test]
fn sigint_to_the_program_alone_ends_it_and_no_changelog_is_printed() {
    // kill -INT <pid> while rpmdev-vercmp runs: the run ends by the signal,
    // with nothing on standard output for a caller to take for a changelog
    let sb = sb_slow();
    let (old, new) = (sb.p("old.json"), sb.p("new.json"));
    let child = spawn_prep(&sb, "sbom-changelog", &[&old, &new], &|_| {});
    wait_for_call(&sb, "rpmdev-vercmp");
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    let (code, signal, out, err) = finish(child);
    assert_eq!((code, signal), (None, Some(libc::SIGINT)), "{err}");
    assert_eq!(out, "");
    assert!(sb.tmp_is_empty());
}

#[test]
fn sigint_to_the_whole_group_ends_the_run_after_the_trap() {
    // Ctrl-C: the command dies of SIGINT too, and so does bash, after its
    // EXIT trap has removed the work folder
    let sb = sb_slow();
    let (old, new) = (sb.p("old.json"), sb.p("new.json"));
    let child = spawn_prep(&sb, "sbom-changelog", &[&old, &new], &|c| {
        c.process_group(0);
    });
    wait_for_call(&sb, "rpmdev-vercmp");
    // SAFETY: the group this test made for the child.
    unsafe { libc::kill(-(child.id() as i32), libc::SIGINT) };
    let (code, signal, _, err) = finish(child);
    assert_eq!((code, signal), (None, Some(libc::SIGINT)), "{err}");
    assert!(sb.tmp_is_empty());
}

#[test]
fn sbom_changelog_usr1_runs_its_trap() {
    let sb = sb_slow();
    let (old, new) = (sb.p("old.json"), sb.p("new.json"));
    let child = spawn_prep(&sb, "sbom-changelog", &[&old, &new], &|_| {});
    wait_for_call(&sb, "rpmdev-vercmp");
    unsafe { libc::kill(child.id() as i32, libc::SIGUSR1) };
    let (code, signal, _, err) = finish(child);
    assert_eq!((code, signal), (None, Some(libc::SIGUSR1)), "{err}");
    assert!(sb.tmp_is_empty(), "the work folder is left");
}

#[test]
fn sbom_changelog_stamps_the_time_it_was_made() {
    let mut sb = sb_new();
    sb.env.retain(|(k, _)| k != "GENERATED");
    sbom(&sb.p("old.json"), &[("a", "1-1")]);
    sbom(&sb.p("new.json"), &[("a", "1-1")]);
    let before = chrono::Utc::now().timestamp();
    let o = sb.run("sbom-changelog", &[&sb.p("old.json"), &sb.p("new.json")]);
    let after = chrono::Utc::now().timestamp();
    assert_eq!(o.status, 0, "{}", o.err);
    let doc: serde_json::Value = serde_json::from_str(&o.out).unwrap();
    let stamp = doc["generated"].as_str().unwrap();
    assert!(stamp.len() == 20 && stamp.ends_with('Z'), "{stamp}");
    let t = chrono::DateTime::parse_from_rfc3339(stamp).unwrap().timestamp();
    assert!((before..=after).contains(&t), "{stamp}");
}

#[test]
fn repo_key_with_its_reader_gone_is_sigpipe_after_the_trap() {
    // `repo-key.sh ... | true`: printf meets a closed pipe, the trap removes
    // the key copy and GNUPGHOME, and the run ends of SIGPIPE
    let sb = rk();
    let mut child = spawn_prep(&sb, "repo-key", &[&url(&sb, "right.asc"), FPR, "mise"], &|_| {});
    drop(child.stdout.take());
    let (code, signal, _, err) = finish(child);
    assert_eq!((code, signal), (None, Some(libc::SIGPIPE)), "{err}");
    assert!(sb.tmp_is_empty());
}

#[test]
fn repo_key_says_so_when_the_path_cannot_be_written_and_leaves_nothing() {
    let sb = rk();
    let full = std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
    let mut c = Command::new(sb.tree.join("scripts/repo-key.sh"));
    c.stdout(full);
    let o = sb.run_with(c, &[&url(&sb, "right.asc"), FPR, "mise"]);
    assert_eq!(o.status, 1);
    assert!(o.err.starts_with("repo-key: cannot write to standard output: "), "{}", o.err);
    assert!(sb.tmp_is_empty());
}

#[test]
fn a_retry_delay_that_is_not_a_number_of_seconds_is_exit_2_before_anything_is_fetched() {
    let mut sb = rk();
    for bad in ["x", "1.5", "-3", "2+1"] {
        sb.set("REPO_KEY_RETRY_S", bad);
        let o = sb.run("repo-key", &[&url(&sb, "right.asc"), FPR, "mise"]);
        assert_eq!((o.status, o.out.as_str()), (2, ""), "{bad}");
        assert_eq!(o.err, format!("repo-key: REPO_KEY_RETRY_S={bad} is not a number of seconds\n"));
    }
    assert_eq!(sb.calls(), "");
    assert!(sb.tmp_is_empty());
    // a leading zero is still decimal
    sb.set("REPO_KEY_RETRY_S", "08");
    let o = sb.run("repo-key", &[&url(&sb, "nothing.asc"), FPR, "mise"]);
    assert_eq!(o.status, 2, "{}", o.err);
    let calls = sb.calls();
    let sleeps: Vec<&str> = calls.lines().filter(|l| l.starts_with("sleep")).map(|l| l.split(' ').nth(1).unwrap()).collect();
    assert_eq!(sleeps, ["[8]", "[16]"]);
    assert!(sb.tmp_is_empty());
}

#[test]
fn sync_branding_stops_at_a_file_in_a_folders_place_and_leaves_no_temp_folder() {
    let sb = sy();
    let s = sb.tree.join("system_files/usr/share");
    std::fs::create_dir_all(&s).unwrap();
    std::fs::write(s.join("pulsar"), "a file").unwrap();
    let o = sb.run("sync-branding", &[]);
    assert_eq!(o.status, 1);
    assert!(o.err.starts_with(&format!("sync-branding: cannot make the folder {}/pulsar/brand: ", s.display())), "{}", o.err);
    assert_eq!(o.err.lines().count(), 1, "{}", o.err);
    assert!(sb.tmp_is_empty());
    // a font folder with no cut in it is refused by name
    let sb = sy();
    let cuts = sb.tree.join("assets/fonts/JetBrains_Mono/static");
    std::fs::remove_file(cuts.join("JetBrainsMono-Regular.ttf")).unwrap();
    let o = sb.run("sync-branding", &[]);
    assert_eq!((o.status, o.err.clone()), (1, format!("sync-branding: no .ttf in {}\n", cuts.display())));
    assert!(sb.tmp_is_empty());
}

#[test]
fn a_file_that_cannot_be_written_is_exit_2_by_name() {
    // could not determine: nothing is concluded from a run whose log, or
    // whose configuration, was never written
    for (f, more) in [("storage.conf", 0), ("Containerfile.toy", 0), ("resolve.log", 0), ("absent.log", 1), ("mismatch.conf", 2), ("mismatch.log", 2)] {
        let sb = rc();
        let w = sb.p("work");
        std::fs::create_dir_all(format!("{w}/{f}")).unwrap();
        let o = rcrun(&sb, &[]);
        assert_eq!(o.status, 2, "{f}");
        assert!(o.err.starts_with(&format!("rechunk-selftest: cannot write {w}/{f}: ")) && o.err.lines().count() == 1, "{f}: {}", o.err);
        assert_eq!(sb.calls().lines().filter(|l| l.starts_with("podman [run]")).count(), more, "{f}: {}", sb.calls());
    }
}

