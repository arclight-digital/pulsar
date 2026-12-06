//! The glass scenarios: glass (every surface, two monitors, two scales, a
//! game, Power Saver, a notification stack), switchers, glass-picks and
//! overview-glass. Each writes <name>-report.json and exits 1 on a failure.
//!
//! (Port of the functions of those names in tests/theme-gate/scenario.py;
//! rust/PORTING.md.)

use super::more::set_scale;
use super::*;
use gtk::gdk_pixbuf::{Colorspace, Pixbuf};

// The glass on each surface, as glass.js keeps it: a Surface per offscreen-
// painted host (a menu's BoxPointer, an OSD, the banner bin, the dash) with a
// mirror under it (the blur) and one over it (the light), and a WindowGlass
// per GTK window with its blur inside the window actor. It reads glass.js's
// own bookkeeping (Glass._surfaces, Glass._windows, Surface._under/_over/
// _backdrop/_lightActor/_box, WindowGlass._backdrop): if glass.js renames
// them, this fails loudly with "update GLASS_PROBE", never passes silently.
// Every rectangle is in stage pixels, off the actors' transforms.
const GLASS_PROBE: &str = include_str!("js/glass_probe.js");
// A game covering its monitor (glass.js Glass._watchCover): window glass
// beneath it is off, and every blur on that monitor holds still instead of
// blurring again on each frame the game draws. The game is gate-game,
// redrawing every frame; a blur's work is counted by wrapping that
// LiveBlur's own _blur (the pyramid, run once per fresh blur).
const GAME_JS: &str = include_str!("js/game_js.js");
const STACK_EFFECT: &str = "pulsar-stack-cut";
// The second monitor the glass scenario adds, right of the first: past glass
// bugs lived there (e0b025a: blur reaching into a neighbor was never redrawn).
const GLASS_SECOND: &str = "1920x1200";
const GLASS_SCALES: [f64; 2] = [1.0, 1.25];
const POPOVER_APP: &str = "digital.arclight.GatePopover";
const MONITORS: &str = "JSON.stringify(Main.layoutManager.monitors.map(m => [m.x, m.y, m.width, m.height]))";

type Faults = Vec<(String, Vec<String>)>;

/// Probe until every surface in `what` (JS pushing onto `out`) is right, or
/// `settle` seconds have gone: glass lays out a frame after its host.
fn probe_glass(what: &str, settle: f64) -> (Json, Faults) {
    let js = GLASS_PROBE.replace("WHAT", what);
    let t0 = Instant::now();
    loop {
        let (recs, why) = ej(&js);
        let mut faults: Faults = Vec::new();
        if recs == Json::Null {
            faults.push(("probe".into(), vec![format!("Eval failed: {why}")]));
        } else {
            for r in recs.as_array().map(Vec::as_slice).unwrap_or_default() {
                let name = r.get("name").map(J::show).unwrap_or_default();
                let f = judge::glass_faults(r, 1.5);
                match faults.iter_mut().find(|(k, _)| *k == name) {
                    Some(slot) => slot.1 = f,
                    None => faults.push((name, f)),
                }
            }
            if faults.iter().all(|(_, f)| f.is_empty()) {
                return (recs, faults);
            }
        }
        if t0.elapsed().as_secs_f64() > settle {
            return (recs, faults);
        }
        sleep(0.3);
    }
}

fn guarded(js: &str) {
    eval_js(&format!("try {{ {js}; }} catch (e) {{ log('gate: ' + e); }} 1"));
}

fn popover_action(name: &str) {
    let _ = sh(
        &[
            "gdbus", "call", "--session", "--dest", POPOVER_APP, "--object-path", "/digital/arclight/GatePopover", "--method",
            "org.gtk.Actions.Activate", name, "[]", "{}",
        ],
        false,
    );
}

/// A number from the Shell plus a whole one, an int staying an int.
fn plus(v: &Json, n: i64) -> Json {
    match v.as_i64() {
        Some(i) => Json::from(i + n),
        None => json::float(v.as_f64().unwrap_or(f64::NAN) + n as f64),
    }
}

fn pixels(png: &Path) -> R<(gtk::glib::Bytes, usize, usize, i64, i64)> {
    let pb = Pixbuf::from_file(png).map_err(|e| format!("{}: {e}", png.display()))?;
    Ok((pb.read_pixel_bytes(), pb.rowstride() as usize, pb.n_channels() as usize, pb.width() as i64, pb.height() as i64))
}

/// range(a, b, step)
fn range(a: i64, b: i64, step: usize) -> impl Iterator<Item = i64> {
    (a..b).step_by(step)
}

/// A collapsed notification group in the date menu stacks its older cards
/// behind the newest, and on glass each card behind is cut wherever a card
/// over it lies (glass.js StackCut), or its text reads through. Nothing else
/// in the gate builds a stack, so nothing else draws that shader; on GNOME
/// 51 it is a different shader API from 50's (Shell.GLSLEffect is gone).
/// Three identical cards against one: where the newest card lies, a working
/// cut leaves the two screenshots the same.
fn glass_stack(checks: &mut Checks) -> R<Json> {
    set_scale(1.0)?;
    let menu = "Main.panel.statusArea.dateMenu.menu";
    // Main.notify's notifications all come from the one system source, so they
    // land in one group, as the calendar-notification surface's does
    let notify = "for (let i = 0; i < N; i++) Main.notify('Stacked card', 'the same words on every card'); 1";
    let group = format!(
        "(() => {{ const walk = a => a.constructor.name === 'NotificationMessageGroup' ? a : \
         a.get_children().map(walk).find(Boolean); return walk({menu}.actor); }})()"
    );
    // the newest card: the group paints its children last to first
    let top = format!(
        "(() => {{ const g = {group}; const b = g?.get_children().find(c => c.visible && c.child?.get_theme_node); \
         if (!b) return JSON.stringify(null); const a = b.child; const [x, y] = a.get_transformed_position(); \
         const [w, h] = a.get_transformed_size(); return JSON.stringify([x, y, w, h]); }})()"
    );
    let stacked = |n: i64, name: &str| -> (Json, Json, PathBuf) {
        eval_js("Main.messageTray.getSources().forEach(s => s.destroy()); 1");
        sleep(1.0);
        eval_js(&notify.replace('N', &n.to_string()));
        sleep(1.5);
        eval_js(&format!("{menu}.open(false); 1"));
        sleep(2.5);
        let rect = ej(&top).0;
        let cut = ej(&format!(
            "(() => {{ const g = {group}; if (!g) return JSON.stringify(null); \
             return JSON.stringify(g.get_children().map(c => c.child ?? c)\
             .map(a => a.get_effect?.('{STACK_EFFECT}')).filter(Boolean)\
             .map(e => ({{enabled: e.enabled, over: e._lay?.() ?? -1}}))); }})()"
        ))
        .0;
        let dir = shots();
        let _ = fs::create_dir_all(&dir);
        let out = dir.join(format!("stack-{name}.png"));
        let _ = sh(
            &[
                "gdbus", "call", "--session", "--dest", "org.gnome.Shell.Screenshot", "--object-path", "/org/gnome/Shell/Screenshot",
                "--method", "org.gnome.Shell.Screenshot.Screenshot", "false", "false", &out.to_string_lossy(),
            ],
            false,
        );
        eval_js(&format!("{menu}.close(false); Main.messageTray.getSources().forEach(s => s.destroy()); 1"));
        sleep(1.0);
        (rect, cut, out)
    };
    let (one_rect, _, one) = stacked(1, "one");
    let (three_rect, cuts, three) = stacked(3, "three");
    // back to the scale the scale loop left, which the game checks expect
    set_scale(GLASS_SCALES[GLASS_SCALES.len() - 1])?;
    let mut run = json::obj(vec![("one".into(), one_rect.clone()), ("three".into(), three_rect.clone()), ("effects".into(), cuts.clone())]);
    let behind = cuts.as_array().map(|l| l.iter().filter(|c| c.get("over").and_then(Json::as_f64).is_some_and(|o| o > 0.0)).count()).unwrap_or(0);
    checks.add("stack: the cards behind the newest carry the cut, and something lies over them", behind >= 2, &cuts.to_string());
    if !(one_rect.is_array() && three_rect.is_array()) {
        checks.add(
            "stack: the newest card reads the same over two cards as over none",
            false,
            &format!("no card found: {} / {}", one_rect.to_string(), three_rect.to_string()),
        );
        return Ok(run);
    }
    let ((pa, stride, n, ..), (pb, ..)) = (pixels(&one)?, pixels(&three)?);
    // inside the newest card, clear of its rounded edge; it sits in the same
    // place either way, so the rect from the three-card run is used for both
    let v = |i: usize| three_rect.at(i).as_f64().unwrap_or(0.0) as i64;
    let (x, y, w, h) = (v(0), v(1), v(2), v(3));
    let mut diffs: Vec<i64> = Vec::new();
    for yy in range(y + 6, y + h - 6, 2) {
        for xx in range(x + 12, x + w - 12, 2) {
            let o = yy as usize * stride + xx as usize * n;
            let at = |p: &gtk::glib::Bytes, k: usize| p.get(o + k).copied().unwrap_or(0) as i64;
            diffs.push((0..3).map(|k| (at(&pa, k) - at(&pb, k)).abs()).max().unwrap_or(0));
        }
    }
    let moved = diffs.iter().filter(|d| **d > 24).count() as f64 / diffs.len().max(1) as f64;
    run.set("moved", json::float(moved));
    let level = (one_rect.at(1).as_f64().unwrap_or(f64::NAN) - three_rect.at(1).as_f64().unwrap_or(f64::NAN)).abs() < 2.0;
    checks.add(
        "stack: the newest card reads the same over two cards as over none",
        !diffs.is_empty() && moved < 0.01 && level,
        &format!("{:.2}% of its pixels moved; card at {} then {}", moved * 100.0, one_rect.to_string(), three_rect.to_string()),
    );
    Ok(run)
}

fn glass_game(checks: &mut Checks) -> R<Json> {
    let js = |what: &str| eval_js(&GAME_JS.replace("WHAT", what)).1;
    let jsj = |what: &str| ej(&GAME_JS.replace("WHAT", what)).0;
    let mut run = json::obj(vec![]);
    let mut game: Vec<Child> = Vec::new();

    fn start(game: &mut Vec<Child>, args: &[String]) -> R<bool> {
        let mut argv = vec!["/usr/libexec/theme-gate/gate-game"];
        argv.extend(args.iter().map(String::as_str));
        game.push(popen(&argv, true, &[], None)?);
        let up = wait_for(&GAME_JS.replace("WHAT", "return !!game()?.is_mapped();"), "true", 15.0);
        sleep(1.0);
        Ok(up)
    }
    fn stop(game: &mut Vec<Child>) {
        for p in game.drain(..) {
            end(p);
        }
        wait_for(&GAME_JS.replace("WHAT", "return !!game();"), "false", 5.0);
        sleep(1.0);
    }
    // (frames drawn, fresh blurs of `effect`) over `secs`
    let work = |effect: &str| -> Json {
        js(&format!("const e = count({effect}); if (e) e.__gateBlur = 0; __gate.frames = 0; return 1;"));
        sleep(2.0);
        let v = jsj(&format!("return JSON.stringify([__gate.frames, ({effect})?.__gateBlur ?? null]);"));
        if v.is_array() { v } else { Json::Array(vec![Json::from(0), Json::Null]) }
    };
    let holds = |v: &Json| v.at(0).as_f64().is_some_and(|f| f >= 20.0) && v.at(1).as_f64().is_some_and(|b| b <= 2.0);

    let mons = ej(MONITORS).0;
    let demo = "'org.gnome.Adwaita1.Demo'";
    let pop = format!("'{POPOVER_APP}'");

    // a fullscreen game over the demo, on the first monitor
    start(&mut game, &["fullscreen".into(), "0".into()])?;
    let off = js(&format!("return backdrop({demo})?.visible;"));
    checks.add("game: window glass beneath a fullscreen game is off", off == "false", &format!("visible={off}"));
    js("Main.panel.statusArea.quickSettings.menu.open(false); return 1;");
    sleep(1.0);
    let qs = "g._surfaces.get(Main.panel.statusArea.quickSettings.menu._boxPointer)?._blur";
    let w = work(qs);
    let (frames, blurs) = (w.at(0).clone(), w.at(1).clone());
    run.set("quick settings over a fullscreen game", json::obj(vec![("frames".into(), frames.clone()), ("blurs".into(), blurs.clone())]));
    checks.add(
        "game: Quick Settings over a fullscreen game blurs once and holds",
        holds(&w),
        &format!("{} blurs in {} frames", blurs.to_string(), frames.to_string()),
    );
    js("Main.panel.statusArea.quickSettings.menu.close(false); return 1;");
    stop(&mut game);
    let back = js(&format!("return backdrop({demo})?.visible;"));
    checks.add("game: window glass is back when the fullscreen game quits", back == "true", &format!("visible={back}"));

    // a borderless game exactly the size of the second monitor, over the
    // popover fixture's window there
    if mons.len() > 1 {
        let m = mons.at(1);
        let (x, y, w, h) = (m.at(0).to_string(), m.at(1).to_string(), m.at(2).to_string(), m.at(3).to_string());
        start(&mut game, &["borderless".into(), w.clone(), h.clone()])?;
        js(&format!("game().meta_window.move_resize_frame(false, {x}, {y}, {w}, {h}); return 1;"));
        sleep(1.0);
        let rect = js("const r = game().meta_window.get_frame_rect(); return [r.x, r.y, r.width, r.height].join(' ');");
        let off = js(&format!("return backdrop({pop})?.visible;"));
        checks.add(
            "game: window glass beneath a borderless monitor-sized game is off",
            off == "false",
            &format!("visible={off}, game at {rect}, monitor {}", m.to_string()),
        );
        stop(&mut game);
        let back = js(&format!("return backdrop({pop})?.visible;"));
        checks.add("game: window glass is back when the borderless game quits", back == "true", &format!("visible={back}"));
    }

    // Glass off while a game runs (GameMode has a client) or in Power Saver,
    // each by its own switch: the Shell as with Glass and Lighting off, and
    // GTK windows' glass, which they keep, held still. Read back as glass.js
    // keeps it: the uiGroup classes the sheet keys off, the top bar's glass,
    // the open Quick Settings' blur and light.
    let state = "const ui = Main.layoutManager.uiGroup; const s = g._surfaces.get(\
                 Main.panel.statusArea.quickSettings.menu._boxPointer); return [ui.has_style_class_name('pulsar-glass'), \
                 ui.has_style_class_name('pulsar-lit'), !!g._panel, !!s?._backdrop.visible, !!s?._lightActor.visible]\
                 .join(' ');";
    let (on, off) = ("true true true true true", "false false false false false");
    let actors = "let n = 0; const walk = a => { n++; a.get_children().forEach(walk); }; walk(global.stage); return n;";
    let blur = format!("g._windows.get(app({demo}))?._blur");
    // (Eval answers a string JSON-encoded)
    let glass_now = |want: &str| wait_for(&GAME_JS.replace("WHAT", state), &Json::String(want.into()).to_string(), 5.0);
    let key = |k: &str| format!("/org/gnome/shell/extensions/pulsar-theme/{k}");

    js("Main.panel.statusArea.quickSettings.menu.open(false); return 1;");
    sleep(1.0);
    let on_path = sh(&["sh", "-c", "command -v gamemoded"], false).is_ok_and(|r| r.code == 0);
    if on_path {
        let gm = popen(&["gamemoded"], false, &[], None)?;
        sleep(1.0);
        start(&mut game, &["borderless".into(), "800".into(), "600".into()])?;
        let m0 = mons.at(0);
        js(&format!(
            "game().meta_window.move_resize_frame(false, {}, {}, 800, 600); return 1;",
            plus(m0.at(0), 300).to_string(),
            plus(m0.at(1), 200).to_string()
        ));
        js("Main.panel.statusArea.quickSettings.menu.open(false); return 1;");
        sleep(1.0);
        let pid = game.first().map(|c| c.id().to_string()).unwrap_or_default();
        let gamemode = |m: &str| {
            let _ = sh(
                &[
                    "gdbus", "call", "--session", "--dest", "com.feralinteractive.GameMode", "--object-path", "/com/feralinteractive/GameMode",
                    "--method", &format!("com.feralinteractive.GameMode.{m}"), &pid,
                ],
                false,
            );
        };
        gamemode("RegisterGame");
        sleep(1.0);
        let ok = glass_now(on);
        checks.add("gaming: glass stays on by default while a game runs", ok, &js(state));
        dconf(&key("glass-off-gaming"), "true")?;
        let ok = glass_now(off);
        checks.add("gaming: switched on, the glass is off while a game runs", ok, &js(state));
        let held = work(&blur);
        run.set("gaming, GTK window glass", held.clone());
        checks.add(
            "gaming: a GTK window's glass holds still while the glass is off",
            holds(&held),
            &format!("{} blurs in {} frames", held.at(1).to_string(), held.at(0).to_string()),
        );
        gamemode("UnregisterGame");
        let ok = glass_now(on);
        checks.add("gaming: the glass is back when the game leaves GameMode", ok, &js(state));
        gamemode("RegisterGame");
        glass_now(off);
        stop(&mut game);
        end(gm);
        let ok = glass_now(on);
        checks.add("gaming: the glass is back when gamemoded goes", ok, &js(state));
        sh(&["dconf", "reset", &key("glass-off-gaming")], true)?;
    } else {
        checks.add("gaming: gamemoded is in the image", false, "no gamemoded");
    }

    let ppd = popen(&["/usr/libexec/theme-gate/gate-fakeppd"], false, &[], None)?;
    sleep(1.5);
    let profile = |p: &str| {
        let _ = sh(
            &[
                "gdbus", "call", "--system", "--dest", "org.freedesktop.UPower.PowerProfiles", "--object-path",
                "/org/freedesktop/UPower/PowerProfiles", "--method", "org.freedesktop.DBus.Properties.Set",
                "org.freedesktop.UPower.PowerProfiles", "ActiveProfile", &format!("<'{p}'>"),
            ],
            false,
        );
    };
    profile("power-saver");
    let ok = glass_now(off);
    checks.add("power saver: the glass is off in Power Saver", ok, &js(state));
    profile("balanced");
    let ok = glass_now(on);
    checks.add("power saver: the glass is back when Power Saver ends", ok, &js(state));
    dconf(&key("glass-off-power-saver"), "false")?;
    profile("power-saver");
    sleep(1.0);
    let ok = glass_now(on);
    checks.add("power saver: switched off, the glass stays on in Power Saver", ok, &js(state));
    sh(&["dconf", "reset", &key("glass-off-power-saver")], true)?;
    let ok = glass_now(off);
    checks.add("power saver: switched back on, the glass goes at once", ok, &js(state));
    profile("balanced");
    glass_now(on);
    // twenty times off and on with Quick Settings open: nothing left behind
    let before = js(actors);
    for _ in 0..20 {
        profile("power-saver");
        glass_now(off);
        profile("balanced");
        glass_now(on);
    }
    let after = js(actors);
    run.set("actors after 20 flips", json::strs(&[&before, &after]));
    checks.add("power saver: twenty flips leave no actors behind", before == after, &format!("{before} actors before, {after} after"));
    js("Main.panel.statusArea.quickSettings.menu.close(false); return 1;");
    end(ppd);
    Ok(run)
}

/// Glass and light on, two monitors, at 1.0 and 1.25: for each surface
/// (Quick Settings, a desktop menu on the second monitor, the OSD on each
/// monitor, a banner, the dash, a GTK4 window, a GTK popover) the glass
/// exists, sits exactly where its host does, shows while it shows, and
/// nothing in the Shell's log says glass.js caught an error. Writes
/// glass-report.json; exit 1 on any failure.
pub fn glass() -> R<i32> {
    glass_switches(&["glass", "window-glass", "lighting", "power-on", "glow", "focus-brackets"])?;
    // (Mutter 50 lays out in logical pixels and takes 1.25 as it is: no
    // scale-monitor-framebuffer, which it logs as an unknown feature)
    start_shell(&[GLASS_SECOND])?;
    // the theme after the switches, before the apps: GTK takes its glass half
    // (translucent grounds) from gtk.css at launch
    pt(&["set", "pulsar", "--no-restart"], true)?;
    kill_apps();
    start_app(&["adwaita-1-demo"])?;
    start_app(&["/usr/libexec/theme-gate/gate-popover"])?;
    let shell = gnome_shell_version()?;
    let mut runs: Vec<(String, Json)> = Vec::new();
    let mut checks = Checks::default();
    let apps = format!("['org.gnome.Adwaita1.Demo','{POPOVER_APP}']");
    let up = wait_for(
        &format!("{apps}.every(id => global.get_window_actors().some(a => a.meta_window.get_gtk_application_id?.() === id))"),
        "true",
        30.0,
    );
    checks.add("the GTK4 windows came up", up, "");
    for scale in GLASS_SCALES {
        let got = set_scale(scale)?;
        let tag = format!("scale {scale}");
        let mons = ej(MONITORS).0;
        if mons.len() < 2 {
            checks.add(&format!("{tag}: two monitors"), false, &format!("monitors: {}", mons.to_string()));
            continue;
        }
        let (p, s) = (mons.at(0), mons.at(1));
        let (sx, sy) = (s.at(0), s.at(1));
        // the demo on the first monitor, the popover's window on the second
        let place = json::obj(vec![
            ("org.gnome.Adwaita1.Demo".into(), Json::Array(vec![plus(p.at(0), 60), plus(p.at(1), 80), Json::from(1000), Json::from(700)])),
            (POPOVER_APP.into(), Json::Array(vec![plus(sx, 60), plus(sy, 80), Json::from(700), Json::from(500)])),
        ]);
        let placed = wait_for(
            &format!(
                "(() => {{ const c = {}; let n = 0; for (const a of global.get_window_actors()) {{ \
                 const w = a.meta_window, k = w.get_gtk_application_id?.(); if (!c[k] || w.get_transient_for()) continue; \
                 const r = w.get_frame_rect(); if (Math.abs(r.x - c[k][0]) < 4 && Math.abs(r.y - c[k][1]) < 4) n++; \
                 else w.move_resize_frame(false, ...c[k]); }} return n; }})()",
                place.to_string()
            ),
            "2",
            10.0,
        );
        checks.add(&format!("{tag}: windows placed on both monitors"), placed, "");
        let mut run: Vec<(String, Json)> = Vec::new();
        let mut check = |checks: &mut Checks, label: &str, what: &str, before: &str, after: &str| {
            if !before.is_empty() {
                guarded(before);
            }
            let (recs, faults) = probe_glass(what, 6.0);
            if !after.is_empty() {
                guarded(after);
            }
            let bad: Vec<String> = faults.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}: {}", v.join(", "))).collect();
            let probed = recs.len() > 0;
            let detail = if !bad.is_empty() { bad.join("; ") } else if probed { String::new() } else { "nothing probed".into() };
            checks.add(&format!("{tag}: {label}"), bad.is_empty() && probed, &detail);
            run.push((label.to_string(), recs));
        };

        let qs = "Main.panel.statusArea.quickSettings.menu";
        check(
            &mut checks,
            "Quick Settings",
            &format!("out.push(surf('quick settings', {qs}._boxPointer))"),
            &format!("{qs}.open(false)"),
            &format!("{qs}.close(false)"),
        );
        // a desktop menu on the second monitor, opened where a click would
        let bg = "Main.layoutManager._bgManagers[1].backgroundActor._backgroundMenu";
        check(
            &mut checks,
            "desktop menu on the second monitor",
            &format!("out.push(surf('desktop menu', {bg}._boxPointer))"),
            &format!("Main.layoutManager.setDummyCursorGeometry({}, {}, 0, 0); {bg}.open(false)", plus(sx, 300).to_string(), plus(sy, 300).to_string()),
            &format!("{bg}.close(false)"),
        );
        // the OSD on each monitor, held up: it hides itself after 1.5s
        check(
            &mut checks,
            "OSD on each monitor",
            "Main.osdWindowManager._osdWindows.forEach((o, i) => out.push(surf('osd ' + i, o)))",
            "Main.osdWindowManager.showAll(new imports.gi.Gio.ThemedIcon({name: 'audio-volume-medium-symbolic'}), \
             'Volume', 0.5, 1); for (const o of Main.osdWindowManager._osdWindows) if (o._hideTimeoutId) { \
             imports.gi.GLib.source_remove(o._hideTimeoutId); o._hideTimeoutId = 0; }",
            "Main.osdWindowManager.hideAll()",
        );
        // a critical banner: it stays until it is dismissed
        check(
            &mut checks,
            "notification banner",
            "out.push(surf('banner', Main.messageTray._bannerBin))",
            "import('resource:///org/gnome/shell/ui/messageTray.js').then(m => { \
             const src = new m.Source({title: 'Pulsar glass'}); Main.messageTray.add(src); \
             src.addNotification(new m.Notification({source: src, title: 'Glass', body: 'a banner', \
             urgency: m.Urgency.CRITICAL})); })",
            "Main.messageTray.getSources().forEach(s => s.destroy())",
        );
        check(&mut checks, "dash", "out.push(surf('dash', Main.overview.dash))", "Main.overview.show()", "Main.overview.hide()");
        wait_for("Main.overview.visible", "false", 5.0);
        let wins = format!(
            "global.get_window_actors().map(a => a.meta_window).filter(w => {apps}.includes(w.get_gtk_application_id?.()) \
             && !w.get_transient_for()).forEach(w => out.push(win(w)))"
        );
        check(&mut checks, "GTK4 windows", &wins, "", "");
        let popped = format!(
            "global.get_window_actors().map(a => a.meta_window).filter(w => w.get_transient_for() && \
             w.get_transient_for().get_gtk_application_id?.() === '{POPOVER_APP}')"
        );
        popover_action("popup");
        let opened = wait_for(&format!("{popped}.length > 0"), "true", 8.0);
        if opened {
            check(&mut checks, "GTK popover on the second monitor", &format!("{popped}.forEach(w => out.push(win(w)))"), "", "");
        } else {
            checks.add(&format!("{tag}: GTK popover on the second monitor"), false, "the fixture's popover never opened a window");
        }
        popover_action("popdown");
        wait_for(&format!("{popped}.length"), "0", 5.0);
        runs.push((
            tag,
            json::obj(vec![
                ("scales".into(), Json::Array(got.into_iter().map(json::float).collect())),
                ("monitors".into(), mons.clone()),
                ("probed".into(), json::obj(run)),
            ]),
        ));
    }
    runs.push(("game".into(), glass_game(&mut checks)?));
    // last: it changes the scale and leaves the system source's notifications
    // in its wake, neither of which the game checks expect
    runs.push(("stack".into(), glass_stack(&mut checks)?));
    kill_apps();
    stop_shell();
    checks.shell_log("glass");
    let report = json::obj(vec![
        ("gnome_shell".into(), Json::String(shell.clone())),
        ("runs".into(), json::obj(runs)),
        ("checks".into(), checks.json()),
        ("ok".into(), Json::Bool(checks.ok())),
    ]);
    write_report("glass-report.json", &json::dump(&report, 1))?;
    checks.print();
    println!("GLASS {} on {shell}", if checks.ok() { "PASS" } else { "FAIL" });
    Ok(if checks.ok() { 0 } else { 1 })
}

fn finish(name: &str, title: &str, shell: &str, checks: &mut Checks, probed: Option<Json>) -> R<i32> {
    kill_apps();
    stop_shell();
    checks.shell_log(name);
    let mut report = vec![("gnome_shell".to_string(), Json::String(shell.to_string())), ("checks".to_string(), checks.json())];
    if let Some(p) = probed {
        report.push(("probed".into(), p));
    }
    report.push(("ok".into(), Json::Bool(checks.ok())));
    write_report(&format!("{name}-report.json"), &json::dump(&json::obj(report), 1))?;
    checks.print();
    println!("{title} {} on {shell}", if checks.ok() { "PASS" } else { "FAIL" });
    Ok(if checks.ok() { 0 } else { 1 })
}

/// Glass on the switchers' second surfaces, which come and go while the
/// popup stays: Alt+Tab's window thumbnails (an app with two windows) and
/// the "not responding" dialog, a Dialog of its own that is not a
/// ModalDialog. Each is probed like glass's surfaces and screenshotted; the
/// thumbnails' glass must also go when the list does. Writes
/// switchers-report.json; exit 1 on any failure.
pub fn switchers() -> R<i32> {
    glass_switches(&["glass", "lighting", "power-on"])?;
    start_shell(&[])?;
    pt(&["set", "pulsar", "--no-restart"], true)?;
    kill_apps();
    let shell = gnome_shell_version()?;
    let mut checks = Checks::default();
    let mut probed: Vec<(String, Json)> = Vec::new();
    for _ in 0..2 {
        start_app(&["ptyxis", "--new-window"])?;
        sleep(2.0);
    }
    let two = wait_for("global.get_window_actors().filter(a => a.meta_window.get_wm_class() === 'org.gnome.Ptyxis').length", "2", 30.0);
    checks.add("two windows of one app (Ptyxis)", two, "");
    eval_js(
        "Promise.all([import('resource:///org/gnome/shell/ui/altTab.js'), \
         import('resource:///org/gnome/shell/ui/closeDialog.js')])\
         .then(([a, c]) => { globalThis._gateAltTab = a; globalThis._gateClose = c; }); 1",
    );
    let loaded = wait_for("!!globalThis._gateAltTab && !!globalThis._gateClose", "true", 10.0);
    checks.add("the Shell's switcher modules loaded", loaded, "");

    let mut check = |checks: &mut Checks, label: &str, what: &str, before: &str| {
        guarded(before);
        let (recs, faults) = probe_glass(what, 6.0);
        probed.push((label.to_string(), recs));
        for (name, fl) in faults {
            checks.add(&format!("{label}: {name}"), fl.is_empty(), &fl.join("; "));
        }
    };

    // Alt+Tab, Ptyxis selected with its first window: the thumbnails open
    // (no key is held here, and a popup shown without one finishes itself
    // after a moment: as if Alt were still down)
    check(
        &mut checks,
        "Alt+Tab",
        "{ const p = globalThis._gateSwitch; out.push(surf('apps list', p)); \
         out.push(surf('window thumbnails', p, p._thumbnails, p._thumbnails)); }",
        "const p = globalThis._gateSwitch = new globalThis._gateAltTab.AppSwitcherPopup(); \
         p._resetNoModsTimeout = () => {}; \
         p.show(false, 'switch-applications', 0); \
         p._select(p._items.findIndex(i => i.app?.get_id() === 'org.gnome.Ptyxis.desktop'), 0)",
    );
    screenshot("switchers-alt-tab");
    // back to the app alone: the list fades and is destroyed, its glass with it
    let glass_of = format!("const g = Main.extensionManager.lookup('{EXT}')?.stateObj?._glass; ");
    let had = eval_js(&format!("(() => {{ {glass_of}return g._surfaces.has(globalThis._gateSwitch._thumbnails); }})()")).1 == "true";
    eval_js(
        "globalThis._gateThumbs = globalThis._gateSwitch._thumbnails; \
         globalThis._gateSwitch._select(globalThis._gateSwitch._selectedIndex, null, true); 1",
    );
    let gone = wait_for(
        &format!("(() => {{ {glass_of}return !!globalThis._gateThumbs && !g._surfaces.has(globalThis._gateThumbs); }})()"),
        "true",
        5.0,
    );
    checks.add("Alt+Tab: the thumbnails' glass goes when the list does", had && gone, if had { "" } else { "there was no glass to go" });
    eval_js("globalThis._gateSwitch.destroy(); 1");

    // "not responding" over the first Ptyxis window
    check(
        &mut checks,
        "not responding",
        "{ const d = globalThis._gateCloseDialog._dialog; \
         out.push(surf('dialog', d, null, d?._dialog)); }",
        "const w = global.get_window_actors().filter(a => a.meta_window.get_wm_class() === 'org.gnome.Ptyxis').at(-1).meta_window; \
         (globalThis._gateCloseDialog = new globalThis._gateClose.CloseDialog(w)).show()",
    );
    screenshot("switchers-not-responding");
    eval_js("globalThis._gateCloseDialog.hide(); 1");

    // (the report lists its checks before what was probed)
    kill_apps();
    stop_shell();
    checks.shell_log("switchers");
    let report = json::obj(vec![
        ("gnome_shell".into(), Json::String(shell.clone())),
        ("checks".into(), checks.json()),
        ("probed".into(), json::obj(probed)),
        ("ok".into(), Json::Bool(checks.ok())),
    ]);
    write_report("switchers-report.json", &json::dump(&report, 1))?;
    checks.print();
    println!("SWITCHERS {} on {shell}", if checks.ok() { "PASS" } else { "FAIL" });
    Ok(if checks.ok() { 0 } else { 1 })
}

/// Glass never comes first under the pointer. Not being reactive keeps
/// clicks off it, but the Shell also asks for the topmost actor at any
/// reactivity (Clutter.PickMode.ALL) and walks up from it: a drag's drop
/// target (the dash, which takes an icon to reorder the favorites or a new
/// one from the app grid), Alt+Tab's hovered item, the panel button under
/// the pointer while a panel menu is open. With glass, light, power-on and
/// the focus brackets in place, each of those points must still reach its
/// own actor. Writes glass-picks-report.json; exit 1 on failure.
pub fn glass_picks() -> R<i32> {
    glass_switches(&["glass", "lighting", "power-on", "focus-brackets"])?;
    dconf("/org/gnome/shell/favorite-apps", "['org.gnome.Ptyxis.desktop', 'org.gnome.TextEditor.desktop', 'org.gnome.Nautilus.desktop']")?;
    start_shell(&[])?;
    pt(&["set", "pulsar", "--no-restart"], true)?;
    kill_apps();
    let shell = gnome_shell_version()?;
    let mut checks = Checks::default();
    // a list the Shell gave, or why it gave none
    let or = |a: &Json, why: &str| if a.len() > 0 { a.to_string() } else { why.to_string() };
    // a banner up (Pulsar's theme notice, the Shell's own "unsafe mode" and
    // "Screen Lock disabled") puts the whole-screen message tray over
    // everything, glass or none, as it does in stock GNOME. The Shell times
    // a banner out only for a user who was active within a second of its
    // showing (messageTray.js, _userActiveWhileNotificationShown), and a
    // headless Shell has no such user: one shown later than that stays up
    // for good. So dismiss them, as screenshot() does, until none is up.
    let quiet = wait_for("(Main.messageTray.getSources().forEach(s => s.destroy()), !Main.messageTray.visible)", "true", 30.0);
    checks.add("no notification banner is up", quiet, "");
    // what the Shell's drag does: the topmost actor at the point, any
    // reactivity; null when nothing is there
    eval_js(
        "globalThis._gatePick = (x, y) => global.stage.get_actor_at_pos(imports.gi.Clutter.PickMode.ALL, x, y); \
         globalThis._gateMid = a => { const [x, y] = a.get_transformed_position(); \
         const [w, h] = a.get_transformed_size(); return [x + w / 2, y + h / 2]; }; \
         globalThis._gateGlassOver = a => { const p = a.get_parent(); const k = p?.get_children() ?? []; \
         return k.slice(k.indexOf(a) + 1).some(c => c.constructor.name === 'PulsarGlassMirror'); }; 1",
    );

    // the dash, in the overview
    eval_js("Main.overview.show(); 1");
    let up = wait_for("Main.overview.visible && !Main.overview.animationInProgress", "true", 10.0);
    checks.add("the overview came up", up, "");
    sleep(2.5);
    let over = wait_for("_gateGlassOver(Main.overview.dash)", "true", 10.0);
    checks.add("the dash has its glass over it", over, "");
    let (hits, why) = ej(
        "(() => { const dash = Main.overview.dash; \
         const icons = dash._box.get_children().filter(a => a.child?._delegate?.app); \
         return JSON.stringify(icons.map(a => { let t = _gatePick(..._gateMid(a)); const picked = t; \
         while (t && !t._delegate?.handleDragOver) t = t.get_parent(); \
         return [a.child._delegate.app.get_id(), !!t && dash.contains(t), picked?.constructor.name ?? null]; })); })()",
    );
    checks.add("the dash shows the three favorites", hits.len() == 3, &or(&hits, &why));
    for h in hits.as_array().map(Vec::as_slice).unwrap_or_default() {
        checks.add(
            &format!("a drag over {} in the dash reaches the dash", h.at(0).show()),
            h.at(1).as_bool() == Some(true),
            &format!("topmost actor there: {}", h.at(2).show()),
        );
    }

    // the focus brackets, drawn over everything while they show: placed over
    // the first dash icon, then picked once laid out, at that icon's middle
    let brackets = format!("Main.extensionManager.lookup('{EXT}')?.stateObj?._glass?._brackets?._area");
    let (placed, why) = ej(&format!(
        "(() => {{ const b = {brackets}; if (!b) return JSON.stringify(null); \
         const icon = Main.overview.dash._box.get_children()[0]; \
         const [x, y] = icon.get_transformed_position(); const [w, h] = icon.get_transformed_size(); \
         Main.layoutManager.uiGroup.set_child_above_sibling(b, null); \
         b.remove_all_transitions(); b.set({{x, y, width: w, height: h, opacity: 255}}); b.show(); \
         return JSON.stringify(b.constructor.name); }})()"
    ));
    let no_brackets = |why: &str| if why.is_empty() { "no brackets".to_string() } else { why.to_string() };
    checks.add("the focus brackets are there to place", placed.is_string(), &if placed.is_string() { placed.show() } else { no_brackets(&why) });
    let laid = wait_for(
        &format!(
            "(() => {{ const b = {brackets}; const icon = Main.overview.dash._box.get_children()[0]; \
             const [bx, by] = b.get_transformed_position(); const [ix, iy] = icon.get_transformed_position(); \
             return b.is_mapped() && b.has_allocation() && Math.abs(bx - ix) < 1 && Math.abs(by - iy) < 1; }})()"
        ),
        "true",
        5.0,
    );
    checks.add("the focus brackets lie over the dash icon", laid, "");
    let (got, why) = ej(&format!(
        "(() => {{ const b = {brackets}; const icon = Main.overview.dash._box.get_children()[0]; \
         const t = _gatePick(..._gateMid(icon)); const r = [icon.contains(t), t?.constructor.name ?? null]; \
         b.hide(); return JSON.stringify(r); }})()"
    ));
    checks.add(
        "the focus brackets over a dash icon leave the icon under the pointer",
        got.at(0).as_bool() == Some(true),
        &if got.is_array() { format!("topmost actor there: {}", got.at(1).show()) } else { no_brackets(&why) },
    );

    // focus that comes back while the brackets fade out keeps them: the
    // fade's end used to hide them anyway, over the control still focused
    let fb = format!("Main.extensionManager.lookup('{EXT}')?.stateObj?._glass?._brackets");
    // with animations on: off, the fade ends at once and there is no race
    let anim = "/org/gnome/desktop/interface/enable-animations";
    let was = sh(&["dconf", "read", anim], false)?.stdout.trim().to_string();
    dconf(anim, "true")?;
    // the Shell also inhibits them when it draws in software, as here: lifted
    // for this check, by as many as it took, and put back after
    eval_js(
        "(() => { const s = imports.gi.St.Settings.get(); let n = 0; \
         while (!s.enable_animations && n < 4) { s.uninhibit_animations(); n++; } \
         globalThis._gateLifted = n; return s.enable_animations; })()",
    );
    let animated = wait_for("imports.gi.St.Settings.get().enable_animations", "true", 5.0);
    eval_js(&format!(
        "(() => {{ const fb = {fb}; if (!fb) return 0; fb._wanted = () => true; \
         global.stage.set_key_focus(Main.overview.dash._box.get_children()[0]); fb._update(); return 1; }})()"
    ));
    sleep(0.6);
    eval_js(&format!("(() => {{ const fb = {fb}; if (!fb) return 0; fb._hide(); fb._update(); return 1; }})()"));
    sleep(0.6);
    let (got, why) = ej(&format!(
        "(() => {{ const fb = {fb}; if (!fb) return JSON.stringify(null); \
         const r = [fb._area.visible, fb._area.opacity]; delete fb._wanted; \
         global.stage.set_key_focus(null); fb._area.remove_all_transitions(); fb._area.hide(); \
         return JSON.stringify(r); }})()"
    ));
    eval_js(
        "(() => { const s = imports.gi.St.Settings.get(); \
         for (let i = 0; i < (globalThis._gateLifted ?? 0); i++) s.inhibit_animations(); return 1; })()",
    );
    if was.is_empty() {
        let _ = sh(&["dconf", "reset", anim], false);
    } else {
        dconf(anim, &was)?;
    }
    let kept = got.at(0).as_bool() == Some(true) && got.at(1).as_f64() == Some(255.0) && got.len() == 2;
    checks.add(
        "focus back inside the brackets' fade-out keeps them shown",
        animated && kept,
        &if got.is_array() { format!("animations on: {animated}; visible, opacity: {got}") } else { no_brackets(&why) },
    );
    eval_js("Main.overview.hide(); 1");
    wait_for("!Main.overview.visible", "true", 10.0);
    sleep(1.0);

    // the panel's buttons, under the lit hairline over its last rows
    let (got, why) = ej(
        "(() => { const m = Main.panel.statusArea.dateMenu; const [x, y] = m.get_transformed_position(); \
         const [w, h] = m.get_transformed_size(); const t = _gatePick(x + w / 2, y + h - 1); \
         return JSON.stringify([m.contains(t), t?.constructor.name ?? null]); })()",
    );
    checks.add(
        "the clock's last row is the clock, under the panel's hairline",
        got.at(0).as_bool() == Some(true),
        &format!("topmost actor there: {}", if got.is_array() { got.at(1).show() } else { why.clone() }),
    );

    // Alt+Tab's items, which follow the pointer only when it is over them
    start_app(&["ptyxis", "--new-window"])?;
    let up = wait_for("global.get_window_actors().some(a => a.meta_window.get_wm_class() === 'org.gnome.Ptyxis')", "true", 30.0);
    checks.add("a Ptyxis window came up", up, "");
    eval_js(
        "import('resource:///org/gnome/shell/ui/altTab.js').then(a => { \
         const p = globalThis._gateSwitch = new a.AppSwitcherPopup(); p._resetNoModsTimeout = () => {}; \
         p.show(false, 'switch-applications', 0); }); 1",
    );
    let up = wait_for("!!globalThis._gateSwitch?._switcherList?.get_stage()", "true", 10.0);
    checks.add("Alt+Tab came up", up, "");
    sleep(2.0);
    let list = "globalThis._gateSwitch._switcherList";
    let has = wait_for(&format!("Main.extensionManager.lookup('{EXT}').stateObj._glass._surfaces.has(globalThis._gateSwitch)"), "true", 5.0);
    checks.add("Alt+Tab's list has its glass", has, "");
    let (got, why) = ej(&format!(
        "(() => JSON.stringify({list}._items.map(i => {{ const t = _gatePick(..._gateMid(i)); \
         return [i.contains(t), t?.constructor.name ?? null]; }})))()"
    ));
    checks.add("Alt+Tab shows an item", got.len() >= 1, &or(&got, &why));
    for (n, item) in got.as_array().map(Vec::as_slice).unwrap_or_default().iter().enumerate() {
        checks.add(
            &format!("Alt+Tab item {n} is under the pointer over it"),
            item.at(0).as_bool() == Some(true),
            &format!("topmost actor there: {}", item.at(1).show()),
        );
    }
    eval_js("globalThis._gateSwitch.destroy(); 1");

    finish("glass-picks", "GLASS-PICKS", &shell, &mut checks, None)
}

/// Mean R and G over the middle third of rect, away from text and edges;
/// fx, the part of its width (default the middle third).
fn mean(png: &Path, rect: &Json, fx: (f64, f64)) -> R<(f64, f64)> {
    let (px, stride, n, ..) = pixels(png)?;
    let v = |i: usize| rect.at(i).as_f64().unwrap_or(0.0) as i64;
    let (x, y, rw, rh) = (v(0), v(1), v(2), v(3));
    let (mut r, mut g, mut c) = (0u64, 0u64, 0u64);
    for yy in range(y + rh.div_euclid(3), y + (2 * rh).div_euclid(3), 6) {
        for xx in range(x + (rw as f64 * fx.0) as i64, x + (rw as f64 * fx.1) as i64, 6) {
            let o = yy as usize * stride + xx as usize * n;
            r += px.get(o).copied().unwrap_or(0) as u64;
            g += px.get(o + 1).copied().unwrap_or(0) as u64;
            c += 1;
        }
    }
    if c == 0 {
        return Err(format!("{}: no pixels to average in the rectangle {rect}", png.display()));
    }
    Ok((round_to(r as f64 / c as f64, 1), round_to(g as f64 / c as f64, 1)))
}

fn pair(p: (f64, f64)) -> String {
    format!("({:?}, {:?})", p.0, p.1)
}

/// A window's glass in the overview frosts what is beneath its preview, not
/// what was beneath the window on the desktop. The wallpaper is red at the
/// sides and green in a middle band; the window sits on the red, its
/// preview lands on the green. Read through the window's glass, the window
/// on the desktop must come out redder than its preview (else the check can
/// tell nothing) and the preview greener.
///
/// One reading is judged against the other, never red against green in one
/// reading: a glass window is 80% of the terminal's own ground (since
/// 2026-11-09), which has more green than red in it to begin with. On
/// GNOME Shell 51.1 (2026-12-04) an opaque terminal read R,G = (11, 14)
/// wherever it was; with glass it read (17, 18) over the red and (11, 19)
/// over the green. With the terminal's ground taken away (profile opacity
/// 0) the glass alone read (43, 32) over the red and (16, 40) over the
/// green: it carries the wallpaper, and the 80% ground hides most of it.
/// The first version asked for red above green by 8 on the desktop and
/// failed on that ground with the glass working.
/// Writes overview-glass-report.json; exit 1 on failure.
pub fn overview_glass() -> R<i32> {
    const THIRD: (f64, f64) = (1.0 / 3.0, 2.0 / 3.0);
    // how much further toward green (G minus R) one reading is than
    // another; the glass moved it by 7, an opaque window by 0
    const MOVED: f64 = 4.0;
    let greener = |a: (f64, f64), than: (f64, f64)| (a.1 - a.0) - (than.1 - than.0);
    glass_switches(&["glass", "window-glass"])?;
    start_shell(&[])?;
    pt(&["set", "pulsar", "--no-restart"], true)?;
    let (w, h) = size();
    let wall = PathBuf::from(std::env::var("HOME").map_err(|_| "HOME is not set".to_string())?).join("split.png");
    let band_w = (w as f64 * 0.4) as i32;
    let pb = Pixbuf::new(Colorspace::Rgb, false, 8, w as i32, h as i32).ok_or("no pixbuf")?;
    pb.fill(0xff0000ff);
    let band = Pixbuf::new(Colorspace::Rgb, false, 8, band_w, h as i32).ok_or("no pixbuf")?;
    band.fill(0x00ff00ff);
    band.copy_area(0, 0, band_w, h as i32, &pb, (w as f64 * 0.3) as i32, 0);
    pb.savev(&wall, "png", &[]).map_err(|e| format!("{}: {e}", wall.display()))?;
    for k in ["picture-uri", "picture-uri-dark"] {
        dconf(&format!("/org/gnome/desktop/background/{k}"), &format!("'file://{}'", wall.display()))?;
    }
    kill_apps();
    start_app(&["ptyxis", "--new-window"])?;
    let shell = gnome_shell_version()?;
    let mut checks = Checks::default();
    let find = "global.get_window_actors().find(a => a.meta_window.get_wm_class() === 'org.gnome.Ptyxis')";
    let up = wait_for(&format!("!!{find}"), "true", 30.0);
    checks.add("a Ptyxis window came up", up, "");
    let (wf, hf) = (w as f64, h as f64);
    // on the red, well clear of the green band
    eval_js(&format!("{find}.meta_window.move_resize_frame(false, 40, 120, {}, {}); 1", (wf * 0.24) as i64, (hf * 0.45) as i64));
    sleep(2.5);

    let rect = ej(&format!("(() => {{ const r = {find}.meta_window.get_frame_rect(); return JSON.stringify([r.x, r.y, r.width, r.height]); }})()")).0;
    if !matches!(rect, Json::Array(_)) {
        return Err(format!("the window's frame rectangle could not be read: {}", rect));
    }
    let desk = mean(&screenshot("overview-glass-desktop"), &rect, THIRD)?;
    eval_js("Main.overview.show(); 1");
    wait_for("Main.overview.visible && !Main.overview.animationInProgress", "true", 10.0);
    sleep(2.5);
    // The big preview's place on the screen: the largest clone (the
    // workspace thumbnail's is tiny).
    let preview = || {
        ej(&format!(
            "(() => {{ const src = {find}; let hit = null; \
             const walk = a => {{ if (a instanceof imports.gi.Clutter.Clone && a.source === src && \
             (!hit || a.get_transformed_size()[0] > hit.get_transformed_size()[0])) hit = a; \
             a.get_children().forEach(walk); }}; walk(Main.layoutManager.overviewGroup); \
             if (!hit) return JSON.stringify(null); const [x, y] = hit.get_transformed_position(); \
             const [w, h] = hit.get_transformed_size(); return JSON.stringify([x, y, w, h]); }})()"
        ))
    };
    let overview = |show: bool| {
        eval_js(&format!("Main.overview.{}(); 1", if show { "show" } else { "hide" }));
        wait_for(if show { "Main.overview.visible && !Main.overview.animationInProgress" } else { "!Main.overview.visible" }, "true", 10.0);
        sleep(if show { 2.5 } else { 1.5 });
    };
    // a list the Shell gave, or why it gave none
    let or = |a: &Json, why: &str| if a.len() > 0 { a.to_string() } else { why.to_string() };

    let (prev, why) = preview();
    checks.add("the window has a preview in the overview", prev.is_array(), &or(&prev, &why));
    if prev.is_array() {
        let ov = mean(&screenshot("overview-glass-overview"), &prev, THIRD)?;
        let centre = prev.at(0).as_f64().unwrap_or(f64::NAN) + prev.at(2).as_f64().unwrap_or(f64::NAN) / 2.0;
        checks.add("the preview sits over the green band", wf * 0.3 < centre && centre < wf * 0.7, &format!("preview {}", prev.to_string()));
        checks.add(
            "on the desktop the window's glass shows the red behind it",
            desk.0 >= ov.0 + MOVED,
            &format!("R,G = {} on the red, {} on the green", pair(desk), pair(ov)),
        );
        checks.add(
            "in the overview the preview's glass shows what is beneath the preview, not the red it left",
            greener(ov, desk) >= MOVED,
            &format!("R,G = {}, on the desktop {}", pair(ov), pair(desk)),
        );
    }
    overview(false);
    // A window shrunk to under half its size: its preview's glass is blurred
    // afresh, not the big window's old blur squeezed into it (it was taken
    // for the workspace thumbnail, by its size against the big preview's).
    // Big, its preview runs out over the red sides; small, it sits wholly on
    // the green, so a squeezed old blur shows red at the preview's sides.
    eval_js(&format!("{find}.meta_window.move_resize_frame(false, 40, 80, {}, {}); 1", (wf * 0.8) as i64, (hf * 0.8) as i64));
    sleep(2.0);
    overview(true);
    let big = preview().0;
    overview(false);
    eval_js(&format!("{find}.meta_window.move_resize_frame(false, 40, 120, {}, {}); 1", (wf * 0.2) as i64, (hf * 0.25) as i64));
    sleep(2.0);
    overview(true);
    let (small, why) = preview();
    if big.is_array() && small.is_array() {
        let shot = screenshot("overview-glass-shrunk");
        let sides = [mean(&shot, &small, (0.08, 0.2))?, mean(&shot, &small, (0.8, 0.92))?];
        let (bw, sw) = (big.at(2).as_f64().unwrap_or(f64::NAN), small.at(2).as_f64().unwrap_or(f64::NAN));
        checks.add("the preview is under half the size it had", sw < bw / 2.0, &format!("{bw:.0} then {sw:.0}"));
        checks.add(
            "a shrunk window's preview is frosted afresh, green out to its sides",
            sides.iter().all(|s| greener(*s, desk) >= MOVED),
            &format!("R,G at its sides = [{}, {}], on the desktop {}", pair(sides[0]), pair(sides[1]), pair(desk)),
        );
    } else {
        checks.add("the shrunk window has a preview in the overview", false, &or(&small, &why));
    }
    overview(false);
    finish("overview-glass", "OVERVIEW-GLASS", &shell, &mut checks, None)
}
