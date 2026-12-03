//! sync-branding: the image's branding files derived from assets/, written
//! under system_files/usr/share. assets/ is the source of truth; re-run this
//! whenever the art changes.
//!
//! assets/brand/ is the designer's package dropped in whole. in-os/ is drawn
//! for the OS (the GDM logo, the Plymouth watermark and the app icon), so
//! those are installed as supplied. The mark is a responsive family: a cut
//! at 56px or below comes from a `-small` drawing, never shrunk from the
//! large one. The cuts rendered here (the icon sizes, the About lockups) are
//! rasterized from the SVG well above their size, then reduced in linear
//! light with Lanczos and a soft unsharp pass (SHARPEN, default
//! 0x0.5+0.30+0.015; SHARPEN=none renders flat). The icon art is never
//! trimmed; the lockups are, because their cuts fill a fixed panel box.
//!
//! magick, scripts/render-ascii-logo (the terminal mark for `pulsar
//! manifest`: rust/pulsar-theme's render-ascii-logo, where the script ran
//! python3 on render-ascii-logo.py with the same arguments), fc-scan, sort
//! and rm are run as the script ran them; grep, dirname, mkdir -p and
//! install are done here.
//!
//! The GNOME About lockups keep Fedora's file names
//! (fedora_whitelogo_med.png for dark, fedora_logo_med.png for light):
//! gnome-control-center has those paths compiled in, at 279x80. The fonts
//! are the static cuts only: the variable and static files report the same
//! family names, and fontconfig would pick between them by scan order. OFL.txt
//! travels with them, as the license requires. (Port of
//! scripts/sync-branding.sh.)

use crate::sh::{self, Cmd, Exit, Io, R};
use crate::tools;
use std::path::{Path, PathBuf};

struct Sync {
    work: PathBuf,
    sharp: Vec<String>,
}

/// `dirname PATH`, as coreutils prints it.
fn dirname(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return if p.is_empty() { ".".into() } else { "/".into() };
    }
    match t.rfind('/') {
        None => ".".into(),
        Some(i) => {
            let d = t[..i].trim_end_matches('/');
            if d.is_empty() {
                "/".into()
            } else {
                d.into()
            }
        }
    }
}

impl Sync {
    /// Reduce a master to a target: linear light, Lanczos, soft unsharp.
    /// Extra magick arguments (gravity/extent) land after the resize, before
    /// the write.
    fn reduce(&self, src: &Path, geom: &str, dst: &str, extra: &[&str]) -> R {
        sh::mkdir_p(Path::new(&dirname(dst)))?;
        Cmd::new("magick", 83)
            .args(["-background", "none"])
            .arg(src)
            .args(["-colorspace", "RGB", "-filter", "Lanczos", "-resize", geom, "-colorspace", "sRGB"])
            .args(&self.sharp)
            .args(extra)
            .args(["-depth", "8", "-strip", dst])
            .run()
    }

    /// Install a file the designer drew for its target, and say what it is:
    /// these are fixed-size PNGs, so the size printed is the size that
    /// ships.
    fn supplied(&self, src: &str, dst: &str) -> R {
        tools::install(Path::new(src), Path::new(dst), 0o644, true)?;
        let size = Cmd::new("magick", 92).args(["identify", "-format", "%wx%h", dst]).output().1;
        sh::echo(&format!("  {dst} ({size}, as supplied)"))
    }

    /// Contain into the About panel's fixed box.
    fn fit279(&self, master: &Path, dst: &str) -> R {
        self.reduce(master, "279x80", dst, &["-gravity", "center", "-extent", "279x80"])?;
        sh::echo(&format!("  {dst} (279x80)"))
    }
}

/// grep -qi 'SVG.*RSVG' on magick's list of formats.
fn has_rsvg(list: &[u8]) -> bool {
    tools::lines(list).into_iter().any(|l| {
        let l = l.to_ascii_lowercase();
        match l.windows(3).position(|w| w == b"svg") {
            Some(i) => tools::contains(&l[i + 3..], b"rsvg"),
            None => false,
        }
    })
}

pub fn main(args: &[String]) -> R {
    // The original reads no arguments.
    let _ = args;
    let repo = sh::repo_of(sh::argv0(), 36).to_string_lossy().into_owned();
    let a = format!("{repo}/assets");
    let b = format!("{a}/brand");
    let s = format!("{repo}/system_files/usr/share");

    if !sh::command_v("magick") {
        sh::eecho("needs ImageMagick 7 (magick)")?;
        return Err(Exit(1));
    }
    // librsvg, or the marks' glow is silently dropped
    let (_, list) = Cmd::new("magick", 44).args(["-list", "format"]).output_raw();
    if !has_rsvg(&list) {
        sh::eecho("needs an ImageMagick built against librsvg -- its own MSVG renderer")?;
        sh::eecho("ignores <filter>, which silently drops the marks' glow")?;
        return Err(Exit(1));
    }
    for f in [
        "svg/pulsar-mark-small.svg",
        "svg/pulsar-tile-small.svg",
        "svg/pulsar-lockup-horizontal.svg",
        "svg/pulsar-lockup-horizontal-light.svg",
        "in-os/pulsar-logo-icon.svg",
        "in-os/pulsar-gdm-logo.png",
        "in-os/watermark.png",
    ] {
        if !sh::readable(&format!("{b}/{f}")) {
            sh::eecho(&format!("missing asset: {b}/{f}"))?;
            return Err(Exit(1));
        }
    }

    let sharpen = sh::var_or("SHARPEN", "0x0.5+0.30+0.015");
    let sharp = if sharpen == "none" { Vec::new() } else { vec!["-unsharp".to_string(), sharpen] };
    let work = tools::mktemp(true)?;
    sh::trap_rm_dir(Some(&work), 1);
    let sy = Sync { work: work.clone(), sharp };

    // One high rasterization per source, reused by every cut taken from it:
    // 768dpi puts the 256-unit icon art at 2048px, 384dpi the lockups at
    // ~4700px.
    let w = |n: &str| sy.work.join(n);
    Cmd::new("magick", 69)
        .args(["-background", "none", "-density", "768", &format!("{b}/in-os/pulsar-logo-icon.svg"), "-depth", "16"])
        .arg(w("icon.png"))
        .run()?;
    Cmd::new("magick", 71)
        .args(["-background", "none", "-density", "768", &format!("{b}/svg/pulsar-tile-small.svg"), "-depth", "16"])
        .arg(w("icon-small.png"))
        .run()?;
    Cmd::new("magick", 73)
        .args(["-background", "none", "-density", "384", &format!("{b}/svg/pulsar-lockup-horizontal.svg")])
        .args(["-trim", "+repage", "-depth", "16"])
        .arg(w("lockup.png"))
        .run()?;
    Cmd::new("magick", 75)
        .args(["-background", "none", "-density", "384", &format!("{b}/svg/pulsar-lockup-horizontal-light.svg")])
        .args(["-trim", "+repage", "-depth", "16"])
        .arg(w("lockup-light.png"))
        .run()?;

    // Icons: the tile, large sizes from in-os/pulsar-logo-icon.svg, 48px
    // from the small drawing.
    sh::echo("App icon (hicolor)        <- in-os/pulsar-logo-icon (>56px), svg/pulsar-tile-small (<=56px)")?;
    let scalable = format!("{s}/icons/hicolor/scalable/apps/pulsar-logo-icon.svg");
    tools::install(Path::new(&format!("{b}/in-os/pulsar-logo-icon.svg")), Path::new(&scalable), 0o644, true)?;
    sh::echo(&format!("  {scalable}"))?;
    for sz in [512, 256, 128, 64, 48] {
        let master = if sz <= 56 { w("icon-small.png") } else { w("icon.png") };
        let dst = format!("{s}/icons/hicolor/{sz}x{sz}/apps/pulsar-logo-icon.png");
        sy.reduce(&master, &format!("{sz}x{sz}"), &dst, &[])?;
        sh::echo(&format!("  {dst} ({sz}px)"))?;
    }

    // The welcome's hero mark, in both colourings, as supplied.
    sh::echo("Welcome mark              <- svg/pulsar-mark, svg/pulsar-mark-light")?;
    for m in ["pulsar-mark", "pulsar-mark-light"] {
        let dst = format!("{s}/pulsar/brand/{m}.svg");
        tools::install(Path::new(&format!("{b}/svg/{m}.svg")), Path::new(&dst), 0o644, true)?;
        sh::echo(&format!("  {dst}"))?;
    }

    // GDM: the file org.gnome.login-screen's logo key points at
    // (zz0-pulsar.gschema.override).
    sh::echo("GDM login                 <- in-os/pulsar-gdm-logo.png")?;
    sy.supplied(&format!("{b}/in-os/pulsar-gdm-logo.png"), &format!("{s}/pulsar/pulsar-gdm-logo.png"))?;

    // The terminal mark for `pulsar manifest`: the small drawing, 19 rows.
    Cmd::new(format!("{repo}/scripts/render-ascii-logo"), 162)
        .arg(format!("{b}/svg/pulsar-mark-small.svg"))
        .args(["--rows", "19", "-o"])
        .arg(format!("{s}/pulsar/logo.ansi"))
        .run()?;

    // GNOME Settings -> About: Fedora's compiled-in names, 279x80.
    sh::echo("GNOME About lockup        <- svg/pulsar-lockup-horizontal")?;
    sy.fit279(&w("lockup.png"), &format!("{s}/pixmaps/fedora_whitelogo_med.png"))?;
    sh::echo("GNOME About lockup (light) <- svg/pulsar-lockup-horizontal-light")?;
    sy.fit279(&w("lockup-light.png"), &format!("{s}/pixmaps/fedora_logo_med.png"))?;

    // Plymouth: the designer's 400x110 cut for black.
    sh::echo("Plymouth watermark        <- in-os/watermark.png")?;
    sy.supplied(&format!("{b}/in-os/watermark.png"), &format!("{s}/plymouth/themes/pulsar/watermark.png"))?;

    // Fonts: the static cuts, and OFL.txt beside them.
    sh::echo("Fonts                     <- static cuts")?;
    let fonts = format!("{s}/fonts/pulsar");
    Cmd::new("rm", 223).arg("-rf").arg(&fonts).run()?;
    for (src, dst) in [("Host_Grotesk", "host-grotesk"), ("JetBrains_Mono", "jetbrains-mono")] {
        // globbed once: the count comes from the same list that was installed
        let st = format!("{a}/fonts/{src}/static");
        let mut faces: Vec<PathBuf> =
            crate::publish::glob(Path::new(&st), "*.ttf").into_iter().map(|n| PathBuf::from(format!("{st}/{n}"))).collect();
        if faces.is_empty() {
            faces.push(PathBuf::from(format!("{st}/*.ttf")));
        }
        let into = format!("{fonts}/{dst}");
        sh::mkdir_p(Path::new(&into))?;
        let target = PathBuf::from(format!("{into}/"));
        tools::install_into(&faces, &target, 0o644)?;
        tools::install_into(&[PathBuf::from(format!("{a}/fonts/{src}/OFL.txt"))], &target, 0o644)?;
        sh::echo(&format!("  {into}/ ({} faces + OFL)", faces.len()))?;
    }

    sh::echo("")?;
    sh::echo("family names in use (must match zz0-pulsar.gschema.override):")?;
    let (st, _) = sh::pipeline(
        vec![
            Cmd::new("fc-scan", 241).args(["--format", "  %{family[0]}\\n", &fonts]).stderr(Io::Null),
            Cmd::new("sort", 241).arg("-u"),
        ],
        false,
    );
    if st != 0 {
        return Err(Exit(st));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirnames() {
        assert_eq!(dirname("/a/b/c.png"), "/a/b");
        assert_eq!(dirname("c.png"), ".");
        assert_eq!(dirname("/c"), "/");
        assert_eq!(dirname("/a//b/"), "/a");
    }

    #[test]
    fn rsvg() {
        assert!(has_rsvg(b"  MSVG  SVG  rw+  ImageMagick's own SVG\n     SVG  SVG  rw+   Scalable Vector Graphics (RSVG 2.60.0)\n"));
        assert!(!has_rsvg(b"     SVG  SVG  rw+   Scalable Vector Graphics (XML 2.9)\n"));
        assert!(!has_rsvg(b"rsvg svg\n"));
    }
}
