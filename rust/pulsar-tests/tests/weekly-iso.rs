//! tests/weekly-iso.bats, in Rust: what the weekly hands build-iso.sh, run
//! end to end with every step faked: a copy of weekly.sh in a scratch repo
//! whose check.sh and build-iso.sh only record that they ran. The real
//! build-iso.sh is iso-installer.bats's and iso-kickstart.bats's to test.

#[path = "common/release.rs"]
mod release;
use release::*;

struct S {
    t: T,
    fake: String,
    log: String,
    work: String,
    store: String,
}

fn setup() -> Option<S> {
    if !need_release() {
        return None;
    }
    // Only the stubs and the harmless tools: an image-builder on this host
    // must not hide whether the weekly would have installed one (none can:
    // the case's PATH has no host folder).
    let mut t = T::new(&["git"]);
    let fake = t.p("repo");
    let log = t.p("calls");
    std::fs::create_dir_all(format!("{fake}/scripts")).unwrap();
    std::fs::copy(rp("scripts/weekly.sh"), format!("{fake}/scripts/weekly.sh")).unwrap();
    write_exec(
        std::path::Path::new(&format!("{fake}/scripts/check.sh")),
        &format!("#!/usr/bin/env bash\necho check >> \"{log}\"\n"),
    );
    write_exec(
        std::path::Path::new(&format!("{fake}/scripts/build-iso.sh")),
        &format!("#!/usr/bin/env bash\necho \"build-iso $*\" >> \"{log}\"\n"),
    );
    t.sh(&format!(
        "git -C '{fake}' init -q && git -C '{fake}' -c user.name=t -c user.email=t@t -c commit.gpgsign=false commit -q --allow-empty -m fixture"
    ));
    t.stub("podman", &format!("#!/usr/bin/env bash\necho \"podman $*\" >> \"{log}\"\n"));
    // dnf "installs" image-builder by creating it, as the real one would.
    t.stub(
        "dnf",
        &format!(
            "#!/usr/bin/env bash\necho \"dnf $*\" >> \"{log}\"\nprintf '#!/usr/bin/env bash\\nexit 0\\n' > \"{0}/image-builder\"\nchmod +x \"{0}/image-builder\"\n",
            t.bin.display()
        ),
    );
    let work = t.p("work");
    let store = t.p("ib-store");
    for (k, v) in [
        ("IMAGE", "ghcr.io/arclight-digital/pulsar".to_string()),
        ("IMAGE_NVIDIA", "ghcr.io/arclight-digital/pulsar-nvidia".to_string()),
        ("PULSAR_SIGNER_URL", "https://signer.invalid".to_string()),
        ("PULSAR_SIGNER_TOKEN_FILE", "/dev/null".to_string()),
        ("PULSAR_SIGNER_CA_FILE", "/dev/null".to_string()),
        ("PULSAR_CHANNEL", "scheduled".to_string()),
        ("PULSAR_ISO_WORK", work.clone()),
        ("PULSAR_IMAGE_BUILDER_STORE", store.clone()),
    ] {
        t.setenv(k, &v);
    }
    Some(S { t, fake, log, work, store })
}

impl S {
    fn weekly(&self, env: &[(&str, &str)], separate: bool) -> Out {
        self.t.run_env(&format!("{}/scripts/weekly.sh", self.fake), &[], env, separate)
    }
    fn calls(&self) -> String {
        read(&self.log)
    }
    fn build_iso(&self, body: &str) {
        write_exec(std::path::Path::new(&format!("{}/scripts/build-iso.sh", self.fake)), body);
    }
}

#[test]
fn a_scheduled_week_builds_and_publishes_the_live_installer_for_both_variants() {
    let Some(s) = setup() else { return };
    std::fs::create_dir_all(&s.store).unwrap();
    let o = s.weekly(&[], false);
    assert_eq!(o.status, 0, "{}", o.output);
    let calls = s.calls();
    assert_eq!(calls.lines().next(), Some("check"), "{calls}");
    assert!(calls.lines().any(|l| l == "dnf install -y image-builder"), "{calls}");
    for (v, img) in [("vanilla", "pulsar"), ("nvidia", "pulsar-nvidia")] {
        let head = format!("build-iso --kind installer --variant {v} --image ghcr.io/arclight-digital/{img} ");
        assert!(calls.lines().any(|l| l.starts_with(&head) && l.ends_with("--push")), "{calls}");
    }
    // image-builder's store goes between variants, like bib's.
    assert!(!exists(&s.store));
}

#[test]
fn pulsar_iso_kind_anaconda_is_the_fallback_and_installs_nothing() {
    let Some(s) = setup() else { return };
    let o = s.weekly(&[("PULSAR_ISO_KIND", "anaconda")], false);
    assert_eq!(o.status, 0, "{}", o.output);
    let calls = s.calls();
    assert!(!calls.lines().any(|l| l.starts_with("dnf")), "{calls}");
    assert_eq!(calls.lines().filter(|l| l.starts_with("build-iso --kind anaconda ")).count(), 2, "{calls}");
}

#[test]
fn an_unknown_pulsar_iso_kind_builds_nothing() {
    let Some(s) = setup() else { return };
    let o = s.weekly(&[("PULSAR_ISO_KIND", "live")], false);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(!s.calls().lines().any(|l| l.starts_with("build-iso")));
}

#[test]
fn a_manual_week_still_publishes_nothing() {
    let Some(s) = setup() else { return };
    let o = s.weekly(&[("PULSAR_CHANNEL", "manual")], false);
    assert_eq!(o.status, 0, "{}", o.output);
    let calls = s.calls();
    assert_eq!(calls.lines().filter(|l| l.starts_with("build-iso --kind installer ")).count(), 2, "{calls}");
    assert!(!calls.contains("--push"), "{calls}");
}

#[test]
fn each_variant_is_handed_its_own_image_the_work_dir_and_the_signer() {
    let Some(s) = setup() else { return };
    std::fs::create_dir_all(&s.store).unwrap();
    let o = s.weekly(&[], false);
    assert_eq!(o.status, 0, "{}", o.output);
    let tail = format!(
        "--work {} --signer-url https://signer.invalid --signer-token-file /dev/null --signer-ca-file /dev/null --push",
        s.work
    );
    let got: Vec<String> = s.calls().lines().filter(|l| l.starts_with("build-iso")).map(str::to_string).collect();
    assert_eq!(
        got.join("\n"),
        format!(
            "build-iso --kind installer --variant vanilla --image ghcr.io/arclight-digital/pulsar {tail}\nbuild-iso --kind installer --variant nvidia --image ghcr.io/arclight-digital/pulsar-nvidia {tail}"
        )
    );
}

#[test]
fn the_disk_is_reclaimed_after_each_variant_before_the_next_one_builds() {
    // The ISO droplet holds one variant's image, osbuild store and ISO at a
    // time, not two. build-iso.sh here notes what the last variant left behind.
    let Some(s) = setup() else { return };
    s.build_iso(&format!(
        "#!/usr/bin/env bash\necho \"build-iso $*\" >> \"{log}\"\nfor d in iso store; do [ ! -e \"{w}/${{d}}\" ] || echo \"left behind: ${{d}}\" >> \"{log}\"; done\nmkdir -p \"{w}/iso\" \"{w}/store\"\n",
        log = s.log,
        w = s.work
    ));
    let o = s.weekly(&[], false);
    assert_eq!(o.status, 0, "{}", o.output);
    let got: Vec<String> = s
        .calls()
        .lines()
        .filter(|l| l.starts_with("build-iso") || l.starts_with("podman") || l.starts_with("left behind"))
        .map(|l| {
            // a build-iso line becomes "build-iso <variant>"
            match (l.starts_with("build-iso"), l.find("--variant ")) {
                (true, Some(i)) => {
                    let v: String = l[i + 10..].chars().take_while(|c| c.is_ascii_lowercase()).collect();
                    if v.is_empty() { l.to_string() } else { format!("build-iso {v}") }
                }
                _ => l.to_string(),
            }
        })
        .collect();
    assert_eq!(
        got.join("\n"),
        "build-iso vanilla\npodman image prune --all --force\nbuild-iso nvidia\npodman image prune --all --force"
    );
    assert!(!exists(&format!("{}/iso", s.work)));
    assert!(!exists(&format!("{}/store", s.work)));
}

#[test]
fn the_week_names_the_commit_it_builds_wherever_it_was_started_from() {
    let Some(mut s) = setup() else { return };
    s.t.cwd = Some(s.t.d());
    let o = s.weekly(&[], false);
    assert_eq!(o.status, 0, "{}", o.output);
    let head = s.t.sh(&format!("git -C '{}' rev-parse --short HEAD", s.fake));
    let want = format!("building from {head}: fixture");
    assert!(o.lines().iter().any(|l| *l == want), "{}", o.output);
}

#[test]
fn image_and_image_nvidia_are_required_before_anything_runs() {
    let Some(s) = setup() else { return };
    let o = s.weekly(&[("IMAGE_NVIDIA", UNSET)], true);
    assert_ne!(o.status, 0);
    assert!(o.err_has("IMAGE_NVIDIA is not set"), "{}", o.stderr);
    let o = s.weekly(&[("IMAGE_NVIDIA", UNSET), ("IMAGE", UNSET)], true);
    assert_ne!(o.status, 0);
    assert!(o.err_has("IMAGE is not set"), "{}", o.stderr);
    assert!(!exists(&s.log));
}

#[test]
fn an_unset_or_unknown_channel_builds_nothing_and_says_what_to_set() {
    // Publishing an ISO is signing something; nothing may guess whether this
    // run is entitled to sign over what is already published.
    let Some(s) = setup() else { return };
    let o = s.weekly(&[("PULSAR_CHANNEL", UNSET)], true);
    assert_eq!(o.status, 2, "{}", o.stderr);
    assert!(o.err_has("set PULSAR_CHANNEL=scheduled|manual in /etc/pulsar/build.env."), "{}", o.stderr);
    let o = s.weekly(&[("PULSAR_CHANNEL", "weekly")], true);
    assert_eq!(o.status, 2, "{}", o.stderr);
    assert_eq!(o.stderr, "weekly: PULSAR_CHANNEL=weekly is not scheduled or manual");
    assert!(!exists(&s.log));
}

#[test]
fn with_no_home_the_week_takes_it_from_the_passwd_entry_and_hands_it_on() {
    // cloud-init sets none, and the aws CLI build-iso.sh publishes through
    // expands ~ for its config.
    let Some(s) = setup() else { return };
    s.build_iso(&format!("#!/usr/bin/env bash\necho \"build-iso HOME=${{HOME:-<unset>}}\" >> \"{}\"\n", s.log));
    let o = s.weekly(&[("HOME", UNSET)], true);
    assert_eq!(o.status, 0, "{}", o.stderr);
    let home = s.t.sh("getent passwd \"$(id -u)\" | cut -d: -f6");
    let want = format!("build-iso HOME={home}");
    assert_eq!(s.calls().lines().filter(|l| *l == want).count(), 2, "{}", s.calls());
}

#[test]
fn with_no_home_and_no_passwd_entry_the_week_stops_and_says_why() {
    // getent for a key it does not have: nothing, and exit 2. Under pipefail
    // that exit used to end the run on the assignment, before the message.
    let Some(s) = setup() else { return };
    s.t.stub("getent", "#!/usr/bin/env bash\nexit 2\n");
    let o = s.weekly(&[("HOME", UNSET)], true);
    assert_eq!(o.status, 2, "{}", o.stderr);
    let uid = s.t.sh("id -u");
    assert!(o.err_has(&format!("no $HOME and no passwd entry for uid {uid}")), "{}", o.stderr);
    assert!(!exists(&s.log));
}

#[test]
fn the_weekly_lets_the_installer_build_go_permissive_on_its_throwaway_builder() {
    let Some(s) = setup() else { return };
    s.build_iso(&format!("#!/usr/bin/env bash\necho \"build-iso permissive=${{PULSAR_ISO_PERMISSIVE:-}}\" >> \"{}\"\n", s.log));
    let o = s.weekly(&[], false);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(s.calls().lines().filter(|l| *l == "build-iso permissive=1").count(), 2, "{}", s.calls());
}

#[test]
fn weekly_preflight_catches_bad_r2_and_bad_signer_before_building() {
    let Some(mut s) = setup() else { return };
    let tok = s.t.p("signer.tok");
    let curl_log = s.t.p("curl.log");
    write(&tok, "secret\n");
    s.t.stub(
        "curl",
        &format!(
            "#!/usr/bin/env bash\n\
             printf 'ARGV:%s\\n' \"$*\" >> \"{curl_log}\"\n\
             prev=''\n\
             for a in \"$@\"; do\n\
               if [ \"$prev\" = \"-H\" ] && [[ \"$a\" == @* ]]; then\n\
                 printf 'AUTH:%s\\n' \"$(cat \"${{a#@}}\")\" >> \"{curl_log}\"\n\
               fi\n\
               prev=\"$a\"\n\
             done\n\
             printf '%s' \"${{CURL_HTTP_CODE:-400}}\"\n\
             exit \"${{CURL_RC:-0}}\"\n"
        ),
    );
    s.t.stub("aws", "#!/usr/bin/env bash\nexit \"${AWS_RC:-0}\"\n");

    let o = s.t.run_env(
        &format!("{}/scripts/weekly.sh", s.fake),
        &["--preflight"],
        &[
            ("PULSAR_SIGNER_TOKEN_FILE", &tok),
            ("R2_BUCKET", "bkt"),
            ("R2_ACCOUNT_ID", "acct"),
            ("AWS_ACCESS_KEY_ID", "k"),
            ("AWS_SECRET_ACCESS_KEY", "s"),
        ],
        true,
    );
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(o.has("signer: answers at https://signer.invalid"), "{}", o.output);
    assert!(o.has("r2: bucket bkt reachable"), "{}", o.output);
    assert!(!exists(&s.log));
    let recorded = read(&curl_log);
    assert!(recorded.contains("https://signer.invalid/sign-blob"), "{recorded}");
    assert!(!recorded.contains("/cert"), "{recorded}");
    assert!(recorded.contains("AUTH:Authorization: Bearer secret"), "{recorded}");
    assert!(recorded.lines().filter(|l| l.starts_with("ARGV:")).all(|l| !l.contains("secret")), "{recorded}");

    // Wrong scope / unauthorized (401), artifact signing disabled (503), and
    // transport/TLS failures must all stop preflight before building.
    for (http_code, rc, want) in [("401", "0", "HTTP 401"), ("503", "0", "HTTP 503"), ("000", "60", "curl exit 60")] {
        let o = s.t.run_env(
            &format!("{}/scripts/weekly.sh", s.fake),
            &["--preflight"],
            &[
                ("PULSAR_SIGNER_TOKEN_FILE", &tok),
                ("CURL_HTTP_CODE", http_code),
                ("CURL_RC", rc),
            ],
            true,
        );
        assert_eq!(o.status, 1, "code={http_code} rc={rc} stderr={}", o.stderr);
        assert!(o.err_has("/sign-blob") && o.err_has(want), "{}", o.stderr);
    }

    let o = s.weekly(
        &[
            ("PULSAR_SIGNER_TOKEN_FILE", &tok),
            ("CURL_HTTP_CODE", "401"),
        ],
        true,
    );
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("/sign-blob") && o.err_has("HTTP 401"), "{}", o.stderr);
    assert!(!s.calls().contains("build-iso"), "{}", s.calls());
    assert!(!s.calls().contains("dnf "), "{}", s.calls());

    let o = s.weekly(
        &[
            ("PULSAR_SIGNER_TOKEN_FILE", &tok),
            ("R2_BUCKET", "bkt"),
            ("R2_ACCOUNT_ID", "acct"),
            ("AWS_ACCESS_KEY_ID", "k"),
            ("AWS_RC", "1"),
        ],
        true,
    );
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("R2 bucket bkt"), "{}", o.stderr);
    assert!(!s.calls().contains("build-iso"), "{}", s.calls());
    assert!(!s.calls().contains("dnf "), "{}", s.calls());
}

#[test]
fn weekly_supports_local_cosign_key_and_plain_http_signer() {
    let Some(s) = setup() else { return };
    let key = s.t.p("cosign.key");
    write(&key, "-----BEGIN ENCRYPTED COSIGN PRIVATE KEY-----\n");
    let o = s.weekly(
        &[("PULSAR_SIGNER_URL", UNSET), ("PULSAR_SIGNER_TOKEN_FILE", UNSET), ("PULSAR_SIGNER_CA_FILE", UNSET), ("PULSAR_COSIGN_KEY", &key)],
        true,
    );
    assert_eq!(o.status, 0, "{}", o.stderr);
    let calls = s.calls();
    assert_eq!(calls.lines().filter(|l| l.contains(&format!("--cosign-key {key}"))).count(), 2, "{calls}");
    assert!(!calls.contains("--signer-url"), "{calls}");

    // Plain-HTTP local pulsar-signer does not require PULSAR_SIGNER_CA_FILE.
    write(&s.log, "");
    let o = s.weekly(&[("PULSAR_SIGNER_URL", "http://127.0.0.1:8099"), ("PULSAR_SIGNER_CA_FILE", UNSET)], true);
    assert_eq!(o.status, 0, "{}", o.stderr);
    let calls = s.calls();
    assert_eq!(calls.lines().filter(|l| l.contains("--signer-url http://127.0.0.1:8099")).count(), 2, "{calls}");
    assert!(!calls.contains("--signer-ca-file"), "{calls}");
}
