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
//! It runs magick, fc-scan and scripts/render-ascii-logo (the terminal mark
//! for `pulsar manifest`, rust/pulsar-theme's).
//!
//! The GNOME About lockups keep Fedora's file names
//! (fedora_whitelogo_med.png for dark, fedora_logo_med.png for light):
//! gnome-control-center has those paths compiled in, at 279x80. The fonts
//! are the static cuts only: the variable and static files report the same
//! family names, and fontconfig would pick between them by scan order. OFL.txt
//! travels with them, as the license requires.
//!
//! Exit: 0; 1 a missing tool or asset, or a file that could not be written;
//! else the status of the command that failed.

use crate::run::{self, fail, R};
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

struct Sync {
    sharp: Vec<String>,
}

/// The folder a file goes in, made.
fn parent_made(dst: &Path) -> R {
    let dir = dst.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).or_else(|e| fail(1, &format!("cannot make the folder {}: {e}", dir.display())))
}

/// A copy of `src` at `dst`, mode 0644, its folder made.
fn copy(src: &Path, dst: &Path) -> R {
    parent_made(dst)?;
    std::fs::copy(src, dst)
        .and_then(|_| std::fs::set_permissions(dst, std::fs::Permissions::from_mode(0o644)))
        .or_else(|e| fail(1, &format!("cannot copy {} to {}: {e}", src.display(), dst.display())))
}

impl Sync {
    /// Reduce a master to a target: linear light, Lanczos, soft unsharp.
    /// Extra magick arguments (gravity/extent) land after the resize, before
    /// the write.
    fn reduce(&self, src: &Path, geom: &str, dst: &Path, extra: &[&str]) -> R {
        parent_made(dst)?;
        run::check(
            run::cmd("magick")
                .args(["-background", "none"])
                .arg(src)
                .args(["-colorspace", "RGB", "-filter", "Lanczos", "-resize", geom, "-colorspace", "sRGB"])
                .args(&self.sharp)
                .args(extra)
                .args(["-depth", "8", "-strip"])
                .arg(dst),
        )
    }

    /// Install a file the designer drew for its target, and say what it is:
    /// these are fixed-size PNGs, so the size printed is the size that
    /// ships.
    fn supplied(&self, src: &Path, dst: &Path) -> R {
        copy(src, dst)?;
        let size = run::stdout(run::cmd("magick").args(["identify", "-format", "%wx%h"]).arg(dst)).1;
        run::line(&format!("  {} ({size}, as supplied)", dst.display()))
    }

    /// Contain into the About panel's fixed box.
    fn fit279(&self, master: &Path, dst: &Path) -> R {
        self.reduce(master, "279x80", dst, &["-gravity", "center", "-extent", "279x80"])?;
        run::line(&format!("  {} (279x80)", dst.display()))
    }
}

/// Whether magick's list of formats has SVG read by librsvg.
fn has_rsvg(formats: &str) -> bool {
    regex::Regex::new("(?i)svg.*rsvg").is_ok_and(|re| re.is_match(formats))
}

pub fn main(_args: &[String]) -> R {
    let repo = run::repo()?;
    let a = repo.join("assets");
    let b = a.join("brand");
    let s = repo.join("system_files/usr/share");

    if which::which("magick").is_err() {
        return fail(1, "needs ImageMagick 7 (magick)");
    }
    // librsvg, or the marks' glow is silently dropped
    let (_, formats) = run::stdout(run::cmd("magick").args(["-list", "format"]));
    if !has_rsvg(&formats) {
        return fail(
            1,
            "needs an ImageMagick built against librsvg (its own MSVG renderer ignores <filter>, which silently drops the marks' glow)",
        );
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
        if std::fs::File::open(b.join(f)).is_err() {
            return fail(1, &format!("missing asset: {}", b.join(f).display()));
        }
    }

    let sharpen = run::var_or("SHARPEN", "0x0.5+0.30+0.015");
    let sy = Sync { sharp: if sharpen == "none" { Vec::new() } else { vec!["-unsharp".to_string(), sharpen] } };
    let work = run::temp_dir("pulsar-branding.")?;

    // One high rasterization per source, reused by every cut taken from it:
    // 768dpi puts the 256-unit icon art at 2048px, 384dpi the lockups at
    // ~4700px.
    for (density, src, trim, master) in [
        ("768", "in-os/pulsar-logo-icon.svg", false, "icon.png"),
        ("768", "svg/pulsar-tile-small.svg", false, "icon-small.png"),
        ("384", "svg/pulsar-lockup-horizontal.svg", true, "lockup.png"),
        ("384", "svg/pulsar-lockup-horizontal-light.svg", true, "lockup-light.png"),
    ] {
        let mut c = run::cmd("magick");
        c.args(["-background", "none", "-density", density]).arg(b.join(src));
        if trim {
            c.args(["-trim", "+repage"]);
        }
        run::check(c.args(["-depth", "16"]).arg(work.join(master)))?;
    }

    // Icons: the tile, large sizes from in-os/pulsar-logo-icon.svg, 48px
    // from the small drawing.
    run::line("App icon (hicolor)        <- in-os/pulsar-logo-icon (>56px), svg/pulsar-tile-small (<=56px)")?;
    let scalable = s.join("icons/hicolor/scalable/apps/pulsar-logo-icon.svg");
    copy(&b.join("in-os/pulsar-logo-icon.svg"), &scalable)?;
    run::line(&format!("  {}", scalable.display()))?;
    for sz in [512, 256, 128, 64, 48] {
        let master = work.join(if sz <= 56 { "icon-small.png" } else { "icon.png" });
        let dst = s.join(format!("icons/hicolor/{sz}x{sz}/apps/pulsar-logo-icon.png"));
        sy.reduce(&master, &format!("{sz}x{sz}"), &dst, &[])?;
        run::line(&format!("  {} ({sz}px)", dst.display()))?;
    }

    // The welcome's hero mark, in both colourings, as supplied.
    run::line("Welcome mark              <- svg/pulsar-mark, svg/pulsar-mark-light")?;
    for m in ["pulsar-mark", "pulsar-mark-light"] {
        let dst = s.join(format!("pulsar/brand/{m}.svg"));
        copy(&b.join(format!("svg/{m}.svg")), &dst)?;
        run::line(&format!("  {}", dst.display()))?;
    }

    // GDM: the file org.gnome.login-screen's logo key points at
    // (zz0-pulsar.gschema.override).
    run::line("GDM login                 <- in-os/pulsar-gdm-logo.png")?;
    sy.supplied(&b.join("in-os/pulsar-gdm-logo.png"), &s.join("pulsar/pulsar-gdm-logo.png"))?;

    // The terminal mark for `pulsar manifest`: the small drawing, 19 rows.
    run::check(
        run::cmd(repo.join("scripts/render-ascii-logo"))
            .arg(b.join("svg/pulsar-mark-small.svg"))
            .args(["--rows", "19", "-o"])
            .arg(s.join("pulsar/logo.ansi")),
    )?;

    // GNOME Settings -> About: Fedora's compiled-in names, 279x80.
    run::line("GNOME About lockup        <- svg/pulsar-lockup-horizontal")?;
    sy.fit279(&work.join("lockup.png"), &s.join("pixmaps/fedora_whitelogo_med.png"))?;
    run::line("GNOME About lockup (light) <- svg/pulsar-lockup-horizontal-light")?;
    sy.fit279(&work.join("lockup-light.png"), &s.join("pixmaps/fedora_logo_med.png"))?;

    // Plymouth: the designer's 400x110 cut for black.
    run::line("Plymouth watermark        <- in-os/watermark.png")?;
    sy.supplied(&b.join("in-os/watermark.png"), &s.join("plymouth/themes/pulsar/watermark.png"))?;

    // Fonts: the static cuts, and OFL.txt beside them.
    run::line("Fonts                     <- static cuts")?;
    let fonts = s.join("fonts/pulsar");
    match std::fs::remove_dir_all(&fonts) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return fail(1, &format!("cannot remove {}: {e}", fonts.display()))
        }
        _ => {}
    }
    for (src, dst) in
        [("Isophase_Sans", "isophase-sans"), ("Host_Grotesk", "host-grotesk"), ("JetBrains_Mono", "jetbrains-mono")]
    {
        let cuts = a.join("fonts").join(src).join("static");
        let pattern = format!("{}/*.ttf", glob::Pattern::escape(&cuts.to_string_lossy()));
        let faces: Vec<PathBuf> = glob::glob(&pattern).map(|g| g.flatten().collect()).unwrap_or_default();
        if faces.is_empty() {
            return fail(1, &format!("no .ttf in {}", cuts.display()));
        }
        let into = fonts.join(dst);
        for face in &faces {
            copy(face, &into.join(face.file_name().unwrap_or_default()))?;
        }
        copy(&a.join("fonts").join(src).join("OFL.txt"), &into.join("OFL.txt"))?;
        run::line(&format!("  {}/ ({} faces + OFL)", into.display(), faces.len()))?;
    }

    run::line("")?;
    run::line("family names in use (must match zz0-pulsar.gschema.override):")?;
    let (st, scanned) =
        run::stdout(run::cmd("fc-scan").args(["--format", "  %{family[0]}\\n"]).arg(&fonts).stderr(Stdio::null()));
    for family in scanned.lines().collect::<BTreeSet<_>>() {
        run::line(family)?;
    }
    if st != 0 {
        return Err(run::Exit(st));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_must_be_librsvgs() {
        assert!(has_rsvg("  MSVG  SVG  rw+  ImageMagick's own SVG\n     SVG  SVG  rw+   Scalable Vector Graphics (RSVG 2.60.0)\n"));
        assert!(has_rsvg("     svg  rw+   (rsvg 2.60.0)\n"));
        assert!(!has_rsvg("     SVG  SVG  rw+   Scalable Vector Graphics (XML 2.9)\n"));
        assert!(!has_rsvg("rsvg svg\n"));
        assert!(!has_rsvg("SVG\nRSVG\n"));
    }
}
