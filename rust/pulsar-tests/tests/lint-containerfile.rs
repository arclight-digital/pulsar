// Ported from tests/lint-containerfile.bats.
// Tests for scripts/lint-containerfile.sh, the check step that reads the
// shell inside every RUN before a build pays for it.
//
// The bug: the login step installed glib2-devel for its resource compiler and
// removed it again. Its libmount-devel came at util-linux 2.41.6 and upgraded
// the base's 2.41.5 under the image, and dnf5 remove never took the upgrade
// back, so the 44.20261029.0 nightly died at the step's package-set check.
//
// Pinned here: a RUN that installs a package and removes it again is refused,
// versioned spec or not; removing a package the base ships is not; and the
// shipped Containerfiles pass.
//
// The folder lint-containerfile.sh runs from: PULSAR_GATE_SCRIPTS, or the
// checkout's entries: links to scripts/launch, which starts
// rust/pulsar-launch, which runs rust/pulsar-gate (the build PULSAR_GATE_BIN
// names when it is set).

#[path = "common/slice6.rs"]
mod slice6;
use slice6::*;
use std::path::{Path, PathBuf};

struct Env {
    dir: TmpDir,
    cf: PathBuf,
    path: String,
}

fn setup() -> Env {
    let dir = TmpDir::new();
    let bin = dir.join("tools");
    let mut tools =
        vec!["bash", "sh", "env", "cat", "grep", "sed", "find", "sort", "sha256sum", "mkdir", "dirname", "basename", "head", "mktemp", "rm"];
    tools.extend_from_slice(LAUNCH_TOOLS);
    links(&bin, &tools);
    Env { cf: dir.join("Containerfile"), path: bin.display().to_string(), dir }
}

fn lint_path() -> PathBuf {
    let scripts = var("PULSAR_GATE_SCRIPTS").map(PathBuf::from).unwrap_or_else(|| repo().join("scripts"));
    scripts.join("lint-containerfile.sh")
}

fn lint(e: &Env, files: &[&Path]) -> Out {
    let mut c = clean(lint_path(), &e.path, e.dir.path());
    launch_env(&mut c);
    c.args(files);
    run(&mut c)
}

#[test]
fn regression_a_run_that_installs_a_tool_and_removes_it_again_is_refused_and_says_what_to_do() {
    let e = setup();
    write(
        &e.cf,
        r#"FROM scratch
RUN set -eu; \
    glib="$(rpm -q --qf '%{VERSION}-%{RELEASE}' glib2)"; \
    dnf5 install -y --enablerepo=updates-archive "glib2-devel-${glib}"; \
    glib-compile-resources --version; \
    dnf5 remove -y glib2-devel
"#,
    );
    let o = lint(&e, &[&e.cf]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(o.has(&format!("{}:2: RUN installs glib2-devel and removes it again", e.cf.display())), "{}", o.output);
    assert!(o.has("dnf5 download"), "{}", o.output);
}

#[test]
fn an_unversioned_tool_among_packages_that_stay_is_caught_too() {
    let e = setup();
    write(
        &e.cf,
        "FROM scratch\nRUN dnf5 install -y adw-gtk3-theme libjxl-utils && cjxl in.png out.jxl && dnf5 remove -y libjxl-utils\n",
    );
    let o = lint(&e, &[&e.cf]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(o.has("RUN installs libjxl-utils and removes it again"), "{}", o.output);
    assert!(!o.has("adw-gtk3-theme"), "{}", o.output);
}

#[test]
fn removing_a_package_the_base_ships_is_not_a_temporary_install() {
    let e = setup();
    write(
        &e.cf,
        "FROM scratch\nRUN dnf5 install -y gamemode mangohud && \\\n    dnf5 remove -y gnome-shell-extension-background-logo || true\n",
    );
    let o = lint(&e, &[&e.cf]);
    assert_eq!(o.status, 0, "{}", o.output);
}

#[test]
fn a_package_installed_in_one_run_and_removed_in_another_is_a_separate_decision_not_flagged() {
    let e = setup();
    write(&e.cf, "FROM scratch\nRUN dnf5 install -y foo\nRUN dnf5 remove -y foo\n");
    let o = lint(&e, &[&e.cf]);
    assert_eq!(o.status, 0, "{}", o.output);
}

#[test]
fn a_package_that_only_shares_a_prefix_or_is_a_subpackage_is_not_the_one_removed() {
    let e = setup();
    write(&e.cf, "FROM scratch\nRUN dnf5 install -y glib2-develop glib2-devel-docs && dnf5 remove -y glib2-devel\n");
    let o = lint(&e, &[&e.cf]);
    assert_eq!(o.status, 0, "{}", o.output);
}

#[test]
fn the_shipped_containerfiles_install_no_tool_only_to_remove_it() {
    let e = setup();
    let o = lint(&e, &[&repo().join("Containerfile"), &repo().join("Containerfile.nvidia")]);
    assert_eq!(o.status, 0, "{}", o.output);
}

// the image of each line that is FROM ghcr.io/arclight-digital/pulsar-rust@sha256:<64 hex>, with or without AS rust
fn pin(path: &Path) -> Vec<String> {
    read(path)
        .lines()
        .filter_map(|l| {
            let r = l.strip_prefix("FROM ")?;
            let r = r.strip_suffix(" AS rust").unwrap_or(r);
            let h = r.strip_prefix("ghcr.io/arclight-digital/pulsar-rust@sha256:")?;
            (h.len() == 64 && h.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))).then(|| r.to_string())
        })
        .collect()
}

#[test]
fn containerfile_nvidia_s_rust_stage_and_the_shader_render_image_are_the_toolchain_the_containerfile_pins() {
    // second and third copies of the pin (the repo-key nvidia's phase 0 runs;
    // shader-preview's render-wallpapers), which a toolchain move must move too
    let want = pin(&repo().join("Containerfile"));
    assert_eq!(want.len(), 1, "{want:?}");
    assert_eq!(pin(&repo().join("Containerfile.nvidia")), want);
    assert_eq!(pin(&repo().join("scripts/shader-render.Containerfile")), want);
}

#[test]
fn run_s_own_flags_are_not_shell_mount_before_a_for_loop_is_fine_an_indented_comment_hides_no_broken_shell_after_it() {
    let e = setup();
    write(
        &e.cf,
        "FROM scratch\nRUN --mount=type=bind,source=a,target=/run/a \\\n    for i in 1 2; do echo \"$i\"; done\n",
    );
    let o = lint(&e, &[&e.cf]);
    assert_eq!(o.status, 0, "{}", o.output);
    write(&e.cf, "FROM scratch\nRUN echo a; \\\n    # a note \\\n    if then fi\n");
    let o = lint(&e, &[&e.cf]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(o.has("RUN body is not valid shell"), "{}", o.output);
}

#[test]
fn fedora_version_is_consistent_across_the_repo() {
    let r = repo();
    let arg_fedora = |path: &Path| -> String {
        read(path)
            .lines()
            .find_map(|l| l.strip_prefix("ARG FEDORA_VERSION="))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .expect(&format!("ARG FEDORA_VERSION in {}", path.display()))
            .to_string()
    };
    let want = arg_fedora(&r.join("Containerfile"));
    assert_eq!(arg_fedora(&r.join("Containerfile.nvidia")), want, "Containerfile.nvidia FEDORA_VERSION drifted");
    assert_eq!(arg_fedora(&r.join("Containerfile.rpi")), want, "Containerfile.rpi FEDORA_VERSION drifted");

    let tc = read(&r.join("rust/toolchain/Containerfile"));
    let tc_want = format!("FROM quay.io/fedora/fedora:{want}@sha256:");
    assert!(tc.lines().any(|l| l.starts_with(&tc_want)), "rust/toolchain/Containerfile must pin Fedora {want}");

    let distrobox = read(&r.join("system_files/usr/share/pulsar/distrobox.ini"));
    let db_want = format!("image=registry.fedoraproject.org/fedora-toolbox:{want}");
    assert!(distrobox.lines().any(|l| l.trim() == db_want), "distrobox.ini must reference fedora-toolbox:{want}");

    let os_rel = read(&r.join("system_files/usr/lib/os-release"));
    assert!(os_rel.lines().any(|l| l == format!("VERSION_ID={want}")), "system_files/usr/lib/os-release VERSION_ID must match {want}");
}

#[test]
fn toolchain_containerfile_matches_workspace_cargo_dependencies() {
    use std::collections::BTreeSet;
    let r = repo();
    let tc = read(&r.join("rust/toolchain/Containerfile"));
    let crate_re = regex::Regex::new(r"crate\(([A-Za-z0-9_-]+)/([^)]+)\)").unwrap();
    let mut tc_crates: BTreeSet<String> = BTreeSet::new();
    for cap in crate_re.captures_iter(&tc) {
        tc_crates.insert(cap[1].to_string());
    }
    assert!(!tc_crates.is_empty(), "parsed zero crate(...) entries from rust/toolchain/Containerfile");

    let lock = read(&r.join("rust/Cargo.lock"));
    let lock_re = regex::Regex::new(r#"(?m)^name = "([^"]+)""#).unwrap();
    let locked: BTreeSet<String> = lock_re.captures_iter(&lock).map(|c| c[1].to_string()).collect();

    let dead: Vec<&String> = tc_crates.iter().filter(|c| !locked.contains(*c)).collect();
    assert!(dead.is_empty(), "rust/toolchain/Containerfile lists crates absent from rust/Cargo.lock: {dead:?}");

    // Collect every non-path direct dependency across rust/*/Cargo.toml.
    let pkg_re = regex::Regex::new(r#"package\s*=\s*"([^"]+)""#).unwrap();
    let mut direct: BTreeSet<String> = BTreeSet::new();
    for entry in std::fs::read_dir(r.join("rust")).unwrap() {
        let p = entry.unwrap().path().join("Cargo.toml");
        if !p.is_file() {
            continue;
        }
        let mut in_deps = false;
        for raw in read(&p).lines() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                in_deps = matches!(line, "[dependencies]" | "[dev-dependencies]" | "[build-dependencies]");
                continue;
            }
            if !in_deps {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let k = k.trim();
            let v = v.trim();
            if k.is_empty() || v.contains("path =") || v.contains("path=") {
                continue;
            }
            let pkg = pkg_re.captures(v).map(|c| c[1].to_string()).unwrap_or_else(|| k.to_string());
            direct.insert(pkg);
        }
    }
    let missing: Vec<&String> = direct.iter().filter(|c| !tc_crates.contains(*c)).collect();
    assert!(
        missing.is_empty(),
        "direct workspace dependencies missing from rust/toolchain/Containerfile: {missing:?}"
    );
}
