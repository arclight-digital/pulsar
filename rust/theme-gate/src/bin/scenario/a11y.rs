//! a11y: High Contrast live toggle, desktop glass legibility (pixel-measured
//! WCAG contrast on lit Quick Settings and Date Menu), and reduced motion
//! plus expanded FocusBrackets. Writes a11y-report.json; exit 1 on failure.

use super::*;

const A11Y_PROBE: &str = include_str!("js/a11y_probe.js");
const A11Y_LABELS: &str = include_str!("js/a11y_labels.js");
const LOCK_HIDE: &str = include_str!("js/lock_hide.js");
const QS_FULL: &str = include_str!("js/qs_full.js");

const DEFAULT_THEMES: &[&str] = &["pulsar", "everforest", "solarized"];
const LARGE_PT: f64 = 18.0;
const LARGE_BOLD_PT: f64 = 14.0;

fn config_home() -> PathBuf {
    if let Ok(d) = std::env::var("XDG_CONFIG_HOME") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".config")
}

fn hc_probe() -> Json {
    let (mut v, why) = ej(A11Y_PROBE);
    if !v.is_object() {
        return json::obj(vec![("error".into(), Json::String(why))]);
    }
    let cfg = config_home();
    let gtk4 = fs::read_to_string(cfg.join("gtk-4.0/gtk.css")).unwrap_or_default();
    let gtk3 = fs::read_to_string(cfg.join("gtk-3.0/gtk.css")).unwrap_or_default();
    v.set("gtk4Hc", Json::Bool(gtk4.contains("@media (prefers-contrast: more)")));
    v.set("gtk3Hc", Json::Bool(gtk3.contains("High contrast active: Pulsar GTK 3 overrides suspended")));
    v
}

fn raw_screenshot(rel: &str) -> R<PathBuf> {
    let out = shots().join(format!("{rel}.png"));
    if let Some(p) = out.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    sh(
        &[
            "gdbus", "call", "--session", "--dest", "org.gnome.Shell.Screenshot", "--object-path", "/org/gnome/Shell/Screenshot",
            "--method", "org.gnome.Shell.Screenshot.Screenshot", "false", "false", &out.to_string_lossy(),
        ],
        true,
    )?;
    Ok(out)
}

/// Measure every active visible label, icon, and focus ring under `root`
/// against the live lit glass beneath it (hiding only the measured glyphs for
/// the bare shot, as lockscreen does).
fn measure_surface(checks: &mut Checks, contrast: &mut Vec<Json>, tag: &str, surface: &str, root: &str) -> R<()> {
    let js = A11Y_LABELS.replace("ROOT", root);
    let (mut labels, mut why) = ej(&js);
    if labels.len() == 0 {
        sleep(1.0);
        (labels, why) = ej(&js);
    }
    if labels.len() == 0 {
        checks.add(&format!("{tag} {surface}: labels to measure"), false, &why);
        return Ok(());
    }
    let bare_name = format!("a11y/{tag}-{surface}-bare");
    eval_js(&LOCK_HIDE.replace("SHOWN", "false"));
    sleep(0.6);
    let bare = raw_screenshot(&bare_name)?;
    eval_js(&LOCK_HIDE.replace("SHOWN", "true"));
    for lb in labels.as_array().map(Vec::as_slice).unwrap_or_default() {
        let c = lock::label_contrast(&bare, lb)?;
        let size = lb.get("size").and_then(Json::as_f64).unwrap_or(0.0);
        let bold = lb.get("bold").and_then(Json::as_bool) == Some(true);
        let large = size >= LARGE_PT || (bold && size >= LARGE_BOLD_PT);
        let graphic = lb.get("graphic").and_then(Json::as_bool) == Some(true);
        let need = if large || graphic { 3.0 } else { 4.5 };
        contrast.push(json::obj(vec![
            ("shot".into(), Json::String(format!("{tag}-{surface}"))),
            ("label".into(), lb.get("name").cloned().unwrap_or(Json::Null)),
            ("text".into(), lb.get("text").cloned().unwrap_or(Json::Null)),
            ("contrast".into(), c.map(json::float).unwrap_or(Json::Null)),
            ("need".into(), json::float(need)),
            ("ok".into(), Json::Bool(c.is_some_and(|v| v >= need))),
        ]));
    }
    let _ = fs::remove_file(&bare);
    Ok(())
}

pub fn a11y(only: &[String]) -> R<i32> {
    glass_switches(&["glass", "window-glass", "lighting", "power-on", "glow", "focus-brackets"])?;
    start_shell(&[])?;
    let shell = gnome_shell_version()?;
    let mut checks = Checks::default();
    let mut contrast: Vec<Json> = Vec::new();
    fs::create_dir_all(shots().join("a11y")).map_err(|e| e.to_string())?;

    pt(&["set", "pulsar", "--variant", "dark", "--no-restart"], true)?;
    sleep(1.5);
    eval_js(QS_FULL);
    sleep(1.0);

    // 1. Live High Contrast toggle: off -> on -> off
    let hc_before = hc_probe();
    dconf("/org/gnome/desktop/a11y/interface/high-contrast", "true")?;
    let _ = wait_for(
        "(() => { const d = imports.gi.GLib.build_filenamev([imports.gi.GLib.get_user_state_dir(), 'pulsar-theme', 'shell']); \
         const t = imports.gi.St.ThemeContext.get_for_stage(global.stage).get_theme(); \
         return t.get_custom_stylesheets().filter(f => f && imports.gi.GLib.path_get_dirname(f.get_path()) === d).length === 0 \
         && !Main.layoutManager.uiGroup.has_style_class_name('pulsar-glass'); })()",
        "true",
        8.0,
    );
    // Sync GTK 3 suspension the way glass.js invokes pulsar-theme window-glass
    let _ = pt(&["window-glass"], false);
    sleep(0.8);
    let hc_on = hc_probe();
    dconf("/org/gnome/desktop/a11y/interface/high-contrast", "false")?;
    let _ = wait_for(
        "(() => { const d = imports.gi.GLib.build_filenamev([imports.gi.GLib.get_user_state_dir(), 'pulsar-theme', 'shell']); \
         const t = imports.gi.St.ThemeContext.get_for_stage(global.stage).get_theme(); \
         return t.get_custom_stylesheets().filter(f => f && imports.gi.GLib.path_get_dirname(f.get_path()) === d).length === 1 \
         && Main.layoutManager.uiGroup.has_style_class_name('pulsar-glass'); })()",
        "true",
        8.0,
    );
    let _ = pt(&["window-glass"], false);
    sleep(0.8);
    let hc_after = hc_probe();
    let hc_faults = judge::a11y_hc_faults(&hc_before, &hc_on, &hc_after);
    checks.add("High Contrast unloads Shell sheets, drops glass/glow, yields GTK 4/3, and restores on off", hc_faults.is_empty(), &hc_faults.join("; "));

    // 2. Desktop glass legibility across dark and light stress themes
    let themes: Vec<(String, Vec<String>)> = theme_list()?
        .into_iter()
        .filter(|(k, _)| if only.is_empty() { DEFAULT_THEMES.contains(&k.as_str()) } else { only.contains(k) })
        .collect();
    for (slug, modes) in &themes {
        for mode in modes {
            pt(&["set", slug, "--no-restart"], true)?;
            color_scheme(modes, mode)?;
            sleep(1.5);
            let tag = format!("{slug}-{mode}");

            eval_js("Main.panel.statusArea.quickSettings.menu.open(false); 1");
            sleep(1.2);
            measure_surface(&mut checks, &mut contrast, &tag, "quick-settings", "Main.panel.statusArea.quickSettings.menu.actor")?;
            eval_js("Main.panel.statusArea.quickSettings.menu.close(false); 1");
            sleep(0.6);

            eval_js("Main.messageTray.getSources().forEach(s => s.destroy()); Main.notify('System Update', 'Pulsar staged for next boot'); 1");
            sleep(0.6);
            eval_js("Main.panel.statusArea.dateMenu.menu.open(false); 1");
            sleep(1.2);
            measure_surface(&mut checks, &mut contrast, &tag, "date-menu", "Main.panel.statusArea.dateMenu.menu.actor")?;
            eval_js("Main.panel.statusArea.dateMenu.menu.close(false); Main.messageTray.getSources().forEach(s => s.destroy()); 1");
            sleep(0.5);
        }
    }

    // 3. Reduced motion + expanded dual-tone FocusBrackets
    pt(&["set", "pulsar", "--no-restart"], true)?;
    color_scheme(&["dark".into(), "light".into()], "dark")?;
    sleep(1.0);
    dconf("/org/gnome/desktop/interface/enable-animations", "false")?;
    sleep(0.8);
    eval_js("Main.panel.statusArea.quickSettings.menu.open(false); 1");
    sleep(0.8);
    let (motion_reduced, why_red) = ej(
        "(() => { \
          const g = Main.extensionManager.lookup('pulsar-theme@arclight.digital')?.stateObj?._glass; \
          const br = g?._brackets; \
          const qs = Main.panel.statusArea.quickSettings.menu; \
          let toggle = null, slider = null; \
          const walk = a => { \
            if (!a) return; \
            if (!toggle && a.has_style_class_name?.('quick-toggle') && a.mapped && a.can_focus) toggle = a; \
            if (!slider && (a.has_style_class_name?.('slider-bin') || a.has_style_class_name?.('slider')) && a.mapped && a.can_focus) slider = a; \
            for (const c of a.get_children?.() ?? []) walk(c); \
          }; \
          walk(qs.actor); \
          if (br) br._keyboard = true; \
          let toggleWanted = false, sliderWanted = false, bracketsVisible = false, bracketsOpacity = 0; \
          if (slider && br) { \
            slider.grab_key_focus(); slider.add_style_pseudo_class('focus'); \
            sliderWanted = !!br._wanted(slider); \
          } \
          if (toggle && br) { \
            toggle.grab_key_focus(); toggle.add_style_pseudo_class('focus'); \
            toggleWanted = !!br._wanted(toggle); \
            br._update(); \
            bracketsVisible = !!br._area?.visible; \
            bracketsOpacity = br._area?.opacity ?? 0; \
          } \
          const surf = g?._surfaces?.get(qs._boxPointer); \
          return JSON.stringify({ \
            animations: g?.animations ?? null, \
            powerOn: g?.powerOn ?? null, \
            toggleWanted, sliderWanted, bracketsVisible, bracketsOpacity, \
            trace: surf?._light?.trace ?? null, \
          }); \
        })()",
    );
    eval_js("Main.panel.statusArea.quickSettings.menu.close(false); 1");
    dconf("/org/gnome/desktop/interface/enable-animations", "true")?;
    sleep(0.8);
    let motion_restored = hc_probe();
    let motion_faults = if motion_reduced.is_object() {
        judge::a11y_motion_faults(&motion_reduced, &motion_restored)
    } else {
        vec![format!("motion probe failed: {why_red}")]
    };
    checks.add("reduced motion disables power-on/easing and FocusBrackets covers buttons + sliders", motion_faults.is_empty(), &motion_faults.join("; "));

    kill_apps();
    stop_shell();
    checks.shell_log("a11y");

    let num = |c: &Json, k: &str| c.get(k).and_then(Json::as_f64);
    let ratio = |c: &Json| num(c, "contrast").unwrap_or(0.0) / num(c, "need").unwrap_or(1.0);
    contrast.sort_by(|a, b| ratio(a).total_cmp(&ratio(b)));
    let shown = |c: &Json, k: &str| c.get(k).map(J::show).unwrap_or_default();
    let bad: Vec<&Json> = contrast.iter().filter(|c| c.get("ok").and_then(Json::as_bool) != Some(true)).collect();
    let bad_detail = bad
        .iter()
        .take(25)
        .map(|c| format!("{} {} ({}): {} < {}", shown(c, "shot"), shown(c, "label"), shown(c, "text"), shown(c, "contrast"), shown(c, "need")))
        .collect::<Vec<_>>()
        .join("\n");
    checks.add(&format!("desktop glass labels and icons legible ({} measured)", contrast.len()), bad.is_empty(), &bad_detail);

    let report = json::obj(vec![
        ("gnome_shell".into(), Json::String(shell.clone())),
        ("checks".into(), checks.json()),
        ("hc".into(), json::obj(vec![("before".into(), hc_before), ("on".into(), hc_on), ("after".into(), hc_after)])),
        ("motion".into(), json::obj(vec![("reduced".into(), motion_reduced), ("restored".into(), motion_restored)])),
        ("contrast".into(), Json::Array(contrast.clone())),
        ("ok".into(), Json::Bool(checks.ok())),
    ]);
    write_report("a11y-report.json", &json::dump(&report, 1))?;
    checks.print();
    for c in contrast.iter().take(10) {
        println!("  {:>6} / {}  {:<36} {} ({})", shown(c, "contrast"), shown(c, "need"), shown(c, "shot"), shown(c, "label"), shown(c, "text"));
    }
    println!("A11Y {} on {shell}", if checks.ok() { "PASS" } else { "FAIL" });
    Ok(if checks.ok() { 0 } else { 1 })
}
