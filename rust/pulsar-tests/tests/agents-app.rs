//! The Agents app (rust/pulsar-agents) and what it shares with Settings
//! (rust/pulsar-gui). What it decides (the session name and the command a new
//! session starts with, the terminal's colors, how snapshots, diffs, meters
//! and the Inbox read, the wheel, the sidebar's order) is the crates' tests,
//! each under the name its case here had: rust/pulsar-agents/tests and
//! rust/pulsar-gui/tests. Their GTK cases (the diff view and its comments,
//! the shell panel, the terminal's menu, the launcher's lookup) are
//! tests/gtk.rs there, which runs only under a display.
//!
//! Here: what the image ships for it, and the app run as a program. The
//! program is PULSAR_AGENTS (the image's /usr/libexec/pulsar/pulsar-agents);
//! its case skips without it or without a display. root-check runs this file
//! against each commit's build under a private headless display.
//! (Port of tests/agents-app.bats.)
//!
//! And the one case of rust/pulsar-gui's that asks git (the names a new
//! session mustn't take): the crates' own tests run where there is no git,
//! so it runs here, on a repository git made in the case's folder.

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;
use std::process::{Command, Stdio};

#[test]
fn a_new_sessions_name_avoids_the_repositorys_branches_and_worktrees_which_worktree_would_reuse() {
    let t = Tmp::new();
    let links = t.join("tools");
    tool_links(&links, &["git"]);
    let path = links.to_string_lossy().into_owned();
    let home = t.s("home");
    std::fs::create_dir_all(&home).expect("home");
    // git reads no configuration but the repository's, and looks for a
    // repository no higher than the case's folder
    let top = t.0.to_string_lossy().into_owned();
    let vars: [(&str, &str); 9] = [
        ("HOME", home.as_str()),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_SYSTEM", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CEILING_DIRECTORIES", top.as_str()),
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@t"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@t"),
    ];
    let r = t.s("repo");
    let git = |args: &[&str]| {
        let o = run(&format!("{path}/git"), args, &path, &vars);
        assert_eq!(o.status, 0, "git {args:?}: {}", o.output);
    };
    git(&["init", "-q", "-b", "main", &r]);
    git(&["-C", &r, "commit", "-q", "--allow-empty", "-m", "a"]);
    git(&["-C", &r, "branch", "fix-the-login"]);
    git(&["-C", &r, "branch", "other"]);
    // a worktree as agent run --worktree makes one, on a branch of another
    // name; and a folder left in .worktrees/ that git knows nothing of
    git(&["-C", &r, "worktree", "add", "-q", &format!("{r}/.worktrees/side"), "-b", "side-branch"]);
    std::fs::create_dir_all(format!("{r}/.worktrees/old-one")).expect("a folder");
    std::fs::create_dir_all(format!("{r}/sub")).expect("a folder");
    std::fs::create_dir_all(t.join("plain")).expect("a folder");
    // repo_names starts git from this process's environment
    let mut keep: Vec<(&str, Option<std::ffi::OsString>)> = vec![("PATH", std::env::var_os("PATH"))];
    std::env::set_var("PATH", &path);
    for (k, v) in vars {
        keep.push((k, std::env::var_os(k)));
        std::env::set_var(k, v);
    }
    let sorted = |s: std::collections::HashSet<String>| {
        let mut v: Vec<String> = s.into_iter().collect();
        v.sort();
        v
    };
    let a = sorted(pulsar_gui::repo_names(&r));
    let b = sorted(pulsar_gui::repo_names(&format!("{r}/sub")));
    let w = sorted(pulsar_gui::repo_names(&format!("{r}/.worktrees/side")));
    let c = pulsar_gui::slug_name("Fix the login", &pulsar_gui::repo_names(&r), 4);
    let d = sorted(pulsar_gui::repo_names(&t.s("plain")));
    for (k, v) in keep {
        match v {
            Some(v) => std::env::set_var(k, v),
            None => std::env::remove_var(k),
        }
    }
    // the branches, and every folder of .worktrees/
    assert_eq!(a, ["fix-the-login", "main", "old-one", "other", "side", "side-branch"]);
    // the same from a folder inside it, and from one of its worktrees
    assert_eq!(b, a);
    assert_eq!(w, a);
    assert_eq!(c, "fix-the-login-2");
    // a folder in no repository has none
    assert!(d.is_empty(), "{d:?}");
}

#[test]
fn the_desktop_entry_starts_the_app_from_the_image_under_its_own_icon() {
    let d = "system_files/usr/share/applications/digital.arclight.Pulsar.Agents.desktop";
    assert!(file_has_line(d, "Exec=/usr/libexec/pulsar/pulsar-agents"));
    assert!(file_has_line(d, "Icon=digital.arclight.Pulsar.Agents"));
    let i = "system_files/usr/share/icons/hicolor";
    for f in [
        "scalable/apps/digital.arclight.Pulsar.Agents.svg",
        "symbolic/apps/digital.arclight.Pulsar.Agents-symbolic.svg",
        "16x16/apps/digital.arclight.Pulsar.Agents.svg",
        "32x32/apps/digital.arclight.Pulsar.Agents.svg",
    ] {
        assert!(path(&format!("{i}/{f}")).is_file(), "{f}");
    }
    assert!(image_installs_rust("pulsar-agents"));
    // desktop-file-validate where there is one, from a PATH of it alone
    if ["/usr/bin", "/bin"].iter().any(|b| std::path::Path::new(b).join("desktop-file-validate").exists()) {
        let t = Tmp::new();
        tool_links(&t.join("tools"), &["desktop-file-validate"]);
        let r = run(&t.s("tools/desktop-file-validate"), &[&path(d).to_string_lossy()], &t.s("tools"), &[]);
        assert_eq!(r.status, 0, "{}", r.output);
    }
}

#[test]
fn nothing_in_the_app_animates_without_end_an_endless_animation_redraws_the_window_every_frame() {
    // the pulse on waiting and working sessions did, 240 frames a second on
    // a 240 Hz panel, and the app's memory grew with every frame (4.3 GB in
    // three days, 2026-11-26)
    // grep -rnw 'infinite': the word, with no word character either side
    let word = regex::Regex::new(r"(^|[^A-Za-z0-9_])infinite([^A-Za-z0-9_]|$)").expect("fixed");
    let mut hits = Vec::new();
    let mut stack = vec![path("rust/pulsar-agents/src"), path("rust/pulsar-gui/src")];
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            for e in std::fs::read_dir(&p).expect("a folder").flatten() {
                stack.push(e.path());
            }
        } else if let Ok(bytes) = std::fs::read(&p) {
            for (n, l) in String::from_utf8_lossy(&bytes).lines().enumerate() {
                if word.is_match(l) {
                    hits.push(format!("{}:{}:{l}", p.display(), n + 1));
                }
            }
        }
    }
    assert!(hits.is_empty(), "{}", hits.join("\n"));
    // grep -c: the lines with it
    let n = read("rust/pulsar-agents/src/logic.rs").lines().filter(|l| l.contains("animation:")).count();
    assert_eq!(n, 1, "animations: {n} (only the 900 ms settle after a move)");
}

#[test]
fn another_machine_s_view_the_wheel_keys_the_app_types_are_the_cli_s_byte_for_byte() {
    // the CLI's (rust/pulsar-cli), bound there to tmux's user-keys:
    // grep -rhE over its sources, in the order grep -r reads them
    let cre = regex::Regex::new(r"^(pub )?const WHEEL_KEY_(UP|DOWN|CANCEL): &str = ").expect("fixed");
    let mut srcs: Vec<std::path::PathBuf> = Vec::new();
    let mut dirs = vec![path("rust/pulsar-cli/src")];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).expect("rust/pulsar-cli/src").flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            } else {
                srcs.push(p);
            }
        }
    }
    srcs.sort();
    let mut cli: Vec<String> = Vec::new();
    for p in &srcs {
        let text = String::from_utf8_lossy(&std::fs::read(p).expect("a source")).into_owned();
        cli.extend(text.lines().filter(|l| cre.is_match(l)).map(String::from));
    }
    assert_eq!(
        cli.join("\n"),
        "const WHEEL_KEY_UP: &str = \"\\x1b[9001~\";\nconst WHEEL_KEY_DOWN: &str = \"\\x1b[9002~\";\nconst WHEEL_KEY_CANCEL: &str = \"\\x1b[9003~\";"
    );
    // the app's (rust/pulsar-agents/src/logic.rs)
    let re = regex::Regex::new(r"^pub const WHEEL_KEY_(UP|DOWN|CANCEL): &\[u8\] = ").expect("fixed");
    let logic = read("rust/pulsar-agents/src/logic.rs");
    let app: Vec<&str> = logic.lines().filter(|l| re.is_match(l)).collect();
    assert_eq!(
        app.join("\n"),
        "pub const WHEEL_KEY_UP: &[u8] = b\"\\x1b[9001~\";\npub const WHEEL_KEY_DOWN: &[u8] = b\"\\x1b[9002~\";\npub const WHEEL_KEY_CANCEL: &[u8] = b\"\\x1b[9003~\";"
    );
}

// ---------------------------------------------------------------------------
// the app, run as a program: under the display the test has, with a PATH of
// stand-ins (the CLI, tmux, git, timeout for its dconf read) and links to the
// few tools they use, never the image's
// ---------------------------------------------------------------------------

#[test]
fn the_app_run_on_a_session_it_lists_the_sessions_through_the_cli_and_attaches_its_own_view_of_that_one_term_ends_it() {
    let agents = std::env::var("PULSAR_AGENTS").unwrap_or_default();
    if agents.is_empty() {
        pulsar_tests::skip("no PULSAR_AGENTS (a build of rust/pulsar-agents)");
        return;
    }
    let display = format!(
        "{}{}",
        std::env::var("WAYLAND_DISPLAY").unwrap_or_default(),
        std::env::var("DISPLAY").unwrap_or_default()
    );
    if display.is_empty() {
        pulsar_tests::skip("no display");
        return;
    }
    let t = Tmp::new();
    let home = t.s("home");
    std::fs::create_dir_all(t.join("home/p")).expect("home");
    let bus = AppBus::start(&t).expect("no bus");
    let stub = t.join("stub");
    let links = t.join("links");
    tool_links(&links, &["sh", "sleep"]);
    let calls = t.join("calls");
    std::fs::write(&calls, "").expect("calls");
    let c = calls.to_string_lossy().into_owned();
    slice7::stub(
        &stub,
        "pulsar",
        &format!(
            "#!/bin/sh\necho \"pulsar $*\" >> \"{c}\"\ncase \"$*\" in\n\"agent sessions --json\") echo '[{{\"name\": \"work\", \"agent\": \"claude\", \"state\": \"waiting\", \"dir\": \"{home}/p\", \"started\": 1764700000, \"title\": \"Fix the login\"}}]' ;;\n\"agent attach work\") echo \"view: ${{PULSAR_AGENT_VIEW:-}} ${{TERM_PROGRAM:-}}\" >> \"{c}\"; exec sleep 60 ;;\n\"agent list --json\"|\"agent inbox --json\"*|\"machine list --json\") echo '[]' ;;\nesac\n"
        ),
    );
    slice7::stub(&stub, "tmux", &format!("#!/bin/sh\necho \"tmux $*\" >> \"{c}\"\n"));
    slice7::stub(&stub, "git", &format!("#!/bin/sh\necho \"git $*\" >> \"{c}\"\nexit 128\n"));
    slice7::stub(&stub, "timeout", &format!("#!/bin/sh\necho \"timeout $*\" >> \"{c}\"\nexit 1\n"));
    let err_path = t.join("err");
    let mut cmd = Command::new(&agents);
    cmd.arg("work")
        .env_clear()
        .env("HOME", &home)
        .env("PATH", format!("{}:{}", stub.to_string_lossy(), links.to_string_lossy()))
        .env("PULSAR_CLI", stub.join("pulsar"))
        .env("SHELL", "/nonexistent")
        .env("XDG_STATE_HOME", format!("{home}/.local/state"))
        .env("XDG_DATA_HOME", format!("{home}/.local/share"))
        .env("XDG_CACHE_HOME", format!("{home}/.cache"))
        .env("PULSAR_AGENT_TMUX_SOCKET", "pulsar-agents-test");
    for (k, v) in app_env_vars(&bus.address) {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(std::fs::File::create(&err_path).expect("err")));
    no_core(&mut cmd);
    let mut app = cmd.spawn().expect("the app");
    struct Kill(u32);
    impl Drop for Kill {
        fn drop(&mut self) {
            unsafe { libc::kill(self.0 as i32, libc::SIGTERM) };
        }
    }
    let _guard = Kill(app.id());
    let read_calls = || std::fs::read_to_string(&calls).unwrap_or_default();
    let err = || std::fs::read_to_string(&err_path).unwrap_or_default();
    for _ in 0..150 {
        if read_calls().lines().any(|l| l.starts_with("view: ")) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(has_line(&read_calls(), "pulsar agent sessions --json"), "{}{}", read_calls(), err());
    assert!(has_line(&read_calls(), "pulsar agent attach work"), "{}{}", read_calls(), err());
    // through the app's own view of the session: no tmux keys or status line
    assert!(has_line(&read_calls(), "view: 1 pulsar-agents"), "{}", read_calls());
    // the session it is on is remembered
    let state = t.join("home/.local/state/pulsar/agents-app.json");
    let remembered = || std::fs::read_to_string(&state).unwrap_or_default().contains("\"last\": \"work\"");
    for _ in 0..50 {
        if remembered() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(remembered(), "{}", std::fs::read_to_string(&state).unwrap_or_default());
    unsafe { libc::kill(app.id() as i32, libc::SIGTERM) };
    let st = app.wait().expect("wait");
    // bash's $? for a child TERM ended: 143
    let rc = st.code().unwrap_or_else(|| 128 + std::os::unix::process::ExitStatusExt::signal(&st).unwrap_or(0));
    assert_eq!(rc, 143, "ended with {rc}: {}", err());
    // and said nothing of a panic on its way
    assert!(!err().contains("panicked"), "{}", err());
}
