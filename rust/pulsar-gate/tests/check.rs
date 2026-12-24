//! check (check.sh), as far as it gets before it asks git anything, and its
//! list of the test programs. There is no git on the PATH here.
//!
//! What it runs in which order, what it prints and how a failure ends it
//! needs the files a checkout tracks, so those cases are in
//! rust/pulsar-tests/tests/gate-steps.rs, on checkouts the real git made.

mod common;
use common::T;

#[test]
fn rust_tests_is_every_test_of_the_crate() {
    // one program per tests/<name>.rs of rust/pulsar-tests, each listed
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../pulsar-tests/tests");
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().to_str().and_then(|n| n.strip_suffix(".rs")).map(String::from))
        .collect();
    files.sort();
    assert_eq!(files, pulsar_gate::check::RUST_TESTS);
}

#[test]
fn a_missing_tool_is_status_2() {
    // each tool it asks for is there but jq: the stand-ins write down a
    // call, and none is made
    let t = T::new("ck-missing");
    for tool in ["shellcheck", "xmllint", "python3"] {
        t.stub(tool, "#!/bin/sh\necho \"$0 $*\" >> \"$T/calls\"\n");
    }
    std::fs::create_dir_all(t.p("repo")).unwrap();
    let repo = t.s("repo");
    let (rc, out, err) = t.run(&["check"], "repo", &[("PULSAR_GATE_REPO", repo.as_str())]);
    assert_eq!((rc, out.as_str(), err.as_str()), (2, "", "missing: jq\n"));
    assert!(!t.p("calls").exists(), "{}", t.read("calls"));
    // missing shellcheck with no podman to fall back to is still status 2
    t.stub("jq", "#!/bin/sh\necho \"$0 $*\" >> \"$T/calls\"\n");
    std::fs::remove_file(t.p("bin/shellcheck")).unwrap();
    let (rc, out, err) = t.run(&["check"], "repo", &[("PULSAR_GATE_REPO", repo.as_str())]);
    assert_eq!((rc, out.as_str(), err.as_str()), (2, "", "missing: shellcheck\n"));
    assert!(!t.p("calls").exists(), "{}", t.read("calls"));
    // with shellcheck back too it goes on, to the git this PATH has none of
    t.stub("shellcheck", "#!/bin/sh\necho \"$0 $*\" >> \"$T/calls\"\n");
    let (rc, out, err) = t.run(&["check"], "repo", &[("PULSAR_GATE_REPO", repo.as_str())]);
    assert_eq!((rc, out.as_str()), (1, "\n==> shellcheck\n"), "{err}");
    assert!(err.starts_with("check: git: "), "{err}");
    assert!(!t.p("calls").exists(), "{}", t.read("calls"));
}

#[test]
fn the_floors_are_no_shell_script_and_no_python_file() {
    // floors that say "no checkout": the scripts/ entries are links and the
    // test-side shell and Python are Rust (2026-12-04); scripts/launch and
    // the theme gate's sample.py stay
    assert_eq!((pulsar_gate::check::SHELL_FLOOR, pulsar_gate::check::PY_FLOOR), (0, 0));
}

#[test]
fn target_root_shares_main_target_for_worktrees_and_falls_back_otherwise() {
    let t = T::new("ck-target-root");
    let main = t.p("main");
    std::fs::create_dir_all(main.join(".git/worktrees/w1")).unwrap();
    std::fs::create_dir_all(main.join("rust")).unwrap();
    std::fs::write(main.join("rust/Cargo.toml"), "[workspace]\n").unwrap();
    std::fs::write(main.join(".git/worktrees/w1/commondir"), "../..\n").unwrap();

    // Main checkout uses its own rust/target.
    assert_eq!(pulsar_gate::target_root(&main), main.join("rust/target"));

    // Worktree with absolute gitdir resolves to main/rust/target.
    let wt1 = t.p("wt1");
    std::fs::create_dir_all(&wt1).unwrap();
    std::fs::write(wt1.join(".git"), format!("gitdir: {}\n", main.join(".git/worktrees/w1").display())).unwrap();
    assert_eq!(pulsar_gate::target_root(&wt1), std::fs::canonicalize(&main).unwrap().join("rust/target"));

    // Worktree with relative gitdir resolves too.
    let wt2 = main.join(".worktrees/w2");
    std::fs::create_dir_all(&wt2).unwrap();
    std::fs::create_dir_all(main.join(".git/worktrees/w2")).unwrap();
    std::fs::write(main.join(".git/worktrees/w2/commondir"), "../..\n").unwrap();
    std::fs::write(wt2.join(".git"), "gitdir: ../../.git/worktrees/w2\n").unwrap();
    assert_eq!(pulsar_gate::target_root(&wt2), std::fs::canonicalize(&main).unwrap().join("rust/target"));

    // Non-git directory falls back cleanly to <dir>/rust/target.
    let plain = t.p("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert_eq!(pulsar_gate::target_root(&plain), plain.join("rust/target"));
}

#[test]
fn prune_target_caches_trims_excess_crate_hashes_old_sessions_and_enforces_size_cap() {
    use std::time::{Duration, SystemTime};
    let t = T::new("ck-prune");
    let root = t.p("target");

    let write_sized = |rel: &str, bytes: usize| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![b'x'; bytes]).unwrap();
        p
    };

    // Four hash dirs for pulsar-agents in check-cargo/debug/build/pulsar-agents/<hash>/out/bin
    let h1 = write_sized("check-cargo/debug/build/pulsar-agents/aaaa1111/out/bin", 1024);
    let h2 = write_sized("check-cargo/debug/build/pulsar-agents/bbbb2222/out/bin", 1024);
    let h3 = write_sized("check-cargo/debug/build/pulsar-agents/cccc3333/out/bin", 1024);
    let h4 = write_sized("check-cargo/debug/build/pulsar-agents/dddd4444/out/bin", 1024);
    // Unchanged dependency crate with a single hash dir stays warm across age sweeps.
    let dep = write_sized("check-cargo/debug/build/libc/eeee5555/out/lib", 512);
    // Incremental sessions: three sessions under one crate.
    let s1 = write_sized("check-cargo/debug/incremental/pkg-1/s-old1/work", 256);
    let s2 = write_sized("check-cargo/debug/incremental/pkg-1/s-mid2/work", 256);
    let s3 = write_sized("check-cargo/debug/incremental/pkg-1/s-new3/work", 256);
    // User's manual debug build must never be touched by check cache pruning.
    let manual = write_sized("debug/build/manual/1111/out/bin", 4096);

    // Space out mtimes cleanly using libc::utimensat via File::set_modified (Rust 1.75+).
    let now = SystemTime::now();
    let set_age = |p: &std::path::Path, secs: u64| {
        let mt = now - Duration::from_secs(secs);
        let f = std::fs::File::options().write(true).open(p).unwrap();
        f.set_modified(mt).unwrap();
    };
    set_age(&h1, 10 * 86400); // oldest (10d)
    set_age(&h2, 3 * 86400);  // 3d
    set_age(&h3, 2 * 3600);   // 2h (kept: #2 newest)
    set_age(&h4, 60);         // 1m (kept: #1 newest + within recent grace)
    set_age(&dep, 30 * 86400); // 30d single hash -> kept warm when under cap
    set_age(&s1, 3 * 3600);
    set_age(&s2, 2 * 3600);
    set_age(&s3, 60);
    set_age(&manual, 30 * 86400);

    // Also set parent hash dirs' mtimes older so shallow_newest_mtime reflects the file mtime.
    for (f, secs) in [(&h1, 10 * 86400), (&h2, 3 * 86400), (&h3, 2 * 3600), (&dep, 30 * 86400), (&s1, 3 * 3600), (&s2, 2 * 3600)] {
        let mut dir = f.parent().unwrap();
        for _ in 0..2 {
            let mt = now - Duration::from_secs(secs);
            if let Ok(fh) = std::fs::File::open(dir) {
                let _ = fh.set_modified(mt);
            }
            if let Some(p) = dir.parent() {
                dir = p;
            }
        }
    }

    // Pass 1: age + keep_per_crate=2 with generous cap.
    pulsar_gate::check::prune_target_caches_with(
        &root,
        now,
        Duration::from_secs(7 * 86400),
        Duration::from_secs(600),
        2,
        Some(1024 * 1024),
    );
    assert!(!h1.parent().unwrap().parent().unwrap().exists(), "oldest excess hash should be pruned");
    assert!(!h2.parent().unwrap().parent().unwrap().exists(), "3rd newest hash should be pruned");
    assert!(h3.exists(), "2nd newest hash within max_age should be kept");
    assert!(h4.exists(), "newest hash should be kept");
    assert!(dep.exists(), "single hash of unchanged dependency stays warm under cap");
    assert!(!s1.parent().unwrap().exists(), "3rd oldest incremental session should be pruned");
    assert!(s2.exists() && s3.exists(), "2 newest incremental sessions should be kept");
    assert!(manual.exists(), "manual rust/target/debug must never be touched");

    // Pass 2: tight size cap (1500 bytes) drops incremental and evicts oldest hashes until under cap.
    pulsar_gate::check::prune_target_caches_with(
        &root,
        now,
        Duration::from_secs(7 * 86400),
        Duration::from_secs(600),
        2,
        Some(1500),
    );
    assert!(!root.join("check-cargo/debug/incremental").exists(), "over-cap should drop check incremental");
    assert!(!dep.exists(), "over-cap should evict oldest hash dir first");
    assert!(h4.exists(), "recent grace protects just-built hash while under cap");
    assert!(manual.exists(), "manual rust/target/debug must still be untouched");
}
