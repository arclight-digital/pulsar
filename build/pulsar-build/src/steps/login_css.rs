//! login-css: the login and lock screens in Pulsar's colors.
//!
//! GNOME Shell reads its theme from gnome-shell-theme.gresource, so the
//! colors go into that file: every resource extracted, stock's own login and
//! lock rules recolored from Pulsar's theme (scripts/pulsar-login-css, run on
//! stock's sheet) and appended to the dark and light sheets, and the
//! resource rebuilt with the same files. The tools come from glib2-devel at
//! the image's own glib2 version, checked against Fedora's key and never
//! installed: the package set must not change. (Port of the Containerfile's
//! shell step; same checks, same messages.)

use crate::common::{fedora_tools, output, output_bytes, package_set, rpm_arch, StepResult};

const RES: &str = "/usr/share/gnome-shell/gnome-shell-theme.gresource";
const SCRIPT: &str = "/tmp/pulsar-login-css";

pub fn run() -> StepResult {
    let before = package_set()?;
    let arch = rpm_arch()?;
    let glib = output("rpm", &["-q", "--qf", "%{VERSION}-%{RELEASE}", &format!("glib2.{arch}")])?;
    let w = format!("/tmp/pulsar-login.{}", std::process::id());
    let bin = fedora_tools(
        &format!("glib2-devel-{glib}.{arch}"),
        &["./usr/bin/gresource", "./usr/bin/glib-compile-resources"],
        &w,
    )?;
    std::env::set_var("PATH", format!("{bin}:{}", std::env::var("PATH").unwrap_or_default()));
    if output("gresource", &["help"]).is_err() || output("glib-compile-resources", &["--version"]).is_err() {
        return Err(format!("the resource tools from glib2-devel-{glib} do not run against the image's glib2"));
    }
    let files: Vec<String> = output("gresource", &["list", RES])?.lines().map(str::to_string).collect();
    for f in &files {
        let dest = format!("{w}{f}");
        if let Some(parent) = std::path::Path::new(&dest).parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("could not create {}: {e}", parent.display()))?;
        }
        std::fs::write(&dest, output_bytes("gresource", &["extract", RES, f])?)
            .map_err(|e| format!("could not write {dest}: {e}"))?;
    }
    let t = format!("{w}/org/gnome/shell/theme");
    let nonempty = |p: &str| std::fs::metadata(p).map_or(false, |m| m.len() > 0);
    if !nonempty(&format!("{t}/gnome-shell-dark.css")) || !nonempty(&format!("{t}/gnome-shell-light.css")) {
        return Err("the Shell's theme resource no longer has gnome-shell-dark.css and -light.css".into());
    }
    let login = output_bytes(
        "python3",
        &[SCRIPT, &format!("{t}/gnome-shell-dark.css"), "/usr/share/pulsar/themes/pulsar/theme.toml"],
    )?;
    let login_text = String::from_utf8_lossy(&login).to_string();
    std::fs::write(format!("{w}/login.css"), &login).map_err(|e| format!("could not write login.css: {e}"))?;
    if !login_text.lines().any(|l| l.starts_with("#lockDialogGroup {")) {
        return Err("no #lockDialogGroup rule came out of stock's sheet; the login ground stays grey".into());
    }
    for v in ["dark", "light"] {
        use std::io::Write;
        let p = format!("{t}/gnome-shell-{v}.css");
        std::fs::OpenOptions::new()
            .append(true)
            .open(&p)
            .and_then(|mut f| f.write_all(&login))
            .map_err(|e| format!("could not append to {p}: {e}"))?;
    }
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?><gresources><gresource prefix=\"/\">\n");
    for f in &files {
        xml.push_str(&format!("<file>{}</file>\n", f.strip_prefix('/').unwrap_or(f)));
    }
    xml.push_str("</gresource></gresources>\n");
    std::fs::write(format!("{w}/theme.gresource.xml"), xml).map_err(|e| format!("could not write the resource list: {e}"))?;
    output(
        "glib-compile-resources",
        &[&format!("--sourcedir={w}"), &format!("--target={RES}"), &format!("{w}/theme.gresource.xml")],
    )?;
    if output("gresource", &["list", RES])?.lines().count() != files.len() {
        return Err("the rebuilt theme resource lost files".into());
    }
    let dark = output_bytes("gresource", &["extract", RES, "/org/gnome/shell/theme/gnome-shell-dark.css"])?;
    if !String::from_utf8_lossy(&dark).contains("pulsar-login-css") {
        return Err("the rebuilt theme resource does not carry the login colors".into());
    }
    let rules = login_text.lines().filter(|l| l.contains('{')).count();
    if package_set()? != before {
        return Err("the login step changed the package set".into());
    }
    std::fs::remove_dir_all(&w).map_err(|e| format!("could not remove {w}: {e}"))?;
    std::fs::remove_file(SCRIPT).map_err(|e| format!("could not remove {SCRIPT}: {e}"))?;
    println!("login screen: {rules} of stock's login and lock rules in Pulsar's colors");
    Ok(())
}
