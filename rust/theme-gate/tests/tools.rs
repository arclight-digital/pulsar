//! stock-states, sheet-filter-check and blur-kernel on inputs in a temp
//! folder. gtk-css-parse and the gate-* fixture apps load GTK, which needs a
//! display: they are checked in the gate's own session, never here.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("theme-gate-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write(p: &Path, s: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, s).unwrap();
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

// --- stock-states -----------------------------------------------------------

const STOCK: &str = "/* stock */
.button { background-color: #36363a; color: #fafafb; }
.button:hover, .button:active:hover { background-color: #3d3d41; }
.popup-menu-item:hover { background-color: rgba(255, 255, 255, 0.1); }
.toggle-switch:checked { background-color: -st-accent-color; }
#LookingGlass { background-color: #222226; }
.weird-new-thing { background-color: #123456; }
";

/// A checkout with this template, and the stock sheet beside it.
fn checkout(name: &str, template: &str) -> (PathBuf, PathBuf) {
    let d = tmp(name);
    write(&d.join("ck/system_files/usr/share/pulsar/theme/templates/gnome-shell.css"), template);
    write(&d.join("stock.css"), STOCK);
    (d.join("ck"), d.join("stock.css"))
}

fn stock_states(ck: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_stock-states")).args(args).env_clear().env("PULSAR_CHECKOUT", ck).output().unwrap()
}

#[test]
fn check_lists_every_stock_grey_the_sheet_leaves_and_why_it_fails() {
    let (ck, stock) = checkout("check", ".button { background-color: {{accent}}; }\n");
    let o = stock_states(&ck, &["check", stock.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    // .button is named; its states, the unnamed control, the text and the
    // accent are not; Looking Glass is allowed and a white wash is no grey
    assert_eq!(
        out(&o),
        ".button (text)  <- stock #fafafb\n\
         .button:active:hover  <- stock #3d3d41\n\
         .button:hover  <- stock #3d3d41\n\
         .toggle-switch:checked (background-color, accent)  <- stock -st-accent-color\n\
         .weird-new-thing  <- stock #123456\n"
    );
    assert!(err(&o).starts_with("5 stock state(s) keep stock's grey; run `"), "{}", err(&o));
    assert!(err(&o).ends_with(" emit` and replace the block between the markers in gnome-shell.css\n"), "{}", err(&o));
}

#[test]
fn check_passes_a_sheet_that_names_them_all() {
    let (ck, stock) = checkout(
        "passes",
        ".button, .button:hover, .button:active:hover, .weird-new-thing, .toggle-switch:checked { background-color: #000; color: #fff; }\n",
    );
    let o = stock_states(&ck, &["check", stock.to_str().unwrap()]);
    assert_eq!((o.status.code(), out(&o), err(&o)), (Some(0), String::new(), String::new()));
}

#[test]
fn emit_refuses_a_selector_no_family_claims() {
    let (ck, stock) = checkout("orphan", "");
    let o = stock_states(&ck, &["emit", stock.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(err(&o), "no family claims these; add one to FAMILIES or TEXT_SPECIAL:\n  .weird-new-thing\n");
}

#[test]
fn emit_writes_the_block_by_family_and_state_without_the_old_one() {
    let d = tmp("emit");
    let ck = d.join("ck");
    // the old block names .button:hover; emit reads the sheet without it
    write(
        &ck.join("system_files/usr/share/pulsar/theme/templates/gnome-shell.css"),
        "/* BEGIN stock states (rust/theme-gate: stock-states emit) */\n.button:hover { background-color: red; }\n/* END stock states */\n.button { background-color: #000; }\n",
    );
    write(&d.join("stock.css"), ".button { background-color: #36363a; }\n.button:hover, .button:active:hover { background-color: #3d3d41; }\n.button:focus { box-shadow: inset 0 0 0 2px st-transparentize(-st-accent-color, 0.2) !important; }\n.button.default:focus { box-shadow: inset 0 0 0 2px st-transparentize(st-lighten(-st-accent-color, 30%), 0.2) !important; }\n.check-box:focus StBin { box-shadow: inset 0 0 0 2px st-transparentize(-st-accent-color, 0.65); }\n.message-close-button:hover { background-color: #3d3d41; }\n.flat.message-close-button:hover { background-color: #3d3d41; }\n.icon-button:checked { background-color: #3d3d41; color: st-transparentize(white, 0.35); }\n.toggle-switch:checked { background-color: -st-accent-color; }\n.toggle-switch:checked:hover { background-color: st-lighten(-st-accent-color, 5%); }\n.check-box:checked:active StIcon { background-color: st-darken(-st-accent-color, 7%); color: st-darken(-st-accent-fg-color, 7%); }\n.shell-link { color: st-lighten(-st-accent-color, 20%); }\n");
    let o = stock_states(&ck, &["emit", d.join("stock.css").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(
        out(&o),
        "/* BEGIN stock states (rust/theme-gate: stock-states emit) */
/* Every selector stock paints in its own grey, restated at stock's own
   specificity: this sheet loads after stock's, so each wins on order. First
   in the sheet on purpose -- every hand-written rule below wins a tie with
   these (a checked quick toggle is also a .button, and stays the accent).
   Generated: edit FAMILIES in the script, not these lines. */
.button:hover,
.message-close-button:hover {
  background-color: rgba({{foreground_rgb}}, 0.16); }
.button:active:hover,
.icon-button:checked {
  background-color: rgba({{foreground_rgb}}, 0.22); }
.flat.message-close-button:hover {
  background-color: rgba({{foreground_rgb}}, 0.08); }
/* Text stock sets in its own foreground, in the theme's (TEXT_SPECIAL: the
   hues that mean something). */
.icon-button:checked {
  color: rgba({{foreground_rgb}}, 0.65); }
/* Stock's accent fills, in the theme's accent rather than the nearest of
   GNOME's named ones (ACCENT). */
.check-box:checked:active StIcon {
  background-color: {{accent_active}}; }
.check-box:checked:active StIcon {
  color: {{accent_fg}}; }
.shell-link {
  color: {{accent_text}}; }
.toggle-switch:checked {
  background-color: {{accent}}; }
.toggle-switch:checked:hover {
  background-color: {{accent_hover}}; }
/* Keyboard focus rings and drop targets, contrast-verified in every theme
   (focus_ring on neutral controls, accent_fg on accent-filled ones). */
.button.default:focus {
  box-shadow: inset 0 0 0 2px {{accent_fg}} !important; }
.button:focus {
  box-shadow: inset 0 0 0 2px {{focus_ring}} !important; }
.check-box:focus StBin {
  box-shadow: inset 0 0 0 2px {{focus_ring}}; }
/* END stock states */
"
    );
}

#[test]
fn an_unknown_mode_prints_the_usage() {
    let (ck, stock) = checkout("usage", "");
    let o = stock_states(&ck, &["frob", stock.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(out(&o).starts_with("stock-states check [stock.css...]"), "{}", out(&o));
}

// --- sheet-filter-check -----------------------------------------------------

const CSS: &str = "@media (prefers-color-scheme: light) {
:root {
  --popover-bg-color: alpha(#ffffff, 0.5);
}
}
@media (prefers-color-scheme: dark) {
:root {
  --popover-bg-color: alpha(#1a1e38, 0.5);
}
}
";

fn filter(id: &str, first: &str, mid: [&str; 3]) -> String {
    let ramp = |m: &str| format!("0 {m} 1");
    format!(
        "<filter id=\"{id}\">{first}<feComponentTransfer result=\"glass\"><feFuncR type=\"table\" tableValues=\"{}\"/><feFuncG type=\"table\" tableValues=\"{}\"/><feFuncB type=\"table\" tableValues=\"{}\"/></feComponentTransfer></filter>",
        ramp(mid[0]),
        ramp(mid[1]),
        ramp(mid[2])
    )
}

const OVER: &str = "<feFlood flood-color=\"#fff\"/><feComposite in=\"SourceGraphic\" operator=\"over\"/>";
const DARK: [&str; 3] = ["0.102", "0.1176", "0.2196"];

fn svg(filters: &[String]) -> String {
    format!("<svg xmlns=\"http://www.w3.org/2000/svg\">{}</svg>", filters.concat())
}

fn sfc(name: &str, svg_text: &str, css: &str) -> Output {
    let d = tmp(name);
    write(&d.join("f.svg"), svg_text);
    write(&d.join("gtk.css"), css);
    Command::new(env!("CARGO_BIN_EXE_sheet-filter-check"))
        .args([d.join("f.svg"), d.join("gtk.css")])
        .env_clear()
        .output()
        .unwrap()
}

#[test]
fn filters_that_lay_the_page_over_the_surface_color_pass() {
    let good = svg(&[filter("light-popover", OVER, ["1", "1", "1"]), filter("dark-popover", OVER, DARK)]);
    let o = sfc("good", &good, CSS);
    assert_eq!((o.status.code(), out(&o)), (Some(0), "ok\n".into()));
}

#[test]
fn each_broken_filter_is_named_with_what_is_wrong() {
    let s = svg(&[
        filter("light-popover", "<feFlood/><feComposite operator=\"in\"/>", ["1", "1", "1"]),
        filter("dark-popover", OVER, ["0.5", "0.5", "0.5"]),
    ]);
    let o = sfc("broken", &s, CSS);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        out(&o),
        "light-popover: does not start by laying the page over the window's color\n\
         dark-popover: ramp middle [0.5, 0.5, 0.5] is not the popover color [0.10196078431372549, 0.11764705882352941, 0.2196078431372549]\n"
    );
    // one filter, no ramp, too many table entries, and a ramp running light to dark
    let big = format!(
        "<filter id=\"light-popover\">{OVER}<feComponentTransfer result=\"t\"><feFuncR type=\"table\" tableValues=\"{}\"/></feComponentTransfer></filter>",
        "0 ".repeat(33)
    );
    let o = sfc("big", &svg(&[big]), CSS);
    assert_eq!(out(&o), "only 1 filters\nlight-popover: t: 33 table entries, GTK takes 32\nlight-popover: no ramp\n");
    let down = filter("dark-popover", OVER, DARK).replace("0 0.102 1", "1 0.102 0");
    let o = sfc("down", &svg(&[filter("light-popover", OVER, ["1", "1", "1"]), down]), CSS);
    assert_eq!(out(&o), "dark-popover: ramp does not run dark to light\n");
}

// --- blur-kernel ------------------------------------------------------------

#[test]
fn blur_kernel_measures_glass_js_kernel_as_it_says() {
    // glass.js: two levels 1.85 apart, 11.0 at 1x (width x 2 / scale)
    let o = Command::new(env!("CARGO_BIN_EXE_blur-kernel")).args(["2", "1.85", "1"]).env_clear().output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(out(&o), "levels 2 offset 1.85 @1.0x: width  5.48  unevenness   6.0%\n");
}
