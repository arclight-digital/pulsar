//! theme: the theme engine, its wallpapers, and the Shell extension that
//! paints with it.
//!
//! - adw-gtk3 (GTK 3 apps take the theme), vte291-gtk4 and gtksourceview5
//!   (pulsar-agents' terminal and diff view) installed;
//! - the wallpapers the build rendered as PNG converted to JPEG XL q99 with
//!   cjxl from libjxl-utils at the image's own libjxl version, checked
//!   against Fedora's key and never installed (the package set must not
//!   change); a brand PNG name stays, as a link to its .jxl, because saved
//!   settings name it; no PNG may ship;
//! - silk, the old name, leads to nebula;
//! - every theme template present, at least 16 themes, all parse and pass
//!   the WCAG AA audit;
//! - the extension declares the running Shell (one that doesn't is never
//!   loaded), exactly one override sets enabled-extensions, its settings
//!   schema compiles, and both of Pulsar's extensions are on by default;
//! - the desktop entries validate.
//!
//! (Port of the Containerfile's shell step; same checks, same messages.)

use crate::common::{chmod, fedora_tools, files_ending, is_rpi, output, output_any, package_set, rpm_arch, status, StepResult};
use std::path::Path;

const APPS: &[&str] = &[
    "/usr/libexec/pulsar/pulsar-theme",
    "/usr/libexec/pulsar/pulsar-theme-picker",
    "/usr/libexec/pulsar/pulsar-welcome",
    "/usr/libexec/pulsar/pulsar-settings",
    "/usr/libexec/pulsar/pulsar-agents",
];
const THEMES: &str = "/usr/share/pulsar/themes";
const BRAND: &str = "/usr/share/backgrounds/pulsar";
const EXT: &str = "/usr/share/gnome-shell/extensions/pulsar-theme@arclight.digital";

fn must(cmd: &str, args: &[&str]) -> StepResult {
    match status(cmd, args)? {
        0 => Ok(()),
        rc => Err(format!("{cmd} {} exited {rc}", args.join(" "))),
    }
}

/// The theme folders, sorted as a shell glob sorts them.
fn theme_dirs() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(THEMES)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| !n.starts_with('.'))
                .map(|n| format!("{THEMES}/{n}"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Any file under `dir` (recursively) whose name ends with `suffix`.
fn any_under(dir: &str, suffix: &str, files_only: bool) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.filter_map(|e| e.ok()).any(|e| {
        let p = e.path();
        let ft = e.file_type().ok();
        if ft.map_or(false, |t| t.is_dir()) {
            any_under(&p.to_string_lossy(), suffix, files_only)
        } else {
            e.file_name().to_string_lossy().ends_with(suffix) && (!files_only || ft.map_or(false, |t| t.is_file()))
        }
    })
}

fn count_named(dir: &str, name: &str) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.filter_map(|e| e.ok())
        .map(|e| {
            if e.file_type().map_or(false, |t| t.is_dir()) {
                count_named(&e.path().to_string_lossy(), name)
            } else {
                usize::from(e.file_name() == name)
            }
        })
        .sum()
}

fn to_jxl(png: &str) -> Result<String, String> {
    let jxl = format!("{}.jxl", png.strip_suffix(".png").unwrap_or(png));
    must("cjxl", &["-q", "99", "--quiet", png, &jxl])?;
    if std::fs::metadata(&jxl).map_or(true, |m| m.len() == 0) {
        return Err(format!("cjxl wrote nothing for {png}"));
    }
    Ok(jxl)
}

/// ln -sfn target link
fn link(target: &str, link: &str) -> StepResult {
    if std::fs::symlink_metadata(link).is_ok() {
        std::fs::remove_file(link).map_err(|e| format!("could not replace {link}: {e}"))?;
    }
    std::os::unix::fs::symlink(target, link).map_err(|e| format!("could not link {link}: {e}"))
}

pub fn run() -> StepResult {
    for a in APPS {
        chmod(a, 0o755)?;
    }
    let free_kb: u64 = output("df", &["--output=avail", "-k", "/"])?
        .lines()
        .last()
        .and_then(|l| l.trim().parse().ok())
        .unwrap_or(0);
    if free_kb <= 1_048_576 {
        return Err(format!("{free_kb}KB free on /; a full disk is not a mirror"));
    }
    must("dnf5", &["install", "-y", "adw-gtk3-theme", "vte291-gtk4", "gtksourceview5"])?;
    let before = package_set()?;
    wallpapers()?;
    if package_set()? != before {
        return Err("converting the wallpapers changed the package set".into());
    }
    engine()?;
    extension()?;
    for d in [
        "digital.arclight.Pulsar.ThemePicker",
        "digital.arclight.Pulsar.Welcome",
        "digital.arclight.Pulsar.Settings",
    ] {
        must("desktop-file-validate", &[&format!("/usr/share/applications/{d}.desktop")])?;
    }
    let list = output_any("/usr/libexec/pulsar/pulsar-theme", &["list"]);
    let shell_major = shell_major();
    println!(
        "theme engine: {} themes, audit clean, extension declares Shell {shell_major}",
        list.lines().count()
    );
    Ok(())
}

fn wallpapers() -> StepResult {
    let arch = rpm_arch()?;
    let jxl = output("rpm", &["-q", "--qf", "%{VERSION}-%{RELEASE}", &format!("libjxl.{arch}")])?;
    let jw = format!("/tmp/pulsar-jxl.{}", std::process::id());
    let bin = fedora_tools(&format!("libjxl-utils-{jxl}.{arch}"), &["./usr/bin/cjxl"], &jw)?;
    std::env::set_var("PATH", format!("{bin}:{}", std::env::var("PATH").unwrap_or_default()));
    if output("cjxl", &["--version"]).is_err() {
        return Err(format!("cjxl from libjxl-utils-{jxl} does not run against the image's libjxl"));
    }
    let mut n = 0;
    for d in theme_dirs() {
        for png in files_ending(&format!("{d}/backgrounds"), ".png") {
            if !Path::new(&png).exists() {
                continue;
            }
            to_jxl(&png)?;
            std::fs::remove_file(&png).map_err(|e| format!("could not remove {png}: {e}"))?;
            n += 1;
        }
    }
    let mut b = 0;
    for png in files_ending(BRAND, ".png").into_iter().filter(|p| {
        Path::new(p).file_name().map_or(false, |n| n.to_string_lossy().starts_with("pulsar-"))
    }) {
        let meta = std::fs::symlink_metadata(&png);
        if !meta.map_or(false, |m| m.file_type().is_file()) {
            continue;
        }
        let jxl = to_jxl(&png)?;
        std::fs::remove_file(&png).map_err(|e| format!("could not remove {png}: {e}"))?;
        let name = Path::new(&jxl).file_name().unwrap().to_string_lossy().to_string();
        std::os::unix::fs::symlink(&name, &png).map_err(|e| format!("could not link {png}: {e}"))?;
        b += 1;
    }
    std::fs::remove_dir_all(&jw).map_err(|e| format!("could not remove {jw}: {e}"))?;
    for v in ["dark", "light"] {
        link(&format!("pulsar-nebula-{v}.jxl"), &format!("{BRAND}/pulsar-silk-{v}.png"))?;
        for d in theme_dirs() {
            let bg = format!("{d}/backgrounds");
            if Path::new(&format!("{bg}/nebula-{v}.jxl")).exists() {
                link(&format!("nebula-{v}.jxl"), &format!("{bg}/silk-{v}.jxl"))?;
            }
        }
    }
    println!("brand wallpapers: {b} converted to JPEG XL q99, the old .png names kept as links");
    if any_under(BRAND, ".png", true) {
        return Err(format!("PNG renders left under {BRAND}; only .jxl is meant to ship"));
    }
    if b > 0 && std::fs::metadata(format!("{BRAND}/pulsar-silk-dark.png")).map_or(true, |m| m.len() == 0) {
        return Err("pulsar-silk-dark.png does not resolve; every account that saved it would lose its wallpaper".into());
    }
    if n == 0 {
        println!("theme wallpapers: none rendered (--no-wallpapers build); themes fall back to the brand pair");
    } else {
        let du = output_any("du", &["-sh", THEMES]);
        println!("theme wallpapers: {n} converted to JPEG XL q99 ({} of themes)", du.split_whitespace().next().unwrap_or("?"));
    }
    if any_under(THEMES, ".png", false) {
        return Err(format!("PNG renders left under {THEMES}; only .jxl is meant to ship"));
    }
    Ok(())
}

fn engine() -> StepResult {
    for t in ["gtk4.css", "gtk3.css", "ptyxis.palette", "gtksourceview.xml", "gnome-shell.css", "btop.theme"] {
        let p = format!("/usr/share/pulsar/theme/templates/{t}");
        if std::fs::metadata(&p).map_or(true, |m| m.len() == 0) {
            return Err(format!("theme template {t} is missing; every 'pulsar theme set' would die rendering it"));
        }
    }
    let themes = count_named(THEMES, "theme.toml");
    if themes < 16 {
        return Err(format!("only {themes} themes under {THEMES}"));
    }
    let list = output_any("/usr/libexec/pulsar/pulsar-theme", &["list"]);
    if list.lines().any(|l| l.starts_with('!')) {
        println!("{list}");
        return Err("a shipped theme does not parse".into());
    }
    if status("/usr/libexec/pulsar/pulsar-theme", &["audit"])? != 0 {
        return Err("a shipped theme fails the WCAG AA contrast audit above".into());
    }
    if !Path::new("/usr/share/themes/adw-gtk3").is_dir() || !Path::new("/usr/share/themes/adw-gtk3-dark").is_dir() {
        return Err("adw-gtk3 is not installed; GTK3 apps would silently keep stock colours".into());
    }
    Ok(())
}

fn shell_major() -> String {
    let v: String = output_any("gnome-shell", &["--version"]).chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
    v.split('.').next().unwrap_or_default().to_string()
}

fn extension() -> StepResult {
    let meta = format!("{EXT}/metadata.json");
    if output_any("jq", &["-r", ".uuid", &meta]) != "pulsar-theme@arclight.digital" {
        return Err(format!("{meta} does not name pulsar-theme@arclight.digital"));
    }
    let major = shell_major();
    if !crate::common::succeeds("jq", &["-e", "--arg", "v", &major, ".\"shell-version\" | index($v)", &meta]) {
        println!("FATAL: the pulsar-theme extension does not declare GNOME Shell {major}");
        println!("       it declares: {}", output_any("jq", &["-c", ".\"shell-version\"", &meta]));
        println!("       an extension that does not declare the running Shell is never loaded, and every theme loses its top bar");
        println!("       bump shell-version only after tests/theme-gate/gate.sh passes on the new Shell");
        return Err(format!("the pulsar-theme extension does not declare GNOME Shell {major}"));
    }
    let setters = files_ending("/usr/share/glib-2.0/schemas", ".gschema.override")
        .into_iter()
        .filter(|f| f.rsplit('/').next().map_or(false, |n| n.contains("pulsar")))
        .filter(|f| std::fs::read_to_string(f).map_or(false, |t| t.lines().any(|l| l.starts_with("enabled-extensions="))))
        .count();
    if setters != 1 {
        return Err(format!("{setters} Pulsar overrides set org.gnome.shell enabled-extensions; exactly one may, or the last file silently wins"));
    }
    let dir = "/tmp/schemas";
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir(dir).map_err(|e| format!("could not create {dir}: {e}"))?;
    let gs = |schema: &str, key: &str| -> Result<String, String> {
        let out = std::process::Command::new("gsettings")
            .args(["get", schema, key])
            .env("HOME", "/tmp")
            .env("GSETTINGS_SCHEMA_DIR", dir)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).to_string())
        }
    };
    let compiled = status("glib-compile-schemas", &[&format!("--targetdir={dir}"), "/usr/share/glib-2.0/schemas"]).map_or(false, |c| c == 0);
    let ext = if compiled { gs("org.gnome.shell", "enabled-extensions") } else { Err(String::new()) };
    let fx = if compiled { gs("org.gnome.shell.extensions.pulsar-theme", "glass") } else { Err(String::new()) };
    let (Ok(ext), Ok(glass)) = (ext, fx) else {
        return Err("the pulsar-theme extension's settings schema does not compile; its prefs and Pulsar Settings' effects would crash".into());
    };
    std::fs::remove_dir_all(dir).map_err(|e| format!("could not remove {dir}: {e}"))?;
    let expected: &[&str] = if is_rpi() {
        &["pulsar-theme@arclight.digital"]
    } else {
        &["gamescale@arclight.digital", "pulsar-theme@arclight.digital"]
    };
    for u in expected {
        if !ext.contains(&format!("'{u}'")) {
            return Err(format!("{u} is not in the default enabled-extensions ({ext})"));
        }
    }
    if is_rpi() && glass != "false" {
        return Err(format!("rpi variant should default glass to false (got {glass})"));
    }
    Ok(())
}
