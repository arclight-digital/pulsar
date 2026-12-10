//! The cases of tests/akmods-cert.bats, against the binary, plus the lines
//! each stream carries and the edges of the placeholder check.
//!
//! The bug these exist for: GNOME Software's Secure Boot prompt enrols
//! /etc/pki/akmods/certs/public_key.der, and on a Pulsar host that file was a
//! key akmods-keygen generated locally, not the one that signed the nvidia
//! module. On 2026-09-10 a BIOS update cleared the MOK list, the prompt
//! appeared, the user went through it exactly as designed, it reported
//! success, and the driver stayed rejected. The decisions pinned here: the
//! real cert lands at that path on a fresh host, a decoy already there is
//! replaced (both halves), a correct file is left alone, and a missing or
//! empty MOK.der is a loud failure that touches nothing.
//!
//! Everything happens in a temp folder; the image build runs these as root,
//! so nothing here leans on a permission being denied.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_akmods-cert");
const PLACEHOLDER: &str = "placeholder: the private key is kept on the signer host, never here.";

struct Env {
    dir: PathBuf,
    mok: PathBuf,
    akmods: PathBuf,
    public_key: PathBuf,
    private_key: PathBuf,
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("akmods-cert-tests.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mok = dir.join("MOK.der");
        let akmods = dir.join("akmods");
        std::fs::write(&mok, "the cert that signed the module\n").unwrap();
        Env {
            public_key: akmods.join("certs/public_key.der"),
            private_key: akmods.join("private/private_key.priv"),
            dir,
            mok,
            akmods,
        }
    }

    fn run(&self) -> Run {
        let out = Command::new(BIN)
            .env("PULSAR_MOK", &self.mok)
            .env("PULSAR_AKMODS_DIR", &self.akmods)
            .output()
            .unwrap();
        Run {
            code: out.status.code().unwrap(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn seed_decoy(&self) {
        std::fs::create_dir_all(self.akmods.join("certs")).unwrap();
        std::fs::create_dir_all(self.akmods.join("private")).unwrap();
        std::fs::write(&self.public_key, "decoy public key from akmods-keygen\n").unwrap();
        std::fs::write(&self.private_key, "decoy private key from akmods-keygen\n").unwrap();
    }

    fn p(&self, p: &Path) -> String {
        p.display().to_string()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().mode() & 0o7777
}

fn inode(p: &Path) -> u64 {
    std::fs::metadata(p).unwrap().ino()
}

fn read(p: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(p).unwrap()).into_owned()
}

#[test]
fn fresh_host_the_real_cert_and_a_placeholder_private_key_land() {
    let e = Env::new("fresh");
    let r = e.run();
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert_eq!(std::fs::read(&e.public_key).unwrap(), std::fs::read(&e.mok).unwrap());
    assert_eq!(mode(&e.public_key), 0o444);
    assert_eq!(read(&e.private_key), format!("{PLACEHOLDER}\n"));
    assert_eq!(mode(&e.private_key), 0o400);
    assert_eq!(r.stdout, format!("akmods-cert: installed {} at {}\n", e.p(&e.mok), e.p(&e.public_key)));
    assert_eq!(r.stderr, "");
    // nothing left at the temporary names
    assert!(!e.akmods.join("certs/public_key.der.tmp").exists());
    assert!(!e.akmods.join("private/private_key.priv.tmp").exists());
}

#[test]
fn a_decoy_pair_is_replaced_both_halves_and_says_so() {
    let e = Env::new("decoy");
    e.seed_decoy();
    let r = e.run();
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert_eq!(std::fs::read(&e.public_key).unwrap(), std::fs::read(&e.mok).unwrap());
    assert!(!read(&e.private_key).contains("decoy"), "decoy key survived");
    assert_eq!(read(&e.private_key), format!("{PLACEHOLDER}\n"));
    assert_eq!(mode(&e.public_key), 0o444);
    assert_eq!(mode(&e.private_key), 0o400);
    assert_eq!(
        r.stdout,
        format!(
            "akmods-cert: replacing {pk}; it is not the cert that signed the nvidia module\n\
             akmods-cert: installed {mok} at {pk}\n\
             akmods-cert: replacing {sk} with the placeholder; nothing on this host signs modules\n",
            pk = e.p(&e.public_key),
            mok = e.p(&e.mok),
            sk = e.p(&e.private_key),
        )
    );
    assert_eq!(r.stderr, "");
}

#[test]
fn a_correct_pair_is_left_untouched_on_the_second_run() {
    let e = Env::new("second");
    assert_eq!(e.run().code, 0);
    let (pub_inode, priv_inode) = (inode(&e.public_key), inode(&e.private_key));
    let r = e.run();
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert_eq!(inode(&e.public_key), pub_inode);
    assert_eq!(inode(&e.private_key), priv_inode);
    assert_eq!(r.stdout, format!("akmods-cert: {} already is {}\n", e.p(&e.public_key), e.p(&e.mok)));
    assert!(!r.stdout.contains("replacing"));
    assert_eq!(r.stderr, "");
}

#[test]
fn only_the_half_that_drifted_is_rewritten() {
    let e = Env::new("drift");
    assert_eq!(e.run().code, 0);
    let pub_inode = inode(&e.public_key);
    // A new file, as akmods-keygen writes one: the port leaves the key 0400,
    // which only root could write into in place.
    std::fs::remove_file(&e.private_key).unwrap();
    std::fs::write(&e.private_key, "decoy private key from akmods-keygen\n").unwrap();
    let r = e.run();
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert_eq!(inode(&e.public_key), pub_inode);
    assert_eq!(read(&e.private_key), format!("{PLACEHOLDER}\n"));
    assert_eq!(mode(&e.private_key), 0o400);
    assert_eq!(
        r.stdout,
        format!(
            "akmods-cert: {} already is {}\n\
             akmods-cert: replacing {} with the placeholder; nothing on this host signs modules\n",
            e.p(&e.public_key),
            e.p(&e.mok),
            e.p(&e.private_key)
        )
    );
}

#[test]
fn a_drifted_public_key_alone_is_rewritten() {
    let e = Env::new("pubdrift");
    assert_eq!(e.run().code, 0);
    let priv_inode = inode(&e.private_key);
    std::fs::remove_file(&e.public_key).unwrap();
    std::fs::write(&e.public_key, "decoy public key from akmods-keygen\n").unwrap();
    let r = e.run();
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert_eq!(std::fs::read(&e.public_key).unwrap(), std::fs::read(&e.mok).unwrap());
    assert_eq!(mode(&e.public_key), 0o444);
    assert_eq!(inode(&e.private_key), priv_inode);
    assert!(!r.stdout.contains(&format!("replacing {}", e.p(&e.private_key))), "{}", r.stdout);
}

fn assert_fails_loudly_and_touches_nothing(e: &Env, r: &Run) {
    assert_eq!(r.code, 1, "{}{}", r.stdout, r.stderr);
    assert_eq!(
        r.stderr,
        format!("akmods-cert: FATAL: {} is missing or empty; nothing to hand GNOME Software\n", e.p(&e.mok))
    );
    assert_eq!(r.stdout, "");
    assert!(read(&e.public_key).contains("decoy"));
    assert!(read(&e.private_key).contains("decoy"));
}

#[test]
fn an_empty_mok_der_fails_loudly_and_touches_nothing() {
    // Copied through, an empty file would replace the decoy with a cert that
    // matches nothing, and the run would report success.
    let e = Env::new("emptymok");
    e.seed_decoy();
    std::fs::write(&e.mok, "").unwrap();
    let r = e.run();
    assert_fails_loudly_and_touches_nothing(&e, &r);
}

#[test]
fn a_missing_mok_der_fails_loudly_and_touches_nothing() {
    let e = Env::new("missingmok");
    e.seed_decoy();
    std::fs::remove_file(&e.mok).unwrap();
    let r = e.run();
    assert_fails_loudly_and_touches_nothing(&e, &r);
}

#[test]
fn a_missing_mok_der_on_a_fresh_host_makes_no_folders() {
    let e = Env::new("missingfresh");
    std::fs::remove_file(&e.mok).unwrap();
    assert_eq!(e.run().code, 1);
    assert!(!e.akmods.exists());
}

#[test]
fn the_placeholder_counts_with_no_trailing_newline_or_several() {
    // `[ "$(cat key)" = "$placeholder" ]`: the command substitution strips
    // every trailing newline, so these are left alone.
    for (name, body) in [("nonl", PLACEHOLDER.to_string()), ("extranl", format!("{PLACEHOLDER}\n\n\n"))] {
        let e = Env::new(name);
        assert_eq!(e.run().code, 0);
        std::fs::remove_file(&e.private_key).unwrap();
        std::fs::write(&e.private_key, &body).unwrap();
        let ino = inode(&e.private_key);
        let r = e.run();
        assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
        assert_eq!(inode(&e.private_key), ino, "{name}: rewritten");
        assert_eq!(read(&e.private_key), body, "{name}");
        assert!(!r.stdout.contains("replacing"), "{name}: {}", r.stdout);
    }
}

#[test]
fn a_placeholder_with_more_after_it_is_replaced() {
    let e = Env::new("longer");
    assert_eq!(e.run().code, 0);
    std::fs::remove_file(&e.private_key).unwrap();
    std::fs::write(&e.private_key, format!("{PLACEHOLDER}\nand a key\n")).unwrap();
    let r = e.run();
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert_eq!(read(&e.private_key), format!("{PLACEHOLDER}\n"));
    assert!(r.stdout.contains(&format!("replacing {}", e.p(&e.private_key))), "{}", r.stdout);
}

#[test]
fn an_empty_private_key_is_replaced_and_said_so() {
    // akmods-keygen's condition is ConditionFileNotEmpty: an empty key would
    // let it generate a decoy pair again.
    let e = Env::new("emptypriv");
    std::fs::create_dir_all(e.akmods.join("private")).unwrap();
    std::fs::write(&e.private_key, "").unwrap();
    let r = e.run();
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert_eq!(read(&e.private_key), format!("{PLACEHOLDER}\n"));
    assert_eq!(mode(&e.private_key), 0o400);
    assert!(r.stdout.contains(&format!("replacing {}", e.p(&e.private_key))), "{}", r.stdout);
}

#[test]
fn stale_temporary_files_are_replaced() {
    let e = Env::new("stale");
    std::fs::create_dir_all(e.akmods.join("certs")).unwrap();
    std::fs::create_dir_all(e.akmods.join("private")).unwrap();
    std::fs::write(e.akmods.join("certs/public_key.der.tmp"), "old").unwrap();
    std::fs::write(e.akmods.join("private/private_key.priv.tmp"), "old and longer than the rest").unwrap();
    let r = e.run();
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert_eq!(std::fs::read(&e.public_key).unwrap(), std::fs::read(&e.mok).unwrap());
    assert_eq!(mode(&e.public_key), 0o444);
    assert_eq!(read(&e.private_key), format!("{PLACEHOLDER}\n"));
    assert_eq!(mode(&e.private_key), 0o400);
    assert!(!e.akmods.join("certs/public_key.der.tmp").exists());
}

#[test]
fn dangling_links_at_both_paths_are_replaced_quietly() {
    // `[ -e ]` follows the link, so neither gets a "replacing" line.
    let e = Env::new("dangling");
    std::fs::create_dir_all(e.akmods.join("certs")).unwrap();
    std::fs::create_dir_all(e.akmods.join("private")).unwrap();
    std::os::unix::fs::symlink(e.dir.join("nowhere"), &e.public_key).unwrap();
    std::os::unix::fs::symlink(e.dir.join("nowhere2"), &e.private_key).unwrap();
    let r = e.run();
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    assert_eq!(r.stdout, format!("akmods-cert: installed {} at {}\n", e.p(&e.mok), e.p(&e.public_key)));
    assert!(!std::fs::symlink_metadata(&e.public_key).unwrap().file_type().is_symlink());
    assert_eq!(read(&e.private_key), format!("{PLACEHOLDER}\n"));
}

#[test]
fn a_file_where_a_folder_goes_fails_with_exit_1() {
    let e = Env::new("certsfile");
    std::fs::create_dir_all(&e.akmods).unwrap();
    std::fs::write(e.akmods.join("certs"), "").unwrap();
    let r = e.run();
    assert_eq!(r.code, 1, "{}{}", r.stdout, r.stderr);
    assert_eq!(r.stdout, "");
    assert!(r.stderr.contains(&e.p(&e.akmods.join("certs"))), "{}", r.stderr);
    // mkdir -p tried the other folder too
    assert!(e.akmods.join("private").is_dir());
}

#[test]
fn an_empty_variable_means_the_default_path() {
    // `${PULSAR_MOK:-/etc/pki/pulsar/MOK.der}`: empty is the default. Whether
    // or not this machine has that file, the run names it; the cert, if any,
    // only lands in the temp folder.
    let e = Env::new("emptyvar");
    let out = Command::new(BIN)
        .env("PULSAR_MOK", "")
        .env("PULSAR_AKMODS_DIR", &e.akmods)
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("/etc/pki/pulsar/MOK.der"), "{text}");
}
