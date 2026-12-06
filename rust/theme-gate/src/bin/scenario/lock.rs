//! lockscreen: the wallpaper under one glass, and every word on it legible
//! on any wallpaper. Writes lockscreen-report.json, worst first; exit 1 on
//! failure.
//!
//! (Port of label_contrast, lock_corpus and lockscreen in
//! tests/theme-gate/scenario.py; rust/PORTING.md.)

use super::*;
use gtk::gdk_pixbuf::{InterpType, Pixbuf};

// The lock screen's glass (glass.js LockGlass), as glass.js keeps it: the
// unlock dialog's wallpapers with their stock blur off, the dialog marked
// for the sheet's text rules, and the ground (LockGlass._ground) over every
// screen, the only glass on it (no panel behind the prompt: Nick,
// 2026-11-08). Reads glass.js's own bookkeeping: if it renames them, this
// fails loudly.
const LOCK_PROBE: &str = include_str!("js/lock_probe.js");
// Every visible label with text under the lock screen's ROOT (the clock, or
// the prompt): where it is on screen, and the color it is lettered in.
const LOCK_LABELS: &str = include_str!("js/lock_labels.js");
const LOCK_HIDE: &str = include_str!("js/lock_hide.js");
// WCAG: large text (the clock) needs 3:1, everything else 4.5:1. Measured
// against the screen with the text hidden, at each label's worst pixels:
// the LOCK_PERCENTILE lowest contrast inside its box, so a few stray pixels
// do not decide it, and a small bright patch behind a word still does.
const LOCK_LARGE_PT: f64 = 18.0;
const LOCK_PERCENTILE: f64 = 0.02;

/// The LOCK_PERCENTILE-lowest contrast between the label's color and the
/// pixels inside its box in `png` (the screen with it hidden): a
/// translucent color laid over each pixel first, as it is drawn; a ring
/// measured on its band along the box's edge only.
fn label_contrast(png: &Path, label: &Json) -> R<Option<f64>> {
    let pb = Pixbuf::from_file(png).map_err(|e| format!("{}: {e}", png.display()))?;
    let (px, rs, n) = (pb.read_pixel_bytes(), pb.rowstride() as i64, pb.n_channels() as i64);
    let rect = label.get("rect").unwrap_or(&Json::Null);
    let v = |i: usize| rect.at(i).as_f64().unwrap_or(0.0) as i64;
    let (x, y, w, h) = (v(0), v(1), v(2), v(3));
    let (x0, y0) = (x.max(0), y.max(0));
    let (x1, y1) = ((pb.width() as i64).min(x + w), (pb.height() as i64).min(y + h));
    let lin: Vec<f64> = (0..256).map(|i| i as f64 / 255.0).map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }).collect();
    let lum = |r: i64, g: i64, b: i64| {
        let l = |c: i64| lin[c.clamp(0, 255) as usize];
        0.2126 * l(r) + 0.7152 * l(g) + 0.0722 * l(b)
    };
    let color = label.get("color").unwrap_or(&Json::Null);
    let c = |i: usize| color.at(i).as_f64().unwrap_or(0.0);
    let (fr, fg, fb) = (c(0), c(1), c(2));
    let al = if color.len() > 3 { c(3) } else { 1.0 };
    let ring = label.get("ring").and_then(Json::as_f64).map(|r| r as i64);
    let step = if ring.is_some() { 1 } else { 2 };
    let mut cs: Vec<f64> = Vec::new();
    for yy in (y0..y1).step_by(step) {
        let o = yy * rs;
        for xx in (x0..x1).step_by(step) {
            if let Some(ring) = ring {
                if x + ring <= xx && xx < x + w - ring && y + ring <= yy && yy < y + h - ring {
                    continue;
                }
            }
            let i = (o + xx * n) as usize;
            let at = |k: usize| px.get(i + k).copied().unwrap_or(0) as i64;
            let (r_, g_, b_) = (at(0), at(1), at(2));
            let b = lum(r_, g_, b_);
            let mix = |f: f64, p: i64| (f * al + p as f64 * (1.0 - al)).round_ties_even() as i64;
            let t = lum(mix(fr, r_), mix(fg, g_), mix(fb, b_));
            let (hi, lo) = if t > b { (t, b) } else { (b, t) };
            cs.push((hi + 0.05) / (lo + 0.05));
        }
    }
    if cs.is_empty() {
        return Ok(None);
    }
    cs.sort_by(|a, b| a.total_cmp(b));
    Ok(Some(round_to(cs[(cs.len() as f64 * LOCK_PERCENTILE) as usize], 2)))
}

/// (slug, mode, wallpaper or None for the theme's own) for every theme x
/// mode on its own wallpaper, and every GNOME stock wallpaper under the
/// Pulsar theme in the mode it is made for (-d dark, -l light; one with no
/// pair in both).
fn lock_corpus(themes: &[(String, Vec<String>)]) -> Vec<(String, String, Option<String>)> {
    let mut out: Vec<(String, String, Option<String>)> =
        themes.iter().flat_map(|(slug, modes)| modes.iter().map(move |m| (slug.clone(), m.clone(), None))).collect();
    let gnome = Path::new("/usr/share/backgrounds/gnome");
    let mut files: Vec<PathBuf> = fs::read_dir(gnome)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    files.retain(|f| matches!(f.extension().and_then(|e| e.to_str()), Some("jxl" | "png" | "jpg" | "svg" | "webp")));
    files.sort();
    for f in files {
        let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let path = f.to_string_lossy().into_owned();
        let pulsar = |mode: &str| ("pulsar".to_string(), mode.to_string(), Some(path.clone()));
        if stem.ends_with("-d") {
            out.push(pulsar("dark"));
        } else if stem.ends_with("-l") {
            out.push(pulsar("light"));
        } else {
            out.push(pulsar("dark"));
            out.push(pulsar("light"));
        }
    }
    out
}

fn probe() -> Json {
    let (v, why) = ej(LOCK_PROBE);
    if v.is_object() { v } else { json::obj(vec![("error".into(), Json::String(why))]) }
}

fn lock() -> (bool, String) {
    let (ok, out) = eval_js("Main.screenShield ? (Main.screenShield.lock(false), 'asked') : 'no screen shield'");
    if wait_for("Main.sessionMode.isLocked && !!Main.screenShield._dialog", "true", 10.0) {
        // the screen fades to black as it locks, and comes back when the
        // user moves (_onUserBecameActive): as if they had
        eval_js("Main.screenShield._shortLightbox.lightOff(); Main.screenShield._longLightbox.lightOff(); 1");
        return (true, String::new());
    }
    (false, format!("{ok} {out}"))
}

fn unlock() -> bool {
    eval_js("Main.screenShield.deactivate(false); 1");
    wait_for("!Main.sessionMode.isLocked && !Main.screenShield._dialog", "true", 10.0)
}

/// Shoot the screen as it is, then with every label, icon and focus ring
/// under `root` hidden (LOCK_HIDE), and measure each against the second.
fn measure(checks: &mut Checks, contrast: &mut Vec<Json>, tag: &str, page: &str, root: &str) -> R<()> {
    let js = LOCK_LABELS.replace("ROOT", root);
    let (mut labels, mut why) = ej(&js);
    if labels.len() == 0 {
        sleep(1.5);
        (labels, why) = ej(&js);
    }
    if labels.len() == 0 {
        checks.add(&format!("{tag} {page}: labels to measure"), false, &why);
        return Ok(());
    }
    let full = screenshot(&format!("lock/{tag}-{page}-full"));
    eval_js(&LOCK_HIDE.replace("SHOWN", "false"));
    sleep(0.8);
    let bare = screenshot(&format!("lock/{tag}-{page}-bare"));
    eval_js(&LOCK_HIDE.replace("SHOWN", "true"));
    for lb in labels.as_array().map(Vec::as_slice).unwrap_or_default() {
        let c = label_contrast(&bare, lb)?;
        // WCAG 1.4.3: large text 3:1, other text 4.5:1; 1.4.11: graphics 3:1
        let large = lb.get("size").and_then(Json::as_f64).is_some_and(|s| s >= LOCK_LARGE_PT);
        let need = if large || lb.get("graphic").and_then(Json::as_bool) == Some(true) { 3.0 } else { 4.5 };
        contrast.push(json::obj(vec![
            ("shot".into(), Json::String(format!("{tag}-{page}"))),
            ("label".into(), lb.get("name").cloned().unwrap_or(Json::Null)),
            ("text".into(), lb.get("text").cloned().unwrap_or(Json::Null)),
            ("contrast".into(), c.map(json::float).unwrap_or(Json::Null)),
            ("need".into(), json::float(need)),
            ("ok".into(), Json::Bool(c.is_some_and(|c| c >= need))),
        ]));
    }
    // kept small: the measured screen, for the contact sheet (PNG: the
    // image's JPEG writer saves a screenshot grey)
    let pb = Pixbuf::from_file(&full).map_err(|e| format!("{}: {e}", full.display()))?;
    let small = shots().join("lock").join(format!("{tag}-{page}.png"));
    pb.scale_simple(pb.width().div_euclid(2), pb.height().div_euclid(2), InterpType::Bilinear)
        .ok_or("scale_simple: no memory")?
        .savev(&small, "png", &[])
        .map_err(|e| format!("{}: {e}", small.display()))?;
    fs::remove_file(&full).map_err(|e| format!("{}: {e}", full.display()))?;
    fs::remove_file(&bare).map_err(|e| format!("{}: {e}", bare.display()))?;
    Ok(())
}

/// The lock screen: the wallpaper under one glass, and every word on it
/// legible on any wallpaper. Locks once per theme x mode and, while locked,
/// goes through that theme's own wallpaper and (for Pulsar) every GNOME
/// stock one, measuring each label of the clock and the prompt against the
/// screen with the text hidden (label_contrast). Also: the desktop's glass
/// down while locked and back after, no panel behind the prompt, stock with
/// glass off. Shots: lock/<slug>-<mode>-<wallpaper>-clock.png (and -prompt),
/// the measured ones scaled down.
pub fn lockscreen(only: &[String]) -> R<i32> {
    glass_switches(&["glass", "window-glass"])?;
    // the Shell has a lock screen only where GDM answers (gate-fakegdm)
    let child = popen(&["/usr/libexec/theme-gate/gate-fakegdm"], false, &[], None)?;
    procs().push(Proc { child, shell: false });
    sleep(1.5);
    start_shell(&[])?;
    let shell = gnome_shell_version()?;
    let mut checks = Checks::default();
    let mut contrast: Vec<Json> = Vec::new();
    if !Path::new("/run/systemd/seats").is_dir() {
        checks.add("/run/systemd/seats is there (run.sh mounts it for lockscreen)", false, "");
    }
    fs::create_dir_all(shots().join("lock")).map_err(|e| e.to_string())?;
    let flag = |v: &Json, k: &str| v.get(k).and_then(Json::as_bool) == Some(true);
    // the glass under the clock: its rectangle, null when there is none
    let ground = |v: &Json| v.get("ground").is_some_and(Json::is_array);
    let on = |b: &Json| b.as_bool() == Some(true);
    let eq = |v: &Json, k: &str, n: f64| v.get(k).and_then(Json::as_f64) == Some(n);
    let blurs = |v: &Json| v.get("blurs").and_then(Json::as_array).cloned().unwrap_or_default();

    let themes: Vec<(String, Vec<String>)> = theme_list()?.into_iter().filter(|(k, _)| only.is_empty() || only.contains(k)).collect();
    let corpus = lock_corpus(&themes);
    let mut first = true;
    for (slug, modes) in &themes {
        for mode in modes {
            pt(&["set", slug, "--no-restart"], true)?;
            color_scheme(modes, mode)?;
            sleep(1.5);
            let tag = format!("{slug}-{mode}");
            let (ok, detail) = lock();
            checks.add(&format!("{tag}: locked"), ok, &detail);
            sleep(1.5);
            let v = probe();
            if first {
                let d = v.to_string();
                checks.add("the desktop's glass is down while locked", flag(&v, "lock") && !flag(&v, "glass"), &d);
                checks.add("the dialog is marked for the sheet's text", flag(&v, "marked"), &d);
                checks.add("the stock blur is off", !blurs(&v).is_empty() && !blurs(&v).iter().any(on), &d);
                checks.add("the ground covers the screen", v.get("ground") == v.get("dialogSize"), &d);
                checks.add("the ground is the only glass under the clock", eq(&v, "glasses", 1.0), &d);
            }
            let walls: Vec<&Option<String>> = corpus.iter().filter(|(s, m, _)| s == slug && m == mode).map(|(_, _, w)| w).collect();

            // the theme's own, to come back to for the prompt's pass
            let mut own = Vec::new();
            for k in ["picture-uri", "picture-uri-dark"] {
                own.push((k, sh(&["gsettings", "get", "org.gnome.desktop.background", k], false)?.stdout.trim().to_string()));
            }
            let wallpaper = |wall: &Option<String>| -> R<String> {
                for (k, mine) in &own {
                    let val = match wall {
                        Some(w) => format!("'file://{w}'"),
                        None => mine.clone(),
                    };
                    dconf(&format!("/org/gnome/desktop/background/{k}"), &val)?;
                }
                sleep(1.5);
                Ok(match wall {
                    Some(w) => Path::new(w).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                    None => "own".into(),
                })
            };
            // the clock on every wallpaper, then the prompt on every one
            // (it sits on the same glass, with no panel behind it)
            for wall in &walls {
                let name = wallpaper(wall)?;
                eval_js("Main.screenShield._dialog._clock._hint.opacity = 255; 1");
                measure(&mut checks, &mut contrast, &format!("{tag}-{name}"), "clock", "Main.screenShield._dialog._clock")?;
            }
            eval_js("Main.screenShield._dialog._showPrompt(); 1");
            let up = wait_for("Main.screenShield._dialog._promptBox.visible && Main.screenShield._dialog._promptBox.opacity === 255", "true", 10.0);
            checks.add(&format!("{tag}: the prompt came up"), up, "");
            // no login service answers here: ask for the password as a real
            // one does, so the field, its hint and its focus ring are there
            eval_js("Main.screenShield._dialog._authPrompt.setQuestion('Password'); 1");
            sleep(1.5);
            if first {
                let v = probe();
                checks.add("no panel behind the prompt: the ground is the only glass", eq(&v, "glasses", 1.0), &v.to_string());
            }
            for wall in walls.iter().rev() {
                let name = wallpaper(wall)?;
                measure(&mut checks, &mut contrast, &format!("{tag}-{name}"), "prompt", "Main.screenShield._dialog._promptBox")?;
            }
            let ok = unlock();
            checks.add(&format!("{tag}: unlocked"), ok, "");
            sleep(1.0);
            if first {
                let v = probe();
                checks.add("the desktop's glass is back after unlock", flag(&v, "glass") && !flag(&v, "lock"), &v.to_string());
            }
            first = false;
            println!("  {slug:<12} {mode:<5} {} wallpaper(s)", walls.len());
            let _ = std::io::stdout().flush();
        }
    }

    dconf("/org/gnome/shell/extensions/pulsar-theme/glass", "false")?;
    sleep(1.0);
    let (ok, detail) = lock();
    checks.add("glass off: locked", ok, &detail);
    sleep(1.5);
    let v = probe();
    let b = blurs(&v);
    checks.add(
        "glass off: the stock lock screen (blurred, no glass, no marks)",
        !b.is_empty() && b.iter().all(on) && !flag(&v, "marked") && !ground(&v),
        &v.to_string(),
    );
    let ok = unlock();
    checks.add("glass off: unlocked", ok, "");

    let problems = shell_log_problems("lockscreen");
    checks.add("no glass warnings or JS errors in the Shell's log", problems.is_empty(), &problems.iter().take(20).cloned().collect::<Vec<_>>().join("\n"));
    stop_shell();
    let num = |c: &Json, k: &str| c.get(k).and_then(Json::as_f64);
    let key = |c: &Json| num(c, "contrast").unwrap_or(0.0) / num(c, "need").unwrap_or(1.0);
    contrast.sort_by(|a, b| key(a).total_cmp(&key(b)));
    let shown = |c: &Json, k: &str| c.get(k).map(J::show).unwrap_or_default();
    let bad: Vec<&Json> = contrast.iter().filter(|c| !flag(c, "ok")).collect();
    let detail = bad
        .iter()
        .take(30)
        .map(|c| format!("{} {}: {} < {}", shown(c, "shot"), shown(c, "label"), shown(c, "contrast"), shown(c, "need")))
        .collect::<Vec<_>>()
        .join("\n");
    checks.add(&format!("every label legible on every wallpaper ({} measured)", contrast.len()), bad.is_empty(), &detail);
    let report = json::obj(vec![
        ("gnome_shell".into(), Json::String(shell)),
        ("checks".into(), checks.json()),
        ("contrast".into(), Json::Array(contrast.clone())),
    ]);
    write_report("lockscreen-report.json", &json::dump(&report, 2))?;
    for c in contrast.iter().take(12) {
        println!("  {:>6} / {}  {:<40} {}", shown(c, "contrast"), shown(c, "need"), shown(c, "shot"), shown(c, "label"));
    }
    let failed: Vec<&(String, bool, String)> = checks.0.iter().filter(|c| !c.1).collect();
    for (check, _, detail) in &failed {
        println!("FAIL {check}: {}", first_chars(detail, 600));
    }
    println!("lockscreen: {}/{} passed", checks.0.len() - failed.len(), checks.0.len());
    Ok(if failed.is_empty() { 0 } else { 1 })
}

fn first_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
