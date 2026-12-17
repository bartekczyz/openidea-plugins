//! Whether a local port speaks https: one probe before a tunnel to it starts.

use crate::target::{self, Scheme, Target, names_scheme};
use openidea_plugin::host;
use openidea_plugin::{Error, HttpRequest, HttpResponse};

/// How long the probe waits for the local server.
const PROBE_TIMEOUT_MS: u32 = 1500;

/// Whether the probe's `https` request reached a TLS server: it answered, or the
/// handshake failed on its certificate or with a TLS alert.
fn speaks_tls(result: &Result<HttpResponse, Error>) -> bool {
    match result {
        Ok(_) => true,
        Err(Error::Failed(message)) => {
            let message = message.to_ascii_lowercase();
            message.contains("certificate") || message.contains("fatal alert")
        }
        Err(_) => false,
    }
}

/// `target` as `input` named it, or over https when it is a local port typed without a
/// scheme whose server speaks https.
pub(crate) fn resolve(input: &str, target: Target) -> Target {
    if names_scheme(input) || !target.is_local() || target.scheme == Scheme::Https {
        return target;
    }
    let probe = HttpRequest {
        method: "HEAD".into(),
        url: format!("https://{}/", target.label()),
        timeout_ms: Some(PROBE_TIMEOUT_MS),
        ..HttpRequest::default()
    };
    if speaks_tls(&host::fetch(&probe)) { Target { scheme: Scheme::Https, ..target } } else { target }
}

/// What an edited target `input` means for a tunnel sharing `current`: the same host and
/// port without a scheme keeps the current scheme, anything else is resolved. `None` when
/// `input` doesn't parse.
pub(crate) fn resolve_edit(input: &str, current: &Target) -> Option<Target> {
    let target = target::parse(input).ok()?;
    let same_port = target.port == current.port && target.host.eq_ignore_ascii_case(&current.host);
    if same_port && !names_scheme(input) {
        return Some(Target { scheme: current.scheme, ..target });
    }
    Some(resolve(input, target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::parse;
    use openidea_plugin::mock::MockHost;

    fn failed(message: &str) -> Result<HttpResponse, Error> {
        Err(Error::Failed(message.into()))
    }

    fn status(status: u16) -> Result<HttpResponse, Error> {
        Ok(HttpResponse { status, ..HttpResponse::default() })
    }

    #[test]
    fn any_answer_or_a_tls_failure_speaks_tls() {
        for result in [
            status(200),
            status(400),
            status(404),
            failed("invalid peer certificate: UnknownIssuer"),
            failed("received fatal alert: HandshakeFailure"),
            failed("Invalid Peer Certificate: Expired"),
        ] {
            assert!(speaks_tls(&result), "{result:?}");
        }
    }

    #[test]
    fn other_failures_do_not() {
        for result in [
            failed("tcp connect error: Connection refused (os error 61)"),
            failed("received corrupt message of type InvalidContentType"),
            failed("operation timed out"),
            Err(Error::Denied("net:localhost".into())),
            Err(Error::Invalid("x".into())),
        ] {
            assert!(!speaks_tls(&result), "{result:?}");
        }
    }

    /// A mock IDE with `net:localhost` and `net:127.0.0.1` whose local server answers `answer`.
    fn host(answer: fn() -> Result<HttpResponse, Error>) -> MockHost {
        let host = MockHost::install().with_capabilities(&["net:localhost", "net:127.0.0.1"]);
        host.on_fetch(move |_| answer());
        host
    }

    fn resolved(input: &str) -> String {
        resolve(input, parse(input).unwrap()).origin()
    }

    #[test]
    fn a_tls_port_becomes_https_after_one_head_request() {
        let host = host(|| status(404));
        assert_eq!(resolved("5173"), "https://localhost:5173");
        assert_eq!(resolved("127.0.0.1:8443"), "https://127.0.0.1:8443");
        let requests = host.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            (requests[0].method.as_str(), requests[0].url.as_str(), requests[0].timeout_ms),
            ("HEAD", "https://localhost:5173/", Some(PROBE_TIMEOUT_MS))
        );
        assert_eq!(requests[1].url, "https://127.0.0.1:8443/");
        assert!(requests[0].headers.is_empty() && requests[0].body.is_none());
    }

    #[test]
    fn a_plain_port_stays_http() {
        let _host = host(|| failed("received corrupt message of type InvalidContentType"));
        assert_eq!(resolved("5173"), "http://localhost:5173");
    }

    #[test]
    fn without_the_capability_nothing_is_probed() {
        let host = MockHost::install();
        host.on_fetch(|_| status(200));
        assert_eq!(resolved("5173"), "http://localhost:5173");
        assert!(host.requests().is_empty());
    }

    #[test]
    fn a_named_scheme_or_another_machine_is_not_probed() {
        let host = host(|| status(200));
        assert_eq!(resolved("http://localhost:5173"), "http://localhost:5173");
        assert_eq!(resolved("https://localhost:5173"), "https://localhost:5173");
        assert_eq!(resolved("example.com:8080"), "http://example.com:8080");
        assert!(host.requests().is_empty());
    }

    #[test]
    fn an_edit_to_the_same_port_keeps_the_scheme() {
        let host = host(|| failed("tcp connect error: Connection refused (os error 61)"));
        let https = parse("https://localhost:5173").unwrap();
        for same in ["5173", "localhost:5173", "LOCALHOST:5173/"] {
            assert_eq!(resolve_edit(same, &https).map(|t| t.scheme), Some(Scheme::Https), "{same:?}");
        }
        assert!(host.requests().is_empty());
        assert_eq!(resolve_edit("http://localhost:5173", &https).unwrap().origin(), "http://localhost:5173");
        assert_eq!(resolve_edit("127.0.0.1:5173", &https).unwrap().origin(), "http://127.0.0.1:5173");
        assert_eq!(host.requests().len(), 1, "another host is probed");
    }

    #[test]
    fn an_edit_to_another_port_is_probed() {
        let host = host(|| status(200));
        let http = parse("5173").unwrap();
        assert_eq!(resolve_edit("4000", &http).unwrap().origin(), "https://localhost:4000");
        assert_eq!(host.requests().len(), 1);
        assert_eq!(resolve_edit("abc", &http), None);
    }
}
