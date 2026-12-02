//! The SBOM, run against stand-ins: an rpm that answers only the program's
//! own query from a database file (the lines rpm 6.0.2 printed on Fedora 44,
//! as in tests/rpm-sbom.bats), a podman that answers `image inspect` with a
//! digest and runs `run --rm --network=none REF CMD...` as CMD, and a jq that
//! records its arguments and input and prints a marker. The toolchain image
//! has no jq, so the document's content is checked by the bats file against
//! the binary (rust/PORTING.md, parity); here it is what jq is handed. The
//! PATH is the stand-ins and links to cat and date, nothing else.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_rpm-sbom");
const REF: &str = "ghcr.io/arclight-digital/pulsar:44";
const DIGEST: &str = "sha256:05e3c351a7e762aca8fb067a9a92c1f775a7c4fbb1382c97cdd87bd6fb5b162c";
const QF: &str = r"%{NAME}\t%{EPOCH}\t%{VERSION}\t%{RELEASE}\t%{ARCH}\t%{LICENSE}\n";

const BASH: &str = "bash\t(none)\t5.3.9\t3.fc44\tx86_64\tGPL-3.0-or-later\n";
const KEY1: &str = "gpg-pubkey\t(none)\te9a491a3de247814e7e067eae06f8ecdd651ff2e\t5dadbbc1\t(none)\tpubkey\n";
const FONTS: &str = "fonts-filesystem\t1\t5.0.0\t2.fc44\tnoarch\tMIT\n";
const NM: &str = "NetworkManager\t1\t1.56.1\t2.fc44\tx86_64\tGPL-2.0-or-later AND LGPL-2.1-or-later\n";
const KEY2: &str = "gpg-pubkey\t(none)\t79bdb88f9bbf73910fd4095b6a2af96194843c65\t5dadbc64\t(none)\tpubkey\n";
const LIBSTDCXX: &str = "libstdc++\t(none)\t16.2.1\t2.fc44\tx86_64\tGPL-3.0-or-later AND LGPL-3.0-or-later\n";

// The query as rpm gets it, or a refusal. RPM_KILL ends it by a signal.
// What it was started with (cat's /proc status shows the dispositions the
// stand-in's shell got, which it hands on) and the program's own.
const RPM: &str = "#!/bin/sh\n\
    echo \"rpm $*\" >> \"$CALLS\"\n\
    [ \"$1 $2 $3\" = \"-qa --qf $WANT_QF\" ] || { echo \"rpm stub: unexpected query: $*\" >&2; exit 1; }\n\
    cat /proc/self/status > \"$OUT/rpm.status\"\n\
    cat /proc/$PPID/status > \"$OUT/parent.status\"\n\
    cat \"$RPMDB\"\n\
    [ -z \"$RPM_KILL\" ] || kill -\"$RPM_KILL\" $$\n\
    exit \"${RPM_EXIT:-0}\"\n";

// `image inspect REF --format {{.Digest}}` prints DIGEST and a newline, or
// exits 125 for an image it doesn't have (podman 5); INSPECT_OUT and
// INSPECT_EXIT replace that. `run` checks its options and runs the rest.
const PODMAN: &str = "#!/bin/sh\n\
    echo \"$(basename_) $*\" >> \"$CALLS\"\n\
    case \"$1\" in\n\
    image)\n\
      echo 'inspect complaint' >&2\n\
      if [ -n \"$INSPECT_EXIT\" ]; then printf '%s' \"$INSPECT_OUT\"; exit \"$INSPECT_EXIT\"; fi\n\
      [ -n \"$DIGEST\" ] || { echo \"Error: $3: image not known\" >&2; exit 125; }\n\
      printf '%s\\n' \"$DIGEST\" ;;\n\
    run)\n\
      shift\n\
      [ \"$1 $2 $3\" = \"--rm --network=none $REF_WANT\" ] || { echo \"podman stub: unexpected run: $*\" >&2; exit 1; }\n\
      shift 3\n\
      [ -z \"$RUN_EXIT\" ] || exit \"$RUN_EXIT\"\n\
      exec \"$@\" ;;\n\
    *) exit 125 ;;\n\
    esac\n";

// Each run's arguments, NUL-separated, and its input, in OUT; the first (-R)
// prints FIRST, the second DOC. jqN.closed: it was started with no stdout.
const JQ: &str = "#!/bin/sh\n\
    if [ \"$1\" = -R ]; then n=1; else n=2; fi\n\
    [ -e /proc/$$/fd/1 ] || : > \"$OUT/jq$n.closed\"\n\
    printf '%s\\0' \"$@\" > \"$OUT/jq$n.args\"\n\
    cat > \"$OUT/jq$n.in\"\n\
    if [ $n = 1 ]; then echo FIRST; exit \"${JQ1_EXIT:-0}\"; fi\n\
    echo DOC; exit \"${JQ2_EXIT:-0}\"\n";

const TOOLS: [&str; 2] = ["cat", "date"];

/// A tool's path on the PATH the tests were started with.
fn which(tool: &str) -> PathBuf {
    std::env::var_os("PATH")
        .and_then(|p| std::env::split_paths(&p).map(|d| d.join(tool)).find(|f| f.is_file()))
        .unwrap_or_else(|| panic!("{tool} is not on PATH"))
}

fn write_exe(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct T {
    dir: PathBuf,
}

struct Run {
    status: i32,
    stdout: String,
    stderr: String,
}

impl T {
    fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("rpm-sbom-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["stub", "tools", "out"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        write_exe(&dir.join("stub/rpm"), RPM);
        write_exe(&dir.join("stub/podman"), &PODMAN.replace("$(basename_)", "podman"));
        write_exe(&dir.join("stub/jq"), JQ);
        // The harmless tools the stand-ins and the program run by name, as
        // links: nothing else of the system's is on the PATH, so a stand-in
        // taken away is "command not found", never the real rpm.
        for tool in TOOLS {
            std::os::unix::fs::symlink(which(tool), dir.join("tools").join(tool)).unwrap();
        }
        let t = T { dir };
        t.db(&[BASH, KEY1, FONTS, NM, KEY2, LIBSTDCXX].concat());
        t
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn db(&self, text: &str) {
        std::fs::write(self.p("rpmdb"), text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    fn calls(&self) -> String {
        self.read("calls")
    }

    /// A jq run's arguments; empty when it didn't run.
    fn jq_args(&self, n: u32) -> Vec<String> {
        let a = self.read(&format!("out/jq{n}.args"));
        a.split_terminator('\0').map(str::to_string).collect()
    }

    /// The second jq's value for --arg NAME.
    fn arg(&self, name: &str) -> String {
        let a = self.jq_args(2);
        let i = a.windows(2).position(|w| w[0] == "--arg" && w[1] == name).unwrap_or_else(|| panic!("no --arg {name}: {a:?}"));
        a[i + 2].clone()
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .env_clear()
            .env("PATH", format!("{}:{}", self.p("stub").display(), self.p("tools").display()))
            .env("CALLS", self.p("calls"))
            .env("RPMDB", self.p("rpmdb"))
            .env("OUT", self.p("out"))
            .env("WANT_QF", QF)
            .env("DIGEST", DIGEST)
            .env("REF_WANT", REF);
        no_core(&mut c);
        c
    }

    fn run_with(&self, c: &mut Command) -> Run {
        let out = c.output().unwrap();
        Run {
            status: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into(),
            stderr: String::from_utf8_lossy(&out.stderr).into(),
        }
    }

    fn run(&self, args: &[&str]) -> Run {
        self.run_with(&mut self.cmd(args))
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// No core file, whatever a child does: a rootless container shares the
/// host's core_pattern.
fn no_core(c: &mut Command) {
    unsafe {
        c.pre_exec(|| {
            let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &zero);
            Ok(())
        });
    }
}

// The two jq programs, word for word as scripts/rpm-sbom.sh passes them (the
// text between its single quotes): the document is what they make, and
// these tests are the ones every image build runs.
const FILTER_PACKAGES: &str = r#"
      split("\n") | map(select(length > 0) | split("\t"))
      | map({
          name:    .[0],
          epoch:   .[1],
          version: .[2],
          release: .[3],
          arch:    .[4],
          license: (.[5] // "NOASSERTION")
        })
      | map(. + {
          # The whole value stays parenthesised. Inside object construction jq
          # parses values at a restricted precedence, and older builds reject a
          # bare "(if ... end) + .x" here with "unexpected +, expecting }" --
          # which newer jq accepts, so this passed on Fedora and failed on the
          # Ubuntu runner.
          nevr: ((if .epoch == "(none)" or .epoch == "" then "" else .epoch + ":" end)
                 + .version + "-" + .release)
        })"#;

const FILTER_DOCUMENT: &str = r#"
      {
        spdxVersion: "SPDX-2.3",
        dataLicense: "CC0-1.0",
        SPDXID: "SPDXRef-DOCUMENT",
        name: $ref,
        documentNamespace: $ns,
        creationInfo: {
          created: $created,
          creators: ["Tool: pulsar-rpm-sbom", "Organization: Arclight"]
        },
        comment: "Package inventory read from the image RPM database. filesAnalyzed is false throughout: no file-level records are produced.",
        packages: (to_entries | map(
          .key as $i | .value as $p | {
            SPDXID: ("SPDXRef-Package-rpm-" + ($p.name | gsub("[^a-zA-Z0-9.-]"; "-")) + "-" + ($i | tostring)),
            name: $p.name,
            versionInfo: $p.nevr,
            downloadLocation: "NOASSERTION",
            filesAnalyzed: false,
            licenseConcluded: "NOASSERTION",
            licenseDeclared: ($p.license // "NOASSERTION"),
            copyrightText: "NOASSERTION",
            externalRefs: [{
              referenceCategory: "PACKAGE-MANAGER",
              referenceType: "purl",
              referenceLocator: ("pkg:rpm/fedora/" + $p.name + "@" + $p.nevr + "?arch=" + $p.arch)
            }]
          })),
        relationships: (to_entries | map({
          spdxElementId: "SPDXRef-DOCUMENT",
          relatedSpdxElement: ("SPDXRef-Package-rpm-" + (.value.name | gsub("[^a-zA-Z0-9.-]"; "-")) + "-" + (.key | tostring)),
          relationshipType: "DESCRIBES"
        }))
      }"#;

#[test]
fn the_jq_programs_are_the_scripts_word_for_word() {
    let t = T::new("programs");
    ok(&t.run(&[REF]));
    assert_eq!(t.jq_args(1)[3], FILTER_PACKAGES);
    assert_eq!(t.jq_args(2)[12], FILTER_DOCUMENT);
}

fn ok(r: &Run) {
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "DOC\n", "{}", r.stderr);
}

#[test]
fn an_image_is_queried_in_a_container_with_no_network() {
    let t = T::new("image");
    let r = t.run(&[REF]);
    ok(&r);
    assert_eq!(
        t.calls(),
        format!(
            "podman image inspect {REF} --format {{{{.Digest}}}}\n\
             podman run --rm --network=none {REF} rpm -qa --qf {QF}\n\
             rpm -qa --qf {QF}\n"
        )
    );
    // the runtime's complaints about the inspect are dropped
    assert!(!r.stderr.contains("inspect complaint"), "{}", r.stderr);
}

#[test]
fn every_rpm_but_the_signing_keys_is_handed_to_jq_in_order() {
    let t = T::new("lines");
    ok(&t.run(&[REF]));
    assert_eq!(t.read("out/jq1.in"), [BASH, FONTS, NM, LIBSTDCXX].concat());
    let a = t.jq_args(1);
    assert_eq!(a[..3], ["-R", "-s", "-c"]);
    assert_eq!(a.len(), 4, "{a:?}");
    assert!(a[3].contains(r#"split("\n") | map(select(length > 0) | split("\t"))"#), "{}", a[3]);
    assert!(a[3].contains(r#"license: (.[5] // "NOASSERTION")"#), "{}", a[3]);
    assert!(a[3].contains(r#"(if .epoch == "(none)" or .epoch == "" then "" else .epoch + ":" end)"#), "{}", a[3]);
    // the first jq's output is the second's input, and the second's is ours
    assert_eq!(t.read("out/jq2.in"), "FIRST\n");
}

#[test]
fn the_signing_keys_are_counted_on_stderr() {
    let t = T::new("keys");
    let r = t.run(&[REF]);
    ok(&r);
    assert_eq!(r.stderr, "note: excluded 2 gpg-pubkey pseudo-package(s)\n");

    t.db(&[BASH, FONTS].concat());
    let r = t.run(&[REF]);
    ok(&r);
    assert_eq!(r.stderr, "");
}

/// The note is `echo ... >&2`, the last command of an `||` list: when it
/// can't be written, set -e ends the run there, status 1, with no document
/// and no jq run; a pipe nobody reads kills it with SIGPIPE, as it killed
/// bash, unless SIGPIPE was ignored at start. With no keys there is no
/// note, and nothing changes.
#[test]
fn a_note_that_cannot_be_written_ends_the_run_before_the_document() {
    use std::os::unix::process::ExitStatusExt;
    let full = || std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap();

    let t = T::new("note-full");
    let r = t.run_with(t.cmd(&[REF]).stderr(full()));
    assert_eq!((r.status, r.stdout.as_str()), (1, ""));
    assert!(t.jq_args(1).is_empty() && t.jq_args(2).is_empty());

    let t = T::new("note-closed");
    let mut c = t.cmd(&[REF]);
    unsafe {
        c.pre_exec(|| {
            libc::close(2);
            Ok(())
        });
    }
    let r = t.run_with(&mut c);
    assert_eq!((r.status, r.stdout.as_str()), (1, ""));
    assert!(t.jq_args(1).is_empty() && t.jq_args(2).is_empty());

    let t = T::new("note-pipe");
    for (ignored, want) in [(false, None), (true, Some(1))] {
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        unsafe { libc::close(fds[0]) };
        let w = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fds[1]) };
        let mut c = t.cmd(&[REF]);
        c.stderr(w);
        unsafe {
            c.pre_exec(move || {
                libc::signal(libc::SIGPIPE, if ignored { libc::SIG_IGN } else { libc::SIG_DFL });
                Ok(())
            });
        }
        let out = c.output().unwrap();
        assert_eq!(out.status.code(), want, "SIGPIPE ignored: {ignored}");
        if want.is_none() {
            assert_eq!(out.status.signal(), Some(libc::SIGPIPE));
        }
        assert!(out.stdout.is_empty());
        assert!(t.jq_args(2).is_empty());
    }

    let t = T::new("note-none");
    t.db(&[BASH, FONTS].concat());
    ok(&t.run_with(t.cmd(&[REF]).stderr(full())));
}

#[test]
fn a_line_with_under_five_fields_is_dropped_and_a_key_counts_with_none() {
    let t = T::new("short");
    t.db(&[
        "\n",
        "short\t(none)\t1\t2\n",
        "gpg-pubkey\n",
        "nolicense\t(none)\t1\t2\tx86_64\n",
        "extra\t(none)\t1\t2\tx86_64\tMIT\tmore\n",
        "\n\n\n",
    ]
    .concat());
    let r = t.run(&[REF]);
    ok(&r);
    assert_eq!(r.stderr, "note: excluded 1 gpg-pubkey pseudo-package(s)\n");
    assert_eq!(t.read("out/jq1.in"), "nolicense\t(none)\t1\t2\tx86_64\nextra\t(none)\t1\t2\tx86_64\tMIT\tmore\n");
}

#[test]
fn an_empty_database_hands_jq_nothing() {
    let t = T::new("empty");
    t.db("");
    let r = t.run(&[REF]);
    ok(&r);
    assert_eq!(r.stderr, "");
    assert_eq!(t.read("out/jq1.in"), "");
}

#[test]
fn nul_bytes_in_the_query_output_are_dropped_as_the_shell_dropped_them() {
    let t = T::new("nul");
    t.db("ba\0sh\t(none)\t5.3.9\t3.fc44\tx86_64\tGPL\0-3.0\n");
    let r = t.run(&[REF]);
    ok(&r);
    // once per substitution, however many
    assert_eq!(r.stderr, "rpm-sbom: warning: command substitution: ignored null byte in input\n");
    assert_eq!(t.read("out/jq1.in"), "bash\t(none)\t5.3.9\t3.fc44\tx86_64\tGPL-3.0\n");
}

#[test]
fn the_document_is_named_after_the_exact_digest_it_describes() {
    let t = T::new("digest");
    ok(&t.run(&[REF]));
    assert_eq!(t.arg("ns"), format!("https://pulsar.arclight.digital/spdx/{DIGEST}"));
    assert_eq!(t.arg("digest"), DIGEST);
    assert_eq!(t.arg("ref"), REF);
    let a = t.jq_args(2);
    let prog = a.last().unwrap();
    assert_eq!(a.len(), 13, "{a:?}");
    assert!(prog.contains(r#"spdxVersion: "SPDX-2.3","#), "{prog}");
    assert!(prog.contains(r#"gsub("[^a-zA-Z0-9.-]"; "-")"#), "{prog}");
    assert!(prog.contains(r#"("pkg:rpm/fedora/" + $p.name + "@" + $p.nevr + "?arch=" + $p.arch)"#), "{prog}");
    assert!(prog.contains("filesAnalyzed: false,"), "{prog}");
}

#[test]
fn an_image_whose_digest_cannot_be_read_is_named_unknown() {
    let t = T::new("unknown");
    let r = t.run_with(t.cmd(&[REF]).env("DIGEST", ""));
    ok(&r);
    assert_eq!(t.arg("ns"), "https://pulsar.arclight.digital/spdx/unknown");
    assert_eq!(t.arg("digest"), "unknown");
    assert!(!r.stderr.contains("image not known"), "{}", r.stderr);
}

#[test]
fn what_a_failed_inspect_printed_is_still_the_digest() {
    // `$(... 2>/dev/null || echo "")`: its output, then echo's newline, cut
    let t = T::new("inspect-fails");
    ok(&t.run_with(t.cmd(&[REF]).env("INSPECT_EXIT", "1").env("INSPECT_OUT", "sha256:partial\n\n")));
    assert_eq!(t.arg("digest"), "sha256:partial");
}

#[test]
fn local_describes_the_running_system_from_its_own_rpm_database() {
    for args in [&["--local"][..], &[], &[""]] {
        let t = T::new("local");
        let r = t.run(args);
        if Path::new("/usr/lib/os-release").exists() {
            ok(&r);
            assert_eq!(t.calls(), format!("rpm -qa --qf {QF}\n"), "{args:?}");
            assert!(t.arg("ref").starts_with("local:"), "{}", t.arg("ref"));
            assert!(t.arg("ref").len() > "local:".len(), "{}", t.arg("ref"));
            assert_eq!(t.arg("ns"), "https://pulsar.arclight.digital/spdx/local");
            assert_eq!(t.arg("digest"), "local");
            assert_eq!(t.read("out/jq1.in"), [BASH, FONTS, NM, LIBSTDCXX].concat());
        } else {
            // sourcing a missing os-release failed the assignment: set -e
            assert_eq!((r.status, r.stdout.as_str(), r.stderr.as_str()), (1, "", ""));
            assert_eq!(t.calls(), "");
        }
    }
}

#[test]
fn source_date_epoch_pins_the_creation_time_as_an_spdx_date() {
    let t = T::new("sde");
    ok(&t.run_with(t.cmd(&[REF]).env("SOURCE_DATE_EPOCH", "1700000000")));
    assert_eq!(t.arg("created"), "2023-11-14T22:13:20Z");
}

#[test]
fn without_source_date_epoch_the_creation_time_is_now() {
    for sde in [None, Some("")] {
        let t = T::new("now");
        let mut c = t.cmd(&[REF]);
        if let Some(v) = sde {
            c.env("SOURCE_DATE_EPOCH", v);
        }
        ok(&t.run_with(&mut c));
        let created = t.arg("created");
        let shape: String = created.chars().map(|c| if c.is_ascii_digit() { '9' } else { c }).collect();
        assert_eq!(shape, "9999-99-99T99:99:99Z", "{created}");
        let year: u32 = created[..4].parse().unwrap();
        assert!(year >= 2026, "{created}");
    }
}

#[test]
fn an_epoch_date_cannot_read_leaves_the_time_empty_and_says_so() {
    let t = T::new("bad-sde");
    let r = t.run_with(t.cmd(&[REF]).env("SOURCE_DATE_EPOCH", "abc"));
    ok(&r);
    assert_eq!(t.arg("created"), "");
    assert!(r.stderr.contains("date: invalid date") && r.stderr.contains("@abc"), "{}", r.stderr);
}

#[test]
fn with_no_jq_it_refuses_in_one_line_before_anything_runs() {
    let t = T::new("nojq");
    std::fs::remove_file(t.p("stub/jq")).unwrap();
    let r = t.run(&[REF]);
    assert_eq!((r.status, r.stdout.as_str(), r.stderr.as_str()), (1, "", "jq is required\n"));
    assert_eq!(t.calls(), "");
}

#[test]
fn a_jq_that_is_there_but_not_executable_passes_the_check_and_fails_to_run() {
    // `command -v` finds a file it can't run; running it is then 126
    let t = T::new("jq-noexec");
    std::fs::set_permissions(t.p("stub/jq"), std::fs::Permissions::from_mode(0o644)).unwrap();
    let r = t.run(&[REF]);
    assert_eq!(r.status, 126, "{}", r.stderr);
    assert!(!r.stderr.contains("jq is required"), "{}", r.stderr);
    // named by the path it was found at, as bash names it
    let line = format!("rpm-sbom: {}: Permission denied\n", t.p("stub/jq").display());
    assert_eq!(r.stderr, format!("note: excluded 2 gpg-pubkey pseudo-package(s)\n{line}{line}"));
    assert_eq!(r.stdout, "");
}

/// The SigIgn mask in a /proc status file.
fn sigign(status: &str) -> u64 {
    let line = status.lines().find(|l| l.starts_with("SigIgn:")).unwrap_or_else(|| panic!("{status}"));
    u64::from_str_radix(line["SigIgn:".len()..].trim(), 16).unwrap()
}

const QUIT: u64 = 1 << (libc::SIGQUIT - 1);
const PIPE: u64 = 1 << (libc::SIGPIPE - 1);

#[test]
fn sigquit_is_ignored_here_and_given_back_to_what_runs_as_bash_does() {
    if !Path::new("/usr/lib/os-release").exists() {
        return;
    }
    let t = T::new("quit");
    ok(&t.run(&["--local"]));
    assert_ne!(sigign(&t.read("out/parent.status")) & QUIT, 0, "the program ignores SIGQUIT");
    assert_eq!(sigign(&t.read("out/rpm.status")) & QUIT, 0, "rpm gets it at the default");
    assert_eq!(sigign(&t.read("out/rpm.status")) & PIPE, 0, "and SIGPIPE at the default");

    // started with both ignored, what it runs gets both ignored
    let mut c = t.cmd(&["--local"]);
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGQUIT, libc::SIG_IGN);
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            Ok(())
        });
    }
    ok(&t.run_with(&mut c));
    assert_eq!(sigign(&t.read("out/rpm.status")) & (QUIT | PIPE), QUIT | PIPE);
}

#[test]
fn a_stdout_closed_at_start_is_closed_for_the_jq_that_writes_it() {
    let t = T::new("closed");
    let mut c = t.cmd(&[REF]);
    unsafe {
        c.pre_exec(|| {
            libc::close(1);
            Ok(())
        });
    }
    let r = t.run_with(&mut c);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert!(t.p("out/jq2.closed").exists());
    assert!(!t.p("out/jq1.closed").exists());
}

#[test]
fn a_failed_query_ends_the_run_with_its_status_and_writes_nothing() {
    let t = T::new("rpm-fails");
    let r = t.run_with(t.cmd(&["--local"]).env("RPM_EXIT", "3"));
    if Path::new("/usr/lib/os-release").exists() {
        assert_eq!((r.status, r.stdout.as_str()), (3, ""), "{}", r.stderr);
        assert!(t.jq_args(1).is_empty() && t.jq_args(2).is_empty());
    }

    let t = T::new("run-fails");
    let r = t.run_with(t.cmd(&[REF]).env("RUN_EXIT", "4"));
    assert_eq!((r.status, r.stdout.as_str()), (4, ""), "{}", r.stderr);
    assert!(t.jq_args(1).is_empty() && t.jq_args(2).is_empty());
    assert!(!t.calls().contains("\nrpm "), "{}", t.calls());
}

#[test]
fn a_query_killed_by_a_signal_is_128_plus_it() {
    let t = T::new("rpm-killed");
    let r = t.run_with(t.cmd(&[REF]).env("RPM_KILL", "TERM"));
    assert_eq!((r.status, r.stdout.as_str()), (143, ""), "{}", r.stderr);
}

#[test]
fn no_rpm_is_command_not_found() {
    let t = T::new("no-rpm");
    std::fs::remove_file(t.p("stub/rpm")).unwrap();
    let r = t.run(&[REF]);
    assert_eq!((r.status, r.stdout.as_str()), (127, ""), "{}", r.stderr);
    assert!(r.stderr.contains("rpm: not found") || r.stderr.contains("rpm: command not found"), "{}", r.stderr);
    if Path::new("/usr/lib/os-release").exists() {
        let r = t.run(&["--local"]);
        assert_eq!((r.status, r.stdout.as_str()), (127, ""), "{}", r.stderr);
        assert_eq!(r.stderr, "rpm-sbom: rpm: command not found\n");
    }

    // the runtime missing: no digest, and the query can't start
    let t = T::new("no-podman");
    std::fs::remove_file(t.p("stub/podman")).unwrap();
    let r = t.run(&[REF]);
    assert_eq!((r.status, r.stdout.as_str()), (127, ""), "{}", r.stderr);
    assert_eq!(r.stderr, "rpm-sbom: podman: command not found\n");
}

#[test]
fn container_runtime_names_another_runtime_and_empty_is_podman() {
    let t = T::new("runtime");
    write_exe(&t.p("stub/docker"), &PODMAN.replace("$(basename_)", "docker"));
    ok(&t.run_with(t.cmd(&[REF]).env("CONTAINER_RUNTIME", "docker")));
    assert!(t.calls().starts_with(&format!("docker image inspect {REF} --format {{{{.Digest}}}}\ndocker run ")), "{}", t.calls());
    assert!(!t.calls().contains("podman"), "{}", t.calls());

    let t = T::new("runtime-empty");
    ok(&t.run_with(t.cmd(&[REF]).env("CONTAINER_RUNTIME", "")));
    assert!(t.calls().starts_with("podman image inspect"), "{}", t.calls());

    let t = T::new("runtime-path");
    let r = t.run_with(t.cmd(&[REF]).env("CONTAINER_RUNTIME", "/nonexistent/podman"));
    assert_eq!((r.status, r.stdout.as_str()), (127, ""), "{}", r.stderr);
    assert_eq!(r.stderr, "rpm-sbom: /nonexistent/podman: No such file or directory\n");
}

#[test]
fn the_pipeline_fails_with_its_rightmost_failure() {
    let t = T::new("pipefail");
    let r = t.run_with(t.cmd(&[REF]).env("JQ1_EXIT", "5"));
    assert_eq!(r.status, 5, "{}", r.stderr);
    let r = t.run_with(t.cmd(&[REF]).env("JQ2_EXIT", "2"));
    assert_eq!(r.status, 2, "{}", r.stderr);
    let r = t.run_with(t.cmd(&[REF]).env("JQ1_EXIT", "5").env("JQ2_EXIT", "3"));
    assert_eq!(r.status, 3, "{}", r.stderr);
}
