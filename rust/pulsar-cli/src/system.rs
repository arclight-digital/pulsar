//! pulsar status and pulsar manifest: the image and the machine. jq reads
//! and renders the JSON, as there; the machine's facts come from the same
//! commands (cat, sed, head, tr, nproc, lspci, awk) and files, every row
//! optional; the terminal's width from tput. Widths are measured in the
//! locale's characters and padded in bytes, as bash's ${#} and printf do.
//! (Port of cli/lib/system.sh.)

use crate::common::{self, die, errexit, exit, out_bytes};
use crate::run::{self, Input, Output, Stage};
use std::process::Command;

// ---------------------------------------------------------------------------
// status / manifest
// ---------------------------------------------------------------------------

/// The fields of `rpm-ostree status --json` that matter, and the only shape
/// Pulsar hands out: `status --json` and `report` both use it.
pub fn status_fields(v: &crate::jv::Value) -> Option<crate::jv::Value> {
    use crate::jv::{json, Map, Value};
    const KEPT: [&str; 12] = [
        "booted",
        "staged",
        "pinned",
        "version",
        "timestamp",
        "checksum",
        "container-image-reference",
        "container-image-reference-digest",
        "requested-packages",
        "requested-local-packages",
        "requested-base-removals",
        "requested-base-local-replacements",
    ];
    let mut out = Vec::new();
    for d in crate::jv::items_opt(crate::jv::key(v, "deployments")?) {
        out.push(match d {
            Value::Object(o) => Value::Object(o.iter().filter(|(k, _)| KEPT.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect::<Map<_, _>>()),
            // with_entries of a list keeps none of its numbered entries
            Value::Array(_) => json!({}),
            _ => return None,
        });
    }
    Some(json!({ "deployments": out }))
}

/// What the jq programs of status and manifest did. A None is jq's error.
mod prog {
    use crate::jv::{self, Value};

    /// `a // b`, where the answer must be text to be joined to text.
    fn text<'a>(v: &'a Value, or: &'a str) -> Option<&'a str> {
        if jv::truthy(v) {
            v.as_str()
        } else {
            Some(or)
        }
    }

    /// One row a deployment: the image reference sheds its whole
    /// transport prefix (a single strip left "docker://" behind on
    /// "ostree-image-signed:docker://ghcr.io/...").
    pub fn status_rows(v: &Value) -> Option<Vec<String>> {
        let mut out = Vec::new();
        for d in jv::items_opt(jv::key(v, "deployments")?) {
            let which = if jv::truthy(jv::key(d, "booted")?) {
                "booted"
            } else if jv::truthy(jv::key(d, "staged")?) {
                "staged"
            } else {
                "-"
            };
            let version = text(jv::key(d, "version")?, "?")?;
            let image = jv::key(d, "container-image-reference")?;
            let image = if jv::truthy(image) { image.as_str()? } else { text(jv::key(d, "origin")?, "?")? };
            let pinned = if jv::truthy(jv::key(d, "pinned")?) { "yes" } else { "no" };
            out.push(format!("{which}\t{version}\t{}\t{pinned}", crate::deploy::bare_ref(image)));
        }
        Some(out)
    }

    /// The manifest's first rows, key <TAB> value.
    pub fn head(v: &Value) -> Option<Vec<String>> {
        let k = |k: &str| text(jv::key(v, k)?, "?");
        let mut image = k("image")?.to_string();
        let variant = jv::key(v, "variant")?;
        if jv::truthy(variant) {
            image.push_str(&format!(" ({})", variant.as_str()?));
        }
        let mut out = vec![format!("image\t{image}")];
        let release = jv::key(v, "release")?;
        if jv::truthy(release) {
            out.push(format!("release\t{}", release.as_str()?));
        }
        for (label, key) in [("build", "version"), ("base", "base"), ("built", "built"), ("kernel", "kernel")] {
            out.push(format!("{label}\t{}", k(key)?));
        }
        Some(out)
    }

    /// The manifest's components, key <TAB> value.
    pub fn rest(v: &Value) -> Option<Vec<String>> {
        let c = jv::key(v, "components")?;
        if !jv::truthy(c) {
            return Some(Vec::new());
        }
        match c {
            Value::Object(o) => Some(o.iter().map(|(k, v)| format!("{k}\t{}", jv::tostring(v))).collect()),
            Value::Array(a) if a.is_empty() => Some(Vec::new()),
            _ => None,
        }
    }

    /// `with_entries(select(.value != null and .value != "" and .value != [] and .value != {}))`
    pub fn prune(v: Value) -> Value {
        match v {
            Value::Object(o) => Value::Object(
                o.into_iter()
                    .filter(|(_, v)| match v {
                        Value::Null => false,
                        Value::String(s) => !s.is_empty(),
                        Value::Array(a) => !a.is_empty(),
                        Value::Object(o) => !o.is_empty(),
                        _ => true,
                    })
                    .collect(),
            ),
            v => v,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// What jq 1.8.2 printed for the programs these replaced.
        #[test]
        fn status_and_manifest_rows_are_as_jq_had_them() {
            let v = jv::value(
                br#"{"deployments":[{"staged":true,"version":"45.2","origin":"x:y","junk":1},{"booted":true,"pinned":true,"container-image-reference":"ostree-image-signed:docker://ghcr.io/a/b:latest","checksum":"c"},null,{}]}"#,
            )
            .unwrap();
            assert_eq!(status_rows(&v).unwrap(), ["staged\t45.2\ty\tno", "booted\t?\tghcr.io/a/b:latest\tyes", "-\t?\t?\tno", "-\t?\t?\tno"]);
            assert_eq!(status_rows(&jv::value(br#"{"deployments":[[1]]}"#).unwrap()), None);
            assert_eq!(
                jv::compact(&super::super::status_fields(&jv::value(br#"{"deployments":[{"staged":true,"version":"45.2","junk":1},[1],{}]}"#).unwrap()).unwrap()),
                r#"{"deployments":[{"staged":true,"version":"45.2"},{},{}]}"#
            );
            assert_eq!(super::super::status_fields(&jv::value(br#"{"deployments":[null]}"#).unwrap()), None);
            assert_eq!(rest(&jv::value(br#"{"components":[1]}"#).unwrap()), None);
            assert_eq!(status_rows(&jv::value(br#"{"deployments":[{"version":3}]}"#).unwrap()), None);
            let m = jv::value(br#"{"image":"pulsar","variant":"nvidia","release":"26.12.1","version":"45.1","kernel":"7.3","components":{"mesa":"26","n":3,"z":null}}"#).unwrap();
            assert_eq!(head(&m).unwrap(), ["image\tpulsar (nvidia)", "release\t26.12.1", "build\t45.1", "base\t?", "built\t?", "kernel\t7.3"]);
            assert_eq!(rest(&m).unwrap(), ["mesa\t26", "n\t3", "z\tnull"]);
            let e = jv::value(b"{}").unwrap();
            assert_eq!(head(&e).unwrap(), ["image\t?", "build\t?", "base\t?", "built\t?", "kernel\t?"]);
            assert_eq!(rest(&e).unwrap(), Vec::<String>::new());
            assert_eq!(head(&jv::value(br#"{"image":3}"#).unwrap()), None);
        }
    }
}

/// Bold and the key colour, on when the rest of the colours are (stdout a
/// terminal, no NO_COLOR).
struct Style {
    tty: bool,
    bold: &'static str,
    key: &'static str,
    reset: &'static str,
}

fn style() -> Style {
    let c = common::colors();
    let tty = !c.reset.is_empty();
    Style {
        tty,
        bold: if tty { "\x1b[1m" } else { "" },
        key: if tty { "\x1b[36m" } else { "" },
        reset: c.reset,
    }
}

// --- bash's ways with text -------------------------------------------------

#[repr(C)]
struct MbState {
    count: libc::c_int,
    value: u32,
}

extern "C" {
    fn __ctype_get_mb_cur_max() -> libc::size_t;
    fn mbrlen(s: *const libc::c_char, n: libc::size_t, ps: *mut MbState) -> libc::size_t;
}

/// The byte length of each character of `b` in the locale, as bash walks
/// a string: a byte that starts no valid character is one character.
fn mb_chars(b: &[u8]) -> Vec<usize> {
    let max = unsafe { __ctype_get_mb_cur_max() };
    if max <= 1 {
        return vec![1; b.len()];
    }
    let mut v = Vec::new();
    let mut i = 0;
    let mut st = MbState { count: 0, value: 0 };
    while i < b.len() {
        let n = if b[i] < 0x80 {
            1
        } else {
            let r = unsafe { mbrlen(b[i..].as_ptr() as *const libc::c_char, b.len() - i, &mut st) };
            if r == 0 || r >= usize::MAX - 1 {
                st = MbState { count: 0, value: 0 };
                1
            } else {
                r
            }
        };
        v.push(n);
        i += n;
    }
    v
}

/// `${#s}`
fn mb_len(b: &[u8]) -> i64 {
    mb_chars(b).len() as i64
}

/// `${s:0:n}`
fn mb_head(b: &[u8], n: i64) -> Vec<u8> {
    let n = n.max(0) as usize;
    let end: usize = mb_chars(b).iter().take(n).sum();
    b[..end].to_vec()
}

/// printf's `%-*s`: padded with spaces to `w` bytes.
fn pad(s: &[u8], w: i64) -> Vec<u8> {
    let mut v = s.to_vec();
    while (v.len() as i64) < w {
        v.push(b' ');
    }
    v
}

fn is_ws(c: u8, ifs: &[u8]) -> bool {
    ifs.contains(&c)
}

/// `IFS=<whitespace> read -r a b ...` of one line: the ends trimmed, the
/// fields split on runs of the IFS characters, the last taking the rest.
fn read_fields(line: &[u8], n: usize, ifs: &[u8]) -> Vec<Vec<u8>> {
    let mut s = line;
    while let Some((&c, r)) = s.split_first() {
        if !is_ws(c, ifs) {
            break;
        }
        s = r;
    }
    let mut v = Vec::new();
    for _ in 0..n.saturating_sub(1) {
        let end = s.iter().position(|&c| is_ws(c, ifs)).unwrap_or(s.len());
        v.push(s[..end].to_vec());
        s = &s[end..];
        while let Some((&c, r)) = s.split_first() {
            if !is_ws(c, ifs) {
                break;
            }
            s = r;
        }
    }
    let mut last = s;
    while let Some((&c, r)) = last.split_last() {
        if !is_ws(c, ifs) {
            break;
        }
        last = r;
    }
    v.push(last.to_vec());
    v
}

const DEFAULT_IFS: &[u8] = b" \t\n";

/// The lines a `while read` loop reads from `<<<"$s"`.
fn here_lines(s: &[u8]) -> Vec<&[u8]> {
    s.split(|&c| c == b'\n').collect()
}

/// The lines a `while read` loop reads from a command's output: each one
/// ended by a newline (a last line without one isn't read).
fn read_lines(s: &[u8]) -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = s.split(|&c| c == b'\n').map(|l| l.iter().copied().filter(|&b| b != 0).collect()).collect();
    v.pop();
    v
}

/// cols in `$((cols - ...))`, past `[ "$cols" -gt 0 ]`: bash's arithmetic
/// reads it as its own (a leading 0 is octal), and a digit too big for that
/// ends the run with bash's message.
fn cols_arith(cols: &[u8]) -> i64 {
    crate::arith::num_or_exit(cols, &["cols"]).unwrap_or(0)
}

/// `cols=$(tput cols 2>/dev/null || echo 0)`, on a terminal only; "0"
/// otherwise.
fn term_cols(st: &Style) -> Vec<u8> {
    if !st.tty {
        return b"0".to_vec();
    }
    let (rc, mut o) = run::capture(Command::new("tput").arg("cols"), None, true);
    if rc != 0 {
        o.extend_from_slice(b"0\n");
    }
    run::subst_bytes_warn(&o)
}

/// `$(cmd)` with its stderr to /dev/null: status and output.
fn quiet_subst(c: &mut Command) -> (i32, Vec<u8>) {
    let (st, o) = run::capture(c, None, true);
    (st, run::subst_bytes_warn(&o))
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// main()'s entries: `status` and `manifest` take no arguments.
pub fn cmd(cmd: &str, args: &[String], json: bool, logo: Option<&str>) -> ! {
    common::no_args(cmd, args);
    if cmd == "status" {
        cmd_status(json)
    } else {
        cmd_manifest(json, logo)
    }
}

// ---------------------------------------------------------------------------
// pulsar status
// ---------------------------------------------------------------------------

pub fn cmd_status(json: bool) -> ! {
    common::need("rpm-ostree");
    let (st, js) = run::capture(Command::new("rpm-ostree").args(["status", "--json"]), None, true);
    if st != 0 {
        die("could not read deployment status");
    }
    let js = run::subst_bytes_warn(&js);
    if json {
        let (st, o) = crate::jv::each(crate::jv::values(&js), |v| Some(vec![crate::jv::pretty(&status_fields(v)?)]));
        out_bytes(o.as_bytes());
        if st != 0 {
            eprintln!("pulsar: rpm-ostree status --json: not read as the JSON it should be");
        }
        errexit(st);
        exit(0);
    }
    let (st, tsv) = crate::jv::each(crate::jv::values(&js), prog::status_rows);
    if st != 0 {
        eprintln!("pulsar: rpm-ostree status --json: not read as the JSON it should be");
    }
    errexit(st);
    let tsv = run::subst_bytes_warn(tsv.as_bytes());
    if tsv.is_empty() {
        out_bytes(b"no deployments reported\n");
        exit(0);
    }
    let rows: Vec<Vec<Vec<u8>>> = here_lines(&tsv).into_iter().map(|l| read_fields(l, 4, b"\t")).collect();

    // Columns measured from the data, like the manifest. The image
    // reference is the elastic column: truncated only when a real terminal
    // is too narrow to hold it, and a pipe always gets the full reference.
    let (mut verw, mut imgw) = (7i64, 5i64);
    for r in &rows {
        verw = verw.max(mb_len(&r[1]));
        imgw = imgw.max(mb_len(&r[2]));
    }
    let s = style();
    let cols = term_cols(&s);
    let mut max = 0i64;
    if common::test_int(&cols).map_or(false, |c| c > 0) {
        // $((cols - ...)) reads cols again, as arithmetic does: 060 is 48
        // there, and 08 ends the run
        let cols = cols_arith(&cols);
        max = cols.wrapping_sub(8 + 1).wrapping_sub(verw).wrapping_sub(1 + 1 + 6); // state, gaps, version, pinned
        if max >= 12 && imgw > max {
            imgw = max;
        } else {
            max = 0;
        }
    }

    let mut o = Vec::new();
    o.extend_from_slice(s.bold.as_bytes());
    o.extend(pad(b"STATE", 8));
    o.push(b' ');
    o.extend(pad(b"VERSION", verw));
    o.push(b' ');
    o.extend(pad(b"IMAGE", imgw));
    o.push(b' ');
    o.extend_from_slice(b"PINNED");
    o.extend_from_slice(s.reset.as_bytes());
    o.push(b'\n');
    for r in &rows {
        let mut img = r[2].clone();
        if max > 0 && mb_len(&img) > max {
            img = mb_head(&img, max - 3);
            img.extend_from_slice(b"...");
        }
        o.extend(pad(&r[0], 8));
        o.push(b' ');
        o.extend(pad(&r[1], verw));
        o.push(b' ');
        o.extend(pad(&img, imgw));
        o.push(b' ');
        o.extend_from_slice(&r[3]);
        o.push(b'\n');
    }
    out_bytes(&o);
    exit(0)
}

// ---------------------------------------------------------------------------
// The machine, as opposed to the image: fastfetch's half of the readout.
// Everything is read at run time and every row is optional: a VM with no
// DMI table, a tty with no session, a build container with no /sys each
// drop their row rather than print a question mark. Nothing below may fail
// `manifest`: every reader gives nothing instead of dying, and its caller
// skips it. The readers return raw values and the formatting is
// host_rows': `--json` needs the number, the terminal "8.1 GiB / 62.2 GiB".
// ---------------------------------------------------------------------------

/// Vendors disagree about which DMI field holds the name a human would
/// use (Lenovo's marketing name is in product_version, Dell's in
/// A file of this machine (/proc/cpuinfo, /proc/meminfo), read here; none
/// when it can't be read. PULSAR_CPUINFO and PULSAR_MEMINFO name another,
/// for tests/system.rs.
fn machine_file(var: &str, default: &str) -> Option<Vec<u8>> {
    std::fs::read(common::env_or(var, default)).ok()
}

/// `sed -n 's/^model name[[:space:]]*: //p' | head -1`: the first model
/// name line, what follows its colon and space.
fn first_model_name(text: &[u8]) -> Option<&[u8]> {
    text.split(|&b| b == b'\n').find_map(|l| {
        let rest = l.strip_prefix(b"model name")?;
        let at = rest.iter().position(|b| !matches!(b, b' ' | b'\t' | 0x0b | 0x0c | b'\r')).unwrap_or(rest.len());
        rest[at..].strip_prefix(b": ")
    })
}

/// `awk '/^KEY/ { print $2 }'`: the second field of each line that starts
/// with KEY, one to a line.
fn second_fields(text: &[u8], key: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut lines: Vec<&[u8]> = text.split(|&b| b == b'\n').collect();
    if text.ends_with(b"\n") || text.is_empty() {
        lines.pop();
    }
    for l in lines {
        if !l.starts_with(key) {
            continue;
        }
        let mut f = l.split(|b| matches!(b, b' ' | b'\t')).filter(|f| !f.is_empty());
        f.next();
        out.extend_from_slice(f.next().unwrap_or(b""));
        out.push(b'\n');
    }
    out
}

/// product_name); this order, with the placeholders filtered, gets both.
fn dmi_model() -> Option<Vec<u8>> {
    for f in ["product_version", "product_family", "product_name"] {
        let (st, v) = quiet_subst(Command::new("cat").arg(format!("/sys/devices/virtual/dmi/id/{f}")));
        if st != 0 {
            continue;
        }
        match v.as_slice() {
            b"" | b"None" | b"To Be Filled By O.E.M." | b"System Product Name" | b"Default string"
            | b"Not Specified" | b"Not Applicable" | b"INVALID" => continue,
            _ => return Some(v),
        }
    }
    None
}

fn replace_all(s: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    let mut i = 0;
    while i < s.len() {
        if s[i..].starts_with(from) {
            v.extend_from_slice(to);
            i += from.len();
        } else {
            v.push(s[i]);
            i += 1;
        }
    }
    v
}

/// The CPU's model name with the trademark noise taken out.
fn cpu_name() -> Option<Vec<u8>> {
    let text = machine_file("PULSAR_CPUINFO", "/proc/cpuinfo").unwrap_or_default();
    let mut m = first_model_name(&text).map(<[u8]>::to_vec).unwrap_or_default();
    if !m.is_empty() {
        m.push(b'\n');
    }
    let mut m = run::subst_bytes_warn(&m);
    if m.is_empty() {
        return None;
    }
    for t in [&b"(R)"[..], b"(TM)", b"(tm)", b"(C)"] {
        m = replace_all(&m, t, b"");
    }
    let (_, t) = run::capture(std::process::Command::new("tr").args(["-s", " "]), Some(&m), false);
    let mut m = run::subst_bytes_warn(&t);
    if m.first() == Some(&b' ') {
        m.remove(0);
    }
    if m.last() == Some(&b' ') {
        m.pop();
    }
    Some(run::subst_bytes_warn(&m))
}

/// Threads rather than cores: nproc is what schedulers and gamescope see.
fn cpu_threads() -> Option<Vec<u8>> {
    let (st, n) = quiet_subst(&mut Command::new("nproc"));
    if st == 0 {
        Some(n)
    } else {
        None
    }
}

/// `/sys/bus/pci/devices/*`, sorted as bash sorts a glob; the pattern
/// itself when nothing matches.
fn pci_devices() -> Vec<String> {
    let dir = "/sys/bus/pci/devices";
    let mut v: Vec<String> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .map(|n| format!("{dir}/{n}"))
            .collect(),
        Err(_) => Vec::new(),
    };
    v.sort_by(|a, b| crate::disk::collate(a, b));
    if v.is_empty() {
        v.push(format!("{dir}/*"));
    }
    v
}

/// One line per display-class PCI device, in bus order, as fastfetch
/// prints a GPU line each; 3D controllers too (the discrete card of most
/// hybrid laptops). Without pciutils, the vendor:device pair. The output,
/// and whether there was a line.
fn gpu_names() -> (Vec<u8>, bool) {
    let mut o = Vec::new();
    let mut found = false;
    if common::have("lspci") {
        let (_, list) = run::pipeline(
            vec![
                Stage::new("lspci", &["-mm"]).quiet(),
                Stage::new(
                    "awk",
                    &["-F\"", "$2 ~ /VGA compatible controller|3D controller|Display controller/ { print $6 }"],
                ),
            ],
            Input::Inherit,
            Output::Capture,
        );
        for d in read_lines(&list) {
            if d.is_empty() {
                continue;
            }
            // "GB203M / GN22-X9 [GeForce RTX 5080 Max-Q]" -> the bracketed
            // marketing name, which is the half anyone recognises.
            let mut d = d;
            if let Some(a) = d.iter().position(|&c| c == b'[') {
                if d[a + 1..].contains(&b']') {
                    let after = d.iter().rposition(|&c| c == b'[').unwrap() + 1;
                    let rest = d[after..].to_vec();
                    let end = rest.iter().position(|&c| c == b']').unwrap_or(rest.len());
                    d = rest[..end].to_vec();
                }
            }
            o.extend_from_slice(&d);
            o.push(b'\n');
            found = true;
        }
    } else {
        for line in pci_devices() {
            let (_, class) = quiet_subst(Command::new("cat").arg(format!("{line}/class")));
            if class.starts_with(b"0x03") {
                let (_, vendor) = quiet_subst(Command::new("cat").arg(format!("{line}/vendor")));
                let (_, device) = quiet_subst(Command::new("cat").arg(format!("{line}/device")));
                o.extend_from_slice(&vendor);
                o.push(b':');
                o.extend_from_slice(&device);
                o.push(b'\n');
                found = true;
            }
        }
    }
    (o, found)
}

fn gib(k: &[u8]) -> Vec<u8> {
    let (_, o) = run::capture(
        std::process::Command::new("awk").args([
            "-v",
            &format!("k={}", lossy(k)),
            "BEGIN { printf \"%.1f GiB\\n\", k / 1048576 }",
        ]),
        None,
        false,
    );
    run::subst_bytes_warn(&o)
}

/// "used total" in kB, as /proc/meminfo reports them; used is total less
/// MemAvailable (cache is not memory you have lost), "-" when there's no
/// MemAvailable. Its output, or nothing.
fn mem_kb() -> Option<Vec<u8>> {
    let text = machine_file("PULSAR_MEMINFO", "/proc/meminfo")?;
    let total = run::subst_bytes_warn(&second_fields(&text, b"MemTotal:"));
    if total.is_empty() {
        return None;
    }
    let avail = run::subst_bytes_warn(&second_fields(&text, b"MemAvailable:"));
    let (ts, av) = (lossy(&total), lossy(&avail));
    if !avail.is_empty() {
        let (t, a) = (ts.trim().parse::<i64>().ok()?, av.trim().parse::<i64>().ok()?);
        Some(format!("{} {}\n", t - a, ts).into_bytes())
    } else {
        Some(format!("- {ts}\n").into_bytes())
    }
}

/// `read -r used total < <(mem_kb)`
fn mem_fields() -> Option<(Vec<u8>, Vec<u8>)> {
    let o = mem_kb()?;
    let first = read_lines(&o).into_iter().next()?;
    let mut f = read_fields(&first, 2, DEFAULT_IFS);
    let total = f.pop()?;
    let used = f.pop()?;
    Some((used, total))
}

/// Used / total, fastfetch's form.
fn mem_used_total() -> Option<Vec<u8>> {
    let (used, total) = mem_fields()?;
    if total.is_empty() {
        return None;
    }
    if used == b"-" {
        Some(gib(&total))
    } else {
        let mut v = gib(&used);
        v.extend_from_slice(b" / ");
        v.extend(gib(&total));
        Some(v)
    }
}

/// XDG_CURRENT_DESKTOP is a colon-separated list on derivative desktops
/// ("pop:GNOME"); the last entry is the real one.
fn desktop() -> String {
    let de = common::env_str("XDG_CURRENT_DESKTOP");
    de.rsplit(':').next().unwrap_or("").to_string()
}

fn session_desc() -> Option<String> {
    let (de, ty) = (desktop(), common::env_str("XDG_SESSION_TYPE"));
    match (de.is_empty(), ty.is_empty()) {
        (false, false) => Some(format!("{de} ({ty})")),
        (false, true) => Some(de),
        (true, false) => Some(ty),
        (true, true) => None,
    }
}

fn uptime_s() -> Option<Vec<u8>> {
    let b = std::fs::read("/proc/uptime").ok()?;
    let nl = b.iter().position(|&c| c == b'\n')?;
    let line: Vec<u8> = b[..nl].iter().copied().filter(|&c| c != 0).collect();
    let s = read_fields(&line, 2, DEFAULT_IFS).swap_remove(0);
    let s = match s.iter().rposition(|&c| c == b'.') {
        Some(i) => s[..i].to_vec(),
        None => s,
    };
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// Coarse on purpose: this answers "did you reboot after the update?".
fn uptime_desc() -> Option<String> {
    uptime_desc_of(&uptime_s()?)
}

/// `$((s / 86400))` and the rest, run in `$(uptime_desc)`: s read as
/// bash's arithmetic reads it (0x10 is 16, past 64 bits wraps around). A
/// value it stops at ends that subshell with bash's message, and the row
/// is left out; one it would evaluate as an expression is left out too.
fn uptime_desc_of(s: &[u8]) -> Option<String> {
    let s = match crate::arith::arith(s, &["s"]) {
        crate::arith::Arith::Num(n) => n,
        crate::arith::Arith::Error(msg) => {
            common::flush();
            eprintln!("pulsar: {msg}");
            return None;
        }
        crate::arith::Arith::Unknown => return None,
    };
    let (d, h, m) = (s / 86400, (s % 86400) / 3600, (s % 3600) / 60);
    Some(if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    })
}

/// key<TAB>value rows for whatever this machine will admit to, as
/// `$(host_rows)` has them.
fn host_rows() -> Vec<u8> {
    let mut o = Vec::new();
    let mut row = |k: &str, v: &[u8]| {
        o.extend_from_slice(k.as_bytes());
        o.push(b'\t');
        o.extend_from_slice(v);
        o.push(b'\n');
    };
    if let Some(v) = dmi_model() {
        row("host", &v);
    }
    if let Some(mut c) = cpu_name() {
        if let Some(n) = cpu_threads() {
            c.extend_from_slice(b" (");
            c.extend(n);
            c.extend_from_slice(b" threads)");
        }
        row("cpu", &c);
    }
    for v in read_lines(&gpu_names().0) {
        if !v.is_empty() {
            row("gpu", &v);
        }
    }
    if let Some(v) = mem_used_total() {
        row("memory", &v);
    }
    if let Some(v) = session_desc() {
        row("session", v.as_bytes());
    }
    if let Some(v) = uptime_desc() {
        row("uptime", v.as_bytes());
    }
    run::subst_bytes_warn(&o)
}

/// The same facts as data: raw numbers, and absent fields left out rather
/// than null. All under one "host" key, so `jq 'del(.host)'` gives back
/// the baked manifest. jq's status and output, as `$(host_json)`.
fn host_json() -> (i32, String) {
    let model = lossy(&dmi_model().unwrap_or_default());
    let cpu = lossy(&cpu_name().unwrap_or_default());
    let threads = lossy(&cpu_threads().unwrap_or_default());
    // gpu_names' lines as a list; none found, an empty one
    let (names, found) = gpu_names();
    let gpus: Vec<String> =
        if found { String::from_utf8_lossy(&names).split('\n').filter(|l| !l.is_empty()).map(String::from).collect() } else { Vec::new() };
    let (mut used, total) = match mem_fields() {
        Some((u, t)) => (lossy(&u), lossy(&t)),
        None => ("-".to_string(), String::new()),
    };
    if used == "-" {
        used.clear();
    }
    let de = desktop();
    let ty = common::env_str("XDG_SESSION_TYPE");
    let up = lossy(&uptime_s().unwrap_or_default());
    use crate::jv::{json, Value};
    // --argjson: a number that is no JSON is jq's error (2)
    let num = |s: &str| if s.is_empty() { Some(Value::Null) } else { crate::jv::value(s.as_bytes()) };
    let (Some(threads), Some(used), Some(total), Some(up)) = (num(&threads), num(&used), num(&total), num(&up)) else {
        return (2, String::new());
    };
    // kibibytes to bytes; what is no number can't be multiplied (5)
    let bytes = |v: &Value| match v {
        Value::Null => Some(Value::Null),
        Value::Number(n) => Some(match n.as_i64().and_then(|k| k.checked_mul(1024)) {
            Some(b) => Value::from(b),
            None => crate::jv::number(n.as_f64()? * 1024.0),
        }),
        _ => None,
    };
    let (Some(used), Some(total)) = (bytes(&used), bytes(&total)) else { return (5, String::new()) };
    let host = prog::prune(json!({"model": model, "cpu": cpu, "cpu_threads": threads, "gpu": gpus,
        "memory": prog::prune(json!({"used_bytes": used, "total_bytes": total})),
        "session": prog::prune(json!({"desktop": de, "type": ty})), "uptime_s": up}));
    (0, crate::jv::pretty(&host))
}

// ---------------------------------------------------------------------------
// pulsar manifest
// ---------------------------------------------------------------------------

/// The mark as ASCII, shipped at /usr/share/pulsar/logo.ansi: every line
/// the same visible width, 7-bit.
fn logo_file() -> String {
    let p = common::env_str("PULSAR_LOGO");
    if !p.is_empty() {
        return p;
    }
    format!("{}/logo.ansi", common::env_or("PULSAR_LOGO_DIR", "/usr/share/pulsar"))
}

/// The colour escapes taken out by sed, as the original strips them.
fn strip_escapes(b: &[u8]) -> Vec<u8> {
    let (_, o) = run::pipeline(
        vec![Stage::new("sed", &["s/\x1b\\[[0-9;]*m//g"])],
        Input::Bytes(b.to_vec()),
        Output::Capture,
    );
    run::subst_bytes_warn(&o)
}

/// The art's width, measured from its first line with the escapes
/// stripped: the file is generated, so a width written here would be a
/// second source of truth.
fn logo_width(file: &str) -> i64 {
    // IFS= read -r first < file || true; a file that can't be read leaves
    // `first` unset, which set -u reports where it is used (the strip then
    // reads nothing)
    use std::io::Read;
    let mut first = None;
    if let Some(mut f) = common::open_input(file) {
        let mut b = Vec::new();
        match f.read_to_end(&mut b) {
            Ok(_) => {
                let end = b.iter().position(|&c| c == b'\n').unwrap_or(b.len());
                first = Some(b[..end].iter().copied().filter(|&c| c != 0).collect::<Vec<u8>>());
            }
            Err(e) => eprintln!("pulsar: read: 0: read error: {}", common::strerror(&e)),
        }
    }
    if first.is_none() {
        eprintln!("pulsar: first: unbound variable");
    }
    mb_len(&strip_escapes(&first.unwrap_or_default()))
}

/// `mapfile -t`
fn mapfile(b: &[u8]) -> Vec<Vec<u8>> {
    // each line as a C string: it ends at a NUL byte
    let mut v: Vec<Vec<u8>> = b.split(|&c| c == b'\n').map(|l| l.split(|&c| c == 0).next().unwrap_or(&[]).to_vec()).collect();
    if v.last().map_or(false, |l| l.is_empty()) {
        v.pop();
    }
    v
}

/// fastfetch's shape: art on the left, readout on the right, and whichever
/// column is shorter simply runs out.
fn paste_logo(file: &str, rows: &[u8]) {
    let art = match std::fs::read(file) {
        Ok(b) => mapfile(&b),
        Err(e) => {
            common::flush();
            eprintln!("pulsar: {file}: {}", common::strerror(&e));
            exit(1)
        }
    };
    let mut r = rows.to_vec();
    r.push(b'\n');
    let info = mapfile(&r);
    let plain = strip_escapes(art.first().map_or(&b""[..], |l| l));
    let padding = vec![b' '; mb_len(&plain) as usize];
    let mut o = Vec::new();
    for i in 0..art.len().max(info.len()) {
        o.extend_from_slice(art.get(i).unwrap_or(&padding));
        o.extend_from_slice(b"  ");
        if let Some(l) = info.get(i) {
            o.extend_from_slice(l);
        }
        o.push(b'\n');
    }
    out_bytes(&o);
}

/// key<TAB>value rows in, coloured lines out: the key padded into its
/// column, the value word-wrapped to `avail` columns with continuations
/// under the value column. avail 0 wraps nothing; a word longer than the
/// column is left whole.
fn format_rows(tsv: &[u8], keyw: i64, avail: i64, s: &Style) -> Vec<u8> {
    let mut o = Vec::new();
    for line in here_lines(tsv) {
        let f = read_fields(line, 2, b"\t");
        let (k, v) = (&f[0], &f[1]);
        let mut parts: Vec<Vec<u8>> = Vec::new();
        if avail > 0 {
            let words: Vec<&[u8]> = v.split(|&c| DEFAULT_IFS.contains(&c)).filter(|w| !w.is_empty()).collect();
            let mut cur: Vec<u8> = Vec::new();
            for w in words {
                if cur.is_empty() {
                    cur = w.to_vec();
                } else if mb_len(&cur) + 1 + mb_len(w) <= avail {
                    cur.push(b' ');
                    cur.extend_from_slice(w);
                } else {
                    parts.push(std::mem::replace(&mut cur, w.to_vec()));
                }
            }
            parts.push(cur);
        } else {
            parts.push(v.clone());
        }
        o.extend_from_slice(s.key.as_bytes());
        o.extend(pad(k, keyw + 2));
        o.extend_from_slice(s.reset.as_bytes());
        o.extend_from_slice(&parts[0]);
        o.push(b'\n');
        for p in &parts[1..] {
            o.extend(pad(b"", keyw + 2));
            o.extend_from_slice(p);
            o.push(b'\n');
        }
    }
    o
}

/// The brand palette as terminal blocks, the way fastfetch closes its
/// readout; only on a terminal.
fn swatches(s: &Style) {
    if !s.tty {
        return;
    }
    let mut o = String::from("\n");
    for rgb in ["11;14;26", "36;31;61", "62;203;255", "143;168;255", "75;63;212", "233;237;247"] {
        o.push_str(&format!("\x1b[48;2;{rgb}m   \x1b[0m"));
    }
    o.push('\n');
    out_bytes(o.as_bytes());
}

/// `manifest`: what this image is, what it runs on, what is inside it.
/// `logo` is --logo/--no-logo's "always" or "never", if given; else LOGO
/// from the environment, as bash's ${LOGO:-auto} reads it.
pub fn cmd_manifest(json: bool, logo: Option<&str>) -> ! {
    let m = common::manifest();
    if !common::readable(&m) {
        die(&format!("no manifest at {m} (image predates it, or was built without one)"));
    }
    if json {
        // The baked document plus one key; a machine that can tell us
        // nothing about itself gets no host key at all.
        let (st, hj) = host_json();
        errexit(st);
        if hj.is_empty() || hj == "{}" {
            errexit(run::status(Command::new("cat").arg(&m)));
        } else {
            // . + {host: $host}, of each value in the manifest
            let host = crate::jv::value(hj.as_bytes());
            let text = crate::jv::file_values(&m).zip(host).and_then(|(vals, host)| {
                let mut t = String::new();
                for mut v in vals {
                    match &mut v {
                        crate::jv::Value::Null => v = crate::jv::json!({ "host": host.clone() }),
                        crate::jv::Value::Object(o) => {
                            o.insert("host".into(), host.clone());
                        }
                        _ => return None,
                    }
                    t.push_str(&crate::jv::pretty(&v));
                    t.push('\n');
                }
                Some(t)
            });
            match text {
                Some(t) => out_bytes(t.as_bytes()),
                None => die(&format!("manifest at {m} is not valid JSON")),
            }
        }
        exit(0);
    }
    // Rows leave jq as key<TAB>value, unpadded and uncoloured; in two
    // halves, so the machine's rows go between what the image is and what
    // is inside it.
    let not_json = || -> ! { die(&format!("manifest at {m} is not valid JSON")) };
    let (st, head) = crate::jv::each(crate::jv::file_values(&m), prog::head);
    let head = head.into_bytes();
    if st != 0 {
        not_json();
    }
    let (st, rest) = crate::jv::each(crate::jv::file_values(&m), prog::rest);
    let rest = rest.into_bytes();
    if st != 0 {
        not_json();
    }
    let (head, rest) = (run::subst_bytes_warn(&head), run::subst_bytes_warn(&rest));
    let join = |a: &[u8], b: &[u8]| {
        let mut v = a.to_vec();
        v.push(b'\n');
        v.extend_from_slice(b);
        run::subst_bytes_warn(&v)
    };
    let mut tsv = head;
    let hr = host_rows();
    if !hr.is_empty() {
        tsv = join(&tsv, &hr);
    }
    if !rest.is_empty() {
        tsv = join(&tsv, &rest);
    }

    // The key column is measured, never guessed.
    let mut keyw = 0i64;
    for line in here_lines(&tsv) {
        keyw = keyw.max(mb_len(&read_fields(line, 2, b"\t")[0]));
    }

    // Fit against the real terminal. The art only when it leaves the
    // values a usable column; values wrap inside their column; an explicit
    // --logo skips the fit check; no terminal (cols 0) wraps nothing.
    let s = style();
    let logo = logo.map(str::to_string).unwrap_or_else(|| common::env_str("LOGO"));
    let logo = if logo.is_empty() { "auto".to_string() } else { logo };
    let cols = term_cols(&s);
    let file = logo_file();
    let mut artw = 0i64;
    if logo != "never" && common::readable(&file) && (logo == "always" || s.tty) {
        artw = logo_width(&file);
        if common::test_int(&cols).map_or(false, |c| c > 0)
            && logo != "always"
            && cols_arith(&cols).wrapping_sub(artw).wrapping_sub(2).wrapping_sub(keyw).wrapping_sub(2) < 24
        {
            artw = 0; // art at the price of the information is the wrong trade
        }
    }
    let mut avail = 0i64;
    if common::test_int(&cols).map_or(false, |c| c > 0) {
        avail = cols_arith(&cols).wrapping_sub(keyw).wrapping_sub(2);
        if artw > 0 {
            avail = avail.wrapping_sub(artw).wrapping_sub(2);
        }
        if avail < 16 {
            avail = 0; // too narrow to wrap sensibly
        }
    }

    let rows = run::subst_bytes_warn(&format_rows(&tsv, keyw, avail, &s));
    if artw > 0 {
        paste_logo(&file, &rows);
    } else {
        // printf '%s\n' "$rows"
        let mut r = rows;
        let end = r.len();
        r.push(b'\n');
        common::out_printf(&r, end);
    }
    swatches(&s);
    exit(0)
}

#[cfg(test)]
mod tests {
    use super::uptime_desc_of;

    // /proc/uptime's first number, less its fraction, as bash's arithmetic
    // reads it in $((s / 86400)): each against bash 5.3.15
    #[test]
    fn uptime_is_bash_arithmetic_on_what_proc_uptime_says() {
        assert_eq!(uptime_desc_of(b"8100").as_deref(), Some("2h 15m"));
        assert_eq!(uptime_desc_of(b"90061").as_deref(), Some("1d 1h"));
        assert_eq!(uptime_desc_of(b"59").as_deref(), Some("0m"));
        // hexadecimal is a number to it, and octal
        assert_eq!(uptime_desc_of(b"0x10").as_deref(), Some("0m"));
        assert_eq!(uptime_desc_of(b"07400").as_deref(), Some("1h 4m"));
        // past 64 bits wraps around
        assert_eq!(uptime_desc_of(b"99999999999999999999").as_deref(), Some("89887495734400d 22h"));
        // what it stops at drops the row (its message goes to stderr)
        for v in [&b"abc"[..], b"1.2", b"08"] {
            assert_eq!(uptime_desc_of(v), None, "{v:?}");
        }
    }
}
