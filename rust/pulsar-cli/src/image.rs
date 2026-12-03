//! pulsar sbom, verify and changelog: where the image came from. (Port of
//! cli/lib/image.sh; jq reads and renders the JSON, as there.)

use crate::common::{self, die, errexit, exit, need, out};
use crate::front::Line;
use crate::run::{self, Input, Output, Stage};
use std::process::Command;

/// sbom: generated from the live rpm database, never baked (a file inside
/// the image cannot describe the image that contains it).
pub fn cmd_sbom(line: &Line) -> ! {
    common::no_json(line.json, "sbom");
    let tool = common::env_or("PULSAR_SBOM_TOOL", "/usr/libexec/pulsar/rpm-sbom");
    if !common::executable(&tool) {
        die(&format!("sbom generator missing at {tool}"));
    }
    exit(run::status(Command::new(&tool).arg("--local")))
}

const BOOTED: &str = "[ .deployments[]? | select(.booted == true) ][0]";

/// `printf '%s' "$x" | jq ARGS` as a command substitution; errexit when jq
/// fails (the assignment's status is the pipeline's).
fn jq_subst(input: &str, args: &[&str]) -> String {
    let (st, s) = run::subst(Command::new("jq").args(args), Some(input.as_bytes()), false);
    errexit(st);
    s
}

/// verify: prove where this image came from. The booted image, by digest,
/// against the release key the image ships; the command is printed first,
/// so the line on the screen is the whole answer to "how do I check this
/// myself". Each signature carries its Rekor entry; one from before the
/// build logged them is checked on the key alone only with
/// --allow-pre-rekor.
pub fn cmd_verify(args: &[String]) -> ! {
    let usage = "usage: pulsar verify [--allow-pre-rekor]";
    let mut allow_pre = false;
    let mut rest = args;
    match args.first().map(String::as_str).unwrap_or("") {
        "" => {}
        "--allow-pre-rekor" => {
            allow_pre = true;
            rest = &args[1..];
        }
        "-h" | "--help" => {
            out(&format!("{usage}\n"));
            exit(0)
        }
        _ => die(usage),
    }
    if !rest.is_empty() {
        die(usage);
    }
    let key = common::env_or("PULSAR_COSIGN_KEY", "/etc/pki/containers/pulsar.pub");
    need("rpm-ostree");
    need("jq");
    if !common::readable(&key) {
        die(&format!("this image ships no release key at {key}"));
    }
    let (st, js) = run::subst(Command::new("rpm-ostree").args(["status", "--json"]), None, true);
    if st != 0 {
        die("could not read deployment status");
    }
    let ref_ = jq_subst(
        &js,
        &["-r", &format!("{BOOTED} | (.\"container-image-reference\" // \"\") | sub(\"^([a-z-]+:)+(//)?\"; \"\")")],
    );
    let digest = jq_subst(&js, &["-r", &format!("{BOOTED} | .\"container-image-reference-digest\" // \"\"")]);
    if ref_.is_empty() || digest.is_empty() {
        die("the booted deployment is not a registry image; there is no signature to check");
    }
    // the tag, if any, is on the last path component (a registry may have a port)
    let mut image = ref_.split('@').next().unwrap_or("").to_string();
    let last = image.rsplit('/').next().unwrap_or("").to_string();
    if last.contains(':') {
        if let Some(i) = image.rfind(':') {
            image.truncate(i);
        }
    }
    let image = format!("{image}@{digest}");
    let c = common::colors();
    out(&format!("{}cosign verify --key {key} {image}{}\n", c.dim, c.reset));
    if !common::have("cosign") {
        die("cosign is not on this machine. Install it in a toolbox (toolbox run sudo dnf install -y cosign), then run the command above with toolbox run");
    }
    let st = run::status(common::silent(Command::new("cosign").args(["verify", "--key", &key, &image])));
    if st == 0 {
        out("signed with the release key, and the signature is logged in Rekor\n");
        exit(0);
    }
    // The Rekor check failed. That fails the image, unless you say so
    // (--allow-pre-rekor): then a signature with no bundle at all is
    // checked on the key alone.
    let (st, verified) = run::subst(
        Command::new("cosign").args(["verify", "--key", &key, "--insecure-ignore-tlog=true", &image]),
        None,
        true,
    );
    if st != 0 {
        die(&format!("no signature on {image} verifies against {key}"));
    }
    if !allow_pre {
        die(&format!("{image} is signed with the release key, but no Rekor entry for it verifies. A signature from before Rekor logging has none: pulsar verify --allow-pre-rekor checks that one on the key alone"));
    }
    // Two views have to agree that a key-signed signature has no bundle.
    let (st, bare_matched) = run::subst(
        Command::new("jq").args([
            "-er",
            "if type == \"array\" then [ .[] | select(.optional.Bundle == null) ] | length else error(\"not a list\") end",
        ]),
        Some(verified.as_bytes()),
        true,
    );
    if st != 0 {
        die(&format!("could not read cosign's verify output for {image}"));
    }
    let (st, sigs) = run::subst(Command::new("cosign").args(["download", "signature", &image]), None, true);
    if st != 0 {
        die(&format!("could not download the signatures on {image} to check for a Rekor entry"));
    }
    let (st, bare_listed) = run::subst(
        Command::new("jq").args([
            "-ser",
            "[ .[] | select(type == \"object\" and has(\"Bundle\") and .Bundle == null) ] | length",
        ]),
        Some(sigs.as_bytes()),
        true,
    );
    if st != 0 {
        die(&format!("could not read the signatures cosign downloaded for {image}"));
    }
    let gt0 = |s: &str| s.trim().parse::<i64>().map_or(false, |n| n > 0);
    if gt0(&bare_matched) && gt0(&bare_listed) {
        out("signed with the release key, but not verified in Rekor (signatures from before Rekor logging have no entry)\n");
        exit(0);
    }
    die(&format!("{image} is signed with the release key, but its Rekor entry does not verify"))
}

const CHANGELOG_JQ: &str = r#"
      if .baseline == true then
        "first build, nothing to compare against yet",
        "generated \(.generated // "?")"
      else
        "\(.summary.upgraded // 0) upgraded · \(.summary.added // 0) added · \(.summary.removed // 0) removed"
        + (if (.summary.downgraded // 0) > 0 then " · \(.summary.downgraded) downgraded" else "" end),
        "generated \(.generated // "?")",
        (if (.held.nvidia // "") != "" then "nvidia held back: \(.held.nvidia); nvidia machines stay on the build before" else empty end),
        "",
        (.changed[]? | "  \(if .direction == "downgraded" then "!" else "~" end) \(.name)  \(.from) → \(.to)"),
        (.added[]?   | "  + \(.name)  \(.version)"),
        (.removed[]? | "  - \(.name)  \(.version)")
      end"#;

/// changelog: what moved between the published build and this one.
pub fn cmd_changelog(line: &Line) -> ! {
    let url = common::mf("changelog_url");
    if url.is_empty() {
        die(&format!("this image records no changelog_url; see {}", common::manifest()));
    }
    need("curl");
    let (st, js) = run::subst(Command::new("curl").args(["-fsSL", &url]), None, true);
    if st != 0 {
        die(&format!("could not fetch {url}"));
    }
    if line.json {
        out(&format!("{js}\n"));
        exit(0);
    }
    // A baseline diff says what it is; downgrades are marked !; and a
    // response that is not the changelog dies with a message instead of
    // raw jq stderr.
    let (st, _) = run::pipeline(
        vec![Stage::new("jq", &["-r", CHANGELOG_JQ])],
        Input::Bytes(js.into_bytes()),
        Output::Inherit,
    );
    if st != 0 {
        die(&format!("the response from {url} is not a changelog"));
    }
    exit(0)
}
