//! The theme card, shared by the picker and the welcome app.
//!
//! Each card wears its own theme: the wallpaper that theme ships, its palette
//! as dots over the picture, and a caption band painted in that theme's
//! background and text colors, so the grid previews every theme at once
//! rather than showing sixteen copies of whichever one is applied.
//!
//! ```text
//! pulsar_theme_cards::install_css();
//! let card = pulsar_theme_cards::ThemeCard::new(&theme, true, 300, None);
//! flow.append(card.widget());
//! ```
//!
//! Wallpapers are JPEG XL, which GTK's own loaders cannot read: they go
//! through gdk-pixbuf (glycin), at card size, off the main thread, and fade
//! in when ready.
//! (Port of scripts/pulsar_theme_cards.py; same widgets, classes and CSS.)

use gtk::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib};
use pulsar_theme::{Color, Theme};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;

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

/// The cards' shared CSS, once for the display.
pub fn install_css() {
    if INSTALLED.with(Cell::get) {
        return;
    }
    let prov = gtk::CssProvider::new();
    prov.load_from_string(CSS);
    if let Some(d) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&d, &prov, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    INSTALLED.with(|i| i.set(true));
}

/// The variant to preview: what Dark Style says, if the theme has both.
pub fn mode_for(th: &Theme) -> String {
    if th.variants.len() > 1 {
        if let Ok(m) = pulsar_theme::current_scheme() {
            if th.has(&m) {
                return m;
            }
        }
    }
    th.prefer.clone()
}

/// round(), as Python's: halves to the even neighbour
fn py_round(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// `rgba(r, g, b, a)`; `a` is the alpha as the original's f-string printed
/// it (.45 is "0.45", .10 is "0.1")
pub fn hexa(c: &Color, a: &str) -> String {
    format!("rgba({}, {}, {}, {})", py_round(c.r * 255.0), py_round(c.g * 255.0), py_round(c.b * 255.0), a)
}

/// The variant a card previews: `mode` when the theme has it, else mode_for().
pub fn card_mode(th: &Theme, mode: Option<&str>) -> String {
    match mode {
        Some(m) if th.has(m) => m.to_string(),
        _ => mode_for(th),
    }
}

/// Per-card colors: the CSS of a provider per card, scoped by its slug class.
pub fn card_css(th: &Theme, mode: &str) -> String {
    let v = th.variant(mode);
    let (bg, fg, acc) = (v["background"], v["foreground"], v["accent"]);
    let acc_fg = v.get("accent_fg").unwrap_or(if acc.r + acc.g + acc.b > 1.5 { bg } else { fg });
    let s = &th.slug;
    format!(
        "
.pt-{s} {{ background-color: {bg}; }}
.pt-{s} .pt-art {{ background-image: radial-gradient(circle at 30% 70%, {art}, {bg} 70%);
                         border-radius: 16px 16px 0 0; }}
.pt-{s} .pt-band {{ background-color: {bg}; }}
.pt-{s} .pt-name {{ color: {fg}; }}
.pt-{s} .pt-meta {{ color: {meta}; }}
.pt-{s} .pt-chip {{ color: {fg}; background-color: {chip}; }}
.pt-{s} .pt-badge {{ color: {accfg}; background-color: {acc}; }}
",
        bg = bg.hex(),
        fg = fg.hex(),
        acc = acc.hex(),
        accfg = acc_fg.hex(),
        art = hexa(&acc, "0.45"),
        meta = hexa(&fg, "0.62"),
        chip = hexa(&fg, "0.1"),
    )
}

/// The wallpaper a card shows: the mode's first, else dark's, else light's.
pub fn card_wallpaper(th: &Theme, mode: &str) -> Option<PathBuf> {
    let walls = [th.wallpapers(mode), th.wallpapers("dark"), th.wallpapers("light")]
        .into_iter()
        .find(|w| !w.is_empty())?;
    walls.first().cloned()
}

/// The decoded thumbnail, as plain bytes: a Pixbuf can't cross threads.
struct Thumb {
    bytes: glib::Bytes,
    width: i32,
    height: i32,
    stride: usize,
    alpha: bool,
}

fn load_thumb(pic: &gtk::Picture, path: PathBuf) {
    let pic = pic.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let t = gio::spawn_blocking(move || {
            let pb = gdk_pixbuf::Pixbuf::from_file_at_scale(&path, THUMB_W, -1, true).ok()?;
            Some(Thumb {
                bytes: pb.read_pixel_bytes(),
                width: pb.width(),
                height: pb.height(),
                stride: pb.rowstride() as usize,
                alpha: pb.has_alpha(),
            })
        })
        .await;
        let Ok(Some(t)) = t else { return };
        // shown from an idle, as the original's GLib.idle_add(done)
        glib::idle_add_local_once(move || {
            let Some(pic) = pic.upgrade() else { return };
            // Gdk.Texture.new_for_pixbuf: the pixbuf's bytes, unpremultiplied
            let fmt = if t.alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
            let tex = gdk::MemoryTexture::new(t.width, t.height, fmt, &t.bytes, t.stride);
            pic.set_paintable(Some(&tex));
            pic.add_css_class("loaded");
        });
    });
}

/// One theme's card: a vertical box classed `pt-card pt-<slug>`.
pub struct ThemeCard {
    root: gtk::Box,
    busy: gtk::Box,
    pub theme: Theme,
}

impl ThemeCard {
    /// `mode` lets a caller that tracks Dark Style itself (the welcome) say
    /// which variant to preview; a one-sided theme ignores it.
    pub fn new(th: &Theme, current: bool, width: i32, mode: Option<&str>) -> ThemeCard {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes([String::from("pt-card"), format!("pt-{}", th.slug)])
            .build();
        let mode = card_mode(th, mode);
        let v = th.variant(&mode);
        let prov = gtk::CssProvider::new();
        prov.load_from_string(&card_css(th, &mode));
        // one per theme for the display, replaced when cards are made again
        // (the welcome makes them again on every Dark Style flip and pick)
        if let Some(d) = gdk::Display::default() {
            PROVIDERS.with(|p| {
                let mut p = p.borrow_mut();
                if let Some(old) = p.remove(&th.slug) {
                    gtk::style_context_remove_provider_for_display(&d, &old);
                }
                gtk::style_context_add_provider_for_display(&d, &prov, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
                p.insert(th.slug.clone(), prov);
            });
        }

        let art = gtk::Overlay::builder().css_classes(["pt-art"]).build();
        let pic = gtk::Picture::builder()
            .css_classes(["pt-wall"])
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .build();
        pic.set_size_request(width, py_round(width as f64 * 10.0 / 16.0) as i32);
        art.set_child(Some(&pic));
        if let Some(wp) = card_wallpaper(th, &mode) {
            if wp.exists() {
                load_thumb(&pic, wp);
            }
        }

        let dots = gtk::Box::builder()
            .spacing(5)
            .css_classes(["pt-dots"])
            .halign(gtk::Align::Start)
            .valign(gtk::Align::End)
            .build();
        for k in DOTS {
            let Some(c) = v.get(k) else { continue };
            let d = gtk::DrawingArea::builder().content_width(12).content_height(12).css_classes(["pt-dot"]).build();
            d.set_draw_func(move |_a, cr, w, h| {
                let (w, h) = (w as f64, h as f64);
                cr.arc(w / 2.0, h / 2.0, w.min(h) / 2.0, 0.0, 6.2832);
                cr.set_source_rgb(c.r, c.g, c.b);
                let _ = cr.fill();
            });
            dots.append(&d);
        }
        art.add_overlay(&dots);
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
        #[allow(deprecated)]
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
        root.append(&art);

        let band = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).css_classes(["pt-band"]).build();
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
        for (m, cap) in [("dark", "Dark"), ("light", "Light")] {
            if th.has(m) {
                top.append(&gtk::Label::builder().label(cap).css_classes(["pt-chip"]).build());
            }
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
        root.append(&band);
        ThemeCard { root, busy, theme: th.clone() }
    }

    /// the card's widget, to put in a grid
    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn set_busy(&self, on: bool) {
        self.busy.set_visible(on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hexa_rounds_half_to_even_and_prints_the_alpha_as_given() {
        let c = Color { r: 0.5, g: 1.0, b: 0.0 };
        // 127.5 rounds to 128 (even), as Python's round()
        assert_eq!(hexa(&c, "0.1"), "rgba(128, 255, 0, 0.1)");
        assert_eq!(py_round(212.5), 212);
        assert_eq!(py_round(2.5), 2);
        assert_eq!(py_round(3.5), 4);
    }
}
