//! Whether a local port speaks https: probed right before each start of a tunnel to it.

use crate::target::{self, Scheme, Target, names_scheme};
use openidea_plugin::host;
use openidea_plugin::{Error, HttpRequest, HttpResponse};

/// How long each probe waits for the local server.
const PROBE_TIMEOUT_MS: u32 = 1500;
/// The hosts probed: those the plugin holds `net:` for. `[::1]` has no such capability, and
/// its refusal could pass for a refused redirect (see `speaks_tls`).
const PROBED_HOSTS: [&str; 2] = ["localhost", "127.0.0.1"];

/// Whether the probe's `https` request to `host` reached a TLS server: it answered, the
/// handshake failed on its certificate or with a TLS alert, or the IDE refused a redirect it
/// answered with (only a refused `net:<host>` means the probe itself never went out).
fn speaks_tls(result: &Result<HttpResponse, Error>, host: &str) -> bool {
    match result {
        Ok(_) => true,
        Err(Error::Failed(message)) => {
            let message = message.to_ascii_lowercase();
            message.contains("certificate") || message.contains("fatal alert")
        }
        Err(Error::Denied(capability)) => !capability.eq_ignore_ascii_case(&format!("net:{host}")),
        Err(_) => false,
    }
}

/// Whether a request failed because it waited too long: the server may still be busy.
fn timed_out(result: &Result<HttpResponse, Error>) -> bool {
    matches!(result, Err(Error::Failed(message)) if message.to_ascii_lowercase().contains("timed out"))
}

/// Whether a plain `http` request failed the way a TLS server fails it: it dropped or reset
/// the connection, or sent a TLS alert where an HTTP answer goes. Not an answer (a plain
/// server), a timeout (no telling) or a failure to connect (no server).
fn rejects_plaintext(result: &Result<HttpResponse, Error>) -> bool {
    let Err(Error::Failed(message)) = result else { return false };
    let message = message.to_ascii_lowercase();
    !["timed out", "connect error", "trying to connect", "refused"].iter().any(|m| message.contains(m))
}

/// A `HEAD` request of `url` with the probe's timeout.
fn head(url: String) -> HttpRequest {
    HttpRequest { method: "HEAD".into(), url, timeout_ms: Some(PROBE_TIMEOUT_MS), ..HttpRequest::default() }
}

/// Whether the server of local port `target` speaks https: its `https` probe says so, or that
/// probe timed out (a TLS server busy compiling its first page answers late) and a plain
/// `http` one was then rejected.
fn serves_https(target: &Target) -> bool {
    let tls = host::fetch(&head(format!("https://{}/", target.label())));
    if speaks_tls(&tls, &target.host) {
        return true;
    }
    timed_out(&tls) && rejects_plaintext(&host::fetch(&head(format!("http://{}/", target.label()))))
}

/// `target`, over https when it is a local http port whose server speaks https (a typed
/// `http://` too: http to a TLS port can't work). An https target or another machine's port
/// is never probed, and https is never downgraded.
pub(crate) fn resolve(target: Target) -> Target {
    let probed = target.scheme == Scheme::Http && PROBED_HOSTS.iter().any(|h| target.host.eq_ignore_ascii_case(h));
    if probed && serves_https(&target) { Target { scheme: Scheme::Https, ..target } } else { target }
}

/// What an edited target `input` means for a tunnel sharing `current`: the same host and
/// port without a scheme keeps the current scheme, anything else is the target as parsed (a
/// restart probes it). `None` when `input` doesn't parse.
pub(crate) fn resolve_edit(input: &str, current: &Target) -> Option<Target> {
    let target = target::parse(input).ok()?;
    let same_port = target.port == current.port && target.host.eq_ignore_ascii_case(&current.host);
    let scheme = if same_port && !names_scheme(input) { current.scheme } else { target.scheme };
    Some(Target { scheme, ..target })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::parse;
    use openidea_plugin::mock::MockHost;

    type Answer = fn() -> Result<HttpResponse, Error>;

    const REFUSED: &str = "tcp connect error: Connection refused (os error 61)";
    const PLAIN_HTTP: &str = "received corrupt message of type InvalidContentType";
    const TIMED_OUT: &str = "operation timed out";
    const CLOSED: &str = "connection closed before message completed";

    fn failed(message: &str) -> Result<HttpResponse, Error> {
        Err(Error::Failed(message.into()))
    }

    fn denied(capability: &str) -> Result<HttpResponse, Error> {
        Err(Error::Denied(capability.into()))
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
            assert!(speaks_tls(&result, "localhost"), "{result:?}");
        }
    }

    #[test]
    fn other_failures_do_not() {
        for result in [failed(REFUSED), failed(PLAIN_HTTP), failed(TIMED_OUT), denied("net:localhost")] {
            assert!(!speaks_tls(&result, "localhost"), "{result:?}");
        }
        assert!(!speaks_tls(&Err(Error::Invalid("x".into())), "localhost"));
        assert!(!speaks_tls(&denied("net:127.0.0.1"), "127.0.0.1"));
        assert!(!speaks_tls(&denied("net:localhost"), "LOCALHOST"));
    }

    #[test]
    fn a_refused_redirect_came_over_tls() {
        assert!(speaks_tls(&denied("net:login.example.com"), "localhost"));
        assert!(speaks_tls(&denied("net.http:localhost"), "localhost"));
        assert!(speaks_tls(&denied("net:localhost"), "127.0.0.1"));
    }

    #[test]
    fn a_dropped_or_reset_connection_rejects_plaintext() {
        for message in [
            CLOSED,
            "Connection Closed Before Message Completed",
            "invalid HTTP version parsed",
            "connection reset",
            "connection error: Connection reset by peer (os error 54)",
        ] {
            assert!(rejects_plaintext(&failed(message)), "{message:?}");
        }
    }

    #[test]
    fn an_answer_a_timeout_or_no_server_does_not() {
        for result in [
            status(200),
            status(400),
            failed(TIMED_OUT),
            failed("Operation Timed Out"),
            failed(REFUSED),
            failed("error trying to connect: Connection refused"),
            denied("net:localhost"),
            Err(Error::Invalid("x".into())),
            Err(Error::Cancelled),
        ] {
            assert!(!rejects_plaintext(&result), "{result:?}");
        }
    }

    /// A mock IDE with `net:localhost` and `net:127.0.0.1` whose local server answers
    /// `https` requests with `https` and plain `http` ones with `http`.
    fn server(https: Answer, http: Answer) -> MockHost {
        let host = MockHost::install().with_capabilities(&["net:localhost", "net:127.0.0.1"]);
        host.on_fetch(move |r| if r.url.starts_with("https://") { https() } else { http() });
        host
    }

    /// A mock IDE whose local server answers every request with `answer`.
    fn host(answer: Answer) -> MockHost {
        server(answer, answer)
    }

    /// The probes sent, as `METHOD url`.
    fn probes(host: &MockHost) -> Vec<String> {
        host.requests().iter().map(|r| format!("{} {}", r.method, r.url)).collect()
    }

    fn resolved(input: &str) -> String {
        resolve(parse(input).unwrap()).origin()
    }

    #[test]
    fn a_tls_port_becomes_https_after_one_head_request() {
        let host = host(|| status(404));
        assert_eq!(resolved("5173"), "https://localhost:5173");
        assert_eq!(resolved("127.0.0.1:8443"), "https://127.0.0.1:8443");
        assert_eq!(probes(&host), ["HEAD https://localhost:5173/", "HEAD https://127.0.0.1:8443/"]);
        let request = &host.requests()[0];
        assert_eq!(request.timeout_ms, Some(PROBE_TIMEOUT_MS));
        assert!(request.headers.is_empty() && request.body.is_none());
    }

    #[test]
    fn a_typed_http_url_of_a_tls_port_is_probed_too() {
        let host = host(|| failed("invalid peer certificate: UnknownIssuer"));
        assert_eq!(resolved("http://localhost:5173"), "https://localhost:5173");
        assert_eq!(probes(&host), ["HEAD https://localhost:5173/"]);
    }

    #[test]
    fn a_plain_port_stays_http() {
        let host = host(|| failed(PLAIN_HTTP));
        assert_eq!(resolved("5173"), "http://localhost:5173");
        assert_eq!(probes(&host).len(), 1);
    }

    #[test]
    fn without_the_capability_nothing_is_probed() {
        let host = MockHost::install();
        host.on_fetch(|_| status(200));
        assert_eq!(resolved("5173"), "http://localhost:5173");
        assert!(host.requests().is_empty());
    }

    #[test]
    fn https_another_machine_or_the_ipv6_loopback_is_never_probed() {
        let host = host(|| status(200));
        assert_eq!(resolved("https://localhost:5173"), "https://localhost:5173");
        assert_eq!(resolved("example.com:8080"), "http://example.com:8080");
        assert_eq!(resolved("http://example.com:8080"), "http://example.com:8080");
        // No `net:` capability can name it, and its refusal would pass for a redirect.
        assert_eq!(resolved("[::1]:5173"), "http://[::1]:5173");
        assert!(host.requests().is_empty());
    }

    #[test]
    fn a_redirect_the_ide_refused_is_https() {
        let _host = host(|| denied("net:login.example.com"));
        assert_eq!(resolved("5173"), "https://localhost:5173");
    }

    #[test]
    fn a_slow_tls_server_is_found_by_a_plain_http_probe() {
        let host = server(|| failed(TIMED_OUT), || failed(CLOSED));
        assert_eq!(resolved("5173"), "https://localhost:5173");
        assert_eq!(probes(&host), ["HEAD https://localhost:5173/", "HEAD http://localhost:5173/"]);
        assert!(host.requests().iter().all(|r| r.timeout_ms == Some(PROBE_TIMEOUT_MS)));
    }

    #[test]
    fn a_slow_server_that_answers_or_ignores_plain_http_stays_http() {
        for http in [(|| status(200)) as Answer, || failed(TIMED_OUT), || failed(REFUSED)] {
            let host = server(|| failed(TIMED_OUT), http);
            assert_eq!(resolved("5173"), "http://localhost:5173");
            assert_eq!(probes(&host).len(), 2);
        }
    }

    #[test]
    fn only_a_timeout_sends_the_plain_http_probe() {
        for https in [(|| failed(REFUSED)) as Answer, || failed(PLAIN_HTTP), || denied("net:localhost")] {
            let host = server(https, || failed(CLOSED));
            assert_eq!(resolved("5173"), "http://localhost:5173");
            assert!(probes(&host).len() <= 1, "{:?}", probes(&host));
        }
    }

    #[test]
    fn an_edit_to_the_same_port_keeps_the_scheme() {
        let host = host(|| failed(REFUSED));
        let https = parse("https://localhost:5173").unwrap();
        for same in ["5173", "localhost:5173", "LOCALHOST:5173/"] {
            assert_eq!(resolve_edit(same, &https).map(|t| t.scheme), Some(Scheme::Https), "{same:?}");
        }
        assert!(host.requests().is_empty());
    }

    #[test]
    fn any_other_edit_is_the_target_as_typed_without_a_probe() {
        let host = host(|| status(200));
        let https = parse("https://localhost:5173").unwrap();
        assert_eq!(resolve_edit("http://localhost:5173", &https).unwrap().origin(), "http://localhost:5173");
        assert_eq!(resolve_edit("127.0.0.1:5173", &https).unwrap().origin(), "http://127.0.0.1:5173");
        let http = parse("5173").unwrap();
        assert_eq!(resolve_edit("4000", &http).unwrap().origin(), "http://localhost:4000");
        assert_eq!(resolve_edit("abc", &http), None);
        assert!(host.requests().is_empty(), "the restart probes");
    }
}
