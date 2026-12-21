// Ported from tests/iso-installer.bats.
// The weekly ISO is Pulsar's own live installer, published exactly where and
// how the Anaconda ISO was.
//
// build-iso.sh swaps only its build step by --kind (PULSAR_ISO_KIND); naming,
// checksum, sidecar, signature and upload are shared. These tests hold down
// the installer side of that seam: the default, what build-installer-iso.sh is
// handed, and that its ISO comes out under the names the site links to.
// iso-kickstart holds the Anaconda side.
//
// Stubs on PATH as in iso-kickstart, and a copy of build-iso.sh in a bare
// repo beside a stand-in build-installer-iso.sh, since build-iso.sh finds that
// script from its own location. No podman, no image-builder, no ISO. The
// scripts are entries that run this checkout's build of the Rust programs,
// named by PULSAR_RUST_BIN.

#[path = "common/slice6.rs"]
mod slice6;
use slice6::*;
use std::path::{Path, PathBuf};
use std::process::Command;

const DIGEST: &str = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
const VERSION: &str = "44.20261004.0";

struct Env {
    t: TmpDir,
    real: PathBuf,
    bin: PathBuf,
    work: PathBuf,
    log: PathBuf,
    iso: PathBuf,
    tools: PathBuf,
    rust_bin: String,
}

fn setup() -> Option<Env> {
    let rust_bin = match var("PULSAR_RUST_BIN") {
        Some(b) if Path::new(&b).join("build-iso").is_file() => b,
        _ => {
            skip("needs the release programs: PULSAR_RUST_BIN=$(scripts/release-programs)");
            return None;
        }
    };
    let t = TmpDir::new();
    let real = repo();
    let fake = t.join("repo");
    let e = Env {
        bin: t.join("bin"),
        work: t.join("work"),
        log: t.join("calls"),
        iso: fake.join("scripts/build-iso.sh"),
        tools: t.join("tools"),
        real,
        rust_bin,
        t,
    };
    for d in [fake.join("scripts"), e.bin.clone(), e.work.clone()] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    // and python3, which build-iso.sh and build-installer-iso.sh run
    let mut tools: Vec<&str> = HARMLESS.to_vec();
    tools.push("python3");
    links(&e.tools, &tools);
    std::fs::copy(e.real.join("scripts/build-iso.sh"), &e.iso).expect("copy");
    std::fs::copy(e.real.join("iso-config.toml"), fake.join("iso-config.toml")).expect("copy");
    let log = e.log.display();
    let work = e.work.display();
    // The stand-in records its argv and leaves an ISO named the way the real
    // one names it, so build-iso.sh's rename is exercised too.
    write_exec(
        &fake.join("scripts/build-installer-iso.sh"),
        &format!(
            r#"#!/usr/bin/env bash
printf 'installer %s\n' "$*" >> "{log}"
out=""; variant=""
while [ $# -gt 0 ]; do
  case "$1" in --out) out=$2 ;; --variant) variant=$2 ;; esac
  shift
done
mkdir -p "${{out}}"
echo live > "${{out}}/pulsar-${{variant}}-installer-{VERSION}.iso"
"#
        ),
    );
    write_exec(&e.bin.join("id"), "#!/usr/bin/env bash\n[ \"$1\" = -u ] && { echo 0; exit 0; }\nexec /usr/bin/id \"$@\"\n");
    write_exec(
        &e.bin.join("podman"),
        &format!(
            r#"#!/usr/bin/env bash
printf 'podman %s\n' "$*" >> "{log}"
case "$1" in
  info) echo /var/lib/containers/storage ;;
  run) mkdir -p "{work}/iso/bootiso"; echo anaconda > "{work}/iso/bootiso/install.iso" ;;
esac
exit 0
"#
        ),
    );
    write_exec(
        &e.bin.join("skopeo"),
        &format!(
            "#!/usr/bin/env bash\necho '{{\"Digest\": \"{DIGEST}\", \"Labels\": {{\"org.opencontainers.image.version\": \"{VERSION}\"}}}}'\n"
        ),
    );
    write_exec(&e.bin.join("cosign"), "#!/usr/bin/env bash\nexit 0\n");
    write_exec(&e.bin.join("image-builder"), "#!/usr/bin/env bash\nexit 0\n");
    // curl is only probed for on the --keyless path: a stand-in that reaches nothing
    write_exec(&e.bin.join("curl"), "#!/usr/bin/env bash\necho \"curl stand-in: $*\" >&2\nexit 1\n");
    Some(e)
}

impl Env {
    fn path(&self) -> String {
        format!("{}:{}", self.bin.display(), self.tools.display())
    }
    fn cmd(&self, prog: &Path, vars: &[(&str, &str)]) -> Command {
        let mut c = clean(prog, &self.path(), self.t.path());
        c.env("PULSAR_RUST_BIN", &self.rust_bin);
        for (k, v) in vars {
            c.env(k, v);
        }
        c
    }
    fn build_iso(&self, vars: &[(&str, &str)], args: &[&str]) -> Out {
        let mut c = self.cmd(&self.iso, vars);
        c.args(["--image", "ghcr.io/arclight-digital/pulsar", "--work"]).arg(&self.work).arg("--keyless").args(args);
        run(&mut c)
    }
    fn build(&self, vars: &[(&str, &str)], args: &[&str]) -> Out {
        let o = self.build_iso(vars, args);
        assert_eq!(o.status, 0, "{}", o.output);
        o
    }
    fn log(&self) -> String {
        read(&self.log)
    }
    fn jq(&self, key: &str, file: &Path) -> String {
        run(self.cmd(Path::new("jq"), &[]).args(["-r", key]).arg(file)).output
    }
}

fn line_no(text: &str, prefix: &str) -> usize {
    text.lines().position(|l| l.starts_with(prefix)).map(|i| i + 1).expect(prefix)
}

#[test]
fn the_live_installer_is_the_default_and_bib_never_runs() {
    let Some(e) = setup() else { return };
    let o = e.build(&[], &["--variant", "vanilla"]);
    let log = e.log();
    assert!(log.lines().any(|l| l.starts_with("installer ")), "{log}");
    assert!(!log.lines().any(|l| l.starts_with("podman run")), "{log}");
    assert!(o.has(&format!("ISO for {VERSION} ({DIGEST}, installer)")), "{}", o.output);
}

#[test]
fn the_installer_is_built_from_the_resolved_digest_tagged_and_installs_follow_the_tag() {
    let Some(e) = setup() else { return };
    e.build(&[], &["--variant", "vanilla"]);
    let log = e.log();
    assert!(has_line(&log, &format!("podman pull --retry 5 ghcr.io/arclight-digital/pulsar@{DIGEST}")), "{log}");
    assert!(
        has_line(&log, &format!("podman tag ghcr.io/arclight-digital/pulsar@{DIGEST} ghcr.io/arclight-digital/pulsar:latest")),
        "{log}"
    );
    // The tag before the build, or the build would pull whatever :latest is now.
    assert!(line_no(&log, "podman tag") < line_no(&log, "installer"), "{log}");
    assert!(
        has_line(
            &log,
            &format!(
                "installer --variant vanilla --image ghcr.io/arclight-digital/pulsar:latest --target ghcr.io/arclight-digital/pulsar:latest --out {}/iso",
                e.work.display()
            )
        ),
        "{log}"
    );
}

#[test]
fn track_sets_what_installs_follow() {
    let Some(e) = setup() else { return };
    e.build(&[], &["--variant", "vanilla", "--track", "testing"]);
    assert!(e.log().contains("--target ghcr.io/arclight-digital/pulsar:testing"), "{}", e.log());
}

#[test]
fn the_iso_lands_under_the_name_the_site_links_to_with_its_sidecars() {
    let Some(e) = setup() else { return };
    e.build(&[], &["--variant", "vanilla"]);
    let name = format!("pulsar-{VERSION}-x86_64.iso");
    let iso = e.work.join("iso");
    assert!(iso.join(&name).is_file());
    assert_eq!(read(&iso.join(&name)).trim_end_matches('\n'), "live");
    assert!(!iso.join(format!("pulsar-vanilla-installer-{VERSION}.iso")).exists());
    let o = run(e.cmd(Path::new("sha256sum"), &[]).current_dir(&iso).args(["-c", &format!("{name}.sha256")]));
    assert_eq!(o.status, 0, "{}", o.output);
    let json = iso.join(format!("{name}.json"));
    assert_eq!(e.jq(".installer", &json), "installer");
    assert_eq!(e.jq(".digest", &json), DIGEST);
    assert_eq!(e.jq(".tracks", &json), "ghcr.io/arclight-digital/pulsar:latest");
}

#[test]
fn nvidia_keeps_its_own_name() {
    let Some(e) = setup() else { return };
    let mut c = e.cmd(&e.iso, &[]);
    c.args(["--image", "ghcr.io/arclight-digital/pulsar-nvidia", "--work"]).arg(&e.work).args(["--keyless", "--variant", "nvidia"]);
    let o = run(&mut c);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(e.log().contains("installer --variant nvidia --image ghcr.io/arclight-digital/pulsar-nvidia:latest"), "{}", e.log());
    assert!(e.work.join(format!("iso/pulsar-nvidia-{VERSION}-x86_64.iso")).is_file());
}

#[test]
fn pulsar_iso_kind_anaconda_falls_back_to_bib_and_the_installer_never_runs() {
    let Some(e) = setup() else { return };
    e.build(&[("PULSAR_ISO_KIND", "anaconda")], &["--variant", "vanilla"]);
    let log = e.log();
    assert!(log.lines().any(|l| l.starts_with("podman run ") && l.contains("--type anaconda-iso")), "{log}");
    assert!(!log.lines().any(|l| l.starts_with("installer ")), "{log}");
    let iso = e.work.join(format!("iso/pulsar-{VERSION}-x86_64.iso"));
    assert!(iso.is_file());
    assert_eq!(e.jq(".installer", &e.work.join(format!("iso/pulsar-{VERSION}-x86_64.iso.json"))), "anaconda");
}

#[test]
fn an_iso_an_earlier_run_left_a_no_push_build_is_never_taken_for_this_one_s() {
    let Some(e) = setup() else { return };
    write(&e.work.join("iso/aaa/old.iso"), "stale\n");
    e.build(&[("PULSAR_ISO_KIND", "anaconda")], &["--variant", "vanilla"]);
    assert_eq!(read(&e.work.join(format!("iso/pulsar-{VERSION}-x86_64.iso"))).trim_end_matches('\n'), "anaconda");
    assert!(!e.work.join("iso/aaa/old.iso").exists());
}

#[test]
fn an_unknown_kind_stops_before_anything_is_pulled() {
    let Some(e) = setup() else { return };
    let o = e.build_iso(&[], &["--variant", "vanilla", "--kind", "live"]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("installer or anaconda"), "{}", o.output);
    assert!(!e.log.exists());
}

#[test]
fn the_installer_kind_refuses_to_start_without_image_builder() {
    let Some(e) = setup() else { return };
    std::fs::remove_file(e.bin.join("image-builder")).expect("rm");
    // The real one, if this host has it, must not count: the PATH here is
    // the stand-ins and the links, which never hold it.
    let o = e.build_iso(&[], &["--variant", "vanilla"]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("missing: image-builder"), "{}", o.output);
    assert!(!e.log.exists());
}

// ---------------------------------------------------------------------------
// Nothing on the live ISO installs by itself. The Anaconda ISOs before
// e2fbff7 erased every disk unasked; the live installer has no kickstart, and
// the only thing that can run the backend is the app, after a person has
// picked a disk and confirmed.
// ---------------------------------------------------------------------------

/// The files a search reads: every regular file under each path (symlinks in
/// folders not followed), and the path itself when it is a file
fn files_under(paths: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        for x in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = x.path();
            match std::fs::symlink_metadata(&p) {
                Ok(m) if m.is_dir() => walk(&p, out),
                Ok(m) if m.is_file() => out.push(p),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            walk(p, &mut out);
        } else {
            out.push(p.clone());
        }
    }
    out
}

#[test]
fn the_live_iso_starts_the_app_and_nothing_else_starts_the_install_backend() {
    let real = repo();
    let inst = real.join("system_files.installer");
    let cfi = real.join("Containerfile.installer");
    // Every file in the live overlay and its Containerfile that names the
    // backend: the polkit action that binds it, and the Containerfile that
    // checks the image has it. No unit, no autostart, no script.
    let mut refs: Vec<String> = files_under(&[inst.clone(), cfi.clone()])
        .into_iter()
        .filter(|f| {
            let b = std::fs::read(f).unwrap_or_default();
            let s = String::from_utf8_lossy(&b);
            s.contains("pulsar-install-system") || s.contains("pulsar-install-disk")
        })
        .map(|p| p.display().to_string())
        .collect();
    refs.sort();
    let mut want = vec![
        cfi.display().to_string(),
        inst.join("usr/share/polkit-1/actions/digital.arclight.pulsar.install.policy").display().to_string(),
    ];
    want.sort();
    assert_eq!(refs, want);
    // What starts on login is the GUI, with no arguments.
    assert!(file_has_line(&inst.join("etc/xdg/autostart/digital.arclight.Pulsar.Installer.desktop"), "Exec=pulsar-installer"));
    // No kickstart anywhere in the live build (its builder is rust/pulsar-iso).
    for f in files_under(&[inst, cfi, real.join("rust/pulsar-iso/src/build_installer_iso.rs")]) {
        let s = String::from_utf8_lossy(&std::fs::read(&f).unwrap_or_default()).to_lowercase();
        for w in ["kickstart", "inst.ks", "clearpart", "autopart"] {
            // inst.ks as written: the dot is a dot
            assert!(!s.contains(w), "{} names {w}", f.display());
        }
    }
}

#[test]
fn the_iso_s_boot_menu_is_pulsar_s_no_fedora_version_nothing_it_can_t_do_each_entry_boots_the_live_system() {
    let yaml = read(&repo().join("system_files.installer/usr/lib/image-builder/bootc/iso.yaml"));
    // image-builder's own menu said "Install Pulsar 44" (os-release's
    // VERSION_ID, which is Fedora's) and offered Anaconda's rescue mode
    let names: Vec<&str> = yaml.lines().filter(|l| l.starts_with("    - name: ")).collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(has_line(&yaml, "    - name: \"Install Pulsar\""));
    assert!(!names.iter().any(|n| n.chars().any(|c| c.is_ascii_digit()) || n.contains("Rescue") || n.contains("rescue")));
    // every entry boots the live kernel with the live arguments, plus its own
    assert_eq!(yaml.lines().filter(|l| l.starts_with("      linux: \"${kernelpath} ${root}")).count(), 3);
    assert_eq!(yaml.lines().filter(|l| *l == "      initrd: \"${initrdpath}\"").count(), 3);
    // quiet and rhgb belong on the normal entries, never in shared kernel_args,
    // so basic graphics mode shows live boot output and blocks GPU module probes
    assert!(!has_line(&yaml, "  - \"quiet\"") && !has_line(&yaml, "  - \"rhgb\""), "{yaml}");
    assert!(has_line(&yaml, "      linux: \"${kernelpath} ${root} quiet rhgb\""), "{yaml}");
    assert!(
        has_line(
            &yaml,
            "      linux: \"${kernelpath} ${root} nomodeset plymouth.enable=0 module_blacklist=nouveau,nvidia,nvidia_drm,nvidia_modeset,nvidia_uvm\""
        ),
        "{yaml}"
    );
}

// live_shell_check VERSION: Containerfile.installer's check of the live
// extension's shell-version, run as written against the repo's metadata.json,
// with `gnome-shell --version` answering VERSION
fn live_shell_check(e: &Env, version: &str) -> Out {
    let ext = "/usr/share/gnome-shell/extensions/pulsar-live@arclight.digital";
    let cf = read(&e.real.join("Containerfile.installer"));
    let mut body = String::new();
    let mut on = false;
    for l in cf.lines() {
        if !on && l.starts_with("RUN EXT=/usr/share/gnome-shell/extensions/pulsar-live@") {
            on = true;
        }
        if on {
            body.push_str(l);
            body.push('\n');
            if !l.ends_with('\\') {
                break;
            }
        }
    }
    assert!(!body.is_empty(), "no shell-version check in Containerfile.installer");
    let body = body.trim_end_matches('\n');
    let body = body.strip_prefix("RUN ").unwrap_or(body);
    let body = body.replace(ext, &format!("{}/system_files.installer{ext}", e.real.display()));
    write_exec(&e.bin.join("gnome-shell"), &format!("#!/usr/bin/env bash\necho \"GNOME Shell {version}\"\n"));
    run(e.cmd(Path::new("bash"), &[]).args(["-c", &body]))
}

#[test]
fn the_live_session_s_extension_declares_the_shell_the_image_carries_and_the_build_checks_it() {
    let Some(e) = setup() else { return };
    // the same versions as the theme extension, which the main image's build
    // checks against its Shell and the theme gate runs on
    let live = e.real.join("system_files.installer/usr/share/gnome-shell/extensions/pulsar-live@arclight.digital/metadata.json");
    let theme = e.real.join("system_files/usr/share/gnome-shell/extensions/pulsar-theme@arclight.digital/metadata.json");
    let jqc = |f: &Path| run(e.cmd(Path::new("jq"), &[]).args(["-c", ".\"shell-version\""]).arg(f)).output;
    let declared = jqc(&live);
    assert_eq!(declared, jqc(&theme));
    let majors: Vec<u32> = serde_json::from_str::<Vec<String>>(declared.trim())
        .expect("shell-version JSON array")
        .into_iter()
        .map(|s| s.parse::<u32>().expect("numeric shell major"))
        .collect();
    assert!(!majors.is_empty(), "{declared}");
    for m in &majors {
        let o = live_shell_check(&e, &format!("{m}.1"));
        assert_eq!(o.status, 0, "shell {m}.1: {}", o.output);
    }
    let next = majors.iter().copied().max().unwrap() + 1;
    let o = live_shell_check(&e, &format!("{next}.0"));
    assert_eq!(o.status, 1, "{}", o.output);
    assert_eq!(
        o.output.lines().find(|l| !l.is_empty()).unwrap_or(""),
        format!("FATAL: the pulsar-live extension does not declare GNOME Shell {next}")
    );
}

// ---------------------------------------------------------------------------
// The host must know every SELinux type the image labels with: osbuild relabels
// the live tree on the host, and the kernel refuses a label whose type the
// host's loaded policy lacks. These run the real build-installer-iso.sh with
// podman, skopeo, setenforce and image-builder stubbed, and a fake selinuxfs:
// its context file is /dev/full for a policy that rejects every label, a plain
// file for one that takes them all.
// ---------------------------------------------------------------------------

// enforce: 1 | 0 | none;  policy: knows | lacks. The PULSAR_SELINUXFS it sets.
fn policy_setup(e: &Env, enforce: &str, policy: &str) -> String {
    let fs = e.t.join("selinuxfs");
    std::fs::create_dir_all(&fs).expect("selinuxfs");
    let _ = std::fs::remove_file(fs.join("enforce"));
    if enforce != "none" {
        write(&fs.join("enforce"), &format!("{enforce}\n"));
    }
    let _ = std::fs::remove_file(fs.join("context"));
    match policy {
        "lacks" => std::os::unix::fs::symlink("/dev/full", fs.join("context")).expect("ln"),
        _ => write(&fs.join("context"), ""),
    }
    let log = e.log.display();
    // the installer image's file_contexts, with a context repeated
    write_exec(
        &e.bin.join("podman"),
        &format!(
            r#"#!/usr/bin/env bash
printf 'podman %s\n' "$*" >> "{log}"
case "$1" in
  run)
    case "$*" in
      *flatpak-defaults*) [ -n "${{SEED_FAILS:-}}" ] && exit 1; exit 0 ;;
    esac
    [ -n "${{RUN_FAILS:-}}" ] && exit 1
    printf '/usr/bin/a\tsystem_u:object_r:bin_t:s0\n/usr/lib/systemd/system-generators/systemd-clonesetup-generator\t--\tsystem_u:object_r:systemd_clonesetup_generator_exec_t:s0\n/usr/bin/b\tsystem_u:object_r:bin_t:s0\n/dev/x\t<<none>>\n' ;;
  image) [ "$2" = inspect ] && echo 1000 ;;
esac
exit 0
"#
        ),
    );
    write_exec(&e.bin.join("setenforce"), &format!("#!/usr/bin/env bash\nprintf 'setenforce %s\\n' \"$*\" >> \"{log}\"\n"));
    write_exec(
        &e.bin.join("image-builder"),
        &format!(
            r#"#!/usr/bin/env bash
printf 'image-builder %s\n' "$*" >> "{log}"
[ -z "${{IB_FAIL:-}}" ] || exit 1
while [ $# -gt 0 ]; do [ "$1" = --output-dir ] && touch "$2/out.iso"; shift; done
"#
        ),
    );
    fs.display().to_string()
}

fn installer_build(e: &Env, fs: &str, vars: &[(&str, &str)], want: i32) -> Out {
    let mut c = e.cmd(&e.real.join("scripts/build-installer-iso.sh"), vars);
    c.env("PULSAR_SELINUXFS", fs).arg("--out").arg(e.t.join("out"));
    let o = run(&mut c);
    assert_eq!(o.status, want, "{}", o.output);
    o
}

#[test]
fn the_installer_app_is_the_image_s_rust_program_on_the_live_session_s_path_an_image_without_it_makes_no_installer() {
    let real = repo();
    assert!(image_installs_rust("pulsar-installer"));
    // nothing copies an app of its own into the installer: the build's context
    // has none, and Containerfile.installer takes the image's
    assert!(!read(&real.join("rust/pulsar-iso/src/build_installer_iso.rs")).contains("scripts/pulsar-installer"));
    let cfi = read(&real.join("Containerfile.installer"));
    assert!(!cfi.lines().any(|l| l.starts_with("COPY ") && l.contains("pulsar-installer")));
    // checked with the backend, before anything else of the installer is set up
    assert!(cfi.contains("for b in pulsar-install-system pulsar-install-disk pulsar-installer; do"));
    // and started by name, as the autostart and desktop files run it
    assert!(has_line(&cfi, "    ln -s ../libexec/pulsar/pulsar-installer /usr/bin/pulsar-installer && \\"));
    assert!(file_has_line(
        &real.join("system_files.installer/usr/share/applications/digital.arclight.Pulsar.Installer.desktop"),
        "Exec=pulsar-installer"
    ));
}

#[test]
fn the_installer_s_backend_is_the_image_s_rust_programs_and_an_image_without_them_makes_no_installer() {
    let real = repo();
    assert!(image_installs_rust("pulsar-install-system"));
    assert!(image_installs_rust("pulsar-install-disk"));
    // the installer build copies no backend of its own, and checks the image's
    // before anything else of the installer is set up
    let cfi = read(&real.join("Containerfile.installer"));
    assert!(!cfi.lines().any(|l| l.starts_with("COPY ")
        && (l.contains("pulsar-install-system") || l.contains("pulsar-install-disk"))));
    assert!(cfi.contains("for b in pulsar-install-system pulsar-install-disk pulsar-installer; do"));
    assert!(cfi.contains(r#"test -x "/usr/libexec/pulsar/${b}" ||"#));
    // the app runs it from there, and pkexec allows it there
    assert!(read(&real.join("rust/pulsar-installer/src/lib.rs")).contains(
        r#"let backend = env_str("PULSAR_INSTALL_SYSTEM").unwrap_or_else(|| "/usr/libexec/pulsar/pulsar-install-system".into());"#
    ));
    assert!(read(&real.join("system_files.installer/usr/share/polkit-1/actions/digital.arclight.pulsar.install.policy")).contains(
        r#"<annotate key="org.freedesktop.policykit.exec.path">/usr/libexec/pulsar/pulsar-install-system</annotate>"#
    ));
}

#[test]
fn a_host_whose_policy_lacks_the_image_s_types_is_refused_before_image_builder_and_told_which() {
    let Some(e) = setup() else { return };
    let fs = policy_setup(&e, "1", "lacks");
    let o = installer_build(&e, &fs, &[], 1);
    assert!(o.has("lacks 2 type(s) the image labels with: bin_t systemd_clonesetup_generator_exec_t"), "{}", o.output);
    assert!(o.has("PULSAR_ISO_PERMISSIVE=1"), "{}", o.output);
    assert!(!e.log().lines().any(|l| l.starts_with("image-builder")));
    assert!(!e.log().lines().any(|l| l.starts_with("setenforce")));
}

#[test]
fn pulsar_iso_permissive_1_permissive_for_the_whole_image_builder_run_enforcing_again_after() {
    let Some(e) = setup() else { return };
    let fs = policy_setup(&e, "1", "lacks");
    installer_build(&e, &fs, &[("PULSAR_ISO_PERMISSIVE", "1")], 0);
    let seq: Vec<String> = e
        .log()
        .lines()
        .filter(|l| l.starts_with("setenforce") || l.starts_with("image-builder"))
        .map(|l| l.splitn(3, ' ').take(2).collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(seq, ["setenforce 0", "image-builder build", "setenforce 1"]);
    assert!(e.t.join(format!("out/pulsar-vanilla-installer-{VERSION}.iso")).is_file());
}

#[test]
fn an_image_builder_that_fails_still_leaves_the_host_enforcing() {
    let Some(e) = setup() else { return };
    let fs = policy_setup(&e, "1", "lacks");
    installer_build(&e, &fs, &[("IB_FAIL", "1"), ("PULSAR_ISO_PERMISSIVE", "1")], 1);
    assert_eq!(e.log().lines().filter(|l| l.starts_with("setenforce")).last(), Some("setenforce 1"));
}

#[test]
fn the_labels_are_read_from_the_installer_image_not_the_base() {
    let Some(e) = setup() else { return };
    let fs = policy_setup(&e, "1", "lacks");
    installer_build(&e, &fs, &[], 1);
    // a line that starts podman run --rm --pull=never and goes on to localhost/pulsar-installer:build and file_contexts
    assert!(
        e.log().lines().any(|l| l
            .strip_prefix("podman run --rm --pull=never ")
            .and_then(|r| r.find(" localhost/pulsar-installer:build ").map(|i| &r[i..]))
            .map(|r| r.contains("file_contexts"))
            .unwrap_or(false)),
        "{}",
        e.log()
    );
}

#[test]
fn a_host_that_knows_every_type_builds_enforcing_whatever_pulsar_iso_permissive_says() {
    let Some(e) = setup() else { return };
    let fs = policy_setup(&e, "1", "knows");
    installer_build(&e, &fs, &[("PULSAR_ISO_PERMISSIVE", "1")], 0);
    assert!(!e.log().lines().any(|l| l.starts_with("setenforce")));
    assert!(e.log().lines().any(|l| l.starts_with("image-builder build ")));
}

#[test]
fn a_host_already_permissive_or_without_selinux_builds_without_checking_or_switching() {
    let Some(e) = setup() else { return };
    for enforce in ["0", "none"] {
        write(&e.log, "");
        let _ = std::fs::remove_dir_all(e.t.join("out"));
        let fs = policy_setup(&e, enforce, "lacks");
        installer_build(&e, &fs, &[], 0);
        let log = e.log();
        assert!(!log.lines().any(|l| l.starts_with("setenforce")), "{log}");
        assert!(!log.contains("file_contexts"), "{log}");
        assert!(log.lines().any(|l| l.starts_with("image-builder build ")), "{log}");
    }
}

#[test]
fn an_installer_image_whose_file_contexts_can_t_be_read_stops_the_build() {
    let Some(e) = setup() else { return };
    let fs = policy_setup(&e, "1", "knows");
    let o = installer_build(&e, &fs, &[("PULSAR_ISO_PERMISSIVE", "1"), ("RUN_FAILS", "1")], 1);
    assert!(o.has("could not read the installer image's file_contexts"), "{}", o.output);
    assert!(!e.log().lines().any(|l| l.starts_with("image-builder")));
}

#[test]
fn flatpak_seed_runs_before_podman_build_and_its_failure_stops_the_build() {
    let Some(e) = setup() else { return };
    let fs = policy_setup(&e, "0", "knows");
    installer_build(&e, &fs, &[], 0);
    let log = e.log();
    let seed = log.lines().position(|l| l.starts_with("podman run ") && l.contains("flatpak-defaults") && l.contains("--only core"));
    let build = log.lines().position(|l| l.starts_with("podman build "));
    assert!(seed.is_some() && build.is_some() && seed < build, "{log}");

    write(&e.log, "");
    let _ = std::fs::remove_dir_all(e.t.join("out"));
    let o = installer_build(&e, &fs, &[("SEED_FAILS", "1")], 1);
    assert!(o.has("podman run failed"), "{}", o.output);
    assert!(!e.log().lines().any(|l| l.starts_with("podman build ")), "{}", e.log());
}
