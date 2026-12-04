//! The theme card, shared by the picker and the welcome app.
//!
//! Each card wears its own theme: the wallpaper that theme ships, its palette
//! as dots over the picture, and a caption band painted in that theme's
//! background and text colors, so the grid previews every theme at once
//! rather than showing sixteen copies of whichever one is applied.
//!
//! ```ignore
//! pulsar_theme_cards::install_css();
//! let card = pulsar_theme_cards::ThemeCard::new(&theme, true, 300, None)?;
//! ```
//!
//! Wallpapers are JPEG XL, which GTK's own loaders cannot read: they go
//! through gdk-pixbuf (glycin), at card size, off the main thread, and fade
//! in when ready.
//!
//! Everything a card shows is decided by the plain functions here (its
//! stylesheet, the variant it previews, its wallpaper, dots and chips), so
//! the tests check them without a display; `ThemeCard` only builds the
//! widgets from them.
//! (Port of scripts/pulsar_theme_cards.py; same widgets, CSS classes,
//! stylesheets and loading.)

use gtk::prelude::*;
use gtk::{gdk, glib};
use pulsar_theme::{Color, Error, Theme, Variant};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

pub const THUMB_W: i32 = 640;
pub const DOTS: [&str; 8] = ["accent", "red", "orange", "yellow", "green", "cyan", "blue", "magenta"];

pub const CSS: &str = "
flowboxchild.pt-child { padding: 0; border-radius: 18px; background: none; outline: none; }
flowboxchild.pt-child:selected { background: none; }
.pt-card { border-radius: 16px; box-shadow: 0 1px 2px rgba(0,0,0,.18), 0 6px 18px rgba(0,0,0,.14);
           transition: box-shadow 160ms ease-out; }
flowboxchild.pt-child:hover .pt-card { box-shadow: 0 0 0 2px alpha(currentColor, .25), 0 10px 26px rgba(0,0,0,.22); }
flowboxchild.pt-child:focus-visible .pt-card,
flowboxchild.pt-child:selected:focus-within .pt-card,
flowboxchild.pt-child:selected .pt-card { box-shadow: 0 0 0 3px var(--accent-bg-color), 0 10px 26px rgba(0,0,0,.22); }
.pt-wall { border-radius: 16px 16px 0 0; opacity: 0; transition: opacity 260ms ease-out; }
.pt-wall.loaded { opacity: 1; }
.pt-dots { margin: 10px; padding: 5px 7px; border-radius: 999px; background: rgba(0,0,0,.38); }
.pt-dot { min-width: 12px; min-height: 12px; border-radius: 999px; box-shadow: inset 0 0 0 1px rgba(255,255,255,.22); }
.pt-badge { margin: 10px; padding: 3px 10px; border-radius: 999px; font-weight: 700; font-size: 0.82em; }
.pt-band { border-radius: 0 0 16px 16px; padding: 12px 14px 13px; }
.pt-name { font-weight: 800; font-size: 1.08em; }
.pt-meta { font-size: 0.86em; }
.pt-chip { padding: 1px 8px; border-radius: 999px; font-size: 0.78em; font-weight: 700; }
.pt-busy { border-radius: 16px; background: rgba(0,0,0,.45); }
";

thread_local! {
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
    // the CSS provider each theme's cards use, by slug
    static PROVIDERS: RefCell<HashMap<String, gtk::CssProvider>> = RefCell::new(HashMap::new());
}

/// The shared stylesheet, once per process, for the default display.
pub fn install_css() {
    if INSTALLED.get() {
        return;
    }
    let prov = gtk::CssProvider::new();
    prov.load_from_string(CSS);
    if let Some(d) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&d, &prov, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    INSTALLED.set(true);
}

/// The variant to preview: what Dark Style says (`scheme`), if the theme has
/// both. `scheme` is asked only then, as the original ran gsettings only then.
pub fn mode_with(th: &Theme, scheme: impl FnOnce() -> Result<String, Error>) -> Result<String, Error> {
    if th.variants.len() > 1 {
        let m = scheme()?;
        if th.has(&m) {
            return Ok(m);
        }
    }
    Ok(th.prefer.clone())
}

/// mode_for(pt, th): the variant to preview, Dark Style asked through the engine
pub fn mode_for(th: &Theme) -> Result<String, Error> {
    mode_with(th, pulsar_theme::current_scheme)
}

/// The variant a card previews: `mode` when the caller tracks Dark Style
/// itself (the welcome) and the theme has it; otherwise mode_for.
pub fn card_mode(th: &Theme, mode: Option<&str>, scheme: impl FnOnce() -> Result<String, Error>) -> Result<String, Error> {
    match mode {
        Some(m) if th.has(m) => Ok(m.to_string()),
        _ => mode_with(th, scheme),
    }
}

/// _hexa(c, a): the color as CSS rgba(), the alpha as Python prints a float
pub fn hexa(c: &Color, a: f64) -> String {
    use pulsar_theme::pyfmt::{repr, round_int};
    format!("rgba({}, {}, {}, {})", round_int(c.r * 255.0), round_int(c.g * 255.0), round_int(c.b * 255.0), repr(a))
}

fn key(v: &Variant, k: &str) -> Result<Color, Error> {
    v.get(k).ok_or_else(|| Error { name: "KeyError".into(), msg: format!("'{k}'"), exit: None })
}

/// The badge's text color: the theme's accent_fg, or whichever of its
/// background and foreground a light or dark accent needs.
pub fn accent_fg(v: &Variant) -> Result<Color, Error> {
    let (bg, fg, acc) = (key(v, "background")?, key(v, "foreground")?, key(v, "accent")?);
    Ok(accent_fg_of(v.get("accent_fg"), bg, fg, acc))
}

/// `v.p.get("accent_fg") or (bg if sum((acc.r, acc.g, acc.b)) > 1.5 else fg)`
pub fn accent_fg_of(own: Option<Color>, bg: Color, fg: Color, acc: Color) -> Color {
    match own {
        Some(c) => c,
        None if pulsar_theme::pyfmt::sum([acc.r, acc.g, acc.b]) > 1.5 => bg,
        None => fg,
    }
}

/// A card's own colors, scoped by its theme's slug class.
pub fn card_css(slug: &str, v: &Variant) -> Result<String, Error> {
    let (bg, fg, acc) = (key(v, "background")?, key(v, "foreground")?, key(v, "accent")?);
    let acc_fg = accent_fg(v)?;
    let (bg, fgh) = (bg.hex(), fg.hex());
    Ok(format!(
        "
.pt-{slug} {{ background-color: {bg}; }}
.pt-{slug} .pt-art {{ background-image: radial-gradient(circle at 30% 70%, {}, {bg} 70%);
                         border-radius: 16px 16px 0 0; }}
.pt-{slug} .pt-band {{ background-color: {bg}; }}
.pt-{slug} .pt-name {{ color: {fgh}; }}
.pt-{slug} .pt-meta {{ color: {}; }}
.pt-{slug} .pt-chip {{ color: {fgh}; background-color: {}; }}
.pt-{slug} .pt-badge {{ color: {}; background-color: {}; }}
",
        hexa(&acc, 0.45),
        hexa(&fg, 0.62),
        hexa(&fg, 0.10),
        acc_fg.hex(),
        acc.hex(),
    ))
}

/// The wallpaper a card shows: the previewed mode's first, else the dark
/// one's, else the light one's (whether it exists is the caller's check).
pub fn wallpaper(th: &Theme, mode: &str) -> Option<PathBuf> {
    [th.wallpapers(mode), th.wallpapers("dark"), th.wallpapers("light")]
        .into_iter()
        .find(|w| !w.is_empty())
        .map(|w| w[0].clone())
}

/// The palette dots, in DOTS order, the ones the variant lacks left out.
pub fn dots(v: &Variant) -> Vec<Color> {
    DOTS.iter().filter_map(|k| v.get(k)).collect()
}

/// The chips beside the name: "Dark" and "Light", for the variants it has.
pub fn chips(th: &Theme) -> Vec<&'static str> {
    [("dark", "Dark"), ("light", "Light")].into_iter().filter(|(m, _)| th.has(m)).map(|(_, l)| l).collect()
}

/// The picture's height for a card `width` wide: 16:10, round() as Python's.
pub fn picture_height(width: i32) -> i32 {
    pulsar_theme::pyfmt::round_int(width as f64 * 10.0 / 16.0) as i32
}

/// One theme's card: a vertical box (CSS classes pt-card and pt-<slug>).
#[derive(Clone)]
pub struct ThemeCard {
    pub widget: gtk::Box,
    pub theme: Rc<Theme>,
    pub pic: gtk::Picture,
    pub busy: gtk::Box,
}

impl ThemeCard {
    /// ThemeCard(pt, th, current, width, mode). `mode` lets a caller that
    /// tracks Dark Style itself (the welcome) say which variant to preview;
    /// a one-sided theme ignores it. Err is what the engine raised asking
    /// for Dark Style, or a palette without a color the card needs.
    #[allow(deprecated)] // Gtk.Spinner and Gdk.Texture.new_for_pixbuf, as the original used them
    pub fn new(th: &Theme, current: bool, width: i32, mode: Option<&str>) -> Result<ThemeCard, Error> {
        let widget = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["pt-card".to_string(), format!("pt-{}", th.slug)])
            .build();
        let mode = card_mode(th, mode, pulsar_theme::current_scheme)?;
        let v = th.get_variant(&mode).ok_or_else(|| Error { name: "KeyError".into(), msg: format!("'{mode}'"), exit: None })?;
        // Per-card colors: a provider per card, scoped by its slug class.
        let prov = gtk::CssProvider::new();
        prov.load_from_string(&card_css(&th.slug, v)?);
        // one per theme for the display, replaced when cards are made again
        // (the welcome makes them again on every Dark Style flip and pick)
        if let Some(d) = gdk::Display::default() {
            PROVIDERS.with_borrow_mut(|ps| {
                if let Some(old) = ps.remove(&th.slug) {
                    gtk::style_context_remove_provider_for_display(&d, &old);
                }
                gtk::style_context_add_provider_for_display(&d, &prov, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
                ps.insert(th.slug.clone(), prov);
            });
        }

        let art = gtk::Overlay::builder().css_classes(["pt-art"]).build();
        let pic = gtk::Picture::builder().css_classes(["pt-wall"]).content_fit(gtk::ContentFit::Cover).can_shrink(true).build();
        pic.set_size_request(width, picture_height(width));
        art.set_child(Some(&pic));
        if let Some(wp) = wallpaper(th, &mode) {
            if wp.exists() {
                load_thumb(&pic, wp);
            }
        }

        let dots_box = gtk::Box::builder()
            .spacing(5)
            .css_classes(["pt-dots"])
            .halign(gtk::Align::Start)
            .valign(gtk::Align::End)
            .build();
        for c in dots(v) {
            let d = gtk::DrawingArea::builder().content_width(12).content_height(12).css_classes(["pt-dot"]).build();
            d.set_draw_func(move |_a, cr, w, h| {
                cr.arc(w as f64 / 2.0, h as f64 / 2.0, w.min(h) as f64 / 2.0, 0.0, 6.2832);
                cr.set_source_rgb(c.r, c.g, c.b);
                let _ = cr.fill();
            });
            dots_box.append(&d);
        }
        art.add_overlay(&dots_box);
        if current {
            let badge = gtk::Label::builder()
                .label("Current")
                .css_classes(["pt-badge"])
                .halign(gtk::Align::End)
                .valign(gtk::Align::Start)
                .build();
            art.add_overlay(&badge);
        }
        let busy = gtk::Box::builder()
            .css_classes(["pt-busy"])
            .visible(false)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Fill)
            .build();
        let sp = gtk::Spinner::builder()
            .spinning(true)
            .width_request(32)
            .height_request(32)
            .hexpand(true)
            .vexpand(true)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        busy.append(&sp);
        art.add_overlay(&busy);
        widget.append(&art);

        let band = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .css_classes(["pt-band"])
            .build();
        let top = gtk::Box::builder().spacing(8).build();
        top.append(
            &gtk::Label::builder()
                .label(th.name.as_str())
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["pt-name"])
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
        for chip in chips(th) {
            top.append(&gtk::Label::builder().label(chip).css_classes(["pt-chip"]).build());
        }
        band.append(&top);
        band.append(
            &gtk::Label::builder()
                .label(th.author.as_str())
                .xalign(0.0)
                .css_classes(["pt-meta"])
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
        widget.append(&band);
        Ok(ThemeCard { widget, theme: Rc::new(th.clone()), pic, busy })
    }

    pub fn set_busy(&self, on: bool) {
        self.busy.set_visible(on);
    }
}

/// The wallpaper at card size, read on a thread of its own; shown (and
/// faded in by the "loaded" class) from an idle once it is ready, as the
/// original's GLib.idle_add(done). One that does not load leaves the card's
/// gradient.
#[allow(deprecated)]
fn load_thumb(pic: &gtk::Picture, path: PathBuf) {
    let (tx, rx) = futures_channel::oneshot::channel::<gdk::Texture>();
    std::thread::spawn(move || {
        if let Ok(pb) = gdk_pixbuf::Pixbuf::from_file_at_scale(&path, THUMB_W, -1, true) {
            let _ = tx.send(gdk::Texture::for_pixbuf(&pb));
        }
    });
    let pic = pic.clone();
    glib::MainContext::default().spawn_local(async move {
        if let Ok(tex) = rx.await {
            glib::idle_add_local_once(move || {
                pic.set_paintable(Some(&tex));
                pic.add_css_class("loaded");
            });
        }
    });
}

#[cfg(test)]
mod tests;
