//! Tests for system_files/usr/share/wireplumber/scripts/pulsar/network-sinks.lua.
//!
//! The bug these exist for: on 2026-11-12 talos, a Pulsar desktop with no local
//! audio output, had found the living-room Sonos Arc over AirPlay, and
//! WirePlumber made it the default output on its own. Every "Claude Code is
//! done" notification then played on the Arc, which dropped the TV it was
//! playing for the blip and did not switch back: three times in twenty minutes.
//!
//! Pinned here, against a real PipeWire and WirePlumber: a sink marked
//! node.network (what PipeWire sets on AirPlay, tunnel, ROC and RTP sinks) is
//! never the default or a stream's fallback on its own; it still is when the
//! user picks it, and a stream that names it still reaches it. The first test
//! runs without the hook and must see the bug, so the harness is known to
//! reproduce it.
//!
//! WirePlumber reads the repo's files through XDG_DATA_DIRS, which it searches
//! for both wireplumber.conf.d fragments and scripts: the files tested are the
//! files shipped. The sinks are null sinks; node.network is the only thing
//! the hook reads. The daemons and the pw-* tools run from a PATH of links to
//! them alone, with an environment of the test's own (pw-dump's JSON is read
//! here, where the bats file ran python3 on it). (Port of
//! tests/network-sinks.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use serde_json::Value;
use slice7::*;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const TOOLS: &[&str] = &["pipewire", "wireplumber", "pw-cli", "pw-dump", "pw-metadata", "pw-play", "wpctl"];

struct Env {
    t: Tmp,
    path: String,
    data_dirs: String,
    pw: Option<Child>,
    wp: Option<Child>,
    play: Option<Child>,
}

impl Drop for Env {
    fn drop(&mut self) {
        for c in [self.play.as_mut(), self.wp.as_mut(), self.pw.as_mut()].into_iter().flatten() {
            unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
            let _ = c.wait();
        }
    }
}

/// None when a tool is missing: the case skips
fn setup() -> Option<Env> {
    for t in TOOLS {
        if !["/usr/bin", "/bin"].iter().any(|d| std::path::Path::new(d).join(t).exists()) {
            pulsar_tests::skip(&format!("needs pipewire, wireplumber and pipewire-utils ({t})"));
            return None;
        }
    }
    let t = Tmp::new();
    tool_links(&t.join("tools"), TOOLS);
    let run_dir = t.join("run");
    std::fs::create_dir_all(&run_dir).expect("run");
    std::fs::set_permissions(&run_dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)).expect("chmod");
    let home = t.join("home");
    // Run at a desk, this daemon pair must reach nothing real: no sound card,
    // no Bluetooth, and above all no AirPlay discovery, or the first test (no
    // hook) plays to whatever speaker is on the network.
    let pwc = home.join(".config/pipewire/pipewire.conf.d");
    let wpc = home.join(".config/wireplumber/wireplumber.conf.d");
    std::fs::create_dir_all(&pwc).expect("conf.d");
    std::fs::create_dir_all(&wpc).expect("conf.d");
    std::fs::write(
        pwc.join("90-test.conf"),
        "context.properties = {\n    module.raop = false\n    module.x11.bell = false\n    module.jackdbus-detect = false\n    module.portal = false\n}\n",
    )
    .expect("conf");
    // five seconds of silence: 48 kHz, two channels, 16 bit
    let data_len: u32 = 48000 * 4 * 5;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&48000u32.to_le_bytes());
    wav.extend_from_slice(&(48000u32 * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.resize(wav.len() + data_len as usize, 0);
    std::fs::write(t.join("blip.wav"), wav).expect("blip.wav");
    let path = t.s("tools");
    Some(Env { t, path, data_dirs: "/usr/share".into(), pw: None, wp: None, play: None })
}

impl Env {
    fn cmd(&self, prog: &str) -> Command {
        let home = self.t.s("home");
        let mut c = Command::new(self.t.join("tools").join(prog));
        c.env_clear()
            .env("PATH", &self.path)
            .env("LANG", "C.UTF-8")
            .env("XDG_RUNTIME_DIR", self.t.s("run"))
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", format!("{home}/.config"))
            .env("XDG_STATE_HOME", format!("{home}/.local/state"))
            .env("XDG_DATA_HOME", format!("{home}/.local/share"))
            .env("XDG_DATA_DIRS", &self.data_dirs)
            .stdin(Stdio::null());
        no_core(&mut c);
        c
    }
    /// a tool's status and stdout
    fn tool(&self, prog: &str, args: &[&str]) -> (bool, String) {
        match self.cmd(prog).args(args).stderr(Stdio::null()).output() {
            Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()),
            Err(_) => (false, String::new()),
        }
    }
    fn daemon(&self, prog: &str, log: &str, debug: Option<&str>) -> Child {
        let f = std::fs::File::create(self.t.join(log)).expect("a log");
        let mut c = self.cmd(prog);
        if let Some(d) = debug {
            c.env("WIREPLUMBER_DEBUG", d);
        }
        c.stdout(Stdio::from(f.try_clone().expect("dup"))).stderr(Stdio::from(f));
        c.spawn().expect("a daemon")
    }
    /// start [shipped]: PipeWire, then WirePlumber, with Pulsar's files or without
    fn start(&mut self, shipped: bool) {
        self.data_dirs = if shipped {
            format!("{}:/usr/share", path("system_files/usr/share").to_string_lossy())
        } else {
            "/usr/share".into()
        };
        // On a Pulsar host /usr/share already carries Pulsar's shipped hook,
        // so the baseline test explicitly disables it in the test profile.
        let disable_host_hook = !shipped
            && std::path::Path::new("/usr/share/wireplumber/wireplumber.conf.d/60-pulsar-network-sinks.conf").exists();
        let extra = if disable_host_hook {
            "    custom.pulsar-network-sinks = disabled\n"
        } else {
            ""
        };
        let wpc = self.t.join("home/.config/wireplumber/wireplumber.conf.d");
        std::fs::write(
            wpc.join("90-test.conf"),
            format!(
                "wireplumber.profiles = {{\n  main = {{\n    hardware.audio = disabled\n    hardware.bluetooth = disabled\n    hardware.video-capture = disabled\n{extra}  }}\n}}\n"
            ),
        )
        .expect("conf");
        self.pw = Some(self.daemon("pipewire", "pipewire.log", None));
        assert!(self.wait_for(|e| e.tool("pw-cli", &["info", "0"]).0), "timed out waiting for: pw-cli info 0");
        self.wp = Some(self.daemon("wireplumber", "wireplumber.log", Some("2,s-pulsar-network-sinks:5")));
        assert!(
            self.wait_for(|e| {
                let (ok, out) = e.tool("pw-metadata", &["-n", "default", "0"]);
                ok && out.contains("Found \"default\" metadata")
            }),
            "timed out waiting for: pw-metadata -n default 0\nwireplumber:\n{}",
            self.wp_log()
        );
        // asserted, not trusted: the switches above took
        let objects = self.tool("pw-dump", &[]).1;
        let real = regex::Regex::new(r#"raop-discover|"device.api": "(alsa|bluez5)""#).expect("fixed");
        assert!(
            !objects.lines().any(|l| real.is_match(l)),
            "the test daemons can reach real audio devices or AirPlay speakers"
        );
    }
    /// wait_for: up to 10 s for it to hold
    fn wait_for(&self, f: impl Fn(&Env) -> bool) -> bool {
        for _ in 0..100 {
            if f(self) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }
    fn dump(&self) -> Vec<Value> {
        serde_json::from_str::<Value>(&self.tool("pw-dump", &[]).1)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }
    fn node_name(o: &Value) -> String {
        o["info"]["props"]["node.name"].as_str().unwrap_or("").to_string()
    }
    fn node_id(&self, name: &str) -> Option<u64> {
        self.dump().iter().find(|o| Self::node_name(o) == name).and_then(|o| o["id"].as_u64())
    }
    fn node_id_like(&self, prefix: &str) -> bool {
        self.dump().iter().any(|o| Self::node_name(o).starts_with(prefix))
    }
    /// sink <name> <network> <priority>
    fn sink(&self, name: &str, network: bool, priority: u32) {
        let spec = format!(
            "{{ factory.name=support.null-audio-sink node.name={name}     node.description={name} media.class=Audio/Sink object.linger=true     audio.position=[FL FR] node.network={network} priority.session={priority} priority.driver={priority} }}"
        );
        let _ = self.tool("pw-cli", &["create-node", "adapter", &spec]);
        assert!(self.wait_for(|e| e.node_id(name).is_some()), "timed out waiting for: node_id {name}");
    }
    /// pw-metadata ... default.audio.sink | grep -o '"name":"[^"]*"' | cut -d'"' -f4
    fn default_sink(&self) -> String {
        let out = self.tool("pw-metadata", &["-n", "default", "0", "default.audio.sink"]).1;
        let re = regex::Regex::new(r#""name":"([^"]*)""#).expect("fixed");
        re.captures_iter(&out).map(|c| c[1].to_string()).collect::<Vec<_>>().join("\n")
    }
    /// settled: WirePlumber has processed everything queued so far. A second
    /// metadata key written after the change is seen only once the first is.
    fn settled(&self) {
        let mark = format!("pulsar.test.{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() % 32768).unwrap_or(0));
        assert!(
            self.wait_for(|e| {
                let _ = e.tool("pw-metadata", &["-n", "default", "0", &mark, "1"]);
                e.tool("pw-metadata", &["-n", "default", "0", &mark]).1.contains("value")
            }),
            "timed out waiting for: {mark}\nwireplumber:\n{}",
            self.wp_log()
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    /// play [pw-play args]: starts a stream
    fn play(&mut self, args: &[&str]) {
        let f = std::fs::File::create(self.t.join("play.log")).expect("play.log");
        let mut c = self.cmd("pw-play");
        c.arg("--properties={ media.role = Notification }").args(args).arg(self.t.join("blip.wav"));
        c.stdout(Stdio::from(f.try_clone().expect("dup"))).stderr(Stdio::from(f));
        self.play = Some(c.spawn().expect("pw-play"));
        // a refused stream can be gone before it is seen; that is an answer too
        let mut seen = false;
        for _ in 0..100 {
            let gone = self.play.as_mut().is_some_and(|p| p.try_wait().ok().flatten().is_some());
            if self.node_id_like("pw-play") || gone {
                seen = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(seen, "timed out waiting for the stream");
        self.settled();
    }
    /// the sinks the stream reached, joined by commas, or none
    fn linked_to(&self) -> String {
        let objs = self.dump();
        let names: std::collections::HashMap<u64, String> =
            objs.iter().filter_map(|o| o["id"].as_u64().map(|id| (id, Self::node_name(o)))).collect();
        let name_of = |v: &Value| v.as_u64().and_then(|id| names.get(&id).cloned());
        let mut out: Vec<String> = objs
            .iter()
            .filter(|o| o["type"] == "PipeWire:Interface:Link")
            .filter(|o| name_of(&o["info"]["output-node-id"]).unwrap_or_default().starts_with("pw-play"))
            .map(|o| name_of(&o["info"]["input-node-id"]).unwrap_or_else(|| "None".into()))
            .collect();
        out.sort();
        out.dedup();
        if out.is_empty() {
            "none".into()
        } else {
            out.join(",")
        }
    }
    fn wp_log(&self) -> String {
        std::fs::read_to_string(self.t.join("wireplumber.log")).unwrap_or_default()
    }
}

#[test]
fn without_pulsar_s_hook_a_lone_network_speaker_takes_the_default_and_the_stream() {
    let Some(mut e) = setup() else { return };
    e.start(false);
    e.sink("airplay", true, 1000);
    e.settled();
    assert_eq!(e.default_sink(), "airplay");
    e.play(&[]);
    assert_eq!(e.linked_to(), "airplay");
}

#[test]
fn a_lone_network_speaker_is_not_made_the_default_and_a_stream_is_not_sent_to_it() {
    let Some(mut e) = setup() else { return };
    e.start(true);
    e.sink("airplay", true, 1000);
    e.settled();
    assert_eq!(e.default_sink(), "");
    e.play(&[]);
    assert_eq!(e.linked_to(), "none");
    let log = e.wp_log();
    assert!(log.contains("not choosing network node airplay"), "{log}");
    assert!(log.contains("not sending to network node airplay as a fallback"), "{log}");
    // the search for a local output instead ran, found none, and failed nothing:
    // lines that name lua, "attempt to" or a stack traceback, less the debug lines, that say error, attempt or traceback
    let first = regex::Regex::new(r"(?i)lua|attempt to|stack traceback").expect("fixed");
    let debug = regex::Regex::new(r"(?i)^.*D ").expect("fixed");
    let bad = regex::Regex::new(r"(?i)error|attempt|traceback").expect("fixed");
    let hits: Vec<&str> = log.lines().filter(|l| first.is_match(l) && !debug.is_match(l) && bad.is_match(l)).collect();
    assert!(hits.is_empty(), "{}", hits.join("\n"));
}

#[test]
fn a_local_output_wins_over_a_network_speaker_ranked_above_it() {
    let Some(mut e) = setup() else { return };
    e.start(true);
    e.sink("airplay", true, 2000);
    e.sink("speakers", false, 1000);
    e.settled();
    assert_eq!(e.default_sink(), "speakers");
    e.play(&[]);
    assert_eq!(e.linked_to(), "speakers");
}

#[test]
fn a_network_speaker_the_user_picks_is_the_default_and_plays() {
    let Some(mut e) = setup() else { return };
    e.start(true);
    e.sink("airplay", true, 1000);
    e.sink("speakers", false, 2000);
    e.settled();
    let id = e.node_id("airplay").expect("airplay").to_string();
    let _ = e.tool("wpctl", &["set-default", &id]);
    e.settled();
    assert_eq!(e.default_sink(), "airplay");
    e.play(&[]);
    assert_eq!(e.linked_to(), "airplay");
}

#[test]
fn a_stream_that_names_a_network_speaker_reaches_it() {
    let Some(mut e) = setup() else { return };
    e.start(true);
    e.sink("airplay", true, 1000);
    e.settled();
    e.play(&["--target", "airplay"]);
    assert_eq!(e.linked_to(), "airplay");
}
