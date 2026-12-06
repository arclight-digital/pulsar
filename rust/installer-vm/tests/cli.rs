//! bootcheck and qmp against stand-ins for QEMU's serial console and QMP
//! monitor, each a thread on a socket in a temp folder: nothing here starts
//! a VM or reaches anything outside that folder.
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::thread;
use std::time::Duration;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("installer-vm-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(bin: &str, args: &[&str]) -> Output {
    Command::new(bin).args(args).env_clear().output().unwrap()
}

const PROMPT: &[u8] = b"\r\nPlease enter passphrase for disk Pulsar (luks-1234):";

/// A console: firmware lines, the prompt with a dracut line after it, every
/// key echoed as a redrawn prompt, a fresh prompt after the first line; after
/// the second, `login:` (or, with `boots` false, it hangs up). Returns what it
/// was sent.
fn console(sock: PathBuf, boots: bool) -> thread::JoinHandle<Vec<u8>> {
    let l = UnixListener::bind(&sock).unwrap();
    thread::spawn(move || {
        let (mut c, _) = l.accept().unwrap();
        let mut got = Vec::new();
        c.write_all(b"BdsDxe: loading Boot0001\r\n[    1.234] systemd[1]: starting\r\n").unwrap();
        c.write_all(PROMPT).unwrap();
        c.write_all(b"[    1.97] dracut-initqueue[472]: Failed to start something\r\n").unwrap();
        for line in 0..2 {
            let mut typed = 0;
            loop {
                let mut b = [0u8; 1];
                if c.read(&mut b).unwrap() == 0 {
                    return got;
                }
                got.push(b[0]);
                if b[0] == b'\r' {
                    break;
                }
                typed += 1;
                let mut redraw = PROMPT.to_vec();
                redraw.extend(std::iter::repeat_n(b'*', typed));
                c.write_all(&redraw).unwrap();
            }
            if line == 0 {
                c.write_all(b"\r\nNo key available with this passphrase.\r\n").unwrap();
                c.write_all(PROMPT).unwrap();
            }
        }
        if boots {
            c.write_all(b"\r\n[  OK  ] Reached target Graphical Interface.\r\nlogin: ").unwrap();
            thread::sleep(Duration::from_millis(500));
        }
        got
    })
}

#[test]
fn bootcheck_waits_for_quiet_prompts_and_passes_a_boot_that_unlocks() {
    let d = tmp("boots");
    let sock = d.join("serial.sock");
    let con = console(sock.clone(), true);
    let log = d.join("console.log");
    let out = run(env!("CARGO_BIN_EXE_bootcheck"), &[sock.to_str().unwrap(), log.to_str().unwrap()]);
    let sent = con.join().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "PASS  firmware -> shim -> grub -> kernel -> passphrase prompt\n\
         PASS  wrong passphrase is refused and asked again\n\
         PASS  right passphrase unlocks and the system boots to a login\n"
    );
    assert_eq!(out.status.code(), Some(0));
    // the wrong passphrase first, then the right one, each with a CR
    assert_eq!(sent, b"wrong passphrase\rcorrect horse battery staple\r");
    // everything the console said is in the log
    let logged = std::fs::read(&log).unwrap();
    assert!(logged.starts_with(b"BdsDxe: loading Boot0001\r\n"));
    assert!(logged.ends_with(b"login: "), "{}", String::from_utf8_lossy(&logged));
}

#[test]
fn bootcheck_fails_a_console_that_hangs_up_before_a_login() {
    let d = tmp("hangs-up");
    let sock = d.join("serial.sock");
    let con = console(sock.clone(), false);
    let log = d.join("console.log");
    let out = run(env!("CARGO_BIN_EXE_bootcheck"), &[sock.to_str().unwrap(), log.to_str().unwrap()]);
    con.join().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "PASS  firmware -> shim -> grub -> kernel -> passphrase prompt\n\
         PASS  wrong passphrase is refused and asked again\n\
         FAIL  right passphrase unlocks and the system boots to a login\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

/// A QMP monitor: greets, answers each command with an event then its
/// return (an error for a screendump to a file named *bad*), and keeps every
/// line it was sent.
fn monitor(sock: PathBuf, most: usize) -> thread::JoinHandle<Vec<String>> {
    let l = UnixListener::bind(&sock).unwrap();
    thread::spawn(move || {
        let (c, _) = l.accept().unwrap();
        let mut w = c.try_clone().unwrap();
        let mut r = BufReader::new(c);
        w.write_all(b"{\"QMP\": {\"version\": {}, \"capabilities\": []}}\r\n").unwrap();
        let mut lines = Vec::new();
        for _ in 0..most {
            let mut line = String::new();
            if r.read_line(&mut line).unwrap() == 0 {
                break;
            }
            w.write_all(b"{\"timestamp\": {\"seconds\": 1}, \"event\": \"NIC_RX_FILTER_CHANGED\"}\r\n").unwrap();
            if line.contains("\"screendump\"") && line.contains("bad") {
                w.write_all(b"{\"error\": {\"class\": \"GenericError\", \"desc\": \"Could not open '/bad.png'\"}}\r\n").unwrap();
            } else {
                w.write_all(b"{\"return\": {}}\r\n").unwrap();
            }
            lines.push(line);
        }
        lines
    })
}

fn qmp(name: &str, most: usize, args: &[&str]) -> (Output, Vec<serde_json::Value>) {
    let d = tmp(name);
    let sock = d.join("qmp.sock");
    let mon = monitor(sock.clone(), most);
    let mut a = vec![sock.to_str().unwrap()];
    a.extend_from_slice(args);
    let out = run(env!("CARGO_BIN_EXE_qmp"), &a);
    (out, mon.join().unwrap().iter().map(|l| j(l)).collect())
}

const CAPS: &str = "{\"arguments\":{},\"execute\":\"qmp_capabilities\"}\n";

/// A line QEMU was sent, as the JSON it is: the order of its keys is not
/// part of it.
fn j(line: &str) -> serde_json::Value {
    serde_json::from_str(line).expect("a line of JSON")
}

fn key(k: &str) -> serde_json::Value {
    j(&format!("{{\"arguments\":{{\"command-line\":\"sendkey {k}\"}},\"execute\":\"human-monitor-command\"}}\n"))
}

#[test]
fn qmp_shot_asks_for_a_png_screendump() {
    let (out, lines) = qmp("shot", 10, &["shot", "/tmp/out.png"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        lines,
        [j(CAPS), j("{\"arguments\":{\"filename\":\"/tmp/out.png\",\"format\":\"png\"},\"execute\":\"screendump\"}")]
    );
}

#[test]
fn qmp_keys_sends_each_key_and_type_spells_text_on_a_us_layout() {
    let (out, lines) = qmp("keys", 10, &["keys", "meta_l", "ctrl-alt-t"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(lines, [j(CAPS), key("meta_l"), key("ctrl-alt-t")]);
    let (out, lines) = qmp("type", 20, &["type", "Hi", "~1;"]);
    assert_eq!(out.status.code(), Some(0));
    // the words joined by a space; capitals and shifted symbols with shift
    assert_eq!(
        lines,
        [j(CAPS), key("shift-h"), key("i"), key("spc"), key("shift-grave_accent"), key("1"), key("semicolon")]
    );
}

#[test]
fn qmp_stops_at_an_error_or_a_character_it_cannot_type() {
    let (out, _) = qmp("bad", 10, &["shot", "/tmp/bad.png"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "QMP screendump: {\"class\":\"GenericError\",\"desc\":\"Could not open '/bad.png'\"}\n"
    );
    let (out, lines) = qmp("euro", 10, &["type", "a€"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "cannot type '€'\n");
    assert_eq!(lines, [j(CAPS), key("a")]);
}
