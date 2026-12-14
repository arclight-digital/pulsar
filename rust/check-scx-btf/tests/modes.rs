//! The running and image modes, which ask bpftool (a stand-in here, as the
//! real one answers `btf dump file F format raw`: the dump for a raw BTF
//! file or an ELF, "No such file", exit 254, for a missing one, "Unknown
//! error 4001", exit 95, for anything else). The build runs --image.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard};

const BIN: &str = env!("CARGO_BIN_EXE_check-scx-btf");

// Writing the bpftool stand-in while another thread forks gzip/check-scx-btf
// lets the child briefly inherit the writable fd and trigger ETXTBSY.
static SERIAL: Mutex<()> = Mutex::new(());

struct Env {
    dir: PathBuf,
    _guard: MutexGuard<'static, ()>,
}

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

impl Env {
    fn new(name: &str) -> Env {
        let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("check-scx-btf-modes.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("stub")).unwrap();
        std::fs::create_dir_all(dir.join("modules")).unwrap();
        std::fs::create_dir_all(dir.join("tmp")).unwrap();
        let stub = dir.join("stub/bpftool");
        std::fs::write(
            &stub,
            "#!/bin/sh\n[ \"$1 $2 $3 $5 $6\" = \"btf dump file format raw\" ] || exit 64\nf=$4\n\
             [ -r \"$f\" ] || { echo \"Error: failed to load BTF from $f: No such file or directory\" >&2; exit 254; }\n\
             case \"$(head -c 4 \"$f\" | od -An -tx1 | tr -d ' \\n')\" in\n\
             9feb*|7f454c46) cat \"$BTF_DUMP\" ;;\n\
             *) echo \"Error: failed to load BTF from $f: Unknown error 4001\" >&2; exit 95 ;;\nesac\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("btf-vmlinux"), b"\x9f\xeb\x01\x00").unwrap();
        Env { dir, _guard }
    }

    fn run(&self, args: &[&str], dump: &str, path: Option<&str>) -> (i32, String) {
        let path = path.map(str::to_string).unwrap_or_else(|| {
            format!("{}:{}", self.dir.join("stub").display(), std::env::var("PATH").unwrap())
        });
        let out = Command::new(BIN)
            .args(args)
            .env("PATH", path)
            .env("BTF_DUMP", fixture(dump))
            .env("PULSAR_KERNEL_BTF", self.dir.join("btf-vmlinux"))
            .env("PULSAR_MODULES_DIR", self.dir.join("modules"))
            .env("TMPDIR", self.dir.join("tmp"))
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap(), text)
    }

    /// A bzImage-shaped kernel: "MZ" and "HdrS", then a gzip'd ELF the size
    /// of a kernel further in (Fedora's carries zstd; every box has gzip).
    fn vmlinuz(&self) {
        let elf: Vec<u8> = b"\x7fELF".iter().copied().chain(std::iter::repeat(0).take(11_000_000)).collect();
        let mut gz = Command::new("gzip").args(["-n", "-1"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut stdin = gz.stdin.take().unwrap();
        let w = std::thread::spawn(move || std::io::Write::write_all(&mut stdin, &elf).unwrap());
        let packed = gz.wait_with_output().unwrap().stdout;
        w.join().unwrap();
        let mut blob = b"MZ".to_vec();
        blob.extend(std::iter::repeat(0).take(512));
        blob.extend(b"HdrS");
        blob.extend(std::iter::repeat(0).take(1024));
        blob.extend(packed);
        let d = self.dir.join("modules/7.2.8-200.fc44.x86_64");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("vmlinuz"), blob).unwrap();
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn empty_dir(p: &Path) -> bool {
    std::fs::read_dir(p).map_or(false, |mut r| r.next().is_none())
}

#[test]
fn with_no_argument_it_judges_the_running_kernels_btf() {
    let e = Env::new("running");
    let (rc, out) = e.run(&[], "btf-clean.txt", None);
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("0 carrying"), "{out}");
    assert_eq!(e.run(&[], "btf-malformed.txt", None).0, 1);
}

#[test]
fn an_unreadable_running_btf_is_cannot_determine_and_names_the_file() {
    let e = Env::new("unreadable");
    std::fs::remove_file(e.dir.join("btf-vmlinux")).unwrap();
    let (rc, out) = e.run(&[], "btf-clean.txt", None);
    assert_eq!(rc, 2, "{out}");
    assert!(out.contains(&format!("{} is not readable", e.dir.join("btf-vmlinux").display())), "{out}");
}

#[test]
fn no_bpftool_is_cannot_determine_and_says_so() {
    let e = Env::new("nobpftool");
    let none = e.dir.join("tmp").display().to_string();
    for args in [&[][..], &["--image"][..]] {
        let (rc, out) = e.run(args, "btf-clean.txt", Some(&none));
        assert_eq!(rc, 2, "{out}");
        assert!(out.contains("bpftool is not installed"), "{out}");
    }
}

#[test]
fn image_the_kernel_images_own_btf_is_judged_and_nothing_is_left_in_tmpdir() {
    let e = Env::new("image");
    e.vmlinuz();
    let (rc, out) = e.run(&["--image"], "btf-clean.txt", None);
    assert_eq!(rc, 0, "{out}");
    assert!(out.contains("0 carrying"), "{out}");
    // the extracted vmlinux is tens of MB a run
    assert!(empty_dir(&e.dir.join("tmp")), "left behind in TMPDIR");
}

#[test]
fn image_with_no_kernel_image_is_cannot_determine_and_says_so() {
    let e = Env::new("nokernel");
    let (rc, out) = e.run(&["--image"], "btf-clean.txt", None);
    assert_eq!(rc, 2, "{out}");
    assert!(out.contains(&format!("no {}/*/vmlinuz found", e.dir.join("modules").display())), "{out}");
}
