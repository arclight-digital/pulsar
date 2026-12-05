//! The walk-throughs and the pictures: firstlogin, restart, picker, desktops
//! and sheets print what happened and leave screenshots for a person to
//! judge; folders is the one here that passes or fails.
//!
//! (Port of the functions of those names in tests/theme-gate/scenario.py;
//! rust/PORTING.md.)

use super::*;

const FOLDER_OPEN: &str = include_str!("js/folder_open.js");
const FOLDER_ACTORS: &str = include_str!("js/folder_actors.js");
const QS_FULL: &str = include_str!("js/qs_full.js");
const SHEETS_APP: &str = "digital.arclight.GateSheets";
const WINDOW_TITLES: &str = "global.get_window_actors().map(a => a.meta_window.get_title()).join(' | ')";

fn env(k: &str) -> R<String> {
    std::env::var(k).map_err(|_| format!("{k} is not set"))
}

fn read(p: &Path) -> R<String> {
    fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// One app folder opened again and again, glass on: as many actors in it
/// each time (glass.js once wrapped its own glass in more glass on every
/// open), and the extension turned off after (what the lock screen's
/// teardown does) with no JS error and the Shell still answering.
pub fn folders() -> R<i32> {
    glass_switches(&["glass", "window-glass", "lighting"])?;
    dconf("/org/gnome/desktop/interface/enable-animations", "false")?;
    start_shell(&[])?;
    let mut counts: Vec<Json> = Vec::new();
    for _ in 0..3 {
        eval_js(FOLDER_OPEN);
        sleep(1.5);
        let (n, why) = ej(FOLDER_ACTORS);
        counts.push(if n == Json::Null { Json::String(why) } else { n });
        eval_js("Main.overview.hide(); 1");
        sleep(1.5);
    }
    dconf("/org/gnome/shell/enabled-extensions", "['gamescale@arclight.digital', 'gate-harness@local']")?;
    sleep(2.0);
    let alive = eval_js("1").0;
    let problems = shell_log_problems("folders");
    stop_shell();
    let distinct: BTreeSet<String> = counts.iter().map(J::show).collect();
    let ok = (counts[0].is_i64() || counts[0].is_u64() || counts[0].is_boolean()) && distinct.len() == 1 && alive && problems.is_empty();
    println!(
        "actors in the folder, open after open: {}; Shell answering after the extension went off: {}",
        Json::Array(counts).to_string(),
        py_bool(alive)
    );
    for ln in problems.iter().take(10) {
        println!("  shell log: {ln}");
    }
    println!("{}", if ok { "FOLDERS PASS" } else { "FOLDERS FAIL" });
    Ok(if ok { 0 } else { 1 })
}

pub fn firstlogin() -> R<i32> {
    let home = PathBuf::from(env("HOME")?);
    let stamp = || read(&home.join(".local/state/pulsar-theme/init.json")).map(|s| s.replace('\n', " "));
    println!("== 1. fresh account: pulsar-theme-init.service's ExecStart, before the Shell");
    println!("{}", pt(&["init"], true)?.stdout.trim());
    println!("   stamp: {}", stamp()?);
    start_shell(&[])?;
    println!("   extension state: {}", eval_js(&format!("Main.extensionManager.lookup('{EXT}')?.state")).1);
    launch_apps()?;
    screenshot("firstlogin-1-fresh-desktop");
    quick_settings("firstlogin-1-fresh-quicksettings", false)?;
    println!("== 2. pulsar theme revert -> stock GNOME");
    println!("{}", pt(&["revert"], true)?.stdout.trim());
    stop_shell();
    start_shell(&[])?;
    launch_apps()?;
    screenshot("firstlogin-2-after-revert-desktop");
    quick_settings("firstlogin-2-after-revert-quicksettings", false)?;
    println!("   next login's init: {}", pt(&["init"], true)?.stdout.trim());
    stop_shell();
    println!("== 3. an existing account with its own gtk.css and accent");
    for e in fs::read_dir(&home).map_err(|e| format!("{}: {e}", home.display()))?.flatten() {
        let p = e.path();
        let r = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
        r.map_err(|e| format!("{}: {e}", p.display()))?;
    }
    sh(&["dconf", "reset", "-f", "/"], true)?;
    let css = home.join(".config/gtk-4.0/gtk.css");
    fs::create_dir_all(home.join(".config/gtk-4.0")).map_err(|e| e.to_string())?;
    fs::write(&css, "/* mine */\n:root { --window-bg-color: #202020; }\n").map_err(|e| format!("{}: {e}", css.display()))?;
    dconf("/org/gnome/desktop/interface/accent-color", "'red'")?;
    println!("{}", pt(&["init"], true)?.stdout.trim());
    println!("   stamp: {}", stamp()?);
    println!("   gtk.css untouched: {}", py_bool(read(&css)?.starts_with("/* mine */")));
    start_shell(&[])?;
    launch_apps()?;
    screenshot("firstlogin-3-customised-desktop");
    stop_shell();
    Ok(0)
}

// --------------------------------------------------------------- restart --

fn pids(pattern: &str) -> R<Vec<String>> {
    Ok(sh(&["pgrep", "-f", pattern], false)?.stdout.split_whitespace().map(str::to_string).collect())
}

fn te_pids() -> R<Vec<String>> {
    pids("gnome-text-editor")
}

fn notes_pids() -> R<Vec<String>> {
    pids("theme-gate/gate-notes")
}

fn sample() -> String {
    format!("{GATE}/sample.py")
}

pub fn restart() -> R<i32> {
    let apps = PathBuf::from(env("XDG_DATA_HOME")?).join("applications");
    fs::create_dir_all(&apps).map_err(|e| format!("{}: {e}", apps.display()))?;
    fs::write(
        apps.join("digital.arclight.GateNotes.desktop"),
        "[Desktop Entry]\nType=Application\nName=Notes (fixture)\nExec=/usr/libexec/theme-gate/gate-notes\n",
    )
    .map_err(|e| e.to_string())?;
    start_shell(&[])?;
    pt(&["set", "pulsar", "--no-restart"], true)?;
    start_app(&["gnome-text-editor", &sample()])?;
    start_app(&["/usr/libexec/theme-gate/gate-notes"])?;
    start_app(&["ptyxis", "--new-window"])?;
    sleep(5.0);
    println!("== restart-apps sees:\n{}", pt(&["restart-apps"], true)?.stdout.trim_end());
    let (te0, n0) = (te_pids()?, notes_pids()?);
    println!("== set gruvbox --restart (nothing unsaved)\n{}", pt(&["set", "gruvbox", "--restart"], true)?.stdout.trim_end());
    let (mut waited, mut wins) = (0, String::new());
    for i in 0..12 {
        sleep(1.0);
        waited = i + 1;
        wins = eval_js(WINDOW_TITLES).1;
        if wins.contains("Text Editor") {
            break;
        }
    }
    println!("   Text Editor window after {waited}s: {}", py_bool(wins.contains("Text Editor")));
    let (te1, n1) = (te_pids()?, notes_pids()?);
    let moved = |a: &Vec<String>, b: &Vec<String>| if !b.is_empty() && a != b { "RESTARTED" } else { "NOT restarted" };
    println!("   Text Editor pid {} -> {}: {}", te0.join(", "), te1.join(", "), moved(&te0, &te1));
    println!("   Notes       pid {} -> {}: {}", n0.join(", "), n1.join(", "), moved(&n0, &n1));
    println!("   windows: {}", eval_js(WINDOW_TITLES).1);
    screenshot("restart-1-clean-restarted");
    // now Notes holds unsaved text
    let _ = std::io::stdout().flush();
    let _ = Command::new("pkill").args(["-f", "theme-gate/gate-notes"]).status();
    sleep(1.0);
    start_app(&["/usr/libexec/theme-gate/gate-notes", "--dirty"])?;
    sleep(3.0);
    let n0 = notes_pids()?;
    println!("== set tokyo-night --restart (Notes has unsaved text)\n{}", pt(&["set", "tokyo-night", "--restart"], true)?.stdout.trim_end());
    sleep(1.0);
    let n1 = notes_pids()?;
    println!(
        "   Notes pid {} -> {}: {}",
        n0.join(", "),
        n1.join(", "),
        if n1 == n0 { "KEPT OPEN -- its own Save Changes? dialog is up" } else { "EXITED" }
    );
    println!("   windows: {}", eval_js(WINDOW_TITLES).1);
    eval_js(
        "global.get_window_actors().map(a => a.meta_window).filter(w => w.get_title() === 'Notes')\
         .forEach(w => w.activate(global.get_current_time())); 1",
    );
    sleep(1.0);
    screenshot("restart-2-unsaved-dialog");
    println!("== no TTY: never prompts\n{}", pt(&["set", "nord"], true)?.stdout.trim_end());
    println!("== don't ask again\n{}", pt(&["config", "restart-prompt", "off"], true)?.stdout.trim_end());
    stop_shell();
    Ok(0)
}

pub fn picker() -> R<i32> {
    let (w, h) = size();
    let picker = format!("{PT}-picker");
    start_shell(&[])?;
    pt(&["set", "pulsar", "--no-restart"], true)?;
    start_app(&["gnome-text-editor", &sample()])?;
    sleep(3.0);
    start_app(&[&picker])?;
    sleep(5.0);
    let place = format!(
        "for (const a of global.get_window_actors()) {{ const w=a.meta_window; if (w.get_title() !== 'Themes') continue; \
         w.move_resize_frame(false, {}, {}, 1600, 1200); w.activate(global.get_current_time()); }} 1",
        w.div_euclid(2) - 800,
        h.div_euclid(2) - 600
    );
    eval_js(&place);
    sleep(1.5);
    screenshot("picker");
    let _ = Command::new("pkill").args(["-f", "pulsar-theme-picker"]).status();
    sleep(1.0);
    let child = popen(&[&picker], true, &[("PULSAR_PICKER_AUTOPICK", "tokyo-night")], None)?;
    procs().push(Proc { child, shell: false });
    sleep(3.0);
    eval_js(&place);
    sleep(4.0);
    screenshot("picker-restart-dialog");
    stop_shell();
    Ok(0)
}

// -------------------------------------------------------------- desktops --

fn dict<'a>(v: &'a glib::Variant, key: &str) -> Option<glib::Variant> {
    (0..v.n_children()).map(|i| v.child_value(i)).find(|e| e.child_value(0).str() == Some(key)).and_then(|e| e.child_value(1).as_variant())
}

/// Every virtual monitor's scale, through Mutter's DisplayConfig: the
/// nearest one each one's current mode supports. The first is primary; the
/// others stand in a row to its right, along the top edge.
pub fn set_scale(scale: f64) -> R<Vec<f64>> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).map_err(|e| e.to_string())?;
    let call = |method: &str, args: Option<&glib::Variant>| {
        bus.call_sync(
            Some("org.gnome.Mutter.DisplayConfig"),
            "/org/gnome/Mutter/DisplayConfig",
            "org.gnome.Mutter.DisplayConfig",
            method,
            args,
            None,
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
        )
        .map_err(|e| e.to_string())
    };
    let state = call("GetCurrentState", None)?;
    let serial: u32 = state.child_value(0).get().ok_or("GetCurrentState: no serial")?;
    let monitors = state.child_value(1);
    // 1: logical (framebuffer scaling), where positions are in logical pixels
    let logical_layout = dict(&state.child_value(3), "layout-mode").and_then(|v| v.get::<u32>()).unwrap_or(1) == 1;
    let (mut config, mut x, mut got) = (Vec::new(), 0i64, Vec::new());
    for i in 0..monitors.n_children() {
        let mon = monitors.child_value(i);
        let connector = mon.child_value(0).child_value(0).str().unwrap_or_default().to_string();
        let modes = mon.child_value(1);
        let mode = (0..modes.n_children())
            .map(|m| modes.child_value(m))
            .find(|m| dict(&m.child_value(6), "is-current").and_then(|v| v.get::<bool>()).unwrap_or(false))
            .ok_or_else(|| format!("the monitor {connector} has no current mode"))?;
        let id = mode.child_value(0).str().unwrap_or_default().to_string();
        let width: i32 = mode.child_value(1).get().unwrap_or(0);
        let supported: Vec<f64> = mode.child_value(5).get().unwrap_or_default();
        // min(): the first of the nearest
        let mut sc = *supported.first().ok_or_else(|| format!("the monitor {connector}'s mode lists no scale it supports"))?;
        for s in &supported {
            if (s - scale).abs() < (sc - scale).abs() {
                sc = *s;
            }
        }
        config.push(format!("({x}, 0, {sc:?}, 0, {}, [('{connector}', '{id}', {{}})])", i == 0));
        x += if logical_layout { py_round(width as f64 / sc) } else { width as i64 };
        got.push(sc);
    }
    let text = format!("({serial}, 1, [{}], {{}})", config.join(", "));
    let ty = glib::VariantTy::new("(uua(iiduba(ssa{sv}))a{sv})").map_err(|e| e.to_string())?;
    let args = glib::Variant::parse(Some(ty), &text).map_err(|e| e.to_string())?;
    call("ApplyMonitorsConfig", Some(&args))?;
    sleep(2.0);
    println!("  scale {}", got.iter().map(|s| py_g(*s)).collect::<Vec<_>>().join(" + "));
    let _ = std::io::stdout().flush();
    Ok(got)
}

fn full_quick_settings() {
    println!("  quick settings: {}", eval_js(QS_FULL).1);
    let _ = std::io::stdout().flush();
    sleep(1.0);
}

/// The site's desktop pictures: every theme x variant with the effects on,
/// as a new account has them (the gate's own account has them off). Apps
/// start after each theme is set, since GTK takes the glass half at launch.
pub fn desktops(only: &[String]) -> R<i32> {
    glass_switches(&["glass", "window-glass", "lighting", "power-on", "glow"])?;
    // SCALE (1.25 with SIZE=3200x2000): the desktop laid out at SIZE/SCALE
    // -- the 2560x1600 the four apps' cells need -- and drawn at every pixel
    // of SIZE, so the picture is sharper than the layout. A fractional scale
    // needs Mutter's framebuffer scaling, set before the Shell starts.
    let scale = match std::env::var("SCALE").ok().filter(|s| !s.is_empty()) {
        Some(s) => Some(s.trim().parse::<f64>().map_err(|_| format!("SCALE is not a number: {s}"))?),
        None => None,
    };
    if scale.is_some_and(|s| s % 1.0 != 0.0) {
        dconf("/org/gnome/mutter/experimental-features", "['scale-monitor-framebuffer']")?;
    }
    start_shell(&[])?;
    if let Some(s) = scale {
        set_scale(s)?;
    }
    full_quick_settings();
    let walls = PathBuf::from(std::env::var("WALLS").unwrap_or_else(|_| "/nonexistent".into()));
    for (slug, modes) in theme_list()? {
        if !only.is_empty() && !only.contains(&slug) {
            continue;
        }
        for mode in &modes {
            kill_apps();
            pt(&["set", &slug, "--no-restart"], true)?;
            color_scheme(&modes, mode)?;
            // the theme's wallpaper, when the builder's render is not in
            // this image (WALLS: a directory of <slug>-<mode>.png)
            let wall = walls.join(format!("{slug}-{mode}.png"));
            if wall.exists() {
                for k in ["picture-uri", "picture-uri-dark"] {
                    dconf(&format!("/org/gnome/desktop/background/{k}"), &format!("'file://{}'", wall.display()))?;
                }
            }
            sleep(1.5);
            launch_apps()?;
            sleep(2.0);
            // Quick Settings open over the apps: glass, light and Glow in
            // one frame (its checked toggles and slider are accent-filled)
            eval_js("Main.panel.statusArea.quickSettings.menu.open(); 1");
            sleep(1.5);
            screenshot(&format!("{slug}-{mode}-desktop"));
            eval_js("Main.panel.statusArea.quickSettings.menu.close(); 1");
            println!("  {slug:<12} {mode:<5} shot");
            let _ = std::io::stdout().flush();
        }
    }
    kill_apps();
    stop_shell();
    Ok(0)
}

// ---------------------------------------------------------------- sheets --

fn pkill_sheets() {
    let _ = Command::new("pkill").args(["-f", "theme-gate/gate-sheets"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// In-window sheets and floating dialogs, beside an editor's view: pictures
/// for judging their glass (gate-sheets). SHEETS_GSK picks the GTK renderer
/// for the fixture (default: the gate's cairo).
pub fn sheets(only: &[String]) -> R<i32> {
    glass_switches(&["glass", "window-glass", "lighting", "power-on"])?;
    start_shell(&[])?;
    let (w, h) = size();
    let gsk = std::env::var("SHEETS_GSK")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("GSK_RENDERER").ok())
        .unwrap_or_else(|| "cairo".into());
    let editor: Vec<String> = apps().into_iter().find(|a| a.class == "org.gnome.TextEditor").map(|a| a.argv).unwrap_or_default();
    let editor: Vec<&str> = editor.iter().map(String::as_str).collect();
    for (slug, modes) in theme_list()? {
        if !(if only.is_empty() { slug == "pulsar" } else { only.contains(&slug) }) {
            continue;
        }
        for mode in &modes {
            kill_apps();
            pkill_sheets();
            pt(&["set", &slug, "--no-restart"], true)?;
            color_scheme(&modes, mode)?;
            sleep(1.5);
            let child = popen(&editor, true, &[], Some(GATE))?;
            procs().push(Proc { child, shell: false });
            let child = popen(&["/usr/libexec/theme-gate/gate-sheets", "--float"], true, &[("GSK_RENDERER", &gsk)], None)?;
            procs().push(Proc { child, shell: false });
            wait_for(
                &format!(
                    "['org.gnome.TextEditor','{SHEETS_APP}'].every(id => global.get_window_actors()\
                     .some(a => a.meta_window.get_gtk_application_id?.() === id))"
                ),
                "true",
                30.0,
            );
            sleep(1.0);
            let (half, tall) = (w.div_euclid(2), h - 160);
            let cells = format!(
                "{{\"org.gnome.TextEditor\": [40, 80, {}, {tall}], \"{SHEETS_APP}\": [{}, 80, {}, {tall}]}}",
                half - 60,
                half + 20,
                half - 60
            );
            // the fixture's other windows share its app id: its main one is titled Sheets
            eval_js(&format!(
                "let c={cells}; for (const a of global.get_window_actors()) {{ const w=a.meta_window; \
                 const id=w.get_gtk_application_id?.(), r=c[id]; \
                 if (r && !w.get_transient_for() && (id !== '{SHEETS_APP}' || w.get_title() === 'Sheets')) \
                 w.move_resize_frame(false, ...r); }} 1"
            ));
            // the alert's parent over the editor's code, the alert centered on it
            eval_js(&format!(
                "const ws=global.get_window_actors().map(a => a.meta_window); \
                 const tool=ws.find(w => w.get_title() === 'Tool'); \
                 if (tool) {{ const f=tool.get_frame_rect(); tool.move_frame(false, {} - f.width / 2, {}); \
                 for (const w of ws) if (w.get_transient_for() === tool) {{ const p=tool.get_frame_rect(), r=w.get_frame_rect(); \
                 w.move_frame(false, p.x + (p.width - r.width) / 2, p.y + (p.height - r.height) / 2); w.raise(); }} }} 1",
                w.div_euclid(4),
                h.div_euclid(10)
            ));
            sleep(2.5);
            screenshot(&format!("{slug}-{mode}-sheets"));
            let types = eval_js(
                "global.get_window_actors().map(a => a.meta_window).filter(w => w.get_transient_for())\
                 .map(w => w.get_title() + ':' + w.get_window_type()).join(',')",
            )
            .1;
            println!("  {slug:<12} {mode:<5} shot (transient windows: {types})");
            let _ = std::io::stdout().flush();
        }
    }
    kill_apps();
    pkill_sheets();
    stop_shell();
    Ok(0)
}
