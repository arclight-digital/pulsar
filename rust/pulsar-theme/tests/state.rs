//! The engine's own state and the files it reads besides themes, where
//! the original's Python decides what happens: the picker shortcut init
//! records when its commit fails, the schema XML `revert --to stock`
//! reads, current.json and the baseline manifest holding JSON that is not
//! a dict, and a coding agent's settings that are not JSON. The expected
//! text is the original's on the same files, in the image's Python 3.15.2.

mod common;
use common::*;

const PICKER: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/pulsar-theme-picker/";

/// init sets bound before tx.commit(): a commit that fails still reports
/// the shortcut as bound, and records it so.
#[test]
fn a_failed_picker_commit_still_reports_and_records_the_shortcut_as_bound() {
    let mut e = Env::new("st-init-commit");
    e.production();
    let picker = e.dir.join("picker");
    std::fs::write(&picker, "").unwrap();
    e.with_env("PULSAR_THEME_PICKER", picker.to_str().unwrap());
    e.with_env("DCONF_REFUSE", &format!("{PICKER}name"));
    let o = e.ok(&["init"]);
    assert!(o.stderr.contains(&format!(
        "pulsar-theme: picker shortcut not set: Command [\"dconf\", \"write\", \"{PICKER}name\", \"'Open Themes'\"] returned non-zero exit status 1."
    )), "{}", o.stderr);
    assert!(o.stderr.contains("pulsar-theme: commit failed ("), "{}", o.stderr);
    assert!(o.stdout.lines().any(|l| l == "pulsar-theme: picker shortcut Super+T"), "{}", o.stdout);
    assert!(e.read(&e.state.join("init.json")).contains("\"shortcut\": \"<Super>t\""));
    assert_eq!(e.read(&e.state.join("welcome.pending")), "{\"shortcut\":\"<Super>t\"}");
    // the rollback took the binding back out
    assert_eq!(e.dkey(&format!("{PICKER}binding")), "");
}

fn schemas(e: &Env, name: &str, xml: &[u8]) -> std::path::PathBuf {
    let d = e.dir.join(name);
    mkdirs(&d.join("glib-2.0/schemas"));
    std::fs::write(d.join("glib-2.0/schemas/t.gschema.xml"), xml).unwrap();
    d
}

/// revert --to stock reads the default out of the schema XML as
/// ElementTree reads it, a DOCTYPE's entities and a Latin-1 file included.
#[test]
fn stock_defaults_come_from_schema_xml_with_entities_or_text_past_ascii() {
    for (name, xml, want) in [
        (
            "doctype",
            b"<?xml version=\"1.0\"?><!DOCTYPE schemalist [ <!ENTITY acc \"'teal'\"> ]><schemalist><schema id=\"org.gnome.desktop.interface\"><key name=\"accent-color\"><default>&acc;</default></key></schema></schemalist>".to_vec(),
            "'teal'",
        ),
        (
            "utf8",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<schemalist><schema id=\"org.gnome.desktop.interface\"><key name=\"accent-color\"><default>'r\u{e9}d'</default></key></schema></schemalist>".as_bytes().to_vec(),
            "'r\u{e9}d'",
        ),
    ] {
        let mut e = Env::new(&format!("st-stock-{name}"));
        e.production();
        e.with_env("GS_DEFAULT", "'imagedefault'");
        e.ok(&["set", "nord", "--no-restart"]);
        let d = schemas(&e, name, &xml);
        e.with_env("XDG_DATA_DIRS", d.to_str().unwrap());
        let o = e.ok(&["revert", "--to", "stock"]);
        assert!(o.stdout.contains(&format!("  stock    /org/gnome/desktop/interface/accent-color = {want}  (image default was 'imagedefault')")), "{name}: {}", o.all());
        assert_eq!(e.dkey("/org/gnome/desktop/interface/accent-color"), want, "{name}");
    }
}

/// A schema file that is not UTF-8 stops revert before it changes
/// anything, never partway.
#[test]
fn a_schema_that_is_not_utf8_stops_revert_before_any_change() {
    let mut e = Env::new("st-stock-cp1252");
    e.ok(&["set", "nord", "--no-restart"]);
    let d = schemas(
        &e,
        "cp1252",
        b"<?xml version=\"1.0\" encoding=\"windows-1252\"?><schemalist><schema id=\"org.gnome.desktop.interface\"><key name=\"accent-color\"><default>'r\x80d'</default></key></schema></schemalist>",
    );
    e.with_env("XDG_DATA_DIRS", d.to_str().unwrap());
    let before = (e.read(&e.fake_path()), e.read(&e.gtk4()));
    let o = e.run(&["revert", "--to", "stock"]);
    assert_eq!(o.status, 1);
    assert_eq!(
        o.stderr,
        format!("pulsar-theme: {}/glib-2.0/schemas/t.gschema.xml: the XML is not UTF-8; nothing was reverted\n", d.display())
    );
    assert_eq!((e.read(&e.fake_path()), e.read(&e.gtk4())), before);
    // --to image reads no schema
    e.ok(&["revert", "--to", "image"]);
}

/// A schema file roxmltree refuses ends revert with the file and the reason
/// on one line, not with a default taken as missing.
#[test]
fn a_schema_that_is_not_well_formed_ends_revert_with_the_file_and_the_reason() {
    let mut e = Env::new("st-stock-malformed");
    e.ok(&["set", "nord", "--no-restart"]);
    let d = schemas(
        &e,
        "malformed",
        b"<schemalist><schema id=\"org.gnome.desktop.interface\"><key name=\"accent-color\"><default>'red'</key></schema></schemalist>",
    );
    e.with_env("XDG_DATA_DIRS", d.to_str().unwrap());
    let o = e.run(&["revert", "--to", "stock"]);
    assert_eq!(o.status, 1);
    let line = format!("pulsar-theme: {}/glib-2.0/schemas/t.gschema.xml: expected 'default' tag, not 'key' at 1:93\n", d.display());
    assert!(o.stderr.ends_with(&line), "{}", o.stderr);
    assert_eq!(o.stderr.lines().filter(|l| l.starts_with("pulsar-theme: ")).count(), 1, "{}", o.stderr);
}

fn current(e: &Env, json: &str) {
    mkdirs(&e.state);
    std::fs::write(e.state.join("current.json"), json).unwrap();
}

/// current.json that holds JSON but not a dict: what the original's
/// current_state() callers made of it.
#[test]
fn current_json_that_is_not_a_dict_reads_as_the_original_read_it() {
    let e = Env::new("st-current");
    for (json, out) in [("null", "null"), ("[]", "[]"), ("\"x\"", "\"x\""), ("1", "1")] {
        current(&e, json);
        let o = e.ok(&["current"]);
        assert_eq!(o.stdout, format!("{out}\n"));
    }
    for (json, err) in [
        ("null", "pulsar-theme: no theme applied"),
        ("[]", "pulsar-theme: no theme applied"),
        ("0", "pulsar-theme: no theme applied"),
        ("\"x\"", "TypeError: string indices must be integers, not 'str'"),
        ("[1]", "TypeError: list indices must be integers or slices, not str"),
        ("1.5", "TypeError: 'float' object is not subscriptable"),
        ("true", "TypeError: 'bool' object is not subscriptable"),
    ] {
        current(&e, json);
        let o = e.run(&["bg-next"]);
        assert_eq!((o.status, o.stderr.as_str()), (1, format!("{err}\n").as_str()), "{json}");
    }
    current(&e, "null");
    assert_eq!(e.run(&["next"]).stderr, "AttributeError: 'NoneType' object has no attribute 'get'\n");
    // NaN, and half of a surrogate pair, are not JSON
    current(&e, "NaN");
    assert_eq!(e.run(&["current"]).stderr, "json.decoder.JSONDecodeError: expected value at line 1 column 1\n");
    current(&e, "{\"theme\": \"\\ud800\", \"variant\": \"both\"}");
    assert_eq!(e.run(&["bg-next"]).stderr, "json.decoder.JSONDecodeError: unexpected end of hex escape at line 1 column 18\n");
}

/// The baseline manifest with a part that is not a dict: the error of the
/// call the original made on it.
#[test]
fn a_manifest_part_that_is_not_a_dict_is_the_originals_error() {
    let e = Env::new("st-manifest");
    let man = e.state.join("baseline/manifest.json");
    mkdirs(&e.state.join("baseline"));
    for (json, verb, err) in [
        ("{\"files\": [], \"keys\": {}}", "revert", "AttributeError: 'list' object has no attribute 'items'"),
        ("{\"files\": {}, \"keys\": []}", "revert", "AttributeError: 'list' object has no attribute 'items'"),
        ("{\"files\": {}, \"keys\": {}, \"inflight\": []}", "revert", "AttributeError: 'list' object has no attribute 'items'"),
        ("[]", "revert", "TypeError: pop expected at most 1 argument, got 2"),
        ("\"x\"", "revert", "AttributeError: 'str' object has no attribute 'pop'"),
        ("{\"files\": [], \"keys\": {}}", "set", "TypeError: list indices must be integers or slices, not str"),
        ("{\"files\": {}, \"keys\": \"x\"}", "set", "TypeError: 'str' object does not support item assignment"),
        ("{\"files\": {}, \"keys\": null}", "set", "TypeError: argument of type 'NoneType' is not a container or iterable"),
    ] {
        std::fs::write(&man, json).unwrap();
        let o = if verb == "set" { e.run(&["set", "nord", "--no-restart"]) } else { e.run(&[verb]) };
        assert_eq!(o.stderr.lines().last(), Some(err), "{json} {verb}: {}", o.stderr);
        assert_eq!(o.status, 1);
    }
}

/// A coding agent's settings that are not JSON: the warning names the
/// problem in serde_json's words.
#[test]
fn an_agent_settings_file_that_is_not_json_is_named_in_serde_jsons_words() {
    let e = Env::new("st-gemini");
    e.agent_homes();
    let f = e.home.join(".gemini/settings.json");
    for (text, why) in [
        ("{\"theme\": \"a\\x\"}", "invalid escape at line 1 column 14"),
        ("{\"theme\": \"a\u{1}b\"}", "control character (\\u0000-\\u001F) found while parsing a string at line 1 column 13"),
    ] {
        std::fs::write(&f, text).unwrap();
        let o = e.ok(&["set", "nord", "--no-restart"]);
        assert!(o.stderr.contains(&format!("pulsar-theme: {}: {why}; leaving it alone\n", f.display())), "{}", o.stderr);
        assert_eq!(e.read(&f), text);
    }
    // bytes that are not UTF-8: not JSON either, and never read lossily
    std::fs::write(&f, b"{\"theme\": \"a\xff\"}").unwrap();
    let o = e.ok(&["set", "nord", "--no-restart"]);
    assert!(o.stderr.contains(&format!("pulsar-theme: {} is not UTF-8; leaving it alone\n", f.display())), "{}", o.stderr);
    assert_eq!(std::fs::read(&f).unwrap(), b"{\"theme\": \"a\xff\"}");
}
