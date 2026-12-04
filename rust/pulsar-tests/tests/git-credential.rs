//! /etc/gitconfig makes git keep HTTPS passwords in the keyring
//! (git-credential-libsecret, over oo7's Secret Service) instead of
//! ~/.git-credentials. Pinned here with a stand-in helper on PATH, so no test
//! touches a real keyring: git asks libsecret by default, and a `helper =`
//! with no value in the user's own config clears it, as the file's comment says.
//! (Port of tests/git-credential.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;

struct Env {
    t: Tmp,
    git: String,
    path: String,
    vars: Vec<(String, String)>,
}

fn setup() -> Env {
    let sys = path("system_files/etc/gitconfig").to_string_lossy().into_owned();
    let t = Tmp::new();
    stub(
        &t.join("bin"),
        "git-credential-libsecret",
        "#!/bin/sh\necho \"$1\" >>\"$CALLS\"\n[ \"$1\" = get ] && printf 'username=u\\npassword=from-keyring\\n'\nexit 0\n",
    );
    tool_links(&t.join("tools"), &["git"]);
    let git = t.s("tools/git");
    let path_var = format!("{}:{}", t.s("bin"), t.s("tools"));
    // git looks for helpers in its exec-path before PATH: on a Pulsar machine
    // the real git-credential-libsecret is there, and the stand-in on PATH
    // never ran (the test asked the real keyring). A private exec-path of
    // links to git's own, with the stand-in in place of the real helper.
    let exec_path = run(&git, &["--exec-path"], &path_var, &[]).output;
    let exec = t.join("exec");
    std::fs::create_dir_all(&exec).expect("exec");
    for f in std::fs::read_dir(&exec_path).expect("git's exec-path").flatten() {
        std::os::unix::fs::symlink(f.path(), exec.join(f.file_name())).expect("a link");
    }
    let _ = std::fs::remove_file(exec.join("git-credential-libsecret"));
    std::os::unix::fs::symlink(t.join("bin/git-credential-libsecret"), exec.join("git-credential-libsecret"))
        .expect("the stand-in's link");
    std::fs::write(t.join("global"), "").expect("global");
    let vars = vec![
        ("GIT_EXEC_PATH".to_string(), t.s("exec")),
        ("CALLS".to_string(), t.s("calls")),
        ("GIT_CONFIG_SYSTEM".to_string(), sys),
        ("GIT_CONFIG_GLOBAL".to_string(), t.s("global")),
        ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
    ];
    Env { t, git, path: path_var, vars }
}

impl Env {
    fn git(&self, args: &[&str], stdin: Option<&str>) -> Ran {
        let vars: Vec<(&str, &str)> = self.vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        match stdin {
            None => run(&self.git, args, &self.path, &vars),
            Some(input) => {
                // printf ... | git credential fill
                let f = self.t.join("stdin");
                std::fs::write(&f, input).expect("stdin");
                run_stdin(&self.git, args, &self.path, &vars, &f)
            }
        }
    }
    fn fill(&self) -> Ran {
        self.git(&["credential", "fill"], Some("protocol=https\nhost=example.invalid\n\n"))
    }
}

#[test]
fn git_s_default_credential_helper_is_libsecret() {
    let e = setup();
    assert_eq!(e.git(&["config", "--system", "--get-all", "credential.helper"], None).output, "libsecret");
    let r = e.fill();
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("password=from-keyring"), "{}", r.output);
    assert_eq!(std::fs::read_to_string(e.t.join("calls")).expect("calls").trim_end_matches('\n'), "get");
}

#[test]
fn an_empty_helper_line_in_the_user_s_config_clears_the_system_s() {
    let e = setup();
    std::fs::write(
        e.t.join("global"),
        "[credential]\n\thelper =\n\thelper = \"!f() { echo username=me; echo password=own; }; f\"\n",
    )
    .expect("global");
    let r = e.fill();
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("password=own"), "{}", r.output);
    assert!(!e.t.join("calls").exists());
}
