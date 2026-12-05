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
    let tool = common::sbom_tool();
    if !common::executable(&tool) {
        die(&format!("sbom generator missing at {tool}"));
    }
    exit(run::status(Command::new(&tool).arg("--local")))
}

/// `$(printf '%s' "$x" | jq -r PROG)`; errexit when it fails (the
/// assignment's status is the pipeline's).
fn read<F: Fn(&crate::jv::Value) -> Option<crate::jv::Value>>(input: &str, f: F) -> String {
    let (st, s) = crate::deploy::read(input.as_bytes(), false, f);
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
    if !common::readable(&key) {
        die(&format!("this image ships no release key at {key}"));
    }
    let (st, js) = run::subst(Command::new("rpm-ostree").args(["status", "--json"]), None, true);
    if st != 0 {
        die("could not read deployment status");
    }
    let ref_ = read(&js, crate::deploy::booted_ref);
    let digest = read(&js, |v| crate::deploy::field(v, "booted", "container-image-reference-digest", "".into()));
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
    // each list's signatures that carry no bundle, counted
    let (st, bare_matched) = crate::jv::each(crate::jv::values(verified.as_bytes()).filter(|v| !v.is_empty()), |v| {
        let mut n = 0;
        for s in v.as_array()? {
            if crate::jv::path(s, &["optional", "Bundle"])?.is_null() {
                n += 1;
            }
        }
        Some(vec![n.to_string()])
    });
    let bare_matched = bare_matched.trim_end_matches('\n').to_string();
    if st != 0 {
        die(&format!("could not read cosign's verify output for {image}"));
    }
    let (st, sigs) = run::subst(Command::new("cosign").args(["download", "signature", &image]), None, true);
    if st != 0 {
        die(&format!("could not download the signatures on {image} to check for a Rekor entry"));
    }
    let (st, bare_listed) = match crate::jv::values(sigs.as_bytes()) {
        Some(vals) => (0, vals.iter().filter(|s| s.as_object().is_some_and(|o| o.get("Bundle").is_some_and(crate::jv::Value::is_null))).count().to_string()),
        None => (2, String::new()),
    };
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

/// The changelog as people read it: the lines jq printed, up to its
/// error if it had one (None).
fn changelog(v: &crate::jv::Value, out: &mut Vec<String>) -> Option<()> {
    use crate::jv::{alt, cmp, items_opt, key, path, tostring, Value};
    let or = |keys: &[&str], d: Value| Some(tostring(&alt(path(v, keys)?, d)));
    if key(v, "baseline")? == &Value::Bool(true) {
        out.push("first build, nothing to compare against yet".into());
        out.push(format!("generated {}", or(&["generated"], "?".into())?));
        return Some(());
    }
    let mut head = format!(
        "{} upgraded · {} added · {} removed",
        or(&["summary", "upgraded"], 0.into())?,
        or(&["summary", "added"], 0.into())?,
        or(&["summary", "removed"], 0.into())?
    );
    if cmp(&alt(path(v, &["summary", "downgraded"])?, 0.into()), &Value::from(0)).is_gt() {
        head.push_str(&format!(" · {} downgraded", tostring(path(v, &["summary", "downgraded"])?)));
    }
    out.push(head);
    out.push(format!("generated {}", or(&["generated"], "?".into())?));
    let held = alt(path(v, &["held", "nvidia"])?, "".into());
    if held != Value::from("") {
        out.push(format!("nvidia held back: {}; nvidia machines stay on the build before", tostring(path(v, &["held", "nvidia"])?)));
    }
    out.push(String::new());
    for c in items_opt(key(v, "changed")?) {
        let mark = if key(c, "direction")?.as_str() == Some("downgraded") { "!" } else { "~" };
        out.push(format!("  {mark} {}  {} → {}", tostring(key(c, "name")?), tostring(key(c, "from")?), tostring(key(c, "to")?)));
    }
    for (k, sign) in [("added", "+"), ("removed", "-")] {
        for c in items_opt(key(v, k)?) {
            out.push(format!("  {sign} {}  {}", tostring(key(c, "name")?), tostring(key(c, "version")?)));
        }
    }
    Some(())
}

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
    let mut lines = Vec::new();
    let st = match crate::jv::values(js.as_bytes()) {
        Some(vals) => i32::from(!vals.iter().all(|v| changelog(v, &mut lines).is_some())) * 5,
        None => 2,
    };
    for l in &lines {
        out(&format!("{l}\n"));
    }
    if st != 0 {
        die(&format!("the response from {url} is not a changelog"));
    }
    exit(0)
}
