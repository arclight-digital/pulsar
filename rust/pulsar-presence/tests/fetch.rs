//! Getting Discord's list by every kind of URL urllib took (but ftp), and
//! saying what went wrong as urllib said it. The expected text is what the
//! image's python3 (3.15) printed for the same URLs (urlopen(...).read(),
//! or str() of what it raised); none of these needs a network.

mod common;

use pulsar_presence::fetch::{env_proxy, gai_text};
use pulsar_presence::fetch;

#[test]
fn data_urls_are_read_as_urllib_reads_them() {
    assert_eq!(fetch("data:,%5B1%5D").unwrap(), b"[1]");
    // the fragment is part of the data
    assert_eq!(fetch("data:,[1]#x").unwrap(), b"[1]#x");
    assert_eq!(fetch("data:application/json;base64,WzEsMl0=").unwrap(), b"[1,2]");
    // binascii skips what isn't base64
    assert_eq!(fetch("data:;base64,W z E s M l 0 =").unwrap(), b"[1,2]");
    assert_eq!(fetch("data:;base64,WzEsMl0").unwrap_err(), "Incorrect padding");
    assert_eq!(
        fetch("data:;base64,WzEsM").unwrap_err(),
        "Invalid base64-encoded string: number of data characters (5) cannot be 1 more than a multiple of 4"
    );
    assert_eq!(
        fetch("data:;base64,W").unwrap_err(),
        "Invalid base64-encoded string: number of data characters (1) cannot be 1 more than a multiple of 4"
    );
    assert_eq!(fetch("data:nocomma").unwrap_err(), "not enough values to unpack (expected 2, got 1)");
}

#[test]
fn file_urls_drop_the_query_and_fragment_and_take_only_this_machine() {
    let f = common::Fixture::new("fileurl");
    std::fs::write(f.dir.join("a b.json"), "[1]").unwrap();
    let d = f.dir.display();
    for url in [
        format!("<URL:file://{d}/a%20b.json>"),
        format!("file://{d}/a%20b.json?x=1#frag"),
        format!("file://localhost{d}/a%20b.json"),
        format!("FILE:{d}/a%20b.json"),
    ] {
        assert_eq!(fetch(&url).unwrap(), b"[1]", "{url}");
    }
    assert_eq!(
        fetch(&format!("file://{d}/missing.json")).unwrap_err(),
        format!("<urlopen error [Errno 2] No such file or directory: '{d}/missing.json'>")
    );
    assert_eq!(fetch(&format!("file://{d}")).unwrap_err(), format!("<urlopen error [Errno 21] Is a directory: '{d}'>"));
    assert_eq!(
        fetch(&format!("file://elsewhere.invalid{d}/a%20b.json")).unwrap_err(),
        "<urlopen error file:// scheme is supported only on localhost>"
    );
}

#[test]
fn urls_urllib_had_no_handler_for_are_said_as_it_said_them() {
    assert_eq!(fetch("gopher://x/y").unwrap_err(), "<urlopen error unknown url type: gopher>");
    assert_eq!(fetch("nourl").unwrap_err(), "unknown url type: 'nourl'");
    assert_eq!(fetch("/abs/path").unwrap_err(), "unknown url type: '/abs/path'");
    assert_eq!(fetch("http:///x").unwrap_err(), "<urlopen error no host given>");
    assert_eq!(fetch("https://").unwrap_err(), "<urlopen error no host given>");
}

/// An environment of just `vars`.
fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let vars: Vec<(String, String)> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    move |k| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
}

#[test]
fn the_proxy_is_the_one_urllib_would_take_from_the_environment() {
    let host = "discord.com";
    assert_eq!(env_proxy("https", host, &env(&[])), None);
    assert_eq!(env_proxy("https", host, &env(&[("HTTPS_PROXY", "http://p:3128")])).as_deref(), Some("http://p:3128"));
    // lowercase wins, and set but empty means none
    assert_eq!(
        env_proxy("https", host, &env(&[("HTTPS_PROXY", "http://up:1"), ("https_proxy", "http://low:2")])).as_deref(),
        Some("http://low:2")
    );
    assert_eq!(env_proxy("https", host, &env(&[("HTTPS_PROXY", "http://up:1"), ("https_proxy", "")])), None);
    // only the scheme's own: no ALL_PROXY, no http_proxy for https
    assert_eq!(env_proxy("https", host, &env(&[("ALL_PROXY", "http://a:1"), ("http_proxy", "http://h:1")])), None);
    // CGI's REQUEST_METHOD keeps HTTP_PROXY out, not http_proxy
    assert_eq!(env_proxy("http", host, &env(&[("HTTP_PROXY", "http://u:1"), ("REQUEST_METHOD", "GET")])), None);
    assert_eq!(
        env_proxy("http", host, &env(&[("http_proxy", "http://l:1"), ("REQUEST_METHOD", "GET")])).as_deref(),
        Some("http://l:1")
    );
    // no_proxy: the host, a domain it is in (leading dots ignored), or *
    for no in ["discord.com", ".discord.com", "x.org, com", "*", "DISCORD.COM"] {
        assert_eq!(env_proxy("https", host, &env(&[("https_proxy", "http://p:1"), ("no_proxy", no)])), None, "{no}");
    }
    assert_eq!(
        env_proxy("https", host, &env(&[("https_proxy", "http://p:1"), ("no_proxy", "cord.com,x.org")])).as_deref(),
        Some("http://p:1")
    );
    assert_eq!(env_proxy("https", "discord.com:443", &env(&[("https_proxy", "http://p:1"), ("NO_PROXY", "discord.com")])), None);
}

#[test]
fn a_failed_lookup_is_said_as_pythons_gaierror() {
    // what Rust's std makes of getaddrinfo's EAI_AGAIN and EAI_NONAME
    let e = std::io::Error::other("failed to lookup address information: Temporary failure in name resolution");
    assert_eq!(gai_text(&e).as_deref(), Some("[Errno -3] Temporary failure in name resolution"));
    let e = std::io::Error::other("failed to lookup address information: Name or service not known");
    assert_eq!(gai_text(&e).as_deref(), Some("[Errno -2] Name or service not known"));
    assert_eq!(gai_text(&std::io::Error::other("something else")), None);
}
