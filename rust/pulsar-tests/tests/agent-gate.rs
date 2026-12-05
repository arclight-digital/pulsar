//! The push gate, end to end with real git: a sandboxed agent's push goes
//! through pulsar-agent-gate to an "upstream" on a local path, and the policy
//! holds whatever the agent asks for. Nothing is stubbed.
//!
//! The gate is rust/pulsar-agent-gate, run as the sandbox runs it, as a
//! program: PULSAR_AGENT_GATE names the binary (rust/target/release/
//! pulsar-agent-gate once built, or /usr/libexec/pulsar/pulsar-agent-gate).
//! Without it every case skips. These are the gate's only tests that run
//! git: the toolchain image the crates' own tests run in has none.
//! PATH holds links to git and the few tools the gate, git and the fake
//! GitHub use, nothing else. (Port of tests/agent-gate.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;
use std::process::{Child, Command, Stdio};

const TOOLS: &[&str] = &["git", "sh", "bash", "env", "cat", "python3", "touch", "ssh"];

struct Env {
    t: Tmp,
    gate: String,
    sock: String,
    path: String,
    url: String,
    gate_child: Option<Child>,
    api_child: Option<Child>,
}

impl Drop for Env {
    fn drop(&mut self) {
        for c in [self.gate_child.as_mut(), self.api_child.as_mut()].into_iter().flatten() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_file(&self.sock);
    }
}

fn base_env(t: &Tmp) -> Vec<(String, String)> {
    let _ = t;
    [
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@t"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@t"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        // the host's own credential: what the gate may use, and the sandbox never sees
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "credential.helper"),
        ("GIT_CONFIG_VALUE_0", "!f() { echo username=x; echo password=tok-host-only; }; f"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

static NUM: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn setup() -> Option<Env> {
    let gate = std::env::var("PULSAR_AGENT_GATE").unwrap_or_default();
    if gate.is_empty() || !std::path::Path::new(&gate).is_file() {
        pulsar_tests::skip("needs the gate: PULSAR_AGENT_GATE=<the built pulsar-agent-gate>");
        return None;
    }
    let t = Tmp::new();
    let available: Vec<&str> = TOOLS
        .iter()
        .copied()
        .filter(|x| ["/usr/bin", "/bin"].iter().any(|d| std::path::Path::new(d).join(x).exists()))
        .collect();
    tool_links(&t.join("tools"), &available);
    let path = t.s("tools");
    // a socket path has to fit in 108 bytes
    let sock = format!(
        "/tmp/pgate.{}.{}.sock",
        std::process::id(),
        NUM.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    );
    let mut e = Env { url: t.s("upstream.git"), t, gate, sock, path, gate_child: None, api_child: None };
    e.ok(&["init", "-q", "--bare", "-b", "main", &e.t.s("upstream.git")]);
    e.git(&["clone", "-q", &e.t.s("upstream.git"), &e.t.s("project")]);
    std::fs::write(e.t.join("project/a"), "a\n").expect("a");
    e.ok(&["-C", &e.t.s("project"), "add", "a"]);
    e.ok(&["-C", &e.t.s("project"), "commit", "-qm", "a"]);
    e.ok(&["-C", &e.t.s("project"), "push", "-q", "origin", "main"]);
    let r = e.gate_run(&["setup", &e.t.s("mirror.git"), &e.t.s("project"), &e.gate.clone()]);
    assert_eq!(r.status, 0, "{}", r.output);
    e.serve(None);
    Some(e)
}

impl Env {
    fn vars(&self) -> Vec<(String, String)> {
        let mut v = base_env(&self.t);
        v.push(("PULSAR_GATE_PUSHED".into(), self.t.s("pushed")));
        v
    }
    fn cmd(&self, prog: &str, args: &[&str], unset_creds: bool) -> Ran {
        let vars = self.vars();
        let vr: Vec<(&str, &str)> = vars
            .iter()
            .filter(|(k, _)| !(unset_creds && k.starts_with("GIT_CONFIG_") && k != "GIT_CONFIG_GLOBAL"))
            .map(|(k, x)| (k.as_str(), x.as_str()))
            .collect();
        run_in(Some(&self.t.0), prog, args, &self.path, &vr)
    }
    fn git(&self, args: &[&str]) -> Ran {
        self.cmd(&self.t.s("tools/git"), args, false)
    }
    /// git that must succeed (a bats line outside `run`)
    fn ok(&self, args: &[&str]) -> String {
        let r = self.git(args);
        assert_eq!(r.status, 0, "git {args:?}: {}", r.output);
        r.output
    }
    fn gate_run(&self, args: &[&str]) -> Ran {
        self.cmd(&self.gate, args, false)
    }
    /// "$GATE" serve "$SOCK" "$T/mirror.git" 2>"$T/serve.log" &, waited for
    fn serve(&mut self, api: Option<&str>) {
        let log = std::fs::File::create(self.t.join("serve.log")).expect("serve.log");
        let mut c = Command::new(&self.gate);
        c.args(["serve", &self.sock, &self.t.s("mirror.git")])
            .env("PATH", &self.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log));
        for (k, v) in self.vars() {
            c.env(k, v);
        }
        if let Some(a) = api {
            c.env("PULSAR_GATE_GITHUB_API", a);
        }
        no_core(&mut c);
        self.gate_child = Some(c.spawn().expect("the gate"));
        for _ in 0..50 {
            if is_socket(&self.sock) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    /// git as the sandbox has it: origin rewritten to the gate, no credentials
    fn agit(&self, args: &[&str]) -> Ran {
        let rewrite = format!("url.ext::{} connect {} %s origin.insteadOf={}", self.gate, self.sock, self.url);
        let mut a = vec!["-C".to_string(), self.t.s("project"), "-c".into(), "protocol.ext.allow=always".into(), "-c".into(), rewrite];
        a.extend(args.iter().map(|s| s.to_string()));
        let ar: Vec<&str> = a.iter().map(String::as_str).collect();
        self.git(&ar)
    }
    fn commit(&self, what: &str) {
        let f = self.t.join("project/a");
        let mut text = std::fs::read_to_string(&f).expect("a");
        text.push_str(what);
        text.push('\n');
        std::fs::write(&f, text).expect("a");
        self.ok(&["-C", &self.t.s("project"), "commit", "-qam", what]);
    }
    fn upstream(&self, rev: &str) -> String {
        self.git(&["-C", &self.t.s("upstream.git"), "rev-parse", "--verify", "--quiet", rev]).output
    }
    fn project_rev(&self, rev: &str) -> String {
        self.ok(&["-C", &self.t.s("project"), "rev-parse", rev])
    }
    fn mirror_config(&self, args: &[&str]) -> Ran {
        let mut a = vec!["-C", "", "config"];
        let m = self.t.s("mirror.git");
        a[1] = &m;
        a.extend_from_slice(args);
        self.git(&a)
    }
    /// gh as the sandbox has it: no credential in its own environment
    fn sgh(&self, args: &[&str]) -> Ran {
        let mut a = vec!["gh", self.sock.as_str()];
        a.extend_from_slice(args);
        let vars = self.vars();
        let vr: Vec<(&str, &str)> = vars
            .iter()
            .filter(|(k, _)| !["GIT_CONFIG_COUNT", "GIT_CONFIG_KEY_0", "GIT_CONFIG_VALUE_0"].contains(&k.as_str()))
            .map(|(k, x)| (k.as_str(), x.as_str()))
            .collect();
        // env -u: the variables gone, not empty
        let mut ea: Vec<&str> = vec!["-u", "GIT_CONFIG_COUNT", "-u", "GIT_CONFIG_KEY_0", "-u", "GIT_CONFIG_VALUE_0", &self.gate];
        ea.extend_from_slice(&a);
        run_in(Some(&self.t.join("project")), &self.t.s("tools/env"), &ea, &self.path, &vr)
    }
    /// A fake GitHub API on localhost records what it is sent. The pinned URL
    /// looks like GitHub; git fetches it from the local upstream by insteadOf.
    fn fake_github(&mut self) {
        let py = r#"import http.server, json, sys
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        with open(sys.argv[2], "a") as f:
            f.write(json.dumps({"path": self.path, "auth": self.headers["Authorization"], "body": body}) + "\n")
        if body["head"] == "moved" and self.path != "/elsewhere":
            self.send_response(307); self.send_header("Location", "/elsewhere"); self.end_headers()
            self.wfile.write(json.dumps({"message": "Moved"}).encode()); return
        if body["head"] == "dup":
            self.send_response(422); self.end_headers()
            self.wfile.write(json.dumps({"message": "Validation Failed",
                "errors": [{"message": "A pull request already exists"}]}).encode()); return
        self.send_response(201); self.end_headers()
        self.wfile.write(json.dumps({"html_url": "https://github.com/o/r/pull/7", "number": 7}).encode())
    def log_message(self, *a): pass
s = http.server.HTTPServer(("127.0.0.1", 0), H)
open(sys.argv[1], "w").write(str(s.server_port))
s.serve_forever()
"#;
        std::fs::write(self.t.join("api.py"), py).expect("api.py");
        let mut c = Command::new(self.t.s("tools/python3"));
        c.args([self.t.s("api.py"), self.t.s("port"), self.t.s("api.log")])
            .env("PATH", &self.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        no_core(&mut c);
        self.api_child = Some(c.spawn().expect("the fake API"));
        for _ in 0..50 {
            if std::fs::metadata(self.t.join("port")).is_ok_and(|m| m.len() > 0) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        // the gate is restarted with the API address in its environment
        if let Some(mut g) = self.gate_child.take() {
            let _ = g.kill();
            let _ = g.wait();
        }
        let _ = std::fs::remove_file(&self.sock);
        assert_eq!(self.mirror_config(&["remote.origin.url", "https://github.com/o/r"]).status, 0);
        let key = format!("url.{}.insteadOf", self.t.s("upstream.git"));
        assert_eq!(self.mirror_config(&[&key, "https://github.com/o/r"]).status, 0);
        let port = std::fs::read_to_string(self.t.join("port")).expect("port");
        self.serve(Some(&format!("http://127.0.0.1:{port}")));
    }
    fn kill_api(&mut self) {
        if let Some(mut a) = self.api_child.take() {
            let _ = a.kill();
            let _ = a.wait();
        }
    }
}

fn no_core(c: &mut Command) {
    use std::os::unix::process::CommandExt;
    unsafe {
        c.pre_exec(|| {
            let lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &lim);
            Ok(())
        });
    }
}

fn is_socket(p: &str) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::metadata(p).is_ok_and(|m| m.file_type().is_socket())
}

#[test]
fn a_fast_forward_push_reaches_the_real_remote_as_the_user() {
    let Some(e) = setup() else { return };
    e.commit("b");
    let r = e.agit(&["push", "origin", "main"]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(e.upstream("main"), e.project_rev("main"));
}

#[test]
fn a_new_branch_is_fine() {
    let Some(e) = setup() else { return };
    e.commit("b");
    let r = e.agit(&["push", "origin", "main:refs/heads/feature"]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(!e.upstream("feature").is_empty());
}

#[test]
fn force_push_delete_and_tags_are_refused_and_the_remote_is_untouched() {
    let Some(e) = setup() else { return };
    assert_eq!(e.agit(&["push", "-q", "origin", "main:refs/heads/feature"]).status, 0);
    let before = e.upstream("main");
    e.ok(&["-C", &e.t.s("project"), "commit", "-q", "--amend", "-m", "rewritten"]);
    let r = e.agit(&["push", "-f", "origin", "main"]);
    assert_ne!(r.status, 0);
    assert!(r.output.contains("force-push is not allowed"), "{}", r.output);
    assert_eq!(e.upstream("main"), before);
    let r = e.agit(&["push", "origin", ":feature"]);
    assert!(r.output.contains("deleting a branch is not allowed"), "{}", r.output);
    assert!(!e.upstream("feature").is_empty());
    e.ok(&["-C", &e.t.s("project"), "tag", "v1"]);
    let r = e.agit(&["push", "origin", "v1"]);
    assert!(r.output.contains("only branches can be pushed"), "{}", r.output);
    assert!(e.upstream("v1").is_empty());
}

#[test]
fn push_branches_keeps_the_default_branch_for_the_user() {
    let Some(e) = setup() else { return };
    assert_eq!(e.mirror_config(&["pulsar.push", "branches"]).status, 0);
    e.commit("b");
    let r = e.agit(&["push", "origin", "main"]);
    assert!(r.output.contains("only allows pushing to other branches"), "{}", r.output);
    let r = e.agit(&["push", "origin", "main:refs/heads/work"]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(!e.upstream("work").is_empty());
}

#[test]
fn push_off_refuses_everything_and_says_how_to_turn_it_on() {
    let Some(e) = setup() else { return };
    assert_eq!(e.mirror_config(&["pulsar.push", "off"]).status, 0);
    e.commit("b");
    let r = e.agit(&["push", "origin", "main:refs/heads/work"]);
    assert_ne!(r.status, 0);
    assert!(r.output.contains("pulsar agent sandbox push on"), "{}", r.output);
}

#[test]
fn pull_works_through_the_gate_fresh_from_the_real_remote() {
    let Some(e) = setup() else { return };
    e.git(&["clone", "-q", &e.t.s("upstream.git"), &e.t.s("other")]);
    let f = e.t.join("other/a");
    let mut text = std::fs::read_to_string(&f).expect("a");
    text.push_str("z\n");
    std::fs::write(&f, text).expect("a");
    e.ok(&["-C", &e.t.s("other"), "commit", "-qam", "z"]);
    e.ok(&["-C", &e.t.s("other"), "push", "-q", "origin", "main"]);
    let r = e.agit(&["pull", "-q", "--ff-only", "origin", "main"]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(e.project_rev("main"), e.upstream("main"));
}

#[test]
fn only_the_remotes_pinned_at_setup_exist_the_project_s_config_cannot_add_one() {
    let Some(e) = setup() else { return };
    e.ok(&["-C", &e.t.s("project"), "remote", "add", "evil", &e.t.s("evil.git")]);
    let url = format!("ext::{} connect {} %s evil", e.gate, e.sock);
    let r = e.git(&["-C", &e.t.s("project"), "-c", "protocol.ext.allow=always", "push", &url, "main"]);
    assert_ne!(r.status, 0);
    assert!(r.output.contains("no pinned remote 'evil'"), "{}", r.output);
}

#[test]
fn the_mirror_keeps_its_pinned_url_when_the_project_s_origin_moves() {
    let Some(e) = setup() else { return };
    e.ok(&["init", "-q", "--bare", "-b", "main", &e.t.s("evil.git")]);
    e.ok(&["-C", &e.t.s("project"), "remote", "set-url", "origin", &e.t.s("evil.git")]);
    assert_eq!(e.mirror_config(&["remote.origin.url"]).output, e.t.s("upstream.git"));
    let r = e.gate_run(&["setup", &e.t.s("mirror.git"), &e.t.s("project"), &e.gate]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(e.mirror_config(&["remote.origin.url"]).output, e.t.s("upstream.git"));
}

#[test]
fn the_gate_notes_each_branch_that_reached_the_remote_and_only_those() {
    let Some(e) = setup() else { return };
    e.commit("b");
    assert_eq!(e.agit(&["push", "-q", "origin", "main:refs/heads/feature"]).status, 0);
    e.ok(&["-C", &e.t.s("project"), "commit", "-q", "--amend", "-m", "rewritten"]);
    let _ = e.agit(&["push", "-f", "origin", "main:refs/heads/feature"]);
    let pushed = std::fs::read_to_string(e.t.join("pushed")).expect("pushed");
    assert_eq!(pushed.trim_end_matches('\n'), "origin\trefs/heads/feature");
}

// --- pull requests: `gh pr create` through the gate -------------------------

#[test]
fn gh_pr_create_opens_a_pull_request_as_the_user_with_a_token_the_sandbox_never_had() {
    let Some(mut e) = setup() else { return };
    e.fake_github();
    e.commit("b");
    assert_eq!(e.agit(&["push", "-q", "origin", "main:refs/heads/feature"]).status, 0);
    let r = e.sgh(&["pr", "create", "--title", "Add b", "--body", "why", "--head", "feature", "--draft"]);
    e.kill_api();
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(r.output, "https://github.com/o/r/pull/7");
    // jq -e over each line of the log: every one must be true
    let log = std::fs::read_to_string(e.t.join("api.log")).expect("api.log");
    let want = serde_json::json!({"title":"Add b","body":"why","head":"feature","base":"main","draft":true});
    let mut n = 0;
    for l in log.lines() {
        let v: serde_json::Value = serde_json::from_str(l).expect("a log line");
        assert!(v["path"] == "/repos/o/r/pulls" && v["auth"] == "Bearer tok-host-only" && v["body"] == want, "{l}");
        n += 1;
    }
    assert!(n > 0);
}

#[test]
fn gh_pr_create_refuses_a_head_that_is_not_on_the_remote_and_says_to_push() {
    let Some(mut e) = setup() else { return };
    e.fake_github();
    e.ok(&["-C", &e.t.s("project"), "switch", "-qc", "local-only"]);
    let r = e.sgh(&["pr", "create", "--title", "x"]);
    e.kill_api();
    assert_ne!(r.status, 0);
    assert!(r.output.contains("head branch 'local-only' is not on origin: push it first"), "{}", r.output);
    assert!(!e.t.join("api.log").exists());
}

#[test]
fn gh_pr_create_passes_github_s_refusal_through_and_push_off_means_no_pull_requests() {
    let Some(mut e) = setup() else { return };
    e.fake_github();
    e.commit("b");
    assert_eq!(e.agit(&["push", "-q", "origin", "main:refs/heads/dup"]).status, 0);
    let r = e.sgh(&["pr", "create", "--title", "x", "--head", "dup"]);
    assert!(r.output.contains("GitHub said 422: Validation Failed (A pull request already exists)"), "{}", r.output);
    assert_eq!(e.mirror_config(&["pulsar.push", "off"]).status, 0);
    let r = e.sgh(&["pr", "create", "--title", "x", "--head", "dup"]);
    e.kill_api();
    assert!(r.output.contains("so are pull requests"), "{}", r.output);
}

#[test]
fn the_sandbox_s_gh_does_pr_create_and_nothing_else() {
    let Some(e) = setup() else { return };
    let r = e.sgh(&["pr", "merge", "7"]);
    assert_ne!(r.status, 0);
    assert!(r.output.contains("only `gh pr create` works"), "{}", r.output);
    let r = e.sgh(&["repo", "delete", "o/r", "--yes"]);
    assert_ne!(r.status, 0);
}

#[test]
fn gh_pr_create_on_a_remote_that_is_not_github_says_so() {
    let Some(e) = setup() else { return };
    let r = e.sgh(&["pr", "create", "--title", "x", "--head", "main"]);
    assert_ne!(r.status, 0);
    assert!(r.output.contains("GitHub remotes only"), "{}", r.output);
}

#[test]
fn push_branches_with_the_default_branch_not_known_yet_asked_of_the_remote_at_the_push_and_nothing_goes_while_it_can_t_be_told() {
    let Some(e) = setup() else { return };
    assert_eq!(e.mirror_config(&["pulsar.push", "branches"]).status, 0);
    assert_eq!(e.mirror_config(&["--unset", "pulsar.defaultBranch.origin"]).status, 0);
    e.commit("b");
    let r = e.agit(&["push", "origin", "main"]);
    assert!(r.output.contains("only allows pushing to other branches"), "{}", r.output);
    assert_eq!(e.mirror_config(&["pulsar.defaultBranch.origin"]).output, "main");
    // a remote whose HEAD names no branch: no default to keep, so no push at all
    assert_eq!(e.mirror_config(&["--unset", "pulsar.defaultBranch.origin"]).status, 0);
    e.ok(&["-C", &e.t.s("upstream.git"), "symbolic-ref", "HEAD", "refs/heads/nothing"]);
    let r = e.agit(&["push", "origin", "main:refs/heads/work"]);
    assert!(r.status != 0 && r.output.contains("default branch couldn't be found"), "{}", r.output);
    assert!(e.upstream("work").is_empty());
}

#[test]
fn a_remote_whose_name_or_url_reads_as_an_option_or_a_command_transport_is_never_pinned_or_run() {
    let Some(e) = setup() else { return };
    let t = e.t.s("");
    let t = t.trim_end_matches('/');
    e.ok(&["init", "-q", "--bare", "-b", "main", &e.t.s("u2.git")]);
    let p = e.t.s("project");
    e.ok(&["-C", &p, "config", &format!("remote.--upload-pack=touch {t}/pwned1.url"), &e.t.s("u2.git")]);
    e.ok(&["-C", &p, "config", "remote.second.url", &format!("--upload-pack=touch {t}/pwned2;")]);
    e.ok(&["-C", &p, "config", "remote.third.url", &format!("ext::sh -c touch% {t}/pwned3")]);
    let r = e.gate_run(&["setup", &e.t.s("m2.git"), &p, &e.gate]);
    assert_eq!(r.status, 0, "{}", r.output);
    for n in ["pwned1", "pwned2", "pwned3"] {
        assert!(!e.t.join(n).exists(), "ran: {n}");
    }
    // cut -d' ' -f1 of each remote.*.url line
    let urls = e.git(&["-C", &e.t.s("m2.git"), "config", "--get-regexp", r"^remote\..*\.url$"]).output;
    let keys: Vec<&str> = urls.lines().map(|l| l.split(' ').next().unwrap_or("")).collect();
    assert_eq!(keys.join("\n"), "remote.origin.url", "{}", e.git(&["-C", &e.t.s("m2.git"), "config", "--list"]).output);
    // one put in the mirror's config by hand is no pinned remote either
    assert_eq!(e.mirror_config(&[&format!("remote.--upload-pack=touch {t}/pwned4.url"), &e.t.s("u2.git")]).status, 0);
    let url = format!("ext::{} connect {} %s --upload-pack=touch% {t}/pwned4", e.gate, e.sock);
    let _ = e.git(&["-C", &p, "-c", "protocol.ext.allow=always", "fetch", &url]);
    assert!(!e.t.join("pwned4").exists(), "ran");
}

#[test]
fn push_off_refuses_before_anything_is_fetched_a_sandbox_can_t_hold_more_than_a_few_of_the_gate_s_children() {
    let Some(e) = setup() else { return };
    assert_eq!(e.mirror_config(&["pulsar.push", "off"]).status, 0);
    std::fs::rename(e.t.join("upstream.git"), e.t.join("away.git")).expect("mv");
    e.commit("b");
    let r = e.agit(&["push", "origin", "main:refs/heads/work"]);
    assert!(r.status != 0 && r.output.contains("pushing is off"), "{}", r.output);
    std::fs::rename(e.t.join("away.git"), e.t.join("upstream.git")).expect("mv");
    assert_eq!(e.mirror_config(&["pulsar.push", "on"]).status, 0);
    // eight connections that say nothing: the next one is turned away, not queued for good
    let held: Vec<std::os::unix::net::UnixStream> =
        (0..8).map(|_| std::os::unix::net::UnixStream::connect(&e.sock).expect("connect")).collect();
    std::thread::sleep(std::time::Duration::from_secs(1));
    let r = e.agit(&["push", "origin", "main:refs/heads/work"]);
    assert!(r.status != 0 && r.output.contains("busy with other requests"), "{}", r.output);
    // and once they time out, it serves again, while they're still connected
    std::thread::sleep(std::time::Duration::from_secs(11));
    let r = e.agit(&["push", "origin", "main:refs/heads/work"]);
    drop(held);
    assert_eq!(r.status, 0, "{}", r.output);
}

/// One request to the gate's socket, and all it answers.
fn ask(e: &Env, request: &[u8]) -> String {
    use std::io::{Read, Write};
    let mut s = std::os::unix::net::UnixStream::connect(&e.sock).expect("the gate's socket");
    s.set_read_timeout(Some(std::time::Duration::from_secs(20))).expect("a timeout");
    s.write_all(request).expect("the request");
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn a_ref_line_that_is_not_as_git_writes_one_stops_the_push() {
    use std::io::Write;
    let Some(e) = setup() else { return };
    let before = e.upstream("main");
    // more or fewer words, a blank line, two spaces, a tab, or a name with
    // any kind of space in it
    for line in ["aaaa refs/heads/b", "a b c d", "", " bbbb refs/heads/a", "aaaa  bbbb refs/heads/a", "aaaa bbbb\trefs/heads/a", "aaaa bbbb refs/heads/a\u{a0}b", "aaaa bbbb refs/heads/a\u{2028}b"] {
        let mut c = Command::new(&e.gate);
        c.arg("hook").current_dir(e.t.join("mirror.git")).env("PATH", &e.path).env("PULSAR_GATE_REMOTE", "origin");
        for (k, v) in e.vars() {
            c.env(k, v);
        }
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().expect("the hook");
        child.stdin.take().unwrap().write_all(format!("{line}\n").as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(
            (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned()),
            (Some(1), format!("pulsar gate: not a ref update as git writes one: {line}\n")),
            "{line:?}"
        );
    }
    assert_eq!(e.upstream("main"), before);
    assert!(!e.t.join("pushed").exists());
}

#[test]
fn a_malformed_pull_request_is_refused_before_anything_is_run_for_it() {
    let Some(mut e) = setup() else { return };
    e.fake_github();
    assert_eq!(ask(&e, b"pr-create origin\n[1, 2]\n"), "{\"error\":\"a malformed request\"}\n");
    for (req, said) in [
        (r#"{"title": 5, "head": "feature"}"#, "a malformed request: title is not text"),
        (r#"{"title": "x", "head": ["feature"]}"#, "a malformed request: head is not text"),
        (r#"{"title": "x", "head": "feature", "base": {"a": 1}}"#, "a malformed request: base is not text"),
        (r#"{"title": "x", "head": "feature", "body": true}"#, "a malformed request: body is not text"),
        (r#"{"title": "x", "head": "feature", "draft": "yes"}"#, "a malformed request: draft is not true or false"),
        (r#"{"title": "x", "head": "feature", "draft": 1}"#, "a malformed request: draft is not true or false"),
    ] {
        assert_eq!(ask(&e, format!("pr-create origin\n{req}\n").as_bytes()), format!("{{\"error\":\"{said}\"}}\n"), "{req}");
    }
    // and what the sandbox's gh asks for is checked before the remote is
    let r = e.sgh(&["pr", "create", "--title", "x", "--head", "a..b"]);
    assert_eq!(r.output, "gh: head 'a..b' is not a branch name");
    let r = e.sgh(&["pr", "create", "--title", &"t".repeat(257), "--head", "feature"]);
    assert_eq!(r.output, "gh: a pull request needs a title, 256 characters at most");
    e.kill_api();
    assert!(!e.t.join("api.log").exists());
}

#[test]
fn a_body_of_64_kib_goes_and_one_character_more_does_not() {
    let Some(mut e) = setup() else { return };
    e.fake_github();
    e.commit("b");
    assert_eq!(e.agit(&["push", "-q", "origin", "main:refs/heads/feature"]).status, 0);
    let f = e.t.s("body");
    std::fs::write(&f, "x".repeat(65536)).expect("body");
    let r = e.sgh(&["pr", "create", "-t", "x", "-F", &f, "-H", "feature"]);
    assert_eq!((r.status, r.output.as_str()), (0, "https://github.com/o/r/pull/7"));
    std::fs::write(&f, "x".repeat(65537)).expect("body");
    let r = e.sgh(&["pr", "create", "-t", "x", "-F", &f, "-H", "feature"]);
    e.kill_api();
    assert_eq!((r.status, r.output.as_str()), (1, "gh: the body is over 64 KiB"));
    let log = std::fs::read_to_string(e.t.join("api.log")).expect("api.log");
    assert_eq!(log.lines().count(), 1, "the second never reached GitHub");
}

#[test]
fn a_redirect_is_never_followed_with_the_token() {
    let Some(mut e) = setup() else { return };
    e.fake_github();
    e.commit("b");
    assert_eq!(e.agit(&["push", "-q", "origin", "main:refs/heads/moved"]).status, 0);
    let r = e.sgh(&["pr", "create", "--title", "x", "--head", "moved"]);
    e.kill_api();
    assert_eq!((r.status, r.output.as_str()), (1, "gh: GitHub said 307: Moved"));
    let log = std::fs::read_to_string(e.t.join("api.log")).expect("api.log");
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(!log.contains("/elsewhere"), "the redirect was followed: {log}");
}

#[test]
fn the_socket_is_the_user_s_alone_a_long_request_line_is_dropped_and_a_remote_that_can_t_be_reached_says_why() {
    use std::os::unix::fs::PermissionsExt;
    let Some(e) = setup() else { return };
    assert_eq!(std::fs::metadata(&e.sock).expect("the socket").permissions().mode() & 0o777, 0o700);
    let mut long = vec![b'a'; 600];
    long.push(b'\n');
    assert_eq!(ask(&e, &long), "");
    assert!(ask(&e, b"archive origin\n").contains("ERR pulsar gate: 'archive' is not a git service the gate serves"));
    std::fs::rename(e.t.join("upstream.git"), e.t.join("gone.git")).expect("the upstream moved away");
    let r = e.agit(&["fetch", "origin"]);
    assert_ne!(r.status, 0);
    assert!(r.output.contains(&format!("pulsar gate: could not reach {}: ", e.t.s("upstream.git"))), "{}", r.output);
}
