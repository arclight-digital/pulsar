//! The release programs' cases that need git's answers, on real git: the
//! checkout under test is a repository with real commits, the site is a bare
//! repository beside it, and `git` on PATH is the host's, behind an entry
//! that logs each call (and lets a case fail one named call, or look at
//! what a call was handed). Everything else is the sandbox and the stand-ins
//! of rust/pulsar-release/tests/cli.rs, whose own cases run where there is
//! no git.

#![allow(dead_code)]

include!("../../pulsar-release/tests/support/mod.rs");

fn release_bin() -> PathBuf {
    PathBuf::from(std::env::var("PULSAR_RUST_BIN").unwrap_or_default()).join("pulsar-release")
}

/// False (and says so) without the release programs.
fn ready() -> bool {
    if !release_bin().is_file() {
        pulsar_tests::skip("needs the release programs: PULSAR_RUST_BIN=$(scripts/release-programs)");
        return false;
    }
    true
}

/// pulsar-release's own test files.
fn golden(file: &str) -> String {
    pulsar_tests::repo().join("rust/pulsar-release/tests/golden").join(file).to_string_lossy().into_owned()
}

/// The host's git, from the PATH the test runner has.
fn host_git() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).map(|d| d.join("git")).find(|p| p.is_file()).expect("these cases need git")
}

/// git on the sandbox's PATH: logs the call as the stand-ins do, runs the
/// case's own lines for it if there are any (to fail one named call, or to
/// look at what it was handed), then is the host's git.
const GIT: &str = r#"#!/usr/bin/env bash
l=$( printf 'git'; for a in "$@"; do printf ' [%s]' "${a}"; done; printf ' @%s' "${PWD}"; echo .)
printf '%s\n' "${l%.}" >> "${CALLS}"
[ -f "${ANS}/git" ] && . "${ANS}/git"
exec "${REAL_GIT}" "$@"
"#;

/// The host's git, run by the test itself; what it printed.
fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new(host_git())
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim_end().to_string()
}

/// Everything in the tree, committed; the commit.
fn commit(sb: &Sb, subject: &str) -> String {
    git(&sb.tree, &["add", "-A"]);
    git(&sb.tree, &["commit", "-q", "-m", subject]);
    git(&sb.tree, &["rev-parse", "HEAD"])
}

/// Real git for a sandbox: the tree becomes a repository of one commit,
/// which is returned.
fn real_git(sb: &mut Sb) -> String {
    write_exec(&sb.bin.join("git"), GIT);
    let _ = std::fs::remove_file(sb.ans.join("git"));
    std::fs::write(sb.dir.join("real-git"), "").unwrap();
    sb.set("REAL_GIT", &host_git().to_string_lossy());
    sb.set("GIT_CONFIG_GLOBAL", "/dev/null");
    sb.set("GIT_CONFIG_NOSYSTEM", "1");
    git(&sb.tree, &["init", "-q", "-b", "main"]);
    commit(sb, "the tree under test")
}

/// The base gate's sandbox, with the checkout at the commit the published
/// image records.
fn gate_git(name: &str) -> (Sb, String) {
    let mut sb = gate_sb(name);
    let head = real_git(&mut sb);
    sb.set("PUB_REV", &head);
    (sb, head)
}

/// A night's sandbox, the same way.
fn night_git(name: &str) -> (Sb, String) {
    let mut sb = night_sb(name);
    let head = real_git(&mut sb);
    sb.set("PUB_REV", &head);
    (sb, head)
}

/// publish's sandbox with real git; the site is seeded by `seed_site`, once
/// the case has put what it wants in site-src.
fn pub_git(name: &str) -> Sb {
    let mut sb = pub_sb(name);
    real_git(&mut sb);
    sb
}

/// The site repository (site.git, bare) holding what site-src holds now, on
/// each of these branches.
fn seed_site(sb: &Sb, branches: &[&str]) {
    if !sb.dir.join("site.git").exists() {
        git(&sb.dir, &["init", "-q", "--bare", "-b", "main", "site.git"]);
    }
    let seed = sb.dir.join("site-seed");
    let _ = std::fs::remove_dir_all(&seed);
    git(&sb.dir, &["init", "-q", "-b", "main", "site-seed"]);
    let copied = Command::new("cp").arg("-r").arg(sb.dir.join("site-src/.")).arg(&seed).status().unwrap();
    assert!(copied.success());
    // the site's data folder is there in a clone (git keeps no empty one)
    std::fs::write(seed.join("src/data/.keep"), "").unwrap();
    git(&seed, &["add", "-A"]);
    git(&seed, &["commit", "-q", "--allow-empty", "-m", "seed"]);
    for branch in branches {
        git(&seed, &["push", "-q", "-f", &sb.p("site.git"), &format!("HEAD:refs/heads/{branch}")]);
    }
}

/// publish's sandbox, its site seeded as pub_sb made it.
fn pub_seeded(name: &str) -> Sb {
    let sb = pub_git(name);
    seed_site(&sb, &["main"]);
    sb
}

/// A file of the site repository's branch; None when it has none.
fn in_site(sb: &Sb, branch: &str, path: &str) -> Option<String> {
    let o = Command::new(host_git())
        .args(["--git-dir", &sb.p("site.git"), "show", &format!("{branch}:{path}")])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

// ============================================================= the base gate

#[test]
fn a_bare_name_found_on_path_finds_its_checkout() {
    if !ready() {
        return;
    }
    let (mut sb, _) = gate_git("e2");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    let path = format!("{}:{}", sb.tree.join("scripts").display(), sb.path());
    let o = shell_run(&sb, "nightly.sh --base-check", &path);
    assert_eq!(o.status.code(), Some(3), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(has(&sb.calls(), &format!("[--setopt=reposdir={}/scripts/addon-repos]", sb.tree.display())));
    assert!(has(&sb.calls(), &format!("git [-C] [{}] [cat-file]", sb.tree.display())));
}

#[test]
fn a_relative_path_from_the_checkout_finds_the_checkout() {
    if !ready() {
        return;
    }
    // how infra runs it: cd "${CHECKOUT}" && ./scripts/nightly.sh
    let (mut sb, _) = gate_git("e1");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    let o = shell_run(&sb, &format!("cd '{}' && ./scripts/nightly.sh --base-check", sb.tree.display()), &sb.path());
    assert_eq!(o.status.code(), Some(3), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(has(&sb.calls(), &format!("[--setopt=reposdir={}/scripts/addon-repos]", sb.tree.display())));
    assert!(has(&sb.calls(), &format!("git [-C] [{}] [cat-file]", sb.tree.display())));
}

#[test]
fn an_index_that_omits_its_media_type_is_still_an_index() {
    if !ready() {
        return;
    }
    let (mut sb, _) = gate_git("g22");
    std::fs::write(
        sb.dir.join("base.json"),
        format!("{{\"schemaVersion\":2,\"manifests\":[\n{{\"size\":1234,\"digest\":\"{AMD64_NOW}\",\"platform\":{{\"architecture\":\"amd64\",\"os\":\"linux\"}}}}]}}\n"),
    )
    .unwrap();
    sb.set("PUB_DIGEST", AMD64_NOW);
    assert_eq!(check(&sb).status, 3);
}

#[test]
fn follows_the_build_hosts_architecture() {
    if !ready() {
        return;
    }
    let (mut sb, _) = gate_git("g3");
    write_index(&sb, AMD64_NEW, ARM64_NOW);
    sb.set("ARCH", "arm64");
    sb.set("PUB_DIGEST", ARM64_NOW);
    assert_eq!(check(&sb).status, 3);
}

#[test]
fn the_input_hash_is_not_fetched_when_the_digest_already_matches() {
    if !ready() {
        return;
    }
    let (mut sb, _) = gate_git("g11");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.set("PUB_INPUT", INPUT_NOW);
    sb.set("BASE_INPUT", INPUT_NEW);
    let o = check(&sb);
    assert_eq!(o.status, 3);
    assert!(has(&o.out, &format!("is still {AMD64_NOW}")));
    assert!(!has(&sb.calls(), "silverblue@"));
}

#[test]
fn with_no_base_image_set_the_base_asked_about_is_the_one_build_builds_on() {
    if !ready() {
        return;
    }
    let (mut sb, _) = gate_git("g19");
    sb.unset("BASE_IMAGE");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    assert_eq!(check(&sb).status, 3);
    assert!(has(&sb.calls(), "[docker://quay.io/fedora-ostree-desktops/silverblue:44]"));
}

#[test]
fn image_inputs_changed_since_the_published_commit_build() {
    if !ready() {
        return;
    }
    let (mut sb, published) = gate_git("g16");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    // unchanged, it would skip
    assert_eq!(check(&sb).status, 3);
    std::fs::create_dir_all(sb.tree.join("system_files")).unwrap();
    std::fs::write(sb.tree.join("system_files/motd"), "hello\n").unwrap();
    commit(&sb, "a new motd");
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, &format!("image inputs changed since {} (1):", &published[..12])) && has(&o.out, "  system_files/motd"), "{}", o.out);
    let diff = sb.calls().lines().find(|l| has(l, "[diff] [--name-only]")).unwrap().to_string();
    assert!(has(&diff, &format!("[{published}] [HEAD] [--] [.] [:(exclude)site] [:(exclude)docs]")));
    assert!(has(&diff, "[:(exclude,glob)*.md]"));
}

#[test]
fn the_release_notes_count_though_the_rest_of_docs_doesnt() {
    if !ready() {
        return;
    }
    let (mut sb, _) = gate_git("t4");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    std::fs::create_dir_all(sb.tree.join("docs")).unwrap();
    std::fs::write(sb.tree.join("docs/agents.md"), "a doc\n").unwrap();
    commit(&sb, "a doc the image never sees");
    assert_eq!(check(&sb).status, 3);
    std::fs::write(sb.tree.join("docs/releases.md"), "notes\n").unwrap();
    commit(&sb, "release notes");
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, "(1):") && has(&o.out, "  docs/releases.md"), "{}", o.out);
}

// ================================================================ the night

#[test]
fn a_commit_with_no_gate_record_is_built_and_the_night_names_its_commit() {
    if !ready() {
        return;
    }
    let (sb, head) = night_git("n12");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert!(!has(&o.out, "userland:") && !has(&o.err, "gate record"), "{}{}", o.out, o.err);
    assert!(called(&sb.calls(), "git").iter().all(|l| !has(l, "notes")), "{:?}", sb.calls());
    let short = git(&sb.tree, &["rev-parse", "--short", "HEAD"]);
    assert!(head.starts_with(&short));
    assert!(o.out.lines().any(|l| l == format!("building {short}: the tree under test")), "{}", o.out);
}

#[test]
fn a_dirty_checkout_is_said_for_a_manual_build_only() {
    if !ready() {
        return;
    }
    let (mut sb, _) = night_git("n30");
    std::fs::write(sb.tree.join("scripts/check.sh"), std::fs::read_to_string(sb.tree.join("scripts/check.sh")).unwrap() + "\n# edited\n").unwrap();
    let o = sb.run("nightly", &["--check"]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert!(!has(&o.err, "the worktree is dirty"), "{}", o.err);
    sb.set("PULSAR_CHANNEL", "manual");
    let o = sb.run("nightly", &["--check"]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert!(has(&o.err, "WARNING: the worktree is dirty"), "{}", o.err);
}

#[test]
fn a_skipped_night_prints_the_line_the_build_host_scrapes_and_pings() {
    if !ready() {
        return;
    }
    let (mut sb, _) = night_git("n17");
    sb.unset("PULSAR_FORCE_BUILD");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.set("PULSAR_HEALTHCHECK_URL", "https://hc.example/x");
    sb.set("PULSAR_GATE", "1");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert!(o.out.lines().any(|l| l == "no build tonight: base, repo and add-ons unchanged"));
    assert!(!has(&o.out, "gate: pending") && !has(&o.out, "this build is "));
    let ping = called(&sb.calls(), "curl").into_iter().find(|l| has(l, "--data-binary")).unwrap().to_string();
    assert!(has(&ping, ": base, repo and add-ons unchanged] [https://hc.example/x]"));
}

#[test]
fn shlvl_is_the_callers_for_every_command() {
    if !ready() {
        return;
    }
    // git's entry and the stand-ins are bash scripts, which count
    // themselves: 3 becomes 4
    let (mut sb, _) = night_git("lvl2");
    sb.set("SHLVL", "3");
    sb.ans("git", "case \"$*\" in *rev-parse*) echo \"git SHLVL $SHLVL\" >> \"${CALLS}\" ;; esac\n");
    sb.ans("check.sh", "echo \"check SHLVL $SHLVL\" >> \"${CALLS}\"\n");
    assert_eq!(sb.run("nightly", &["--check"]).status, 0);
    let c = sb.calls();
    assert!(c.lines().any(|l| l == "git SHLVL 4") && c.lines().any(|l| l == "check SHLVL 4"), "{c}");
}

// ================================================================ the build

#[test]
fn the_image_is_labelled_with_the_commit_it_was_built_from_and_a_dirty_tree_says_so() {
    if !ready() {
        return;
    }
    let mut sb = release_sb("rev1");
    let head = real_git(&mut sb);
    assert_eq!(release(&sb, &[]).status, 0);
    let labelled = |sb: &Sb, revision: &str| {
        let c = sb.calls();
        let chunked: Vec<&str> = c.lines().filter(|l| has(l, "[build-chunked-oci]")).collect();
        !chunked.is_empty() && chunked.iter().all(|l| has(l, &format!("[--label] [org.opencontainers.image.revision={revision}] ")))
    };
    assert!(labelled(&sb, &head), "{}", sb.calls());
    std::fs::write(&sb.calls, "").unwrap();
    std::fs::write(sb.tree.join("Containerfile"), "# edited\n").unwrap();
    assert_eq!(release(&sb, &["--allow-existing-version"]).status, 0);
    assert!(labelled(&sb, &format!("{head}-dirty")), "{}", sb.calls());
}

// =============================================================== the publish

#[test]
fn a_hold_file_beside_a_recorded_nvidia_digest_is_not_a_hold() {
    if !ready() {
        return;
    }
    let sb = pub_seeded("pb32");
    std::fs::write(sb.dir.join("work/nvidia-held"), "an old reason\n").unwrap();
    let o = publish(&sb, &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert!(uploads(&sb).iter().any(|u| u == "pulsar/sbom/nvidia-latest.spdx.json"));
    let cl = std::fs::read_to_string(sb.dir.join("r2/b/pulsar/changelog/latest.json")).unwrap();
    assert!(!has(&cl, "held"));
}

#[test]
fn a_site_push_that_never_lands_fails_after_three_attempts() {
    if !ready() {
        return;
    }
    let sb = pub_seeded("pb22");
    let before = git(&sb.dir.join("site.git"), &["rev-parse", "main"]);
    sb.ans("git", "case \" $* \" in *\" push \"*) exit 1 ;; esac\n");
    let o = publish(&sb, &[]);
    assert_eq!(o.status, 1);
    assert!(has(&o.err, "gave up publishing the site commit after 3 attempts"));
    let sleeps: Vec<String> = called(&sb.calls(), "sleep").iter().map(|l| l.split(" @").next().unwrap().to_string()).collect();
    assert_eq!(sleeps, ["sleep [5]", "sleep [10]", "sleep [15]"]);
    assert_eq!(git(&sb.dir.join("site.git"), &["rev-parse", "main"]), before);
}

#[test]
fn a_theme_uniforms_export_that_fails_keeps_the_sites_last_copy() {
    if !ready() {
        return;
    }
    let sb = pub_git("pb21");
    std::fs::create_dir_all(sb.dir.join("site-src/upstream")).unwrap();
    std::fs::write(sb.dir.join("site-src/upstream/theme-uniforms.json"), "{\"themes\":[\"nebula\"]}\n").unwrap();
    seed_site(&sb, &["main"]);
    sb.ans("render-theme-wallpapers", "exit 1\n");
    let o = publish(&sb, &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert!(has(&o.err, "keeping the site's last copy"));
    assert_eq!(in_site(&sb, "main", "upstream/theme-uniforms.json").unwrap(), "{\"themes\":[\"nebula\"]}\n");
    // and the rest of the commit landed
    assert!(in_site(&sb, "main", "src/data/manifest.json").is_some());
}

#[test]
fn nvidia_held_back_and_staged_vanillas_per_build_keys_only() {
    if !ready() {
        return;
    }
    let sb = pub_seeded("pb31");
    std::fs::remove_file(sb.dir.join("work/digest-nvidia")).unwrap();
    std::fs::write(sb.dir.join("work/nvidia-held"), "the nvidia image did not build\n").unwrap();
    assert_eq!(publish(&sb, &["--stage"]).status, 0);
    assert_eq!(uploads(&sb), ["pulsar/sbom/44.20261011.2-vanilla.spdx.json", "pulsar/changelog/44.20261011.2.json"]);
}

#[test]
fn nvidia_held_back_vanilla_alone_is_described_and_promoted() {
    if !ready() {
        return;
    }
    let sb = pub_seeded("pb11");
    std::fs::remove_file(sb.dir.join("work/digest-nvidia")).unwrap();
    std::fs::write(sb.dir.join("work/nvidia-held"), "the nvidia image did not build\n").unwrap();
    let o = publish(&sb, &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert_eq!(
        uploads(&sb),
        [
            "pulsar/sbom/44.20261011.2-vanilla.spdx.json",
            "pulsar/changelog/44.20261011.2.json",
            "pulsar/changelog/latest.json",
            "pulsar/sbom/vanilla-latest.spdx.json"
        ]
    );
    assert_eq!(sb.calls().lines().filter(|l| l.starts_with("oras [attach]")).count(), 1);
    let cl = std::fs::read_to_string(sb.dir.join("r2/b/pulsar/changelog/latest.json")).unwrap();
    assert!(has(&cl, "\"nvidia\": \"the nvidia image did not build\""));
    assert!(has(&in_site(&sb, "main", "src/data/manifest.json").unwrap(), "vanilla"));
}

#[test]
fn publish_reads_and_writes_its_files_itself() {
    if !ready() {
        return;
    }
    // none of the tools the script ran on its own files is needed
    for tool in ["head", "chmod", "mv", "date", "dirname"] {
        let sb = pub_seeded(&format!("tool3{tool}"));
        std::fs::remove_file(sb.dir.join("work/digest-nvidia")).unwrap();
        std::fs::write(sb.dir.join("work/nvidia-held"), "it did not compile\nand more\n").unwrap();
        let o = publish_path(&sb, &sb.path_without(tool));
        assert_eq!(o.status, 0, "{tool}: {}", o.err);
        assert!(has(&o.out, "==> nvidia held back: it did not compile\n"), "{tool}: {}", o.out);
        assert!(has(&sb.calls(), "[push]"), "{tool}");
    }
}

#[test]
fn r2_credentials_come_from_the_build_hosts_file() {
    if !ready() {
        return;
    }
    let mut sb = pub_seeded("pb7");
    sb.unset("AWS_ACCESS_KEY_ID");
    sb.unset("AWS_SECRET_ACCESS_KEY");
    std::fs::write(sb.dir.join("r2.env"), "R2_ACCESS_KEY_ID=r2-key-id\nR2_SECRET_ACCESS_KEY=r2-secret\n").unwrap();
    sb.set("R2_CREDENTIALS_FILE", &sb.p("r2.env"));
    let aws = std::fs::read_to_string(sb.ans.join("aws")).unwrap();
    sb.ans("aws", &format!("echo \"ENV ${{AWS_ACCESS_KEY_ID}}|${{AWS_SECRET_ACCESS_KEY}}|${{AWS_DEFAULT_REGION}}|${{AWS_REQUEST_CHECKSUM_CALCULATION}}\" >> \"${{CALLS}}\"\n{aws}"));
    let o = publish(&sb, &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    let c = sb.calls();
    let envs: std::collections::BTreeSet<&str> = c.lines().filter(|l| l.starts_with("ENV ")).collect();
    assert_eq!(envs.into_iter().collect::<Vec<_>>(), ["ENV r2-key-id|r2-secret|auto|when_required"]);
    sb.set("R2_CREDENTIALS_FILE", &sb.p("no-such-r2.env"));
    let o = publish(&sb, &[]);
    assert_eq!(o.err, format!("publish: cannot read {}\n", sb.p("no-such-r2.env")));
}

#[test]
fn r2_is_reached_at_the_accounts_endpoint() {
    if !ready() {
        return;
    }
    let mut sb = pub_seeded("pb8");
    sb.unset("R2_ENDPOINT");
    sb.set("R2_ACCOUNT_ID", "0123abcd");
    assert_eq!(publish(&sb, &[]).status, 0);
    let c = sb.calls();
    let aws: Vec<&str> = c.lines().filter(|l| l.starts_with("aws ")).collect();
    assert!(!aws.is_empty() && aws.iter().all(|l| has(l, "[--endpoint-url] [https://0123abcd.r2.cloudflarestorage.com]")));
}

#[test]
fn the_r2_credentials_file_is_read_as_bashs_dot_reads_it() {
    if !ready() {
        return;
    }
    for (i, (text, want)) in [
        (&b"export\tR2_ACCESS_KEY_ID=t1\nR2_SECRET_ACCESS_KEY=v\n"[..], "ENV t1|v"),
        (b"R2_ACCESS_KEY_ID=\"\"#x\nR2_SECRET_ACCESS_KEY=v\n", "ENV #x|v"),
        (b"R2_ACCESS_KEY_ID=id1\r\nR2_SECRET_ACCESS_KEY=sec\r\n", "ENV id1\r|sec\r"),
        (b"R2_ACCESS_KEY_ID='a b' # a comment\n# another\nR2_SECRET_ACCESS_KEY=\"q $R2_ACCESS_KEY_ID\"\n", "ENV a b|q a b"),
        (b"R2_ACCESS_KEY_ID=~/k\nR2_SECRET_ACCESS_KEY=v\n", "~"),
    ]
    .into_iter()
    .enumerate()
    {
        let (sb, o) = with_creds(pub_seeded(&format!("cr{i}")), text, &[]);
        assert_eq!(o.status, 0, "{}", o.err);
        let want = if want == "~" { format!("ENV {}/k|v", sb.p("home")) } else { want.to_string() };
        assert_eq!(envs(&sb), [want]);
        assert!(!uploads(&sb).is_empty());
    }
}

#[test]
fn stage_commits_the_site_to_release_and_writes_per_build_keys_only() {
    if !ready() {
        return;
    }
    let sb = pub_seeded("pb12");
    let main_before = git(&sb.dir.join("site.git"), &["rev-parse", "main"]);
    let o = publish(&sb, &["--stage"]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert_eq!(uploads(&sb).len(), 3);
    assert!(has(&sb.calls(), "[push] [-q] [-f] [origin] [HEAD:refs/heads/release/44.20261011.2]"));
    assert!(has(&o.out, "staged 44.20261011.2"));
    assert!(has(&o.out, "site commit staged on release/44.20261011.2 (attempt 1)"));
    // the branch is there with the build's manifest, and main has not moved
    assert!(in_site(&sb, "release/44.20261011.2", "src/data/manifest.json").is_some_and(|m| has(&m, "44.20261011.2")));
    assert_eq!(git(&sb.dir.join("site.git"), &["rev-parse", "main"]), main_before);
}

#[test]
fn the_held_changelog_and_the_summary_are_byte_for_byte_what_they_were() {
    if !ready() {
        return;
    }
    // tests/golden/written: w-changelog.json is what sbom-changelog wrote
    // at a9e8b575; w-held.json and w-summary.txt are jq 1.8.2's
    // `.held = {nvidia: $r}` and `.summary` of it, which is what publish
    // wrote and printed then
    let mut sb = pub_seeded("pbw1");
    std::fs::remove_file(sb.dir.join("work/digest-nvidia")).unwrap();
    std::fs::write(sb.dir.join("work/nvidia-held"), "kernel 7.3.3 \"q\" \u{e9}\n").unwrap();
    std::fs::create_dir_all(sb.dir.join("r2/b/pulsar/sbom")).unwrap();
    std::fs::write(sb.dir.join("r2/b/pulsar/sbom/vanilla-latest.spdx.json"), "{}").unwrap();
    let podman = std::fs::read_to_string(sb.dir.join("ans/podman")).unwrap();
    sb.ans("podman", &format!("case \"$*\" in *fedora:44*) cat \"$W_CHANGELOG\"; exit 0 ;; esac\n{podman}"));
    sb.set("W_CHANGELOG", &golden("written/w-changelog.json"));
    let o = publish(&sb, &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    let want = std::fs::read_to_string(golden("written/w-held.json")).unwrap();
    assert_eq!(std::fs::read_to_string(sb.dir.join("r2/b/pulsar/changelog/latest.json")).unwrap(), want);
    assert_eq!(std::fs::read_to_string(sb.dir.join("r2/b/pulsar/changelog/44.20261011.2.json")).unwrap(), want);
    assert_eq!(std::fs::read_to_string(sb.dir.join("work/publish/changelog.json")).unwrap(), want);
    let summary = std::fs::read_to_string(golden("written/w-summary.txt")).unwrap();
    assert!(has(&o.out, &format!("\n{summary}")), "{}", o.out);
    // the baseline, held: jq 1.8.2's document (tests/golden/baseline.json)
    // with the same key added last
    let sb = pub_seeded("pbw2");
    std::fs::remove_file(sb.dir.join("work/digest-nvidia")).unwrap();
    std::fs::write(sb.dir.join("work/nvidia-held"), "it did not build\n").unwrap();
    let o = publish(&sb, &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    let cl = std::fs::read_to_string(sb.dir.join("r2/b/pulsar/changelog/latest.json")).unwrap();
    let stamp = cl.lines().find_map(|l| l.strip_prefix("  \"generated\": \"")).unwrap().trim_end_matches("\",");
    let want = std::fs::read_to_string(golden("baseline.json"))
        .unwrap()
        .replace("\"G\"", &format!("\"{stamp}\""))
        .replace("\"T\"", "\"ghcr.io/arclight-digital/pulsar@sha256:aaaa\"")
        .replace("  \"changed\": []\n}\n", "  \"changed\": [],\n  \"held\": {\n    \"nvidia\": \"it did not build\"\n  }\n}\n");
    assert_eq!(cl, want);
    assert!(has(&o.out, "\n{\n  \"added\": 0,\n  \"removed\": 0,\n  \"upgraded\": 0,\n  \"downgraded\": 0,\n  \"changed\": 0\n}\n"), "{}", o.out);
}

#[test]
fn the_site_token_reaches_git_in_a_credentials_file_and_is_gone_afterwards() {
    if !ready() {
        return;
    }
    let sb = pub_seeded("pb23");
    std::fs::write(sb.dir.join("git.token"), "sekrit-site\n").unwrap();
    let cred = sb.p("work/publish/git-credentials");
    // what each git call's credentials file held when git was started
    sb.ans("git", "for a in \"$@\"; do case \"$a\" in credential.helper=store*) cat \"${a#credential.helper=store --file=}\" >> \"${S}/cred.log\" ;; esac; done\n");
    let t = sb.p("git.token");
    let o = publish(&sb, &["--git-token-file", &t]);
    assert_eq!(o.status, 0, "{}", o.err);
    let c = sb.calls();
    assert!(!has(&c, "sekrit-site"));
    assert!(has(&c, &format!("git [-c] [credential.helper=store --file={cred}] [clone]")));
    assert!(c.lines().any(|l| has(l, &format!("[credential.helper=store --file={cred}] [push]"))));
    let log = std::fs::read_to_string(sb.dir.join("cred.log")).unwrap();
    assert!(!log.is_empty() && log.lines().all(|l| l == "https://x-access-token:sekrit-site@github.com"));
    assert!(!Path::new(&cred).exists());
}

#[test]
fn upstream_list_globs_comments_and_refusals() {
    if !ready() {
        return;
    }
    let sb = pub_git("pb20");
    std::fs::create_dir_all(sb.tree.join("docs/guides")).unwrap();
    std::fs::write(sb.tree.join("docs/agents.md"), "a doc\n").unwrap();
    std::fs::write(sb.tree.join("docs/guides/steam.md"), "nested\n").unwrap();
    let list = |text: &str| {
        std::fs::write(sb.dir.join("site-src/upstream.list"), text).unwrap();
        seed_site(&sb, &["main"]);
    };
    list("# c\n\ndocs/*\n");
    assert_eq!(publish(&sb, &[]).status, 0);
    assert_eq!(in_site(&sb, "main", "upstream/docs/agents.md").unwrap(), "a doc\n");
    assert!(in_site(&sb, "main", "upstream/docs/guides/steam.md").is_none());

    list("# only a comment\nnothing/*\n");
    let o = publish(&sb, &[]);
    assert_eq!(o.status, 1);
    assert!(has(&o.err, "upstream.list matched nothing"), "{}", o.err);

    list("../x\n");
    assert!(has(&publish(&sb, &[]).err, "upstream.list: '../x' is not a path inside the OS repo"));
    list("GONE.md\n");
    assert!(has(&publish(&sb, &[]).err, "upstream.list: 'GONE.md' is not in the OS repo"));
    std::fs::remove_file(sb.dir.join("site-src/upstream.list")).unwrap();
    seed_site(&sb, &["main"]);
    assert!(has(&publish(&sb, &[]).err, "the site repo has no upstream.list"));
}

#[test]
fn with_a_baseline_the_changelog_is_diffed_inside_fedora() {
    if !ready() {
        return;
    }
    let sb = pub_seeded("pb18");
    std::fs::create_dir_all(sb.dir.join("r2/b/pulsar/sbom")).unwrap();
    std::fs::write(sb.dir.join("r2/b/pulsar/sbom/vanilla-latest.spdx.json"), "{}").unwrap();
    let o = publish(&sb, &["--prev-digest", "sha256:9999"]);
    assert_eq!(o.status, 0, "{}", o.err);
    let c = sb.calls();
    let run = c.lines().find(|l| has(l, "registry.fedoraproject.org/fedora:44")).unwrap();
    assert!(has(run, "[-e] [FROM_REF=ghcr.io/arclight-digital/pulsar@sha256:9999] [-e] [TO_REF=ghcr.io/arclight-digital/pulsar@sha256:aaaa]"));
    assert!(has(&c, "[bash] [-c] [dnf5 -y install rpmdevtools >/dev/null 2>&1 &&\n               ./sbom-changelog.sh prev.spdx.json sbom-vanilla.spdx.json]"));
    // the program itself, which is sbom-changelog under that name: not the
    // checkout's entry (a stub here), which needs the checkout the container
    // doesn't have
    let staged = std::fs::read(sb.dir.join("work/publish/sbom-changelog.sh")).unwrap();
    assert!(staged == std::fs::read(sb.tree.join("scripts/pulsar-release")).unwrap(), "the stage's sbom-changelog.sh is not the program");
}

#[test]
fn with_no_branch_the_site_commit_lands_on_main_and_github_ref_name_names_it_otherwise() {
    if !ready() {
        return;
    }
    let mut sb = pub_git("pb24");
    seed_site(&sb, &["main", "next"]);
    let (w, site) = (sb.p("work"), site_url(&sb));
    let base = [
        "--version", "1", "--image", "ghcr.io/arclight-digital/pulsar", "--image-nvidia",
        "ghcr.io/arclight-digital/pulsar-nvidia", "--work", &w, "--site-repo", &site,
    ];
    let next_before = git(&sb.dir.join("site.git"), &["rev-parse", "next"]);
    assert_eq!(sb.run("publish", &base).status, 0);
    assert!(has(&sb.calls(), &format!("[--branch] [main] [{site}]")));
    assert!(in_site(&sb, "main", "src/data/manifest.json").is_some());
    assert_eq!(git(&sb.dir.join("site.git"), &["rev-parse", "next"]), next_before);
    std::fs::write(&sb.calls, "").unwrap();
    sb.set("GITHUB_REF_NAME", "next");
    assert_eq!(sb.run("publish", &base).status, 0);
    assert!(has(&sb.calls(), "[push] [-q] [origin] [HEAD:next]"));
    assert!(in_site(&sb, "next", "src/data/manifest.json").is_some());
}
