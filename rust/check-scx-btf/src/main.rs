//! check-scx-btf: can this kernel load a sched_ext (BPF) scheduler?
//!
//!     check-scx-btf            the running kernel (/sys/kernel/btf/vmlinux)
//!     check-scx-btf --image    the kernel the image ships (/usr/lib/modules/*/vmlinuz)
//!     check-scx-btf --dump F   a saved `bpftool btf dump ... format raw`
//!
//! Exit 0: every public scx_bpf_* kfunc has a clean prototype, a scheduler
//! can attach. 1: it can't (some carry the implicit trailing `aux` argument,
//! a known Fedora build issue, or there are no scx kfuncs at all). 2: it
//! couldn't tell (no bpftool, no BTF, an empty or unreadable dump), which is
//! never read as either answer.
//!
//! A kfunc's `_impl` twin keeps `aux` by design (7.2+: scx_bpf_cid_curr(cid)
//! is public, scx_bpf_cid_curr_impl(cid, aux) the kernel's side) and is
//! skipped when its public twin is there; a lone `_impl` is checked like any
//! other. The build runs --image (Containerfile, scx-support step), and the
//! answer marks /usr/lib/pulsar/scx-supported.

use pulsar_core::{filter, output};
use std::process::ExitCode;

fn cannot(msg: &str) -> ExitCode {
    eprintln!("check-scx-btf: {msg}");
    ExitCode::from(2)
}

enum Mode {
    Running,
    Image,
    Dump(String),
}

fn main() -> ExitCode {
    let mut mode = Mode::Running;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--image" => mode = Mode::Image,
            "--dump" => mode = Mode::Dump(args.next().unwrap_or_default()),
            "-h" | "--help" => {
                println!("check-scx-btf [--image | --dump FILE]: can this kernel load a sched_ext scheduler?");
                println!("exit 0 yes, 1 no, 2 could not tell");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown argument: {other}");
                return ExitCode::from(2);
            }
        }
    }
    let dump = match mode {
        Mode::Dump(path) => match std::fs::read(&path) {
            Ok(d) => d,
            Err(_) => return cannot(&format!("cannot read dump file: {path}")),
        },
        Mode::Running => {
            let btf = std::env::var("PULSAR_KERNEL_BTF").unwrap_or_else(|_| "/sys/kernel/btf/vmlinux".into());
            if std::fs::File::open(&btf).is_err() {
                return cannot(&format!("{btf} is not readable"));
            }
            if which::which("bpftool").is_err() {
                return cannot("bpftool is not installed");
            }
            match output("bpftool", &["btf", "dump", "file", &btf, "format", "raw"]) {
                Some(d) => d,
                None => return cannot("bpftool could not dump the running kernel's BTF"),
            }
        }
        Mode::Image => match image_dump() {
            Ok(d) => d,
            Err(e) => return cannot(&e),
        },
    };
    if dump.is_empty() {
        return cannot("BTF dump is empty");
    }
    match verdict(&String::from_utf8_lossy(&dump)) {
        Verdict::NoProto(name, tid) => {
            eprintln!("check-scx-btf: {name} has no FUNC_PROTO [{tid}] in the dump");
            ExitCode::from(2)
        }
        Verdict::NoScx => {
            println!("no scx_bpf_* kfuncs in this kernel's BTF: sched_ext is not available");
            ExitCode::from(1)
        }
        Verdict::Counted { clean, malformed } => {
            for (name, params) in malformed.iter().take(5) {
                println!("  MALFORMED  {name}({})", params.join(", "));
            }
            if malformed.len() > 5 {
                println!("  ... and {} more", malformed.len() - 5);
            }
            println!("scx kfuncs: {clean} clean, {} carrying the implicit 'aux' argument", malformed.len());
            ExitCode::from(if malformed.is_empty() { 0 } else { 1 })
        }
    }
}

/// The shipped kernel's BTF: vmlinux out of the compressed vmlinuz, dumped.
fn image_dump() -> Result<Vec<u8>, String> {
    if which::which("bpftool").is_err() {
        return Err("bpftool is not installed".into());
    }
    let modules = std::env::var("PULSAR_MODULES_DIR").unwrap_or_else(|_| "/usr/lib/modules".into());
    let mut kernels: Vec<String> = std::fs::read_dir(&modules)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| format!("{}/vmlinuz", e.path().display()))
                .filter(|p| std::fs::metadata(p).map_or(false, |m| m.is_file()))
                .collect()
        })
        .unwrap_or_default();
    kernels.sort();
    let vmlinuz = kernels.first().ok_or(format!("no {modules}/*/vmlinuz found"))?;
    println!("kernel image: {vmlinuz}");
    let blob = std::fs::read(vmlinuz).map_err(|_| format!("could not extract vmlinux from {vmlinuz}"))?;
    let elf = extract_vmlinux(&blob).ok_or(format!("could not extract vmlinux from {vmlinuz}"))?;
    let work = tempfile::Builder::new().prefix("check-scx-btf").tempdir().map_err(|e| format!("no temporary folder: {e}"))?;
    let path = work.path().join("vmlinux");
    std::fs::write(&path, elf).map_err(|e| format!("could not write vmlinux: {e}"))?;
    output("bpftool", &["btf", "dump", "file", &path.to_string_lossy(), "format", "raw"])
        .ok_or_else(|| "no BTF section in the extracted vmlinux".into())
}

/// The kernel ELF inside a compressed vmlinuz: each compression's magic,
/// in order, tried at each place it appears, until one decompresses to an
/// ELF of more than 10 MB.
///
/// This is what the kernel's scripts/extract-vmlinux does, and kernel-devel
/// ships that script (/usr/src/kernels/<version>/scripts/extract-vmlinux).
/// It is not run here because the image build has no kernel-devel on a
/// night its exact version is not published (the dev-tools step,
/// build/pulsar-build/src/steps/dev_tools.rs), and this check must answer
/// on that night too. If kernel-devel becomes a fixed part of the build,
/// run the script and delete this.
fn extract_vmlinux(blob: &[u8]) -> Option<Vec<u8>> {
    const KINDS: &[(&[u8], &str, &[&str])] = &[
        (b"\x28\xb5\x2f\xfd", "zstd", &["-d", "-c"]),
        (b"\x1f\x8b\x08", "gzip", &["-dc"]),
        (b"\x02\x21\x4c\x18", "lz4", &["-d"]),
        (b"\xfd7zXZ\x00", "xz", &["-dc"]),
        (b"\x5d\x00\x00", "xz", &["-dc"]),
    ];
    for (magic, tool, args) in KINDS {
        let mut from = 0;
        while let Some(i) = find(blob, magic, from) {
            let Some(out) = filter(tool, args, &blob[i..]) else { break };
            if out.len() > 10_000_000 && out.starts_with(b"\x7fELF") {
                return Some(out);
            }
            from = i + 1;
        }
    }
    None
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from >= hay.len() {
        return None;
    }
    hay[from..].windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

#[derive(Debug, PartialEq)]
enum Verdict {
    /// a kfunc whose prototype isn't in the dump: can't tell
    NoProto(String, String),
    NoScx,
    Counted { clean: usize, malformed: Vec<(String, Vec<String>)> },
}

/// The answer from a raw BTF dump: each public scx_bpf_* kfunc's prototype,
/// clean or ending in `aux`.
fn verdict(dump: &str) -> Verdict {
    let mut protos: std::collections::HashMap<String, Vec<String>> = Default::default();
    let mut cur: Option<String> = None;
    for line in dump.lines() {
        if let Some(id) = type_line(line, "FUNC_PROTO") {
            protos.insert(id.clone(), Vec::new());
            cur = Some(id);
        } else if let (Some(id), Some(rest)) = (&cur, line.strip_prefix("\t'")) {
            let name = rest.split('\'').next().unwrap_or_default();
            protos.get_mut(id).unwrap().push(name.to_string());
        } else if !line.starts_with('\t') {
            cur = None;
        }
    }
    // in the order they first appear; a later line for the same name wins
    let mut funcs: Vec<(String, String)> = Vec::new();
    for line in dump.lines() {
        if let Some((name, tid)) = scx_func(line) {
            match funcs.iter_mut().find(|(n, _)| *n == name) {
                Some(f) => f.1 = tid,
                None => funcs.push((name, tid)),
            }
        }
    }
    let (mut clean, mut malformed) = (0, Vec::new());
    for (name, tid) in &funcs {
        if let Some(base) = name.strip_suffix("_impl") {
            if funcs.iter().any(|(n, _)| n == base) {
                continue;
            }
        }
        let Some(params) = protos.get(tid) else { return Verdict::NoProto(name.clone(), tid.clone()) };
        if params.last().map(String::as_str) == Some("aux") {
            malformed.push((name.clone(), params.clone()));
        } else {
            clean += 1;
        }
    }
    if clean == 0 && malformed.is_empty() {
        return Verdict::NoScx;
    }
    Verdict::Counted { clean, malformed }
}

/// `[N] KIND ...` at the start of a line: N.
fn type_line(line: &str, kind: &str) -> Option<String> {
    let rest = line.strip_prefix('[')?;
    let (id, rest) = rest.split_once("] ")?;
    (id.bytes().all(|b| b.is_ascii_digit()) && !id.is_empty() && rest.starts_with(kind)).then(|| id.to_string())
}

/// `[N] FUNC 'scx_bpf_<word>' type_id=<T>`: the name and T.
fn scx_func(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix('[')?;
    let (id, rest) = rest.split_once("] FUNC '")?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (name, rest) = rest.split_once("' type_id=")?;
    let word = name.strip_prefix("scx_bpf_")?;
    if word.is_empty() || !word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    let tid: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    (!tid.is_empty()).then(|| (name.to_string(), tid))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = "[1] FUNC_PROTO '(anon)' ret_type_id=0 vlen=1\n\t'cpu' type_id=2\n\
                        [2] FUNC_PROTO '(anon)' ret_type_id=0 vlen=2\n\t'cpu' type_id=2\n\t'aux' type_id=3\n\
                        [10] FUNC 'scx_bpf_a' type_id=1 linkage=static\n\
                        [11] FUNC 'scx_bpf_b' type_id=2 linkage=static\n\
                        [12] FUNC 'scx_bpf_a_impl' type_id=2 linkage=static\n";

    #[test]
    fn verdicts() {
        assert_eq!(
            verdict(DUMP),
            Verdict::Counted { clean: 1, malformed: vec![("scx_bpf_b".into(), vec!["cpu".into(), "aux".into()])] }
        );
        assert_eq!(verdict("[1] FUNC 'printk' type_id=2 linkage=static\n"), Verdict::NoScx);
        assert_eq!(
            verdict("[5] FUNC 'scx_bpf_x' type_id=99 linkage=static\n"),
            Verdict::NoProto("scx_bpf_x".into(), "99".into())
        );
    }
}
