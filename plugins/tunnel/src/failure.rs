//! Maps host errors to a user message and the fixes worth offering.

use crate::messages;
use openidea_plugin::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    OpenPermissions,
    /// The install page of the provider's CLI.
    Install,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    pub fixes: Vec<Fix>,
}

impl Failure {
    fn new(message: String, fixes: &[Fix]) -> Self {
        Self { message, fixes: fixes.to_vec() }
    }
}

pub fn classify(error: &Error, program: &str) -> Failure {
    match error {
        Error::Denied(m) if m.contains("not trusted") => Failure::new(messages::untrusted(program), &[]),
        Error::Denied(_) => Failure::new(messages::not_allowed(program), &[Fix::OpenPermissions]),
        Error::Failed(m) if m.contains("was not found on PATH when this permission was allowed") => {
            Failure::new(messages::not_found(program), &[Fix::Install, Fix::OpenPermissions])
        }
        // The host's text, or the supervisor's own refusal.
        Error::Invalid(m)
            if m.contains("too many processes")
                || m.contains("processes may run at once")
                || m == messages::TOO_MANY =>
        {
            Failure::new(messages::TOO_MANY.into(), &[])
        }
        other => Failure::new(other.to_string(), &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = "cloudflared";

    #[test]
    fn untrusted_project() {
        let e = Error::Denied("project is not trusted for process execution".into());
        assert_eq!(classify(&e, PROGRAM), Failure { message: messages::untrusted(PROGRAM), fixes: vec![] });
    }

    #[test]
    fn capability_refused() {
        let e = Error::Denied("process:cloudflared".into());
        let f = classify(&e, PROGRAM);
        assert_eq!(f.message, messages::not_allowed(PROGRAM));
        assert_eq!(f.fixes, [Fix::OpenPermissions]);
    }

    #[test]
    fn cli_missing() {
        let e = Error::Failed(
            "process:cloudflared: `cloudflared` was not found on PATH when this permission was allowed. Restarting doesn't approve it".into(),
        );
        let f = classify(&e, PROGRAM);
        assert_eq!(f.message, messages::not_found(PROGRAM));
        assert_eq!(f.fixes, [Fix::Install, Fix::OpenPermissions]);
    }

    #[test]
    fn too_many_from_host() {
        let e = Error::Invalid("too many processes (8)".into());
        assert_eq!(classify(&e, PROGRAM), Failure { message: messages::TOO_MANY.into(), fixes: vec![] });
    }

    #[test]
    fn too_many_from_the_real_host() {
        let e = Error::Invalid("at most 8 processes may run at once: release one first".into());
        assert_eq!(classify(&e, PROGRAM), Failure { message: messages::TOO_MANY.into(), fixes: vec![] });
    }

    #[test]
    fn too_many_from_supervisor() {
        let e = Error::Invalid(messages::TOO_MANY.into());
        assert_eq!(classify(&e, PROGRAM).message, messages::TOO_MANY);
    }

    #[test]
    fn other_errors_use_their_text() {
        let e = Error::Failed("boom".into());
        assert_eq!(classify(&e, PROGRAM), Failure { message: "boom".into(), fixes: vec![] });
        let e = Error::Invalid("bad".into());
        assert_eq!(classify(&e, PROGRAM).message, "invalid: bad");
    }
}
