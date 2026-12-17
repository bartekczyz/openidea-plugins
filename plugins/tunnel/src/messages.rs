//! Every user-facing string of the plugin.

pub const INVALID_TARGET: &str = "Enter a port (1–65535), host:port or an http(s) URL.";
pub const TOO_MANY: &str = "At most 8 tunnels can run at once. Stop one first.";

pub(crate) fn untrusted(program: &str) -> String {
    format!("This project is not trusted, so {program} can't run. Trust the project and try again.")
}

pub(crate) fn not_allowed(program: &str) -> String {
    format!(
        "{program} is not allowed, or it changed since you allowed it (for example after an upgrade). Allow it again in the plugin's permissions."
    )
}

pub(crate) fn not_found(program: &str) -> String {
    format!(
        "{program} was not found when its permission was allowed. Install it, then clear and select its permission again in Settings › Plugins."
    )
}

pub(crate) const PUBLIC_LINK_NOTE: &str = "Anyone with this link can open it.";

pub const NOT_RETRYABLE: &str = "Only a stopped or failed tunnel can be started again.";

pub(crate) fn exited(program: &str, code: i32, last_line: Option<&str>) -> String {
    match last_line {
        Some(line) => format!("{program} exited with code {code}: {line}"),
        None => format!("{program} exited with code {code}"),
    }
}

pub(crate) fn no_url(program: &str, seconds: u64) -> String {
    format!("{program} printed no URL within {seconds} seconds.")
}

pub(crate) fn poll_failed(program: &str, error: &str) -> String {
    format!("{program} stopped: {error}")
}
