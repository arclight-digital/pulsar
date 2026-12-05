//! Discord's list: https and http through ureq with native-tls (the
//! system's OpenSSL and CA store), and file: for the tests' fixtures.

use std::io::Read;
use std::time::Duration;

pub const USER_AGENT: &str = "Pulsar presence (https://getpulsar.dev)";

/// For each connect, read and write, not the whole fetch (Discord's list
/// is about 13 MB, and a slow line still gets it).
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// The bytes at `url`, or what went wrong.
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    if let Some(path) = url.strip_prefix("file://") {
        return std::fs::read(path).map_err(|e| format!("{path}: {e}"));
    }
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(TIMEOUT))
        .timeout_per_read(Some(TIMEOUT))
        .timeout_per_write(Some(TIMEOUT))
        .user_agent(USER_AGENT)
        .build()
        .into();
    let resp = agent.get(url).call().map_err(|e| e.to_string())?;
    // read whole, with no cap: the list is past ureq's 10 MB default
    let mut body = Vec::new();
    resp.into_body().into_reader().read_to_end(&mut body).map_err(|e| e.to_string())?;
    Ok(body)
}
