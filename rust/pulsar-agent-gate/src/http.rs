//! One POST to GitHub's API, through ureq with native-tls: an https://
//! address is checked against the system's OpenSSL certificate store.
//!
//! - 4xx and 5xx answers come back as answers, with their bodies.
//! - No redirect is followed: the request carries the user's token.
//! - The proxy is the one ureq reads from the environment.
//! - 60 seconds for the connection and for each read and write.

use std::io::Read;
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::Agent;

pub struct Response {
    pub code: u16,
    pub reason: String,
    pub body: Vec<u8>,
}

/// The answer, whatever its status; Err is why there was none, in ureq's words.
pub fn post(url: &str, headers: &[(&str, String)], body: &[u8], timeout: Duration) -> Result<Response, String> {
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    let agent: Agent = Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_connect(Some(timeout))
        .timeout_per_read(Some(timeout))
        .timeout_per_write(Some(timeout))
        .build()
        .new_agent();
    let mut rq = agent.post(url);
    for (k, v) in headers {
        rq = rq.header(*k, v);
    }
    let r = rq.send(body).map_err(|e| e.to_string())?;
    let code = r.status().as_u16();
    let reason = r.status().canonical_reason().unwrap_or("").to_string();
    let length = r.headers().get("content-length").and_then(|v| v.to_str().ok()?.trim().parse::<usize>().ok());
    let mut b = Vec::new();
    match r.into_body().into_with_config().limit(u64::MAX).reader().read_to_end(&mut b) {
        Ok(_) => {}
        // a TLS peer that hangs up without close_notify: a body that runs
        // to the close is whole, one short of its Content-Length is not
        Err(e) if e.to_string().contains("unexpected eof while reading") && !length.is_some_and(|n| b.len() < n) => {}
        Err(e) => return Err(e.to_string()),
    }
    Ok(Response { code, reason, body: b })
}
