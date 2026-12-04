//! rpm-sbom: the SBOM attached to every published image, and what
//! `pulsar sbom` prints on a running system.
//!
//! It replaced syft, which needed more than 16GB to scan this image, so this
//! program rather than a widely used scanner is what has to emit valid SPDX.
//! Its output feeds publish.sh's package-count check, sbom-changelog.sh's diff
//! and anyone running `oras discover` on an image, and until this file nothing
//! ran it: publish-stage.bats replaces it with a stub.
//!
//! The program is rust/rpm-sbom, run from PULSAR_RPM_SBOM (rust/target/release/
//! rpm-sbom once built, or /usr/libexec/pulsar/rpm-sbom). Without it every
//! case skips. The crate's own tests (rust/rpm-sbom/tests) run in every
//! build, on a stand-in jq, since the toolchain has none; this file is the
//! one test of the document real jq makes.
//!
//! podman and rpm are stubs, and what they answer is real. The package lines
//! below were printed by rpm 6.0.2 on Fedora 44 with the original's own --qf:
//! tab-separated, "(none)" for a missing epoch, and gpg-pubkey with "(none)" for
//! its arch and "pubkey" for its license, which is how rpm lists an imported
//! signing key. The stub refuses any other query format, so a change to the
//! query cannot keep passing against output it would no longer get.
//! PATH holds the stubs and links to the tools the program and the stubs
//! use, nothing else. (Port of tests/rpm-sbom.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use serde_json::Value;
use slice7::*;

const DIGEST_REAL: &str = "sha256:05e3c351a7e762aca8fb067a9a92c1f775a7c4fbb1382c97cdd87bd6fb5b162c";
const REF: &str = "ghcr.io/arclight-digital/pulsar:44";
const TOOLS: &[&str] = &["bash", "env", "cat", "jq", "awk", "wc", "date", "sed", "tr", "sort", "head", "printf"];

struct Env {
    t: Tmp,
    sbom: String,
    path: String,
}

/// None when PULSAR_RPM_SBOM names no program: the case skips
fn setup() -> Option<Env> {
    let sbom = std::env::var("PULSAR_RPM_SBOM").unwrap_or_default();
    if sbom.is_empty() || !std::path::Path::new(&sbom).is_file() {
        pulsar_tests::skip("needs the program: PULSAR_RPM_SBOM=<the built rpm-sbom>");
        return None;
    }
    let t = Tmp::new();
    let bin = t.join("bin");
    std::fs::write(t.join("calls"), "").expect("calls");
    // The database. A signed-key pair, an epoch on two packages, a noarch one,
    // and libstdc++, whose name is not a legal SPDX id as it stands.
    let rows = [
        ["bash", "(none)", "5.3.9", "3.fc44", "x86_64", "GPL-3.0-or-later"],
        ["gpg-pubkey", "(none)", "e9a491a3de247814e7e067eae06f8ecdd651ff2e", "5dadbbc1", "(none)", "pubkey"],
        ["fonts-filesystem", "1", "5.0.0", "2.fc44", "noarch", "MIT"],
        ["NetworkManager", "1", "1.56.1", "2.fc44", "x86_64", "GPL-2.0-or-later AND LGPL-2.1-or-later"],
        ["gpg-pubkey", "(none)", "79bdb88f9bbf73910fd4095b6a2af96194843c65", "5dadbc64", "(none)", "pubkey"],
        ["libstdc++", "(none)", "16.2.1", "2.fc44", "x86_64", "GPL-3.0-or-later AND LGPL-3.0-or-later"],
    ];
    let db: String = rows.iter().map(|r| r.join("\t") + "\n").collect();
    std::fs::write(t.join("rpmdb"), db).expect("rpmdb");
    stub(
        &bin,
        "rpm",
        "#!/usr/bin/env bash\necho \"rpm $*\" >> \"${CALLS}\"\n[ \"$1 $2 $3\" = \"-qa --qf ${WANT_QF}\" ] || { echo \"rpm stub: unexpected query: $*\" >&2; exit 1; }\ncat \"${RPMDB}\"\n",
    );
    // `podman image inspect REF --format '{{.Digest}}'` prints the digest and a
    // newline, or exits 125 for an image it does not have (both checked against
    // podman 5 on Fedora 44). `podman run ... rpm -qa` is the database above.
    stub(
        &bin,
        "podman",
        r#"#!/usr/bin/env bash
echo "podman $*" >> "${CALLS}"
case "$1" in
  image)
    [ -n "${DIGEST:-}" ] || { echo "Error: $3: image not known" >&2; exit 125; }
    printf '%s\n' "${DIGEST}" ;;
  run)
    shift
    [ "$1 $2 $3" = "--rm --network=none ${REF_WANT}" ] || { echo "podman stub: unexpected run: $*" >&2; exit 1; }
    shift 3
    exec "$@" ;;
  *) exit 125 ;;
esac
"#,
    );
    let available: Vec<&str> = TOOLS
        .iter()
        .copied()
        .filter(|x| ["/usr/bin", "/bin"].iter().any(|d| std::path::Path::new(d).join(x).exists()))
        .collect();
    tool_links(&t.join("tools"), &available);
    let path = format!("{}:{}", t.s("bin"), t.s("tools"));
    Some(Env { t, sbom, path })
}

impl Env {
    fn vars(&self, digest: &str, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        // The query exactly as the program writes it: rpm and not the shell turns
        // these \t and \n into bytes.
        let mut v: Vec<(String, String)> = vec![
            ("CALLS".into(), self.t.s("calls")),
            ("RPMDB".into(), self.t.s("rpmdb")),
            ("WANT_QF".into(), r"%{NAME}\t%{EPOCH}\t%{VERSION}\t%{RELEASE}\t%{ARCH}\t%{LICENSE}\n".into()),
            ("DIGEST".into(), digest.into()),
            ("REF_WANT".into(), REF.into()),
        ];
        v.extend(extra.iter().map(|(k, x)| (k.to_string(), x.to_string())));
        v
    }
    /// the program, which must succeed; its document and its stderr
    fn sbom_with(&self, args: &[&str], digest: &str, extra: &[(&str, &str)]) -> (Value, String) {
        let vars = self.vars(digest, extra);
        let mut vr: Vec<(&str, &str)> = vars.iter().map(|(k, x)| (k.as_str(), x.as_str())).collect();
        // unset SOURCE_DATE_EPOCH CONTAINER_RUNTIME: emptied unless a case sets it
        if !extra.iter().any(|(k, _)| *k == "SOURCE_DATE_EPOCH") {
            vr.push(("SOURCE_DATE_EPOCH", ""));
        }
        let r = run_sep_unset(&self.sbom, args, &self.path, &vr, &["CONTAINER_RUNTIME"]);
        assert_eq!(r.status, 0, "status {}: {}", r.status, r.stderr);
        (serde_json::from_str(&r.output).expect("a JSON document"), r.stderr)
    }
    fn sbom(&self, args: &[&str]) -> Value {
        self.sbom_with(args, DIGEST_REAL, &[]).0
    }
    fn calls(&self) -> String {
        std::fs::read_to_string(self.t.join("calls")).expect("calls")
    }
}

/// run_sep, with these variables removed and an empty value meaning unset
fn run_sep_unset(prog: &str, args: &[&str], path_var: &str, env: &[(&str, &str)], unset: &[&str]) -> RanSep {
    let mut keep: Vec<(&str, &str)> = Vec::new();
    let mut gone: Vec<&str> = unset.to_vec();
    for (k, v) in env {
        if v.is_empty() && *k == "SOURCE_DATE_EPOCH" {
            gone.push(k);
        } else {
            keep.push((k, v));
        }
    }
    // env -u for each: the child never sees them
    let mut a: Vec<String> = Vec::new();
    for g in &gone {
        a.push("-u".into());
        a.push(g.to_string());
    }
    a.push(prog.into());
    a.extend(args.iter().map(|s| s.to_string()));
    let ar: Vec<&str> = a.iter().map(String::as_str).collect();
    let env_bin = std::path::Path::new(path_var.rsplit(':').next().unwrap_or("")).join("env");
    run_sep(&env_bin.to_string_lossy(), &ar, path_var, &keep)
}

fn names(d: &Value) -> String {
    d["packages"].as_array().expect("packages").iter().map(|p| p["name"].as_str().unwrap_or("")).collect::<Vec<_>>().join(" ")
}

fn pkg<'a>(d: &'a Value, name: &str) -> &'a Value {
    d["packages"].as_array().expect("packages").iter().find(|p| p["name"] == name).expect("the package")
}

#[test]
fn an_image_is_described_as_an_spdx_2_3_document_one_package_per_rpm() {
    let Some(e) = setup() else { return };
    let d = e.sbom(&[REF]);
    assert_eq!(d["spdxVersion"], "SPDX-2.3");
    assert_eq!(d["dataLicense"], "CC0-1.0");
    assert_eq!(d["SPDXID"], "SPDXRef-DOCUMENT");
    assert_eq!(d["name"], REF);
    let creators: Vec<&str> = d["creationInfo"]["creators"].as_array().expect("creators").iter().map(|c| c.as_str().unwrap_or("")).collect();
    assert_eq!(creators.join(","), "Tool: pulsar-rpm-sbom,Organization: Arclight");
    assert_eq!(names(&d), "bash fonts-filesystem NetworkManager libstdc++");
    // package-only, as the header promises
    let pkgs = d["packages"].as_array().expect("packages");
    assert_eq!(pkgs.iter().filter(|p| p["filesAnalyzed"] != false).count(), 0);
    let mut vals: Vec<String> = pkgs
        .iter()
        .flat_map(|p| [&p["downloadLocation"], &p["licenseConcluded"], &p["copyrightText"]])
        .map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))
        .collect();
    vals.sort();
    vals.dedup();
    assert_eq!(vals.join(","), "NOASSERTION");
}

#[test]
fn the_signing_keys_rpm_keeps_in_its_database_are_not_packages_and_are_counted() {
    let Some(e) = setup() else { return };
    let (d, stderr) = e.sbom_with(&[REF], DIGEST_REAL, &[]);
    assert_eq!(d["packages"].as_array().expect("packages").iter().filter(|p| p["name"] == "gpg-pubkey").count(), 0);
    assert!(stderr.contains("excluded 2 gpg-pubkey"), "{stderr}");
}

#[test]
fn an_epoch_is_in_the_version_only_when_the_package_has_one() {
    // rpm prints "(none)"; an SBOM that kept it would say (none):5.3.9-3.fc44
    // and break every comparison sbom-changelog.sh makes.
    let Some(e) = setup() else { return };
    let d = e.sbom(&[REF]);
    assert_eq!(pkg(&d, "bash")["versionInfo"], "5.3.9-3.fc44");
    assert_eq!(pkg(&d, "NetworkManager")["versionInfo"], "1:1.56.1-2.fc44");
    assert_eq!(pkg(&d, "fonts-filesystem")["versionInfo"], "1:5.0.0-2.fc44");
    let with_none = d["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .filter(|p| p["versionInfo"].as_str().is_some_and(|v| v.contains("none")))
        .count();
    assert_eq!(with_none, 0);
}

#[test]
fn the_purl_carries_the_name_the_version_and_the_arch() {
    let Some(e) = setup() else { return };
    let d = e.sbom(&[REF]);
    assert_eq!(pkg(&d, "bash")["externalRefs"][0]["referenceLocator"], "pkg:rpm/fedora/bash@5.3.9-3.fc44?arch=x86_64");
    // Where an epoch goes is left open: the purl spec wants it as an epoch=
    // qualifier, and the program puts it in the version today.
    let purl = pkg(&d, "fonts-filesystem")["externalRefs"][0]["referenceLocator"].as_str().unwrap_or("").to_string();
    let re = regex::Regex::new(r"^pkg:rpm/fedora/fonts-filesystem@.*5\.0\.0-2\.fc44.*arch=noarch.*$").expect("fixed");
    assert!(re.is_match(&purl), "{purl}");
}

#[test]
fn the_declared_license_is_rpm_s_own_license_string() {
    let Some(e) = setup() else { return };
    let d = e.sbom(&[REF]);
    assert_eq!(pkg(&d, "NetworkManager")["licenseDeclared"], "GPL-2.0-or-later AND LGPL-2.1-or-later");
}

#[test]
fn every_package_has_a_legal_unique_spdx_id_and_the_document_describes_each_one() {
    let Some(e) = setup() else { return };
    let d = e.sbom(&[REF]);
    // SPDX ids are [A-Za-z0-9.-] after the prefix; libstdc++ has two '+'
    let legal = regex::Regex::new(r"^SPDXRef-[A-Za-z0-9.-]+$").expect("fixed");
    let mut ids: Vec<String> =
        d["packages"].as_array().expect("packages").iter().map(|p| p["SPDXID"].as_str().unwrap_or("").to_string()).collect();
    assert_eq!(ids.iter().filter(|i| !legal.is_match(i)).count(), 0, "{ids:?}");
    ids.sort();
    let mut unique = ids.clone();
    unique.dedup();
    assert_eq!(unique.len(), 4);
    let rels = d["relationships"].as_array().expect("relationships");
    assert_eq!(
        rels.iter().filter(|r| r["spdxElementId"] == "SPDXRef-DOCUMENT" && r["relationshipType"] == "DESCRIBES").count(),
        4
    );
    let mut related: Vec<String> = rels.iter().map(|r| r["relatedSpdxElement"].as_str().unwrap_or("").to_string()).collect();
    related.sort();
    assert_eq!(ids, related);
}

#[test]
fn the_document_is_named_after_the_exact_digest_it_describes() {
    let Some(e) = setup() else { return };
    let d = e.sbom(&[REF]);
    assert_eq!(d["documentNamespace"], format!("https://pulsar.arclight.digital/spdx/{DIGEST_REAL}"));
    assert!(has_line(&e.calls(), &format!("podman image inspect {REF} --format {{{{.Digest}}}}")), "{}", e.calls());
}

#[test]
fn an_image_whose_digest_cannot_be_read_is_named_unknown_never_left_blank() {
    let Some(e) = setup() else { return };
    let (d, _) = e.sbom_with(&[REF], "", &[]);
    assert_eq!(d["documentNamespace"], "https://pulsar.arclight.digital/spdx/unknown");
}

#[test]
fn the_package_query_runs_in_a_container_with_no_network() {
    let Some(e) = setup() else { return };
    e.sbom(&[REF]);
    let want = format!("podman run --rm --network=none {REF} rpm -qa --qf ");
    assert!(e.calls().lines().any(|l| l.starts_with(&want)), "{}", e.calls());
}

#[test]
fn local_describes_the_running_system_from_its_own_rpm_database() {
    let Some(e) = setup() else { return };
    let d = e.sbom(&["--local"]);
    assert!(d["name"].as_str().unwrap_or("").starts_with("local:"));
    assert_eq!(d["documentNamespace"], "https://pulsar.arclight.digital/spdx/local");
    assert_eq!(names(&d), "bash fonts-filesystem NetworkManager libstdc++");
    assert!(!e.calls().lines().any(|l| l.starts_with("podman")), "{}", e.calls());
}

#[test]
fn no_argument_at_all_describes_the_running_system() {
    let Some(e) = setup() else { return };
    let d = e.sbom(&[]);
    assert!(d["name"].as_str().unwrap_or("").starts_with("local:"));
    assert!(e.calls().lines().any(|l| l.starts_with("rpm -qa")), "{}", e.calls());
}

#[test]
fn source_date_epoch_pins_the_creation_time_written_as_the_spdx_date_it_must_be() {
    // SPDX 2.3 wants YYYY-MM-DDThh:mm:ssZ. SOURCE_DATE_EPOCH is seconds since
    // 1970 by definition, so passing it through verbatim made the document
    // invalid exactly when someone asked for a reproducible one.
    let Some(e) = setup() else { return };
    let (d, _) = e.sbom_with(&[REF], DIGEST_REAL, &[("SOURCE_DATE_EPOCH", "1700000000")]);
    assert_eq!(d["creationInfo"]["created"], "2023-11-14T22:13:20Z");
}

#[test]
fn without_source_date_epoch_the_creation_time_is_now_as_an_spdx_date() {
    let Some(e) = setup() else { return };
    let d = e.sbom(&[REF]);
    let re = regex::Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$").expect("fixed");
    assert!(re.is_match(d["creationInfo"]["created"].as_str().unwrap_or("")), "{}", d["creationInfo"]);
}

#[test]
fn with_no_jq_it_refuses_in_one_line_rather_than_emitting_half_a_document() {
    let Some(e) = setup() else { return };
    let sandbox = e.t.join("nojq");
    tool_links(&sandbox, &["bash", "cat", "awk", "wc", "date"]);
    let path_var = format!("{}:{}", e.t.s("bin"), sandbox.to_string_lossy());
    let vars = e.vars(DIGEST_REAL, &[]);
    let vr: Vec<(&str, &str)> = vars.iter().map(|(k, x)| (k.as_str(), x.as_str())).collect();
    let r = run_sep(&e.sbom, &[REF], &path_var, &vr);
    assert_eq!(r.status, 1, "{}", r.stderr);
    assert_eq!(r.stderr, "jq is required");
    assert!(r.output.is_empty());
}
